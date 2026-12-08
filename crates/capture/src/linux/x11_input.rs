//! Inyección de teclado y ratón en X11 mediante `XTest`.

use super::keymap::vk_to_x11_keysym;
use super::x11_capture::monitor_desktop_rect;
use agentdesk_protocol::{InputEvent, MouseBtn};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{self, ConnectionExt as _};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

static TARGET_MONITOR: AtomicUsize = AtomicUsize::new(0);

pub fn set_input_target_monitor(index: usize) {
    TARGET_MONITOR.store(index, Ordering::Relaxed);
}

struct X11InputState {
    conn: RustConnection,
    root: xproto::Window,
    min_keycode: u8,
    max_keycode: u8,
    keysyms_per_keycode: u8,
    keysyms: Vec<u32>,
    sym_to_code: HashMap<u32, (u8, bool)>,
    shift_keycode: u8,
    spare_keycode: Option<u8>,
}

impl X11InputState {
    fn connect() -> Option<Self> {
        let (conn, screen_num) = RustConnection::connect(None).ok()?;
        let _ = conn.xtest_get_version(2, 1).ok()?.reply().ok()?;
        let setup = conn.setup();
        let root = setup.roots[screen_num].root;
        let min_keycode = setup.min_keycode;
        let max_keycode = setup.max_keycode;
        let count = max_keycode.saturating_sub(min_keycode).saturating_add(1);
        let map = conn
            .get_keyboard_mapping(min_keycode, count)
            .ok()?
            .reply()
            .ok()?;
        let stride = map.keysyms_per_keycode.max(1) as usize;
        let mut sym_to_code = HashMap::new();
        let mut spare_keycode = None;

        for idx in 0..count as usize {
            let kc = min_keycode + idx as u8;
            let row = &map.keysyms[idx * stride..((idx + 1) * stride).min(map.keysyms.len())];
            if row.iter().all(|&s| s == 0) {
                if spare_keycode.is_none() {
                    spare_keycode = Some(kc);
                }
                continue;
            }
            if let Some(&s0) = row.first() {
                if s0 != 0 {
                    sym_to_code.entry(s0).or_insert((kc, false));
                }
            }
            if let Some(&s1) = row.get(1) {
                if s1 != 0 {
                    sym_to_code.entry(s1).or_insert((kc, true));
                }
            }
        }
        let shift_keycode = sym_to_code.get(&0xFFE1).map(|x| x.0).unwrap_or(50);

        Some(Self {
            conn,
            root,
            min_keycode,
            max_keycode,
            keysyms_per_keycode: map.keysyms_per_keycode,
            keysyms: map.keysyms,
            sym_to_code,
            shift_keycode,
            spare_keycode,
        })
    }

    fn key_event(&self, detail: u8, pressed: bool) {
        let ev_type = if pressed { 2 } else { 3 }; // KeyPress / KeyRelease
        let _ = self
            .conn
            .xtest_fake_input(ev_type, detail, 0, self.root, 0, 0, 0);
    }

    fn inject_unicode(&mut self, ch: char) {
        let ks = if (ch as u32) < 0x100 {
            ch as u32
        } else {
            0x0100_0000 | (ch as u32)
        };
        if let Some(&(kc, need_shift)) = self.sym_to_code.get(&ks) {
            if need_shift {
                self.key_event(self.shift_keycode, true);
            }
            self.key_event(kc, true);
            self.key_event(kc, false);
            if need_shift {
                self.key_event(self.shift_keycode, false);
            }
            let _ = self.conn.flush();
            return;
        }

        let kc = self.spare_keycode.unwrap_or(self.max_keycode);
        let stride = self.keysyms_per_keycode.max(1) as usize;
        let idx = kc.saturating_sub(self.min_keycode) as usize;
        let start = idx * stride;
        let orig: Vec<u32> = if start + stride <= self.keysyms.len() {
            self.keysyms[start..start + stride].to_vec()
        } else {
            vec![0; stride]
        };
        let mut temp = vec![0u32; stride];
        temp[0] = 0x0100_0000 | (ch as u32);
        let _ = self
            .conn
            .change_keyboard_mapping(1, kc, self.keysyms_per_keycode, &temp);
        let _ = self.conn.sync();
        self.key_event(kc, true);
        self.key_event(kc, false);
        let _ = self.conn.sync();
        let _ = self
            .conn
            .change_keyboard_mapping(1, kc, self.keysyms_per_keycode, &orig);
        let _ = self.conn.flush();
    }
}

