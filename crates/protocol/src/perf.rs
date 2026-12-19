//! Resumen de rendimiento de cada sesión: una línea JSON cada 30 s (y otra al terminar) en el
//! registro `perf`, que también va al servidor. El detalle de cada 2 s queda solo en el equipo.

use std::time::{Duration, Instant};

use crate::telemetry::{perf, Stat};

const EVERY: Duration = Duration::from_secs(30);

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

/// ID de la sesión en `…/ws/relay/<id>?…` (vacío si no está).
pub fn session_of(relay_url: &str) -> String {
    let path = relay_url.split(['?', '#']).next().unwrap_or("");
    path.rsplit('/').find(|p| uuid::Uuid::parse_str(p).is_ok()).unwrap_or("").to_string()
}

/// Lo que ve el técnico: cuadros mostrados y tiempo con la imagen congelada por pérdida.
pub struct ViewerPerf {
    session: String,
    start: Instant,
    rx: u32,
    rx_p2p: u32,
    shown: u32,
    skipped: u32,
    bytes: u64,
    decode: Stat,
    rtt: Stat,
    frozen_since: Option<Instant>,
    frozen_ms: u64,
    frozen_max_ms: u64,
}

impl ViewerPerf {
    pub fn new(session: String) -> Self {
        Self {
            session,
            start: Instant::now(),
            rx: 0,
            rx_p2p: 0,
            shown: 0,
            skipped: 0,
            bytes: 0,
            decode: Stat::default(),
            rtt: Stat::default(),
            frozen_since: None,
            frozen_ms: 0,
            frozen_max_ms: 0,
        }
    }

    pub fn received(&mut self, bytes: usize, p2p: bool, rtt_ms: u64) {
        if self.start.elapsed() >= EVERY {
            self.flush();
        }
        self.rx += 1;
        self.rx_p2p += p2p as u32;
        self.bytes += bytes as u64;
        if rtt_ms > 0 {
            self.rtt.add(rtt_ms as f64);
        }
    }

    /// Cuadro que no se pudo mostrar: la imagen queda quieta hasta el próximo `shown`.
    pub fn skipped(&mut self) {
        self.skipped += 1;
        self.frozen_since.get_or_insert_with(Instant::now);
    }

    pub fn shown(&mut self, decode_ms: f64) {
        self.shown += 1;
        self.decode.add(decode_ms);
        self.close_freeze();
    }

    fn close_freeze(&mut self) {
        if let Some(t) = self.frozen_since.take() {
            let ms = t.elapsed().as_millis() as u64;
            self.frozen_ms += ms;
            self.frozen_max_ms = self.frozen_max_ms.max(ms);
        }
    }

    fn report(&mut self) -> Option<serde_json::Value> {
        if self.rx == 0 {
            return None;
        }
        // Una imagen todavía congelada cuenta hasta acá y sigue en el próximo resumen.
        let still_frozen = self.frozen_since.is_some();
        self.close_freeze();
        let secs = self.start.elapsed().as_secs_f64();
        let out = serde_json::json!({
            "side": "viewer",
            "session": self.session,
            "at": chrono::Utc::now().timestamp(),
            "secs": round1(secs),
            "rx": self.rx,
            "rx_p2p": self.rx_p2p,
            "shown": self.shown,
            "skipped": self.skipped,
            "kb": self.bytes / 1024,
            "frozen_ms": self.frozen_ms,
            "frozen_max_ms": self.frozen_max_ms,
            "rtt_avg": round1(self.rtt.avg()),
            "rtt_max": round1(self.rtt.max),
            "decode_avg": round1(self.decode.avg()),
            "decode_max": round1(self.decode.max),
        });
        self.rx = 0; // el resumen viejo se suelta en la línea siguiente: ya está informado
        *self = Self::new(std::mem::take(&mut self.session));
        self.frozen_since = still_frozen.then(Instant::now);
        Some(out)
    }

    fn flush(&mut self) {
        if let Some(v) = self.report() {
            perf(v.to_string());
        }
    }
}

impl Drop for ViewerPerf {
    fn drop(&mut self) {
        self.flush();
    }
}

/// Lo que manda el equipo: cuadros, cuántos por P2P y cuánto tarda cada envío.
pub struct HostPerf {
    session: String,
    start: Instant,
    frames_p2p: u32,
    send: Stat,
}

impl HostPerf {
    pub fn new(relay_url: &str) -> Self {
        Self { session: session_of(relay_url), start: Instant::now(), frames_p2p: 0, send: Stat::default() }
    }

    pub fn sent(&mut self, ms: f64, p2p: bool) {
        if self.start.elapsed() >= EVERY {
            self.flush();
        }
        self.send.add(ms);
        self.frames_p2p += p2p as u32;
    }

    fn flush(&mut self) {
        let st = self.send.take();
        let (secs, p2p) = (self.start.elapsed().as_secs_f64(), std::mem::take(&mut self.frames_p2p));
        self.start = Instant::now();
        if st.n == 0 {
            return;
        }
        perf(
            serde_json::json!({
                "side": "host",
                "session": self.session,
                "at": chrono::Utc::now().timestamp(),
                "secs": round1(secs),
                "frames": st.n,
                "frames_p2p": p2p,
                "send_avg": round1(st.avg()),
                "send_max": round1(st.max),
            })
            .to_string(),
        );
    }
}

impl Drop for HostPerf {
    fn drop(&mut self) {
        self.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_id_comes_from_the_relay_url() {
        let id = "8b0b8a22-08b5-4b2f-a59a-948f7065c9c0";
        assert_eq!(session_of(&format!("wss://x/ws/relay/{id}?role=host&token=secreto")), id);
        assert_eq!(session_of("ws://127.0.0.1:9"), "");
    }

    #[test]
    fn viewer_report_counts_freezes_and_carries_an_open_one() {
        let mut p = ViewerPerf::new("s".into());
        assert!(p.report().is_none());
        p.received(2048, true, 30);
        p.shown(4.0);
        p.received(1024, false, 50);
        p.skipped();
        std::thread::sleep(Duration::from_millis(30));
        let r = p.report().unwrap();
        assert_eq!((r["rx"].as_u64(), r["rx_p2p"].as_u64()), (Some(2), Some(1)));
        assert_eq!((r["shown"].as_u64(), r["skipped"].as_u64(), r["kb"].as_u64()), (Some(1), Some(1), Some(3)));
        assert_eq!(r["rtt_avg"].as_f64(), Some(40.0));
        assert!(r["frozen_ms"].as_u64().unwrap() >= 30);
        assert!(p.frozen_since.is_some(), "sigue congelada en el resumen que viene");
        assert_eq!(p.session, "s");
        p.rx = 0; // nada que mandar al soltarlo
    }
}
