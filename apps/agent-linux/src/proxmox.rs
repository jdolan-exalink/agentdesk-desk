//! Informe de Proxmox VE para el servidor (diagnóstico "proxmox").
//!
//! Un solo agente instalado en cualquier nodo alcanza para todo el cluster:
//! `pvesh` responde por los demás nodos (pasa por la API del cluster) y lo que
//! solo se ve desde la consola de cada nodo (actualizaciones con su origen,
//! kernel nuevo, pools ZFS) se pregunta por SSH entre nodos, que Proxmox ya deja
//! configurado para root.

use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// ¿Este equipo es un nodo de Proxmox VE?
pub fn available() -> bool {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join("pvesh").is_file()))
        .unwrap_or(false)
        || std::path::Path::new("/usr/bin/pvesh").exists()
}

/// Corre `cmd args…` con un tope de tiempo y devuelve stdout si salió bien.
fn run(cmd: &str, args: &[&str], secs: u64, stdin: Option<&str>) -> Option<String> {
    let mut c = Command::new("timeout");
    c.arg(secs.to_string()).arg(cmd).args(args);
    c.stdout(Stdio::piped()).stderr(Stdio::null());
    c.stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() });
    let mut child = c.spawn().ok()?;
    if let (Some(input), Some(mut si)) = (stdin, child.stdin.take()) {
        let _ = si.write_all(input.as_bytes());
    }
    let out = child.wait_with_output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn pvesh(path: &str, extra: &[&str]) -> Option<Value> {
    let mut args = vec!["get", path, "--output-format", "json"];
    args.extend_from_slice(extra);
    let txt = run("pvesh", &args, 60, None)?;
    serde_json::from_str(&txt).ok()
}

