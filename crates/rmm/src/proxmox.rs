//! Informe de Proxmox VE, compartido entre el agente Linux (lo corre en el nodo)
//! y la app (lo corre por SSH cuando el Proxmox está registrado sin agente).
//!
//! Se arma en dos pasadas de comandos de shell: primero lo del cluster
//! (`base_cmds`), y con eso los de cada nodo (`node_cmds`). Quien lo usa decide
//! cómo correrlos (local, o todos juntos en un solo script por SSH con
//! `script` + `split_script`) y `build` arma el JSON con lo que devolvieron.
//! `pvesh` responde por los demás nodos (pasa por la API del cluster); lo que
//! solo se ve desde la consola de cada nodo (actualizaciones con su origen,
//! kernel nuevo, pools ZFS) se pregunta por SSH entre nodos, que Proxmox ya deja
//! configurado para root.

use base64::Engine;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

/// Lo que se pregunta en la consola de cada nodo. Una línea por dato.
pub const PROBE: &str = r#"
echo "KERNEL=$(uname -r)"
echo "NEWEST=$(ls /boot/vmlinuz-* 2>/dev/null | sed 's|/boot/vmlinuz-||' | sort -V | tail -n1)"
apt-get -s -o Debug::NoLocking=1 dist-upgrade 2>/dev/null | grep '^Inst '
command -v zpool >/dev/null 2>&1 && zpool list -H -o name,health,size,alloc,cap 2>/dev/null | sed 's/^/ZPOOL /'
for f in /sys/class/thermal/thermal_zone*/temp; do [ -r "$f" ] && echo "TEMP=$(cat "$f")"; done 2>/dev/null
exit 0
"#;

const MARK: &str = "@@AGENTDESK@@ ";

fn s(v: &Value, k: &str) -> String {
    match v.get(k) {
        Some(Value::String(x)) => x.clone(),
        Some(Value::Number(x)) => x.to_string(),
        _ => String::new(),
    }
}
fn n(v: &Value, k: &str) -> f64 {
    match v.get(k) {
        Some(Value::Number(x)) => x.as_f64().unwrap_or(0.0),
        Some(Value::String(x)) => x.parse().unwrap_or(0.0),
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        _ => 0.0,
    }
}
fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}
fn safe(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}
fn safe_ip(ip: &str) -> bool {
    !ip.is_empty() && ip.chars().all(|c| c.is_ascii_hexdigit() || matches!(c, '.' | ':'))
}
fn pvesh(path: &str, extra: &str) -> String {
    format!("timeout 60 pvesh get {path} --output-format json {extra}")
}

/// Comandos de la primera pasada: clave → línea de shell.
pub fn base_cmds() -> Vec<(String, String)> {
    vec![
        ("hostname".into(), "hostname -s".into()),
        ("status".into(), pvesh("/cluster/status", "")),
        ("resources".into(), pvesh("/cluster/resources", "")),
        ("storage".into(), pvesh("/storage", "")),
        ("tasks".into(), pvesh("/cluster/tasks", "")),
        ("ceph".into(), pvesh("/cluster/ceph/status", "")),
        ("ha".into(), pvesh("/cluster/ha/status/current", "")),
    ]
}

fn parse(raw: &HashMap<String, String>, k: &str) -> Option<Value> {
    raw.get(k).and_then(|t| serde_json::from_str(t.trim()).ok())
}

/// Nodos del cluster: (nombre, en línea, es el local, IP).
fn nodes_of(raw: &HashMap<String, String>) -> Vec<(String, bool, bool, String)> {
    let local_name = raw.get("hostname").map(|h| h.trim().split('.').next().unwrap_or("").to_string()).unwrap_or_default();
    let status = parse(raw, "status").and_then(|v| v.as_array().cloned()).unwrap_or_default();
    let mut out: Vec<(String, bool, bool, String)> = status
        .iter()
        .filter(|e| s(e, "type") == "node")
        .map(|e| {
            let name = s(e, "name");
            let local = n(e, "local") > 0.0 || name == local_name;
            (name, n(e, "online") > 0.0, local, s(e, "ip"))
        })
        .collect();
    if out.is_empty() && !local_name.is_empty() {
        out.push((local_name, true, true, String::new()));
    }
    out
}

