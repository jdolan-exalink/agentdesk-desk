use super::*;
use std::ffi::{c_void, CStr, CString};
use std::os::raw::c_char;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct ADMacDisplayInfo {
    display_id: u32,
    x: i32,
    y: i32,
    logical_w: u32,
    logical_h: u32,
    pixel_w: u32,
    pixel_h: u32,
    is_primary: bool,
}

impl Default for ADMacDisplayInfo {
    fn default() -> Self {
        Self {
            display_id: 0,
            x: 0,
            y: 0,
            logical_w: 640,
            logical_h: 360,
            pixel_w: 640,
            pixel_h: 360,
            is_primary: true,
        }
    }
}

extern "C" {
    fn ad_mac_set_view_window_frame(ns_view: *mut c_void, x: f64, y: f64, w: f64, h: f64);
    fn ad_mac_enumerate_displays(out_list: *mut ADMacDisplayInfo, max_count: usize) -> usize;
    fn ad_mac_capturer_create(display_id: u32) -> *mut c_void;
    fn ad_mac_capturer_wait_frame(
        cap: *mut c_void,
        timeout_ms: u32,
        last_seq: *mut u64,
        dst: *mut u8,
        dst_cap: usize,
        out_w: *mut u32,
        out_h: *mut u32,
        out_needed: *mut usize,
    ) -> i32;
    fn ad_mac_capturer_switch_display(cap: *mut c_void, display_id: u32) -> bool;
    fn ad_mac_capturer_destroy(cap: *mut c_void);

    fn ad_mac_mouse_move(x: f64, y: f64);
    fn ad_mac_mouse_button(button: i32, pressed: bool, x: f64, y: f64);
    fn ad_mac_mouse_wheel(delta_y: i32);
    fn ad_mac_key_event(keycode: u16, pressed: bool, flags: u64);
    fn ad_mac_unicode_char(utf16: *const u16, len: usize);
    fn ad_mac_media_key(nx_key: i32, pressed: bool);
    fn ad_mac_cursor_pos(out_x: *mut f64, out_y: *mut f64) -> bool;

    fn ad_mac_clipboard_change_count() -> u32;
    fn ad_mac_clipboard_read_text() -> *mut c_char;
    fn ad_mac_clipboard_write_text(utf8: *const c_char) -> bool;
    fn ad_mac_clipboard_read_files() -> *mut c_char;
    fn ad_mac_clipboard_write_files(paths: *const *const c_char, count: usize) -> bool;
    fn ad_mac_free_str(p: *mut c_char);

    fn ad_mac_has_screen_recording() -> bool;
    fn ad_mac_request_screen_recording() -> bool;
    fn ad_mac_has_accessibility() -> bool;
    fn ad_mac_request_accessibility() -> bool;
    fn ad_mac_user_idle_secs() -> f64;
    fn ad_mac_process_rss_mb() -> f64;
}

static INPUT_TARGET_MONITOR: AtomicUsize = AtomicUsize::new(0);
static LAST_TARGET_POS: Mutex<Option<(f64, f64)>> = Mutex::new(None);
static MOD_FLAGS: AtomicU64 = AtomicU64::new(0);

const CG_EVENT_FLAG_SHIFT: u64 = 0x0002_0000;
const CG_EVENT_FLAG_CONTROL: u64 = 0x0004_0000;
const CG_EVENT_FLAG_ALTERNATE: u64 = 0x0008_0000;
const CG_EVENT_FLAG_COMMAND: u64 = 0x0010_0000;

fn enumerate_raw_displays() -> Vec<ADMacDisplayInfo> {
    let mut buf = [ADMacDisplayInfo::default(); 32];
    let n = unsafe { ad_mac_enumerate_displays(buf.as_mut_ptr(), buf.len()) };
    buf[..n].to_vec()
}

fn display_at(index: usize) -> Option<ADMacDisplayInfo> {
    let list = enumerate_raw_displays();
    list.get(index).copied().or_else(|| list.first().copied())
}

