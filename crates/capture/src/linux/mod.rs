//! Backend Linux unificado (Wayland Portal+PipeWire y X11 MIT-SHM/XDamage/XTest).

pub mod clipboard;
pub mod keymap;
pub mod uinput;
pub mod wallpaper;
pub mod wayland_portal;
pub mod x11_capture;
pub mod x11_input;

use crate::{CaptureBackend, CaptureError, RawFrame, ScreenCapturer};
use agentdesk_protocol::{CursorShape, InputEvent, MonitorInfo};
pub use clipboard::{
    clipboard_sequence_number, read_clipboard_files, read_clipboard_text, try_read_clipboard_paths,
    write_clipboard_files,
    write_clipboard_text,
};
pub use wallpaper::WallpaperBlackoutGuard;

pub fn is_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
}

pub enum WindowsCapturer {
    Wayland(wayland_portal::WaylandCapturer),
    X11(x11_capture::X11Capturer),
}

impl WindowsCapturer {
    pub fn new() -> Self {
        Self::new_for_monitor(0)
    }

    pub fn new_for_monitor(monitor_idx: usize) -> Self {
        if is_wayland() {
            if let Ok(w) = wayland_portal::WaylandCapturer::try_new(monitor_idx) {
                return Self::Wayland(w);
            }
        }
        Self::X11(x11_capture::X11Capturer::new_for_monitor(monitor_idx))
    }

    pub fn switch_monitor(&mut self, monitor_idx: usize) -> bool {
        match self {
            Self::Wayland(w) => w.switch_monitor(monitor_idx),
            Self::X11(x) => x.switch_monitor(monitor_idx),
        }
    }

    pub fn capture_bgra_if_changed(
        &mut self,
        timeout_ms: u32,
        out_bgra: &mut Vec<u8>,
    ) -> Result<Option<(u32, u32)>, CaptureError> {
        match self {
            Self::Wayland(w) => w.capture_bgra_if_changed(timeout_ms, out_bgra),
            Self::X11(x) => x.capture_bgra_if_changed(timeout_ms, out_bgra),
        }
    }

    pub fn capture_cursor_state(&self) -> Option<(f32, f32, bool, CursorShape)> {
        match self {
            Self::Wayland(w) => w.capture_cursor_state(),
            Self::X11(x) => x.capture_cursor_state(),
        }
    }
}

impl ScreenCapturer for WindowsCapturer {
    fn capture_rgba(&mut self) -> Result<RawFrame, CaptureError> {
        match self {
            Self::Wayland(w) => w.capture_rgba(),
            Self::X11(x) => x.capture_rgba(),
        }
    }

    fn dimensions(&self) -> (u32, u32) {
        match self {
            Self::Wayland(w) => w.dimensions(),
            Self::X11(x) => x.dimensions(),
        }
    }

    fn backend(&self) -> CaptureBackend {
        match self {
            Self::Wayland(w) => w.backend(),
            Self::X11(x) => x.backend(),
        }
    }
}

pub fn enumerate_monitors() -> Vec<MonitorInfo> {
    if is_wayland() {
        wayland_portal::enumerate_monitors()
    } else {
        x11_capture::enumerate_monitors()
    }
}

pub fn monitor_desktop_rect(index: usize) -> Option<(i32, i32, i32, i32)> {
    if is_wayland() {
        wayland_portal::monitor_desktop_rect(index)
            .or_else(|| x11_capture::monitor_desktop_rect(index))
    } else {
        x11_capture::monitor_desktop_rect(index)
    }
}

pub fn set_input_target_monitor(index: usize) {
    wayland_portal::set_input_target_monitor(index);
    x11_input::set_input_target_monitor(index);
}

pub fn inject_input_event(ev: &InputEvent) {
    if is_wayland() {
        if wayland_portal::inject_input_event(ev) {
            return;
        }
        if uinput::inject_fallback(ev) {
            return;
        }
    }
    x11_input::inject_input_event(ev);
}

pub fn inject_input_event_checked(ev: &InputEvent) -> Option<(i32, i32)> {
    if is_wayland() {
        inject_input_event(ev);
        return None;
    }
    x11_input::inject_input_event_checked(ev)
}

pub fn cursor_is_at(target: (i32, i32)) -> bool {
    if is_wayland() {
        true
    } else {
        x11_input::cursor_is_at(target)
    }
}

/// Bloquea la sesión gráfica (systemd-logind; si no, el protector de pantalla).
pub(crate) fn lock_session() {
    let ok = std::process::Command::new("loginctl")
        .arg("lock-sessions")
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !ok {
        let _ = std::process::Command::new("xdg-screensaver").arg("lock").status();
    }
}

pub fn inject_special_combo(combo: &str) {
    if is_wayland() && wayland_portal::inject_special_combo(combo) {
        return;
    }
    x11_input::inject_special_combo(combo);
}

pub fn current_process_private_mb() -> f64 {
    #[cfg(target_os = "linux")]
    if let Ok(raw) = std::fs::read_to_string("/proc/self/status") {
        for line in raw.lines() {
            if let Some(rest) = line.strip_prefix("VmRSS:") {
                if let Some(kb) = rest.split_whitespace().next().and_then(|s| s.parse::<f64>().ok()) {
                    return (kb / 1024.0 * 10.0).round() / 10.0;
                }
            }
        }
    }
    0.0
}