fn s(v: &Value, k: &str) -> String {
    match v.get(k) {
        Some(Value::String(x)) => x.clone(),
        Some(Value::Number(n)) => n.to_string(),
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

/// Lo que se pregunta en la consola de cada nodo. Una línea por dato.
pub const PROBE: &str = r#"
echo "KERNEL=$(uname -r)"
echo "NEWEST=$(ls /boot/vmlinuz-* 2>/dev/null | sed 's|/boot/vmlinuz-||' | sort -V | tail -n1)"
apt-get -s -o Debug::NoLocking=1 dist-upgrade 2>/dev/null | grep '^Inst '
command -v zpool >/dev/null 2>&1 && zpool list -H -o name,health,size,alloc,cap 2>/dev/null | sed 's/^/ZPOOL /'
for f in /sys/class/thermal/thermal_zone*/temp; do [ -r "$f" ] && echo "TEMP=$(cat "$f")"; done 2>/dev/null
exit 0
"#;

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

fn probe_node(local: bool, ip: &str) -> Option<Probe> {
    let txt = if local {
        run("sh", &["-s"], 120, Some(PROBE))?
    } else {
        if ip.is_empty() {
            return None;
        }
        let target = format!("root@{ip}");
        run(
            "ssh",
            &["-T", "-o", "BatchMode=yes", "-o", "ConnectTimeout=6", "-o", "StrictHostKeyChecking=accept-new", "-o", "LogLevel=ERROR", &target, "sh", "-s"],
            120,
            Some(PROBE),
        )?
    };
    Some(parse_probe(&txt))
}

/// Refresca la lista de paquetes de cada nodo una vez por día (`apt update`
/// por la API, que además deja el aviso de actualizaciones de Proxmox al día).
fn refresh_apt(node: &str) {
    static LAST: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);
    let mut g = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let map = g.get_or_insert_with(HashMap::new);
    if map.get(node).is_some_and(|t| t.elapsed() < Duration::from_secs(24 * 3600)) {
        return;
    }
    map.insert(node.to_string(), Instant::now());
    drop(g);
    let path = format!("/nodes/{node}/apt/update");
    let _ = run("pvesh", &["create", &path, "--quiet", "1"], 30, None);
}

/// Diagnóstico completo del cluster que ve este nodo.
pub fn report() -> Value {
    if !available() {
        return json!({ "kind": "proxmox", "error": "este equipo no es un nodo de Proxmox VE" });
    }
    let local_name = hostname::get().ok().map(|h| h.to_string_lossy().split('.').next().unwrap_or("").to_string()).unwrap_or_default();
    let status = pvesh("/cluster/status", &[]).unwrap_or(Value::Array(vec![]));
    let status = status.as_array().cloned().unwrap_or_default();
    let cl = status.iter().find(|e| s(e, "type") == "cluster");
    let mut nodes_st: Vec<Value> = status.iter().filter(|e| s(e, "type") == "node").cloned().collect();
    if nodes_st.is_empty() {
        nodes_st.push(json!({ "name": local_name, "online": 1, "local": 1, "ip": "" }));
    }
    let standalone = cl.is_none();
    let cluster_name = cl.map(|c| s(c, "name")).unwrap_or_else(|| local_name.clone());
    let quorate = cl.map(|c| n(c, "quorate") > 0.0).unwrap_or(true);

    let resources = pvesh("/cluster/resources", &[]).and_then(|v| v.as_array().cloned()).unwrap_or_default();

    // Último backup por invitado, de los almacenamientos que guardan backups.
    let storage_cfg = pvesh("/storage", &[]).and_then(|v| v.as_array().cloned()).unwrap_or_default();
    let mut last_backup: HashMap<u64, u64> = HashMap::new();
    let mut seen_shared: Vec<String> = Vec::new();
    for st in &storage_cfg {
        if !s(st, "content").split(',').any(|c| c == "backup") || n(st, "disable") > 0.0 {
            continue;
        }
        let name = s(st, "storage");
        let shared = n(st, "shared") > 0.0 || matches!(s(st, "type").as_str(), "pbs" | "nfs" | "cifs" | "cephfs");
        for nd in nodes_st.iter().filter(|x| n(x, "online") > 0.0) {
            if shared && seen_shared.contains(&name) {
                break;
            }
            let node = s(nd, "name");
            let allowed = s(st, "nodes");
            if !allowed.is_empty() && !allowed.split(',').any(|x| x == node) {
                continue;
            }
            let path = format!("/nodes/{node}/storage/{name}/content");
            if let Some(items) = pvesh(&path, &["--content", "backup"]).and_then(|v| v.as_array().cloned()) {
                for it in items {
                    let vmid = n(&it, "vmid") as u64;
                    let ct = n(&it, "ctime") as u64;
                    if vmid > 0 && ct > last_backup.get(&vmid).copied().unwrap_or(0) {
                        last_backup.insert(vmid, ct);
                    }
                }
                if shared {
                    seen_shared.push(name.clone());
                }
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
    for nd in &nodes_st {
        let name = s(nd, "name");
        let online = n(nd, "online") > 0.0;
        let local = n(nd, "local") > 0.0 || name == local_name;
        let ip = s(nd, "ip");
        let res = resources.iter().find(|r| s(r, "type") == "node" && s(r, "node") == name);
        let mut node = json!({
            "name": name, "online": online, "local": local, "ip": ip,
            "cpu": res.map(|r| n(r, "cpu")).unwrap_or(0.0), "maxcpu": res.map(|r| n(r, "maxcpu")).unwrap_or(0.0),
            "mem": res.map(|r| n(r, "mem")).unwrap_or(0.0), "maxmem": res.map(|r| n(r, "maxmem")).unwrap_or(0.0),
            "disk": res.map(|r| n(r, "disk")).unwrap_or(0.0), "maxdisk": res.map(|r| n(r, "maxdisk")).unwrap_or(0.0),
            "uptime": res.map(|r| n(r, "uptime")).unwrap_or(0.0),
        });
        if online {
            refresh_apt(&name);
            let o = node.as_object_mut().expect("objeto");
            if let Some(v) = pvesh(&format!("/nodes/{name}/version"), &[]) {
                o.insert("version".into(), json!(s(&v, "version")));
                o.insert("release".into(), json!(s(&v, "release")));
            }
            if let Some(v) = pvesh(&format!("/nodes/{name}/status"), &[]) {
                o.insert("loadavg".into(), v.get("loadavg").cloned().unwrap_or(Value::Null));
                o.insert("swap".into(), v.get("swap").cloned().unwrap_or(Value::Null));
                o.insert("cpu_model".into(), json!(v.get("cpuinfo").map(|c| s(c, "model")).unwrap_or_default()));
            }
            if let Some(v) = pvesh(&format!("/nodes/{name}/storage"), &[]) {
                let list: Vec<Value> = v.as_array().cloned().unwrap_or_default().iter().map(|st| json!({
                    "storage": s(st, "storage"), "type": s(st, "type"), "shared": n(st, "shared") > 0.0,
                    "active": n(st, "active") > 0.0, "enabled": n(st, "enabled") > 0.0 || st.get("enabled").is_none(),
                    "total": n(st, "total"), "used": n(st, "used"), "avail": n(st, "avail"), "content": s(st, "content"),
                })).collect();
                o.insert("storages".into(), json!(list));
            }
            if let Some(v) = pvesh(&format!("/nodes/{name}/disks/list"), &[]) {
                let list: Vec<Value> = v.as_array().cloned().unwrap_or_default().iter().map(|d| json!({
                    "dev": s(d, "devpath"), "model": s(d, "model"), "health": s(d, "health"),
                    "wearout": d.get("wearout").cloned().unwrap_or(Value::Null), "size": n(d, "size"), "type": s(d, "type"),
                })).collect();
                o.insert("disks".into(), json!(list));
            }
            if let Some(v) = pvesh(&format!("/nodes/{name}/certificates/info"), &[]) {
                let list: Vec<Value> = v.as_array().cloned().unwrap_or_default().iter().map(|c| json!({
                    "file": s(c, "filename"), "notafter": n(c, "notafter"), "subject": s(c, "subject"),
                })).collect();
                o.insert("certs".into(), json!(list));
            }
            if let Some(p) = probe_node(local, &ip) {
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
            } else {
                o.insert("probe".into(), json!(false));
            }
        }
        nodes.push(node);
    }

    let since = now().saturating_sub(24 * 3600);
    let failed_tasks: Vec<Value> = pvesh("/cluster/tasks", &[])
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

    let ceph = pvesh("/cluster/ceph/status", &[]).map(|v| {
        json!({ "health": v.get("health").map(|h| s(h, "status")).unwrap_or_default() })
    });
    let ha = pvesh("/cluster/ha/status/current", &[]).unwrap_or(Value::Null);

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
}