pub fn enumerate_monitors() -> Vec<MonitorInfo> {
    enumerate_raw_displays()
        .into_iter()
        .enumerate()
        .map(|(i, d)| {
            let (w, h) = if d.pixel_w <= 2560 && d.pixel_h <= 1600 {
                (d.pixel_w, d.pixel_h)
            } else {
                (d.logical_w, d.logical_h)
            };
            MonitorInfo {
                index: i,
                name: if d.is_primary {
                    format!("Pantalla {} (Principal)", i + 1)
                } else {
                    format!("Pantalla {}", i + 1)
                },
                width: w,
                height: h,
                is_primary: d.is_primary,
            }
        })
        .collect()
}

pub fn monitor_desktop_rect(index: usize) -> Option<(i32, i32, i32, i32)> {
    let d = display_at(index)?;
    Some((d.x, d.y, d.logical_w as i32, d.logical_h as i32))
}

pub fn set_input_target_monitor(index: usize) {
    INPUT_TARGET_MONITOR.store(index, Ordering::Relaxed);
}

fn norm_to_screen(x_norm: f32, y_norm: f32) -> (f64, f64) {
    let idx = INPUT_TARGET_MONITOR.load(Ordering::Relaxed);
    let (rx, ry, rw, rh) = monitor_desktop_rect(idx).unwrap_or((0, 0, 1920, 1080));
    let nx = x_norm.clamp(0.0, 1.0) as f64;
    let ny = y_norm.clamp(0.0, 1.0) as f64;
    let max_x = (rw - 1).max(0) as f64;
    let max_y = (rh - 1).max(0) as f64;
    (rx as f64 + nx * max_x, ry as f64 + ny * max_y)
}

pub struct WindowsCapturer {
    monitor_idx: usize,
    display_id: u32,
    width: u32,
    height: u32,
    logical_rect: (i32, i32, u32, u32),
    stream_ptr: *mut c_void,
    last_seq: u64,
}

unsafe impl Send for WindowsCapturer {}

impl WindowsCapturer {
    pub fn new() -> Self {
        Self::new_for_monitor(0)
    }

    pub fn new_for_monitor(idx: usize) -> Self {
        let d = display_at(idx).unwrap_or_default();
        let (w, h) = if d.pixel_w <= 2560 && d.pixel_h <= 1600 {
            (d.pixel_w, d.pixel_h)
        } else {
            (d.logical_w, d.logical_h)
        };
        Self {
            monitor_idx: idx,
            display_id: d.display_id,
            width: w & !1,
            height: h & !1,
            logical_rect: (d.x, d.y, d.logical_w, d.logical_h),
            stream_ptr: std::ptr::null_mut(),
            last_seq: 0,
        }
    }

    fn ensure_stream(&mut self) -> Result<(), CaptureError> {
        if !self.stream_ptr.is_null() {
            return Ok(());
        }
        let d = display_at(self.monitor_idx).unwrap_or_default();
        self.display_id = d.display_id;
        self.logical_rect = (d.x, d.y, d.logical_w, d.logical_h);
        let ptr = unsafe { ad_mac_capturer_create(self.display_id) };
        if ptr.is_null() {
            return Err(CaptureError::Backend(
                "No se pudo iniciar ScreenCaptureKit (¿falta permiso de Grabación de pantalla?)"
                    .into(),
            ));
        }
        self.stream_ptr = ptr;
        self.last_seq = 0;
        Ok(())
    }

    pub fn switch_monitor(&mut self, idx: usize) -> bool {
        let Some(d) = display_at(idx) else {
            return false;
        };
        self.monitor_idx = idx;
        self.display_id = d.display_id;
        self.logical_rect = (d.x, d.y, d.logical_w, d.logical_h);
        if self.stream_ptr.is_null() {
            return true;
        }
        unsafe { ad_mac_capturer_switch_display(self.stream_ptr, d.display_id) }
    }