/// Comando que corre `PROBE` en el nodo (local o con un salto SSH como root).
fn probe_cmd(local: bool, ip: &str) -> Option<String> {
    let b = base64::engine::general_purpose::STANDARD.encode(PROBE);
    if local {
        Some(format!("echo {b} | base64 -d | timeout 120 sh -s"))
    } else if safe_ip(ip) {
        Some(format!(
            "echo {b} | base64 -d | timeout 120 ssh -T -o BatchMode=yes -o ConnectTimeout=6 -o StrictHostKeyChecking=accept-new -o LogLevel=ERROR root@{ip} sh -s"
        ))
    } else {
        None
    }
}

/// Comandos de la segunda pasada (por nodo y por almacenamiento de backups).
pub fn node_cmds(raw: &HashMap<String, String>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let nodes = nodes_of(raw);
    for (name, online, local, ip) in &nodes {
        if !online || !safe(name) {
            continue;
        }
        for (k, p) in [("version", "version"), ("nstatus", "status"), ("nstorage", "storage"), ("disks", "disks/list"), ("certs", "certificates/info")] {
            out.push((format!("{k}:{name}"), pvesh(&format!("/nodes/{name}/{p}"), "")));
        }
        if let Some(c) = probe_cmd(*local, ip) {
            out.push((format!("probe:{name}"), c));
        }
    }
    // Último backup por VM: contenido de los almacenamientos que guardan backups
    // (los compartidos se preguntan una sola vez).
    let storage_cfg = parse(raw, "storage").and_then(|v| v.as_array().cloned()).unwrap_or_default();
    for st in &storage_cfg {
        if !s(st, "content").split(',').any(|c| c == "backup") || n(st, "disable") > 0.0 {
            continue;
        }
        let name = s(st, "storage");
        if !safe(&name) {
            continue;
        }
        let shared = n(st, "shared") > 0.0 || matches!(s(st, "type").as_str(), "pbs" | "nfs" | "cifs" | "cephfs");
        let allowed = s(st, "nodes");
        for (node, online, _, _) in nodes.iter().filter(|x| x.1 && safe(&x.0)) {
            if !online || (!allowed.is_empty() && !allowed.split(',').any(|x| x == node)) {
                continue;
            }
            out.push((format!("backups:{node}:{name}"), pvesh(&format!("/nodes/{node}/storage/{name}/content"), "--content backup")));
            if shared {
                break;
            }
        }
    }
    out
}

/// Un solo script que corre todos los comandos y separa sus salidas con marcas.
pub fn script(cmds: &[(String, String)]) -> String {
    let mut sc = String::new();
    for (k, c) in cmds {
        sc.push_str(&format!("echo '{MARK}{k}'\n( {c} ) 2>/dev/null\necho\n"));
    }
    sc.push_str("exit 0\n");
    sc
}

/// Comando para correr `script(cmds)` en una sola llamada (base64, sin problemas de comillas).
pub fn script_cmd(cmds: &[(String, String)]) -> String {
    let b = base64::engine::general_purpose::STANDARD.encode(script(cmds));
    format!("sh -c 'echo {b} | base64 -d | sh -s'")
}

