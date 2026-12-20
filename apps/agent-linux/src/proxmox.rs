//! Informe de Proxmox VE para el servidor (diagnóstico "proxmox").
//!
//! Un solo agente instalado en cualquier nodo alcanza para todo el cluster:
//! `pvesh` responde por los demás nodos (pasa por la API del cluster) y lo que
//! solo se ve desde la consola de cada nodo (actualizaciones con su origen,
//! kernel nuevo, pools ZFS) se pregunta por SSH entre nodos, que Proxmox ya deja
//! configurado para root.

use agentdesk_rmm::proxmox as pve;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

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

fn run_all(cmds: &[(String, String)], raw: &mut HashMap<String, String>) {
    for (k, c) in cmds {
        if let Some(out) = run("sh", &["-c", c], 180, None) {
            raw.insert(k.clone(), out);
        }
    }
}

/// Diagnóstico completo del cluster que ve este nodo (la lógica está en
/// `agentdesk_rmm::proxmox`, compartida con la app, que la corre por SSH).
pub fn report() -> Value {
    if !available() {
        return json!({ "kind": "proxmox", "error": "este equipo no es un nodo de Proxmox VE" });
    }
    let mut raw = HashMap::new();
    run_all(&pve::base_cmds(), &mut raw);
    let plan = pve::node_cmds(&raw);
    for (k, _) in &plan {
        if let Some(node) = k.strip_prefix("version:") {
            refresh_apt(node);
        }
    }
    run_all(&plan, &mut raw);
    pve::build(&raw)
}