    pub fn capture_bgra_if_changed(
        &mut self,
        timeout_ms: u32,
        out_bgra: &mut Vec<u8>,
    ) -> Result<Option<(u32, u32)>, CaptureError> {
        self.ensure_stream()?;
        for attempt in 0..2 {
            let wait_ms = if attempt == 0 { timeout_ms } else { 0 };
            let mut w = 0u32;
            let mut h = 0u32;
            let mut needed = 0usize;
            let rc = unsafe {
                ad_mac_capturer_wait_frame(
                    self.stream_ptr,
                    wait_ms,
                    &mut self.last_seq,
                    out_bgra.as_mut_ptr(),
                    out_bgra.len(),
                    &mut w,
                    &mut h,
                    &mut needed,
                )
            };
            match rc {
                1 => {
                    self.width = w;
                    self.height = h;
                    return Ok(Some((w, h)));
                }
                2 => {
                    out_bgra.resize(needed, 0);
                }
                0 => return Ok(None),
                _ => {
                    unsafe { ad_mac_capturer_destroy(self.stream_ptr) };
                    self.stream_ptr = std::ptr::null_mut();
                    return Err(CaptureError::Backend(
                        "El stream de ScreenCaptureKit se detuvo".into(),
                    ));
                }
            }
        }
        Ok(None)
    }

    pub fn capture_cursor_state(&self) -> Option<(f32, f32, bool, CursorShape)> {
        let mut x = 0.0f64;
        let mut y = 0.0f64;
        if !unsafe { ad_mac_cursor_pos(&mut x, &mut y) } {
            return None;
        }
        let (rx, ry, rw, rh) = self.logical_rect;
        if rw == 0 || rh == 0 {
            return None;
        }
        let lx = x - rx as f64;
        let ly = y - ry as f64;
        let visible = lx >= 0.0 && ly >= 0.0 && lx <= rw as f64 && ly <= rh as f64;
        let nx = (lx / (rw.max(1) as f64)).clamp(0.0, 1.0) as f32;
        let ny = (ly / (rh.max(1) as f64)).clamp(0.0, 1.0) as f32;
        Some((nx, ny, visible, CursorShape::Arrow))
    }
}

impl Drop for WindowsCapturer {
    fn drop(&mut self) {
        if !self.stream_ptr.is_null() {
            unsafe { ad_mac_capturer_destroy(self.stream_ptr) };
            self.stream_ptr = std::ptr::null_mut();
        }
    }
}

impl ScreenCapturer for WindowsCapturer {
    fn capture_rgba(&mut self) -> Result<RawFrame, CaptureError> {
        let mut bgra = Vec::new();
        let (w, h) = match self.capture_bgra_if_changed(100, &mut bgra)? {
            Some(dims) => dims,
            None => return Err(CaptureError::WouldBlock),
        };
        for px in bgra.chunks_exact_mut(4) {
            px.swap(0, 2);
        }
        Ok(RawFrame {
            width: w,
            height: h,
            rgba: bgra,
            backend: CaptureBackend::ScreenCaptureKit,
        })
    }

    fn dimensions(&self) -> (u32, u32) {
        (self.width.max(2), self.height.max(2))
    }

    fn backend(&self) -> CaptureBackend {
        CaptureBackend::ScreenCaptureKit
    }
}