/// Separa la salida de `script` por clave.
pub fn split_script(out: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut key: Option<String> = None;
    let mut buf = String::new();
    for line in out.lines() {
        if let Some(k) = line.strip_prefix(MARK) {
            if let Some(prev) = key.take() {
                map.insert(prev, std::mem::take(&mut buf));
            }
            key = Some(k.trim().to_string());
        } else if key.is_some() {
            buf.push_str(line);
            buf.push('\n');
        }
    }
    if let Some(prev) = key {
        map.insert(prev, buf);
    }
    map
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Update {
    pub pkg: String,
    pub old: String,
    pub new: String,
    pub origin: String,
    pub security: bool,
    pub critical: bool,
}

/// Paquetes cuya actualización de seguridad cuenta como crítica: los que
/// atienden la red o dan root (SSH, TLS, libc, sudo, kernel, QEMU, Proxmox).
pub fn is_critical_pkg(pkg: &str) -> bool {
    const EXACT: &[&str] = &[
        "openssh-server", "openssh-client", "openssh-sftp-server", "openssl", "libc6", "libc-bin", "sudo",
        "polkitd", "libpolkit-gobject-1-0", "xz-utils", "liblzma5", "pve-qemu-kvm", "qemu-server", "pve-manager",
        "proxmox-ve", "pve-cluster", "libpve-access-control", "proxmox-widget-toolkit", "lxc-pve", "corosync",
        "libssh-4", "libgnutls30", "curl", "libcurl4", "systemd",
    ];
    EXACT.contains(&pkg)
        || pkg.starts_with("libssl")
        || pkg.starts_with("linux-image")
        || pkg.starts_with("proxmox-kernel")
        || pkg.starts_with("pve-kernel")
        || pkg.starts_with("libpam")
}

/// `Inst pkg [old] (new Origen:release [arch])` de `apt-get -s dist-upgrade`.
pub fn parse_inst(line: &str) -> Option<Update> {
    let rest = line.strip_prefix("Inst ")?;
    let mut it = rest.splitn(2, ' ');
    let pkg = it.next()?.to_string();
    let tail = it.next().unwrap_or("");
    let old = tail.strip_prefix('[').and_then(|t| t.split(']').next()).unwrap_or("").to_string();
    let paren = tail.find('(').map(|i| &tail[i + 1..]).unwrap_or("");
    let paren = paren.split(')').next().unwrap_or("");
    let mut p = paren.split_whitespace();
    let new = p.next().unwrap_or("").to_string();
    let origin = p.next().unwrap_or("").split(':').next().unwrap_or("").trim_end_matches(',').to_string();
    let security = paren.to_ascii_lowercase().contains("security");
    let critical = security && is_critical_pkg(&pkg);
    Some(Update { pkg, old, new, origin, security, critical })
}

#[derive(Debug, Default, Clone, Serialize, PartialEq)]
pub struct Probe {
    pub kernel: String,
    pub newest_kernel: String,
    pub updates: Vec<Update>,
    pub zfs: Vec<Value>,
    pub temp_c: Option<f64>,
}

pub fn parse_probe(txt: &str) -> Probe {
    let mut p = Probe::default();
    for line in txt.lines() {
        if let Some(k) = line.strip_prefix("KERNEL=") {
            p.kernel = k.trim().to_string();
        } else if let Some(k) = line.strip_prefix("NEWEST=") {
            p.newest_kernel = k.trim().to_string();
        } else if line.starts_with("Inst ") {
            if let Some(u) = parse_inst(line) {
                p.updates.push(u);
            }
        } else if let Some(z) = line.strip_prefix("ZPOOL ") {
            let f: Vec<&str> = z.split('\t').collect();
            if f.len() >= 5 {
                p.zfs.push(json!({
                    "name": f[0], "health": f[1], "size": f[2], "alloc": f[3],
                    "cap_pct": f[4].trim_end_matches('%').parse::<f64>().unwrap_or(0.0),
                }));
            }
        } else if let Some(t) = line.strip_prefix("TEMP=") {
            if let Ok(m) = t.trim().parse::<f64>() {
                let c = m / 1000.0;
                if c > 0.0 && c < 150.0 && p.temp_c.is_none_or(|x| c > x) {
                    p.temp_c = Some(c);
                }
            }
        }
    }
    p
}

/// ¿Corre un kernel más viejo que el último instalado? (hay que reiniciar)
pub fn reboot_required(kernel: &str, newest: &str) -> bool {
    !kernel.is_empty() && !newest.is_empty() && kernel != newest && vercmp(newest, kernel) == std::cmp::Ordering::Greater
}

fn vercmp(a: &str, b: &str) -> std::cmp::Ordering {
    let parts = |x: &str| -> Vec<u64> { x.split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty()).map(|p| p.parse().unwrap_or(0)).collect() };
    parts(a).cmp(&parts(b))
}

