//! Decisiones para no dejar al visor con la pantalla negra: cuándo un cuadro está vacío y cada
//! cuánto se vuelve a probar la captura rápida (DXGI) después de perderla, por ejemplo al
//! bloquear o desbloquear Windows.

use std::time::{Duration, Instant};

/// ¿El cuadro es completamente negro? El alfa no cuenta (GDI lo deja en cualquier valor).
pub fn is_blank_bgra(px: &[u8]) -> bool {
    // Corta en el primer píxel con color: en una pantalla normal no recorre casi nada.
    px.chunks_exact(4).all(|p| p[0] | p[1] | p[2] == 0)
}

/// Reintentos con espera creciente: `first`, el doble, el cuádruple… hasta `max`.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub struct Retry {
    first: Duration,
    max: Duration,
    wait: Duration,
    since: Option<Instant>,
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
impl Retry {
    pub fn new(first: Duration, max: Duration) -> Self {
        Self { first, max, wait: first, since: None }
    }

    /// Falló en `now`: el próximo intento espera el doble que el anterior.
    pub fn failed(&mut self, now: Instant) {
        self.wait = if self.since.is_some() { (self.wait * 2).min(self.max) } else { self.first };
        self.since = Some(now);
    }

    pub fn recovered(&mut self) {
        self.since = None;
    }

    pub fn due(&self, now: Instant) -> bool {
        self.since.is_some_and(|t| now.saturating_duration_since(t) >= self.wait)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_black_is_blank_whatever_the_alpha() {
        assert!(is_blank_bgra(&[0, 0, 0, 255].repeat(1920 * 1080)));
        assert!(is_blank_bgra(&[0, 0, 0, 0].repeat(64)));
    }

    #[test]
    fn one_line_of_text_is_not_blank() {
        let mut px = [0u8, 0, 0, 255].repeat(1920 * 1080);
        // Una línea fina de 40 px, como el cursor de una consola negra.
        let at = (500 * 1920 + 300) * 4;
        for p in px[at..at + 40 * 4].chunks_exact_mut(4) {
            p[1] = 200;
        }
        assert!(!is_blank_bgra(&px));
    }

    #[test]
    fn retry_waits_longer_each_time_and_resets() {
        let t0 = Instant::now();
        let mut r = Retry::new(Duration::from_millis(250), Duration::from_secs(10));
        assert!(!r.due(t0), "sin fallas no hay nada que reintentar");
        r.failed(t0);
        assert!(!r.due(t0 + Duration::from_millis(249)));
        assert!(r.due(t0 + Duration::from_millis(250)));
        r.failed(t0);
        assert!(!r.due(t0 + Duration::from_millis(499)));
        assert!(r.due(t0 + Duration::from_millis(500)));
        for _ in 0..40 {
            r.failed(t0);
        }
        assert!(r.due(t0 + Duration::from_secs(10)), "nunca espera más que el tope");
        r.recovered();
        assert!(!r.due(t0 + Duration::from_secs(60)));
        r.failed(t0);
        assert!(r.due(t0 + Duration::from_millis(250)), "una pérdida nueva empieza de cero");
    }
}