pub fn vk_to_macos_keycode(vk: u16) -> Option<u16> {
    let kc = match vk {
        // Letters A-Z
        0x41 => 0x00, // A
        0x42 => 0x0B, // B
        0x43 => 0x08, // C
        0x44 => 0x02, // D
        0x45 => 0x0E, // E
        0x46 => 0x03, // F
        0x47 => 0x05, // G
        0x48 => 0x04, // H
        0x49 => 0x22, // I
        0x4A => 0x26, // J
        0x4B => 0x28, // K
        0x4C => 0x25, // L
        0x4D => 0x2E, // M
        0x4E => 0x2D, // N
        0x4F => 0x1F, // O
        0x50 => 0x23, // P
        0x51 => 0x0C, // Q
        0x52 => 0x0F, // R
        0x53 => 0x01, // S
        0x54 => 0x11, // T
        0x55 => 0x20, // U
        0x56 => 0x09, // V
        0x57 => 0x0D, // W
        0x58 => 0x07, // X
        0x59 => 0x10, // Y
        0x5A => 0x06, // Z

        // Top row digits 0-9
        0x30 => 0x1D, // 0
        0x31 => 0x12, // 1
        0x32 => 0x13, // 2
        0x33 => 0x14, // 3
        0x34 => 0x15, // 4
        0x35 => 0x17, // 5
        0x36 => 0x16, // 6
        0x37 => 0x1A, // 7
        0x38 => 0x1C, // 8
        0x39 => 0x19, // 9

        // Control / navigation keys
        0x08 => 0x33, // Backspace -> kVK_Delete
        0x09 => 0x30, // Tab
        0x0D => 0x24, // Return
        0x10 | 0xA0 => 0x38, // Shift / LShift
        0xA1 => 0x3C, // RShift
        0x11 | 0xA2 => 0x3B, // Control / LControl
        0xA3 => 0x3E, // RControl
        0x12 | 0xA4 => 0x3A, // Alt / Option
        0xA5 => 0x3D, // ROption
        0x14 => 0x39, // CapsLock
        0x1B => 0x35, // Escape
        0x20 => 0x31, // Space
        0x21 => 0x74, // PageUp
        0x22 => 0x79, // PageDown
        0x23 => 0x77, // End
        0x24 => 0x73, // Home
        0x25 => 0x7B, // LeftArrow
        0x26 => 0x7E, // UpArrow
        0x27 => 0x7C, // RightArrow
        0x28 => 0x7D, // DownArrow
        0x2D => 0x72, // Insert -> Help
        0x2E => 0x75, // Delete -> ForwardDelete
        0x5B => 0x37, // LWin -> Command
        0x5C => 0x36, // RWin -> RightCommand

        // Function keys F1-F20
        0x70 => 0x7A, // F1
        0x71 => 0x78, // F2
        0x72 => 0x63, // F3
        0x73 => 0x76, // F4
        0x74 => 0x60, // F5
        0x75 => 0x61, // F6
        0x76 => 0x62, // F7
        0x77 => 0x64, // F8
        0x78 => 0x65, // F9
        0x79 => 0x6D, // F10
        0x7A => 0x67, // F11
        0x7B => 0x6F, // F12
        0x7C => 0x69, // F13
        0x7D => 0x6B, // F14
        0x7E => 0x71, // F15
        0x7F => 0x6A, // F16
        0x80 => 0x40, // F17
        0x81 => 0x4F, // F18
        0x82 => 0x50, // F19
        0x83 => 0x5A, // F20

        // OEM punctuation
        0xBA => 0x29, // ;:
        0xBB => 0x18, // =+
        0xBC => 0x2B, // ,<
        0xBD => 0x1B, // -_
        0xBE => 0x2F, // .>
        0xBF => 0x2C, // /?
        0xC0 => 0x32, // `~
        0xDB => 0x21, // [{
        0xDC => 0x2A, // \|
        0xDD => 0x1E, // ]}
        0xDE => 0x27, // '"

        // Numpad
        0x60 => 0x52, // KP0
        0x61 => 0x53, // KP1
        0x62 => 0x54, // KP2
        0x63 => 0x55, // KP3
        0x64 => 0x56, // KP4
        0x65 => 0x57, // KP5
        0x66 => 0x58, // KP6
        0x67 => 0x59, // KP7
        0x68 => 0x5B, // KP8
        0x69 => 0x5C, // KP9
        0x6A => 0x43, // Multiply
        0x6B => 0x45, // Add
        0x6D => 0x4E, // Subtract
        0x6E => 0x41, // Decimal
        0x6F => 0x4B, // Divide

        _ => return None,
    };
    Some(kc)
}