/// Arma el informe con las salidas de las dos pasadas (todas en un mismo mapa).
pub fn build(raw: &HashMap<String, String>) -> Value {
    let local_name = raw.get("hostname").map(|h| h.trim().split('.').next().unwrap_or("").to_string()).unwrap_or_default();
    let status = parse(raw, "status").and_then(|v| v.as_array().cloned()).unwrap_or_default();
    let cl = status.iter().find(|e| s(e, "type") == "cluster");
    let standalone = cl.is_none();
    let cluster_name = cl.map(|c| s(c, "name")).unwrap_or_else(|| local_name.clone());
    let quorate = cl.map(|c| n(c, "quorate") > 0.0).unwrap_or(true);
    let resources = parse(raw, "resources").and_then(|v| v.as_array().cloned()).unwrap_or_default();

    let mut last_backup: HashMap<u64, u64> = HashMap::new();
    for (k, txt) in raw {
        if !k.starts_with("backups:") {
            continue;
        }
        let items: Vec<Value> = serde_json::from_str(txt.trim()).unwrap_or_default();
        for it in items {
            let vmid = n(&it, "vmid") as u64;
            let ct = n(&it, "ctime") as u64;
            if vmid > 0 && ct > last_backup.get(&vmid).copied().unwrap_or(0) {
                last_backup.insert(vmid, ct);
            }
        }
    }

    let guests: Vec<Value> = resources
        .iter()
        .filter(|r| matches!(s(r, "type").as_str(), "qemu" | "lxc"))
        .map(|r| {
            let vmid = n(r, "vmid") as u64;
            json!({
                "vmid": vmid, "name": s(r, "name"), "type": s(r, "type"), "node": s(r, "node"),
                "status": s(r, "status"), "template": n(r, "template") > 0.0,
                "cpu": n(r, "cpu"), "maxcpu": n(r, "maxcpu"), "mem": n(r, "mem"), "maxmem": n(r, "maxmem"),
                "disk": n(r, "disk"), "maxdisk": n(r, "maxdisk"), "uptime": n(r, "uptime"), "tags": s(r, "tags"),
                "hastate": s(r, "hastate"),
                "last_backup": last_backup.get(&vmid).copied(),
            })
        })
        .collect();

    let mut nodes = Vec::new();
    for (name, online, local, ip) in nodes_of(raw) {
        let res = resources.iter().find(|r| s(r, "type") == "node" && s(r, "node") == name);
        let mut node = json!({
            "name": name, "online": online, "local": local, "ip": ip,
            "cpu": res.map(|r| n(r, "cpu")).unwrap_or(0.0), "maxcpu": res.map(|r| n(r, "maxcpu")).unwrap_or(0.0),
            "mem": res.map(|r| n(r, "mem")).unwrap_or(0.0), "maxmem": res.map(|r| n(r, "maxmem")).unwrap_or(0.0),
            "disk": res.map(|r| n(r, "disk")).unwrap_or(0.0), "maxdisk": res.map(|r| n(r, "maxdisk")).unwrap_or(0.0),
            "uptime": res.map(|r| n(r, "uptime")).unwrap_or(0.0),
        });
        if online {
            let o = node.as_object_mut().expect("objeto");
            let get = |k: &str| parse(raw, &format!("{k}:{name}"));
            if let Some(v) = get("version") {
                o.insert("version".into(), json!(s(&v, "version")));
                o.insert("release".into(), json!(s(&v, "release")));
            }
            if let Some(v) = get("nstatus") {
                o.insert("loadavg".into(), v.get("loadavg").cloned().unwrap_or(Value::Null));
                o.insert("swap".into(), v.get("swap").cloned().unwrap_or(Value::Null));
                o.insert("cpu_model".into(), json!(v.get("cpuinfo").map(|c| s(c, "model")).unwrap_or_default()));
            }
            if let Some(v) = get("nstorage") {
                let list: Vec<Value> = v.as_array().cloned().unwrap_or_default().iter().map(|st| json!({
                    "storage": s(st, "storage"), "type": s(st, "type"), "shared": n(st, "shared") > 0.0,
                    "active": n(st, "active") > 0.0, "enabled": n(st, "enabled") > 0.0 || st.get("enabled").is_none(),
                    "total": n(st, "total"), "used": n(st, "used"), "avail": n(st, "avail"), "content": s(st, "content"),
                })).collect();
                o.insert("storages".into(), json!(list));
            }
            if let Some(v) = get("disks") {
                let list: Vec<Value> = v.as_array().cloned().unwrap_or_default().iter().map(|d| json!({
                    "dev": s(d, "devpath"), "model": s(d, "model"), "health": s(d, "health"),
                    "wearout": d.get("wearout").cloned().unwrap_or(Value::Null), "size": n(d, "size"), "type": s(d, "type"),
                })).collect();
                o.insert("disks".into(), json!(list));
            }
            if let Some(v) = get("certs") {
                let list: Vec<Value> = v.as_array().cloned().unwrap_or_default().iter().map(|c| json!({
                    "file": s(c, "filename"), "notafter": n(c, "notafter"), "subject": s(c, "subject"),
                })).collect();
                o.insert("certs".into(), json!(list));
            }
            match raw.get(&format!("probe:{name}")).filter(|t| t.contains("KERNEL=")) {
                Some(txt) => {
                    let p = parse_probe(txt);
                    let sec = p.updates.iter().filter(|u| u.security).count();
                    let crit: Vec<&str> = p.updates.iter().filter(|u| u.critical).map(|u| u.pkg.as_str()).collect();
                    o.insert("kernel".into(), json!(p.kernel));
                    o.insert("newest_kernel".into(), json!(p.newest_kernel));
                    o.insert("reboot_required".into(), json!(reboot_required(&p.kernel, &p.newest_kernel)));
                    o.insert("zfs".into(), json!(p.zfs));
                    o.insert("temp_c".into(), json!(p.temp_c));
                    o.insert("updates".into(), json!({
                        "total": p.updates.len(), "security": sec, "critical": crit,
                        "list": p.updates.iter().take(300).collect::<Vec<_>>(),
                    }));
                    o.insert("probe".into(), json!(true));
                }
                None => {
                    o.insert("probe".into(), json!(false));
                }
            }
        }
        nodes.push(node);
    }

    let since = now().saturating_sub(24 * 3600);
    let failed_tasks: Vec<Value> = parse(raw, "tasks")
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .filter(|t| {
            let st = s(t, "status");
            !st.is_empty() && st != "OK" && !st.starts_with("WARNINGS") && n(t, "endtime") as u64 >= since
        })
        .take(40)
        .map(|t| json!({
            "upid": s(&t, "upid"), "node": s(&t, "node"), "type": s(&t, "type"), "id": s(&t, "id"),
            "status": s(&t, "status"), "starttime": n(&t, "starttime"), "endtime": n(&t, "endtime"), "user": s(&t, "user"),
        }))
        .collect();
    let ceph = parse(raw, "ceph").map(|v| json!({ "health": v.get("health").map(|h| s(h, "status")).unwrap_or_default() }));
    let ha = parse(raw, "ha").unwrap_or(Value::Null);

    json!({
        "kind": "proxmox",
        "collected_at": now(),
        "reporter_node": local_name,
        "cluster": { "name": cluster_name, "quorate": quorate, "standalone": standalone },
        "nodes": nodes,
        "guests": guests,
        "failed_tasks": failed_tasks,
        "ceph": ceph,
        "ha": ha,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inst_security_and_critical() {
        let u = parse_inst("Inst openssh-server [1:9.2p1-2+deb12u2] (1:9.2p1-2+deb12u3 Debian-Security:12/stable-security [amd64]) []").unwrap();
        assert_eq!(u.pkg, "openssh-server");
        assert_eq!(u.old, "1:9.2p1-2+deb12u2");
        assert_eq!(u.new, "1:9.2p1-2+deb12u3");
        assert_eq!(u.origin, "Debian-Security");
        assert!(u.security && u.critical);
        let v = parse_inst("Inst pve-manager [8.2.4] (8.2.7 Proxmox:bookworm/pve-no-subscription [amd64])").unwrap();
        assert!(!v.security && !v.critical);
        assert_eq!(v.origin, "Proxmox");
        let w = parse_inst("Inst libtiff6 (4.5.0-6+deb12u1 Debian-Security:12/stable-security [amd64])").unwrap();
        assert!(w.security && !w.critical);
        assert_eq!(w.old, "");
    }

    #[test]
    fn probe_and_reboot() {
        let p = parse_probe("KERNEL=6.8.4-2-pve\nNEWEST=6.8.12-4-pve\nInst sudo [1.9.13p3-1+deb12u1] (1.9.13p3-1+deb12u2 Debian-Security:12/stable-security [amd64])\nZPOOL rpool\tDEGRADED\t928G\t300G\t32%\nTEMP=54000\nTEMP=61000\n");
        assert!(reboot_required(&p.kernel, &p.newest_kernel));
        assert_eq!(p.updates.len(), 1);
        assert!(p.updates[0].critical);
        assert_eq!(p.zfs[0]["health"], "DEGRADED");
        assert_eq!(p.zfs[0]["cap_pct"], 32.0);
        assert_eq!(p.temp_c, Some(61.0));
        assert!(!reboot_required("6.8.12-4-pve", "6.8.12-4-pve"));
    }

    #[test]
    fn script_roundtrip_and_plan() {
        let cmds = vec![("a".to_string(), "echo uno".to_string()), ("b:x".to_string(), "printf 'dos\\ntres'".to_string())];
        let out = format!("{MARK}a\nuno\n\n{MARK}b:x\ndos\ntres\n");
        let m = split_script(&out);
        assert_eq!(m["a"].trim(), "uno");
        assert_eq!(m["b:x"].trim(), "dos\ntres");
        assert!(script_cmd(&cmds).starts_with("sh -c 'echo "));
        let mut raw = HashMap::new();
        raw.insert("hostname".into(), "pve1\n".into());
        raw.insert("status".into(), r#"[{"type":"cluster","name":"casa","quorate":1},{"type":"node","name":"pve1","online":1,"local":1,"ip":"10.0.0.1"},{"type":"node","name":"pve2","online":1,"ip":"10.0.0.2"},{"type":"node","name":"pve3","online":0,"ip":"10.0.0.3"}]"#.into());
        raw.insert("storage".into(), r#"[{"storage":"pbs","type":"pbs","content":"backup"},{"storage":"local","type":"dir","content":"iso,backup"}]"#.into());
        let plan = node_cmds(&raw);
        let keys: Vec<&str> = plan.iter().map(|(k, _)| k.as_str()).collect();
        assert!(keys.contains(&"version:pve1") && keys.contains(&"probe:pve2") && !keys.iter().any(|k| k.ends_with(":pve3")));
        assert_eq!(keys.iter().filter(|k| k.starts_with("backups:") && k.ends_with(":pbs")).count(), 1);
        assert_eq!(keys.iter().filter(|k| k.starts_with("backups:") && k.ends_with(":local")).count(), 2);
        assert!(plan.iter().any(|(k, c)| k == "probe:pve2" && c.contains("root@10.0.0.2")));
        raw.insert("probe:pve1".into(), "KERNEL=6.8.4-2-pve\nNEWEST=6.8.4-2-pve\n".into());
        raw.insert("backups:pve1:pbs".into(), r#"[{"vmid":100,"ctime":1700000000}]"#.into());
        raw.insert("resources".into(), r#"[{"type":"qemu","vmid":100,"name":"w","node":"pve1","status":"running"}]"#.into());
        let rep = build(&raw);
        assert_eq!(rep["cluster"]["name"], "casa");
        assert_eq!(rep["nodes"].as_array().unwrap().len(), 3);
        assert_eq!(rep["nodes"][0]["probe"], true);
        assert_eq!(rep["nodes"][1]["probe"], false);
        assert_eq!(rep["guests"][0]["last_backup"], 1700000000);
    }
}