fn input_state() -> Option<&'static Mutex<X11InputState>> {
    static STATE: OnceLock<Option<Mutex<X11InputState>>> = OnceLock::new();
    STATE
        .get_or_init(|| X11InputState::connect().map(Mutex::new))
        .as_ref()
}

fn norm_to_screen(nx: f32, ny: f32) -> (i32, i32) {
    let idx = TARGET_MONITOR.load(Ordering::Relaxed);
    let (mx, my, mw, mh) = monitor_desktop_rect(idx).unwrap_or((0, 0, 1920, 1080));
    let px = mx + (nx.clamp(0.0, 1.0) * (mw.saturating_sub(1)) as f32).round() as i32;
    let py = my + (ny.clamp(0.0, 1.0) * (mh.saturating_sub(1)) as f32).round() as i32;
    (px, py)
}

pub fn cursor_is_at(target: (i32, i32)) -> bool {
    let Some(lock) = input_state() else {
        return true;
    };
    let Ok(st) = lock.lock() else {
        return true;
    };
    let Ok(Ok(qp)) = st.conn.query_pointer(st.root).map(|c| c.reply()) else {
        return true;
    };
    (qp.root_x as i32 - target.0).abs() <= 2 && (qp.root_y as i32 - target.1).abs() <= 2
}

pub fn inject_input_event_checked(ev: &InputEvent) -> Option<(i32, i32)> {
    inject_input_event(ev);
    match ev {
        InputEvent::MouseMoveNorm { x, y } => Some(norm_to_screen(*x, *y)),
        _ => None,
    }
}

pub fn inject_input_event(ev: &InputEvent) {
    let Some(lock) = input_state() else {
        return;
    };
    let Ok(mut st) = lock.lock() else {
        return;
    };

    match ev {
        InputEvent::MouseMoveNorm { x, y } => {
            let (px, py) = norm_to_screen(*x, *y);
            let _ = st.conn.xtest_fake_input(
                6, // MotionNotify
                0,
                0,
                st.root,
                px as i16,
                py as i16,
                0,
            );
            let _ = st.conn.flush();
        }
        InputEvent::MouseButton { button, pressed } => {
            let detail = match button {
                MouseBtn::Left => 1,
                MouseBtn::Middle => 2,
                MouseBtn::Right => 3,
            };
            let ev_type = if *pressed { 4 } else { 5 }; // ButtonPress / ButtonRelease
            let _ = st.conn.xtest_fake_input(ev_type, detail, 0, st.root, 0, 0, 0);
            let _ = st.conn.flush();
        }
        InputEvent::MouseWheel { delta_y } => {
            if *delta_y == 0 {
                return;
            }
            let detail = if *delta_y > 0 { 4 } else { 5 };
            let steps = ((*delta_y).abs() / 120).clamp(1, 5);
            for _ in 0..steps {
                let _ = st.conn.xtest_fake_input(4, detail, 0, st.root, 0, 0, 0);
                let _ = st.conn.xtest_fake_input(5, detail, 0, st.root, 0, 0, 0);
            }
            let _ = st.conn.flush();
        }
        InputEvent::Key { vk, pressed } => {
            if let Some(ks) = vk_to_x11_keysym(*vk) {
                if let Some(&(kc, _)) = st.sym_to_code.get(&ks) {
                    st.key_event(kc, *pressed);
                    let _ = st.conn.flush();
                }
            }
        }
        InputEvent::UnicodeChar { ch } => {
            st.inject_unicode(*ch);
        }
    }
}

pub fn inject_special_combo(combo: &str) {
    let key = |vk: u16, pressed: bool| inject_input_event(&InputEvent::Key { vk, pressed });
    match combo {
        "Win" => {
            key(0x5B, true);
            key(0x5B, false);
        }
        "Alt+Tab" => {
            key(0x12, true);
            key(0x09, true);
            key(0x09, false);
            key(0x12, false);
        }
        "Ctrl+Alt+Tab" | "Ctrl+Alt+Del" => {
            let vk = if combo == "Ctrl+Alt+Tab" { 0x09 } else { 0x2E };
            key(0x11, true);
            key(0x12, true);
            key(vk, true);
            key(vk, false);
            key(0x12, false);
            key(0x11, false);
        }
        "Lock" => {
            super::lock_session();
        }
        "Ctrl+Shift+Esc" => {
            key(0x11, true);
            key(0x10, true);
            key(0x1B, true);
            key(0x1B, false);
            key(0x10, false);
            key(0x11, false);
        }
        _ => {}
    }
}
