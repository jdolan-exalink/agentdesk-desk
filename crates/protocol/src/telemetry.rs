//! Lightweight session telemetry shared by host, viewer and transport.
//!
//! Lines are appended to `%LOCALAPPDATA%\AgentDesk\logs\<role>-YYYY-MM-DD.log` (falls back to the
//! temp dir), one timestamped line per event, so a slow session can be diagnosed afterwards by
//! lining up the host, viewer and server (relay) logs by time.

use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

static LOCK: Mutex<()> = Mutex::new(());

/// Directory the session logs are written to.
pub fn log_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("PROGRAMDATA"))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("AgentDesk").join("logs")
}

/// Appends `line` to the `role` log (e.g. "host", "viewer") and queues it for the server.
/// Never panics, never blocks long.
pub fn tlog(role: &str, line: impl AsRef<str>) {
    let now = chrono::Local::now();
    append(role, line.as_ref(), now);
    enqueue(vec![(role.to_string(), vec![format!("{} {}", now.format("%H:%M:%S%.3f"), line.as_ref())])]);
}

/// Como `tlog`, pero la línea queda solo en el equipo (detalle de cada 2 s, rutas locales).
pub fn tlog_local(role: &str, line: impl AsRef<str>) {
    append(role, line.as_ref(), chrono::Local::now());
}

/// Resumen de rendimiento (una línea JSON, ver `crate::perf`).
pub fn perf(json: String) {
    append("perf", &json, chrono::Local::now());
    enqueue(vec![("perf".into(), vec![json])]);
}

fn append(role: &str, line: &str, now: chrono::DateTime<chrono::Local>) {
    let dir = log_dir();
    let path = dir.join(format!("{role}-{}.log", now.format("%Y-%m-%d")));
    let _g = LOCK.lock();
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{} [{role}] {}", now.format("%H:%M:%S%.3f"), line);
    }
}

/// Lines waiting to be sent to the server (bounded: a host offline for hours must not grow).
static PENDING: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
static FORWARD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
const MAX_PENDING: usize = 600;

/// Also queue every telemetry line for the server (the app's agent connection drains it).
pub fn enable_forwarding() {
    FORWARD.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Suma líneas a la cola (sin efecto si este proceso no reenvía). La usan `tlog`, el servicio
/// con lo que le pasan la app y el ayudante de sesión, y quien no pudo entregar lo que sacó.
pub fn enqueue(groups: Vec<(String, Vec<String>)>) {
    if !FORWARD.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    if let Ok(mut q) = PENDING.lock() {
        for (role, lines) in groups {
            for line in lines {
                if q.len() >= MAX_PENDING {
                    return;
                }
                q.push((role.clone(), line));
            }
        }
    }
}

/// Registros que otro proceso del equipo puede pasarle al servicio, con el mismo tope que
/// aplica el servidor.
pub fn sanitize(groups: Vec<(String, Vec<String>)>) -> Vec<(String, Vec<String>)> {
    groups
        .into_iter()
        .filter(|(role, _)| matches!(role.as_str(), "host" | "viewer" | "perf" | "updater"))
        .map(|(role, lines)| {
            let lines = lines.into_iter().take(MAX_PENDING).map(|l| l.chars().take(1000).collect()).collect();
            (role, lines)
        })
        .collect()
}

/// Takes the queued lines grouped by role, oldest first.
pub fn drain_for_server() -> Vec<(String, Vec<String>)> {
    let lines = match PENDING.lock() {
        Ok(mut q) => std::mem::take(&mut *q),
        Err(_) => return Vec::new(),
    };
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for (role, line) in lines {
        match out.iter_mut().find(|(r, _)| *r == role) {
            Some((_, v)) => v.push(line),
            None => out.push((role, vec![line])),
        }
    }
    out
}

/// Simple running stats bucket (count / sum / max) reset on every report.
#[derive(Debug, Default, Clone, Copy)]
pub struct Stat {
    pub n: u64,
    pub sum: f64,
    pub max: f64,
}

impl Stat {
    pub fn add(&mut self, v: f64) {
        self.n += 1;
        self.sum += v;
        if v > self.max {
            self.max = v;
        }
    }
    pub fn avg(&self) -> f64 {
        if self.n == 0 { 0.0 } else { self.sum / self.n as f64 }
    }
    pub fn take(&mut self) -> Stat {
        std::mem::take(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_forwards_only_when_enabled_and_stays_bounded() {
        let one = |r: &str, l: &str| vec![(r.to_string(), vec![l.to_string()])];
        enqueue(one("perf", "antes"));
        assert!(drain_for_server().is_empty());
        enable_forwarding();
        enqueue(one("perf", "a"));
        enqueue(one("viewer", "b"));
        enqueue(one("perf", "c"));
        let got = drain_for_server();
        assert_eq!(got[0], ("perf".to_string(), vec!["a".to_string(), "c".to_string()]));
        assert_eq!(got[1].0, "viewer");
        enqueue(vec![("perf".into(), vec!["x".into(); MAX_PENDING * 2])]);
        assert_eq!(drain_for_server()[0].1.len(), MAX_PENDING);
    }

    #[test]
    fn sanitize_drops_unknown_roles_and_long_lines() {
        let got = sanitize(vec![("otro".into(), vec!["x".into()]), ("perf".into(), vec!["ñ".repeat(3000)])]);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].1[0].chars().count(), 1000);
    }
}