#[cfg(test)]
mod live_tests {
    use super::*;

    #[test]
    #[ignore]
    fn x11_live_capture_and_clipboard_probe() {
        let mons = enumerate_monitors();
        println!("monitors: {mons:?}");
        assert!(!mons.is_empty());
        assert_ne!(mons[0].name, "Stub Monitor");

        let mut cap = WindowsCapturer::new();
        assert_eq!(cap.backend(), crate::CaptureBackend::X11);
        let mut bgra = Vec::new();
        let dims = cap.capture_bgra_if_changed(50, &mut bgra).unwrap().unwrap();
        println!("captured frame: {dims:?}, bytes={}", bgra.len());
        assert!(dims.0 >= 640 && dims.1 >= 360);
        assert_eq!(bgra.len(), (dims.0 * dims.1 * 4) as usize);

        let cur = cap.capture_cursor_state();
        println!("cursor: {cur:?}");
        assert!(cur.is_some());

        let wrote = write_clipboard_text("agentdesk-test-ñ");
        println!("clipboard write={wrote}");
        if wrote {
            let read = read_clipboard_text();
            println!("clipboard read={read:?}");
            assert_eq!(read.as_deref(), Some("agentdesk-test-ñ"));
        }

        let wb = crate::WhiteboardOverlay::new();
        wb.set_visible(true);
        wb.add_stroke(agentdesk_protocol::WhiteboardStroke {
            id: 1,
            tool: agentdesk_protocol::WhiteboardTool::Pen,
            color_rgba: 0x00FF00FF,
            thickness: 8.0,
            points: vec![(0.2, 0.2), (0.4, 0.4)],
        });
        std::thread::sleep(std::time::Duration::from_millis(80));
        wb.clear();
        wb.set_visible(false);

        let ptr = crate::RemotePointer::new();
        ptr.move_to(0.5, 0.5);
        std::thread::sleep(std::time::Duration::from_millis(50));
        ptr.hide();

        println!("idle_secs={:?}", crate::hostdiag::user_idle_secs());
        println!("private_mb={}", current_process_private_mb());
    }
}

/// X11: da el foco del teclado a una ventana nuestra. El panel flotante de la sesión es una
/// ventana "override-redirect" (sin gestor de ventanas), que nunca recibe el teclado sola: sin
/// esto no se podía escribir en el chat.
pub fn x11_focus_window(xid: u32) {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{ConnectionExt as _, InputFocus};
    if let Ok((conn, _)) = x11rb::rust_connection::RustConnection::connect(None) {
        // `.check()` espera la respuesta del servidor: si se cierra la conexión apenas se
        // manda el pedido (solo `flush`), el servidor a veces lo descarta.
        if let Ok(cookie) = conn.set_input_focus(InputFocus::PARENT, xid, x11rb::CURRENT_TIME) {
            let _ = cookie.check();
        }
        let _ = conn.flush();
    }
}

/// X11: mueve y redimensiona una ventana nuestra (px físicos, origen arriba-izquierda).
pub fn x11_move_resize_window(xid: u32, x: i32, y: i32, w: i32, h: i32) {
    use x11rb::protocol::xproto::{ConfigureWindowAux, ConnectionExt as _, StackMode};
    if let Ok((conn, _)) = x11rb::rust_connection::RustConnection::connect(None) {
        let cookie = conn.configure_window(
            xid,
            &ConfigureWindowAux::new()
                .x(x)
                .y(y)
                .width(w.max(1) as u32)
                .height(h.max(1) as u32)
                .stack_mode(StackMode::ABOVE),
        );
        // Esperar la respuesta antes de cerrar la conexión: con solo `flush` el servidor
        // descartaba el pedido casi siempre y el panel quedaba grande (un recuadro azul con la
        // pestaña adentro).
        if let Ok(cookie) = cookie {
            let _ = cookie.check();
        }
    }
}

/// X11: el área de trabajo (`_NET_WORKAREA`, sin paneles ni barras de tareas) recortada al
/// rectángulo dado (x, y, ancho, alto). `None` si el gestor de ventanas no la publica.
pub fn x11_work_area_within(rect: (i32, i32, i32, i32)) -> Option<(i32, i32, i32, i32)> {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _};
    let (conn, screen) = x11rb::rust_connection::RustConnection::connect(None).ok()?;
    let root = conn.setup().roots.get(screen)?.root;
    let atom = conn.intern_atom(true, b"_NET_WORKAREA").ok()?.reply().ok()?.atom;
    if atom == 0 {
        return None;
    }
    let reply = conn
        .get_property(false, root, atom, AtomEnum::CARDINAL, 0, 4)
        .ok()?
        .reply()
        .ok()?;
    let v: Vec<i32> = reply.value32()?.map(|n| n as i32).collect();
    if v.len() < 4 || v[2] <= 0 || v[3] <= 0 {
        return None;
    }
    let (rx, ry, rw, rh) = rect;
    let x0 = v[0].max(rx);
    let y0 = v[1].max(ry);
    let x1 = (v[0] + v[2]).min(rx + rw);
    let y1 = (v[1] + v[3]).min(ry + rh);
    (x1 > x0 && y1 > y0).then_some((x0, y0, x1 - x0, y1 - y0))
}