/// Teclas multimedia de Windows (VK_VOLUME_*, VK_MEDIA_*) → NX_KEYTYPE_* de macOS.
pub fn vk_to_nx_media_key(vk: u16) -> Option<i32> {
    Some(match vk {
        0xAF => 0,  // VK_VOLUME_UP -> NX_KEYTYPE_SOUND_UP
        0xAE => 1,  // VK_VOLUME_DOWN -> NX_KEYTYPE_SOUND_DOWN
        0xAD => 7,  // VK_VOLUME_MUTE -> NX_KEYTYPE_MUTE
        0xB3 => 16, // VK_MEDIA_PLAY_PAUSE -> NX_KEYTYPE_PLAY
        0xB0 => 17, // VK_MEDIA_NEXT_TRACK -> NX_KEYTYPE_NEXT
        0xB1 => 18, // VK_MEDIA_PREV_TRACK -> NX_KEYTYPE_PREVIOUS
        _ => return None,
    })
}

fn modifier_mask_for_vk(vk: u16) -> u64 {
    match vk {
        0x10 | 0xA0 | 0xA1 => CG_EVENT_FLAG_SHIFT,
        0x11 | 0xA2 | 0xA3 => CG_EVENT_FLAG_CONTROL,
        0x12 | 0xA4 | 0xA5 => CG_EVENT_FLAG_ALTERNATE,
        0x5B | 0x5C => CG_EVENT_FLAG_COMMAND,
        _ => 0,
    }
}

pub fn inject_input_event(ev: &InputEvent) {
    match ev {
        InputEvent::MouseMoveNorm { x, y } => {
            let (sx, sy) = norm_to_screen(*x, *y);
            *LAST_TARGET_POS.lock().unwrap_or_else(|e| e.into_inner()) = Some((sx, sy));
            unsafe { ad_mac_mouse_move(sx, sy) };
        }
        InputEvent::MouseButton { button, pressed } => {
            let btn = match button {
                MouseBtn::Left => 0,
                MouseBtn::Right => 1,
                MouseBtn::Middle => 2,
            };
            let (sx, sy) = (*LAST_TARGET_POS.lock().unwrap_or_else(|e| e.into_inner()))
                .unwrap_or((f64::NAN, f64::NAN));
            unsafe { ad_mac_mouse_button(btn, *pressed, sx, sy) };
        }
        InputEvent::MouseWheel { delta_y } => unsafe {
            ad_mac_mouse_wheel(*delta_y);
        },
        InputEvent::Key { vk, pressed } => {
            let mask = modifier_mask_for_vk(*vk);
            if mask != 0 {
                if *pressed {
                    MOD_FLAGS.fetch_or(mask, Ordering::Relaxed);
                } else {
                    MOD_FLAGS.fetch_and(!mask, Ordering::Relaxed);
                }
            }
            if let Some(nx) = vk_to_nx_media_key(*vk) {
                unsafe { ad_mac_media_key(nx, *pressed) };
            } else if let Some(kc) = vk_to_macos_keycode(*vk) {
                let flags = MOD_FLAGS.load(Ordering::Relaxed);
                unsafe { ad_mac_key_event(kc, *pressed, flags) };
            }
        }
        InputEvent::UnicodeChar { ch } => {
            let mut buf = [0u16; 2];
            let slice = ch.encode_utf16(&mut buf);
            unsafe { ad_mac_unicode_char(slice.as_ptr(), slice.len()) };
        }
    }
}

pub fn inject_input_event_checked(ev: &InputEvent) -> Option<(i32, i32)> {
    inject_input_event(ev);
    match ev {
        InputEvent::MouseMoveNorm { x, y } => {
            let (sx, sy) = norm_to_screen(*x, *y);
            Some((sx.round() as i32, sy.round() as i32))
        }
        _ => None,
    }
}

pub fn cursor_is_at(target: (i32, i32)) -> bool {
    // CGEventPost is asynchronous: reading the cursor right after posting usually still sees
    // the previous position, which raised a false "macOS is blocking the mouse" warning while
    // control worked fine. On macOS the only thing that drops our events is a missing
    // Accessibility grant, so that is the check.
    if has_accessibility() {
        return true;
    }
    let mut x = 0.0f64;
    let mut y = 0.0f64;
    if !unsafe { ad_mac_cursor_pos(&mut x, &mut y) } {
        return true;
    }
    (x - target.0 as f64).abs() <= 4.0 && (y - target.1 as f64).abs() <= 4.0
}

