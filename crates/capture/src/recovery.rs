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

    pub fn pending(&self) -> bool {
        self.since.is_some()
    }

    pub fn due(&self, now: Instant) -> bool {
        self.since.is_some_and(|t| now.saturating_duration_since(t) >= self.wait)
    }
}

/// Huella rápida de un cuadro, para saber si dos capturas son iguales sin guardar las dos.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub fn frame_hash(px: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64 ^ px.len() as u64;
    let mut it = px.chunks_exact(8);
    for c in &mut it {
        h = (h ^ u64::from_le_bytes(c.try_into().unwrap())).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        h ^= h >> 29;
    }
    for &b in it.remainder() {
        h = (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01B3);
    }
    h
}

/// Descubre una captura rápida (DXGI) que quedó muda: dice «no cambió nada» mientras la
/// pantalla sí cambia. Pasó en un Windows Server después de iniciar sesión con el visor ya
/// conectado: la imagen quedaba congelada aunque el mouse y el teclado llegaban.
///
/// Con DXGI callado se saca cada tanto una copia con GDI. Si dos copias seguidas son distintas
/// y DXGI tampoco avisa en el rato siguiente, no es de fiar. Se comparan copias de GDI entre sí,
/// nunca con la imagen de DXGI, que puede diferir en detalles sin que haya cambiado nada.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
#[derive(Default)]
pub struct SilentWatch {
    last_probe: Option<Instant>,
    last_hash: Option<u64>,
    suspect_since: Option<Instant>,
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
impl SilentWatch {
    const PROBE_EVERY: Duration = Duration::from_secs(1);
    /// Lo que se le da a DXGI para avisar de un cambio que GDI vio primero.
    const GRACE: Duration = Duration::from_millis(300);

    /// DXGI entregó un cuadro (o se creó de nuevo): se empieza de cero.
    pub fn reset(&mut self, now: Instant) {
        *self = Self { last_probe: Some(now), ..Self::default() };
    }

    /// ¿Toca sacar otra copia con GDI?
    pub fn probe_due(&self, now: Instant) -> bool {
        self.suspect_since.is_none()
            && self.last_probe.is_none_or(|t| now.saturating_duration_since(t) >= Self::PROBE_EVERY)
    }

    pub fn probed(&mut self, now: Instant, hash: u64) {
        if self.last_hash.is_some_and(|h| h != hash) {
            self.suspect_since = Some(now);
        }
        self.last_hash = Some(hash);
        self.last_probe = Some(now);
    }

    /// La pantalla cambió y DXGI siguió callado.
    pub fn is_silent(&self, now: Instant) -> bool {
        self.suspect_since.is_some_and(|t| now.saturating_duration_since(t) >= Self::GRACE)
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

    #[test]
    fn frame_hash_sees_a_single_pixel() {
        let a = [10u8, 20, 30, 255].repeat(1024 * 768);
        let mut b = a.clone();
        assert_eq!(frame_hash(&a), frame_hash(&b));
        b[4 * 500_000 + 1] ^= 1;
        assert_ne!(frame_hash(&a), frame_hash(&b));
    }

    #[test]
    fn silent_capture_is_caught_when_the_screen_changes() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut w = SilentWatch::default();
        w.reset(t0);
        assert!(!w.probe_due(at(900)));
        assert!(w.probe_due(at(1000)));
        w.probed(at(1000), 1);
        assert!(!w.is_silent(at(1999)), "una sola copia no dice nada");
        w.probed(at(2000), 2);
        assert!(!w.is_silent(at(2100)), "DXGI todavía puede avisar");
        assert!(w.is_silent(at(2300)));
    }

    #[test]
    fn still_screen_or_a_late_frame_is_not_silence() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut w = SilentWatch::default();
        w.reset(t0);
        for s in 1..60 {
            w.probed(at(s * 1000), 7);
            assert!(!w.is_silent(at(s * 1000 + 900)), "pantalla quieta");
        }
        // Cambia justo antes de la copia y DXGI avisa 16 ms después.
        w.probed(at(60_000), 8);
        w.reset(at(60_016));
        assert!(!w.is_silent(at(61_000)));
    }
}