pub fn inject_special_combo(combo: &str) {
    match combo {
        "Win" => unsafe {
            // Spotlight: Cmd + Space
            ad_mac_key_event(0x37, true, CG_EVENT_FLAG_COMMAND);
            ad_mac_key_event(0x31, true, CG_EVENT_FLAG_COMMAND);
            ad_mac_key_event(0x31, false, CG_EVENT_FLAG_COMMAND);
            ad_mac_key_event(0x37, false, 0);
        },
        "Alt+Tab" => unsafe {
            // App switcher: Cmd + Tab
            ad_mac_key_event(0x37, true, CG_EVENT_FLAG_COMMAND);
            ad_mac_key_event(0x30, true, CG_EVENT_FLAG_COMMAND);
            ad_mac_key_event(0x30, false, CG_EVENT_FLAG_COMMAND);
            ad_mac_key_event(0x37, false, 0);
        },
        "Ctrl+Alt+Tab" => unsafe {
            let both = CG_EVENT_FLAG_CONTROL | CG_EVENT_FLAG_ALTERNATE;
            ad_mac_key_event(0x3B, true, CG_EVENT_FLAG_CONTROL);
            ad_mac_key_event(0x3A, true, both);
            ad_mac_key_event(0x30, true, both);
            ad_mac_key_event(0x30, false, both);
            ad_mac_key_event(0x3A, false, CG_EVENT_FLAG_CONTROL);
            ad_mac_key_event(0x3B, false, 0);
        },
        "Lock" => unsafe {
            // Bloquear pantalla: Control + Cmd + Q
            let both = CG_EVENT_FLAG_COMMAND | CG_EVENT_FLAG_CONTROL;
            ad_mac_key_event(0x3B, true, CG_EVENT_FLAG_CONTROL);
            ad_mac_key_event(0x37, true, both);
            ad_mac_key_event(0x0C, true, both);
            ad_mac_key_event(0x0C, false, both);
            ad_mac_key_event(0x37, false, CG_EVENT_FLAG_CONTROL);
            ad_mac_key_event(0x3B, false, 0);
        },
        "Ctrl+Shift+Esc" | "Ctrl+Alt+Del" => unsafe {
            // Force Quit dialog: Cmd + Option + Esc
            let both = CG_EVENT_FLAG_COMMAND | CG_EVENT_FLAG_ALTERNATE;
            ad_mac_key_event(0x37, true, CG_EVENT_FLAG_COMMAND);
            ad_mac_key_event(0x3A, true, both);
            ad_mac_key_event(0x35, true, both);
            ad_mac_key_event(0x35, false, both);
            ad_mac_key_event(0x3A, false, CG_EVENT_FLAG_COMMAND);
            ad_mac_key_event(0x37, false, 0);
        },
        _ => {}
    }
}

pub fn read_clipboard_text() -> Option<String> {
    let ptr = unsafe { ad_mac_clipboard_read_text() };
    if ptr.is_null() {
        return None;
    }
    let text = unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned();
    unsafe { ad_mac_free_str(ptr) };
    Some(text)
}

pub fn write_clipboard_text(text: &str) -> bool {
    let Ok(c) = CString::new(text) else {
        return false;
    };
    unsafe { ad_mac_clipboard_write_text(c.as_ptr()) }
}

pub fn clipboard_sequence_number() -> u32 {
    unsafe { ad_mac_clipboard_change_count() }
}

pub fn read_clipboard_files() -> Vec<PathBuf> {
    crate::legacy_clipboard_files(&try_read_clipboard_paths().unwrap_or_default())
}

/// Archivos y carpetas copiados, sin tope de tamaño.
pub fn try_read_clipboard_paths() -> Option<Vec<PathBuf>> {
    let ptr = unsafe { ad_mac_clipboard_read_files() };
    if ptr.is_null() {
        return Some(Vec::new());
    }
    let joined = unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned();
    unsafe { ad_mac_free_str(ptr) };
    Some(
        joined
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .collect(),
    )
}

pub fn write_clipboard_files(paths: &[PathBuf]) -> bool {
    if paths.is_empty() {
        return false;
    }
    let mut cstrings = Vec::with_capacity(paths.len());
    for p in paths {
        if let Ok(c) = CString::new(p.to_string_lossy().as_ref()) {
            cstrings.push(c);
        }
    }
    if cstrings.is_empty() {
        return false;
    }
    let ptrs: Vec<*const c_char> = cstrings.iter().map(|c| c.as_ptr()).collect();
    unsafe { ad_mac_clipboard_write_files(ptrs.as_ptr(), ptrs.len()) }
}

pub struct WallpaperBlackoutGuard;

impl WallpaperBlackoutGuard {
    pub fn activate() -> Self {
        Self
    }

    pub fn activate_in_background() -> crate::BackgroundWallpaperGuard {
        crate::BackgroundWallpaperGuard::start()
    }

    pub fn restore_leftover() {}
}

pub fn current_process_private_mb() -> f64 {
    unsafe { ad_mac_process_rss_mb() }
}

/// Moves and resizes the window that hosts `ns_view` (an AppKit `NSView*`). Global top-left
/// coordinates in points.
pub fn set_view_window_frame(ns_view: *mut c_void, x: f64, y: f64, w: f64, h: f64) {
    unsafe { ad_mac_set_view_window_frame(ns_view, x, y, w, h) }
}

pub(crate) fn has_screen_recording() -> bool {
    unsafe { ad_mac_has_screen_recording() }
}

pub(crate) fn request_screen_recording() -> bool {
    unsafe { ad_mac_request_screen_recording() }
}

pub(crate) fn has_accessibility() -> bool {
    unsafe { ad_mac_has_accessibility() }
}

pub(crate) fn request_accessibility() -> bool {
    unsafe { ad_mac_request_accessibility() }
}

pub(crate) fn user_idle_secs() -> Option<u64> {
    let secs = unsafe { ad_mac_user_idle_secs() };
    if secs.is_finite() && secs >= 0.0 {
        Some(secs as u64)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vk_mapping_covers_core_keys() {
        assert_eq!(vk_to_macos_keycode(0x41), Some(0x00)); // A
        assert_eq!(vk_to_macos_keycode(0x5A), Some(0x06)); // Z
        assert_eq!(vk_to_macos_keycode(0x30), Some(0x1D)); // 0
        assert_eq!(vk_to_macos_keycode(0x39), Some(0x19)); // 9
        assert_eq!(vk_to_macos_keycode(0x0D), Some(0x24)); // Return
        assert_eq!(vk_to_macos_keycode(0x1B), Some(0x35)); // Escape
        assert_eq!(vk_to_macos_keycode(0x08), Some(0x33)); // Backspace
        assert_eq!(vk_to_macos_keycode(0x2E), Some(0x75)); // Delete
        assert_eq!(vk_to_macos_keycode(0x25), Some(0x7B)); // Left
        assert_eq!(vk_to_macos_keycode(0x26), Some(0x7E)); // Up
        assert_eq!(vk_to_macos_keycode(0x27), Some(0x7C)); // Right
        assert_eq!(vk_to_macos_keycode(0x28), Some(0x7D)); // Down
        assert_eq!(vk_to_macos_keycode(0x5B), Some(0x37)); // Cmd
        assert_eq!(vk_to_macos_keycode(0x70), Some(0x7A)); // F1
        assert_eq!(vk_to_macos_keycode(0x7B), Some(0x6F)); // F12
    }

    #[test]
    fn enumerate_monitors_and_rss_work() {
        let mons = enumerate_monitors();
        assert!(!mons.is_empty(), "expected at least one active macOS display");
        assert!(mons[0].width > 0 && mons[0].height > 0);
        assert!(mons[0].is_primary);
        assert!(current_process_private_mb() > 0.0);
        let _seq = clipboard_sequence_number();
        let _txt = read_clipboard_text();
    }
}
