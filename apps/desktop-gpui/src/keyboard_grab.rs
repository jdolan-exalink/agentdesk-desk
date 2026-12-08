//! Captura de los atajos del sistema mientras el visor tiene el teclado (como TeamViewer).
//!
//! Hay combinaciones que el sistema local se queda antes de que lleguen a la ventana:
//! Win, Win+E/R/D/Tab..., Alt+Tab, Ctrl+Esc, Impr Pant y las teclas multimedia en Windows;
//! Cmd+Tab, Cmd+Espacio, Cmd+Q/H/W y Control+flechas (Mission Control) en Mac. Mientras la
//! pantalla remota tiene el foco, un gancho de teclado de bajo nivel (Windows) o un "event
//! tap" (Mac, necesita el permiso de Accesibilidad) las intercepta y las manda al remoto.
//!
//! No se pueden capturar Ctrl+Alt+Supr ni Win+L en Windows (las atiende el sistema antes que
//! cualquier programa): para eso está el menú de atajos de la barra.

use agentdesk_protocol::{DataPacket, InputEvent};
use std::collections::BTreeSet;
use std::sync::Mutex;
use uuid::Uuid;

/// Sesión que recibe las teclas capturadas.
pub struct GrabTarget {
    pub session_id: Uuid,
    pub tx: tokio::sync::mpsc::UnboundedSender<DataPacket>,
    pub swap_ctrl_cmd: bool,
}

#[derive(Default)]
struct GrabState {
    target: Option<GrabTarget>,
    /// La tecla Win/Cmd está apretada y la tenemos nosotros (el sistema local no la vio).
    super_down: bool,
    /// Teclas mandadas al remoto que todavía no se soltaron.
    forwarded: BTreeSet<u16>,
}

static STATE: Mutex<Option<GrabState>> = Mutex::new(None);

const VK_LWIN: u16 = 0x5B;
const VK_RWIN: u16 = 0x5C;
const VK_CONTROL: u16 = 0x11;

fn with_state<R>(f: impl FnOnce(&mut GrabState) -> R) -> R {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(GrabState::default))
}

fn send(st: &GrabState, vk: u16, pressed: bool) {
    if let Some(t) = &st.target {
        let _ = t.tx.send(DataPacket::Input(InputEvent::Key { vk, pressed }));
    }
}

/// Suelta en el remoto lo que dejamos apretado.
fn release_forwarded(st: &mut GrabState) {
    for vk in std::mem::take(&mut st.forwarded) {
        send(st, vk, false);
    }
    if st.super_down {
        st.super_down = false;
        let vk = super_vk(st);
        send(st, vk, false);
    }
}

fn super_vk(st: &GrabState) -> u16 {
    if st.target.as_ref().is_some_and(|t| t.swap_ctrl_cmd) {
        VK_CONTROL
    } else {
        VK_LWIN
    }
}

/// El visor tomó el teclado: desde ahora los atajos del sistema van a esta sesión.
pub fn set_target(target: Option<GrabTarget>) {
    with_state(|st| {
        release_forwarded(st);
        st.target = target;
    });
    if STATE.lock().map(|g| g.as_ref().is_some_and(|s| s.target.is_some())).unwrap_or(false) {
        imp::ensure_started();
    }
}

/// La sesión soltó el teclado (perdió el foco, pausó el control o terminó).
pub fn clear_target(session_id: Uuid) {
    with_state(|st| {
        if st.target.as_ref().is_some_and(|t| t.session_id == session_id) {
            release_forwarded(st);
            st.target = None;
        }
    });
}

/// Modificadores al momento de la tecla, según el sistema local.
#[derive(Clone, Copy, Default)]
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
struct LocalMods {
    alt: bool,
    ctrl: bool,
}

/// Decide si una tecla se queda acá (se manda al remoto y el sistema local no la ve).
/// `vk` es el código virtual de Windows; en Mac, Cmd llega como `VK_LWIN`.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
fn handle_key(vk: u16, down: bool, mods: LocalMods, foreground_ours: bool) -> bool {
    with_state(|st| {
        // El "soltar" de una tecla que mandamos va siempre al remoto.
        if !down && st.forwarded.contains(&vk) {
            st.forwarded.remove(&vk);
            send(st, vk, false);
            return true;
        }
        if st.target.is_none() || !foreground_ours {
            return false;
        }
        if vk == VK_LWIN || vk == VK_RWIN {
            let remote_vk = super_vk(st);
            if down {
                if !st.super_down {
                    st.super_down = true;
                }
                send(st, remote_vk, true);
            } else {
                st.super_down = false;
                // Lo apretado junto con Win se suelta antes que Win.
                for k in std::mem::take(&mut st.forwarded) {
                    send(st, k, false);
                }
                send(st, remote_vk, false);
            }
            return true;
        }
        let is_mod = matches!(vk, 0x10..=0x12 | 0xA0..=0xA5);
        let grab = if st.super_down {
            // Con Win/Cmd apretada todo va al remoto, salvo Shift/Ctrl/Alt, que siguen
            // pasando por la ventana para que su estado no se pierda.
            !is_mod
        } else {
            match vk {
                0x09 => mods.alt,                         // Alt+Tab
                0x1B => mods.alt || mods.ctrl,            // Alt+Esc, Ctrl+Esc, Ctrl+Shift+Esc
                0x2C => true,                             // Impr Pant
                0xA6..=0xB7 => true,                      // navegador, volumen, multimedia
                0x25..=0x28 | 0x30..=0x39 => cfg!(target_os = "macos") && mods.ctrl, // Mission Control
                _ => false,
            }
        };
        if !grab {
            return false;
        }
        if down {
            st.forwarded.insert(vk);
        } else {
            st.forwarded.remove(&vk);
        }
        send(st, vk, down);
        true
    })
}

#[cfg(windows)]
mod imp {
    use super::{handle_key, LocalMods};
    use std::sync::Once;
    use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL};
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, DispatchMessageW, GetForegroundWindow, GetMessageW, GetWindowThreadProcessId,
        SetWindowsHookExW, TranslateMessage, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, LLKHF_ALTDOWN, LLKHF_INJECTED,
        MSG, WH_KEYBOARD_LL, WM_KEYDOWN, WM_SYSKEYDOWN,
    };

    static STARTED: Once = Once::new();

    pub fn ensure_started() {
        STARTED.call_once(|| {
            let _ = std::thread::Builder::new()
                .name("agentdesk-keyboard-grab".into())
                .spawn(|| unsafe {
                    let hmod = GetModuleHandleW(windows::core::PCWSTR::null()).unwrap_or_default();
                    let Ok(_hook) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), HINSTANCE::from(hmod), 0) else {
                        eprintln!("[teclado] no se pudo instalar el gancho de teclado");
                        return;
                    };
                    // El gancho de bajo nivel necesita un bucle de mensajes en su hilo.
                    let mut msg = MSG::default();
                    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                });
        });
    }

    fn foreground_is_ours() -> bool {
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.0.is_null() {
                return false;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            pid == GetCurrentProcessId()
        }
    }

    unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 {
            let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            // Lo que inyecta otro programa (o este mismo, cuando además es el host) pasa.
            if kb.flags.0 & LLKHF_INJECTED.0 == 0 {
                let msg = wparam.0 as u32;
                let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
                let mods = LocalMods {
                    alt: kb.flags.0 & LLKHF_ALTDOWN.0 != 0,
                    ctrl: (GetAsyncKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0,
                };
                if handle_key(kb.vkCode as u16, down, mods, foreground_is_ours()) {
                    return LRESULT(1);
                }
            }
        }
        CallNextHookEx(HHOOK::default(), code, wparam, lparam)
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::{handle_key, LocalMods, VK_LWIN};
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicPtr, Ordering};
    use std::sync::{Once, OnceLock};

    type TapCallback = extern "C" fn(*mut c_void, u32, *mut c_void, *mut c_void) -> *mut c_void;

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn CGEventTapCreate(
            tap: u32,
            place: u32,
            options: u32,
            events_of_interest: u64,
            callback: TapCallback,
            user_info: *mut c_void,
        ) -> *mut c_void;
        fn CGEventTapEnable(tap: *mut c_void, enable: bool);
        fn CGEventGetIntegerValueField(event: *mut c_void, field: u32) -> i64;
        fn CGEventGetFlags(event: *mut c_void) -> u64;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFMachPortCreateRunLoopSource(alloc: *const c_void, port: *mut c_void, order: isize) -> *mut c_void;
        fn CFRunLoopGetCurrent() -> *mut c_void;
        fn CFRunLoopAddSource(rl: *mut c_void, source: *mut c_void, mode: *const c_void);
        fn CFRunLoopRun();
        static kCFRunLoopCommonModes: *const c_void;
    }

    const K_CG_SESSION_EVENT_TAP: u32 = 1;
    const K_CG_HEAD_INSERT_EVENT_TAP: u32 = 0;
    const K_CG_EVENT_TAP_OPTION_DEFAULT: u32 = 0;
    const K_CG_EVENT_KEY_DOWN: u32 = 10;
    const K_CG_EVENT_KEY_UP: u32 = 11;
    const K_CG_EVENT_FLAGS_CHANGED: u32 = 12;
    const K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
    const K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT: u32 = 0xFFFF_FFFF;
    const K_CG_KEYBOARD_EVENT_KEYCODE: u32 = 9;
    // Marcas de modificadores de CGEventFlags.
    const FLAG_COMMAND: u64 = 0x0010_0000;
    const FLAG_CONTROL: u64 = 0x0004_0000;
    const FLAG_ALTERNATE: u64 = 0x0008_0000;

    static TAP: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
    static STARTED: Once = Once::new();

    /// Código de tecla de Mac → VK de Windows (inverso del que usa el host).
    fn mac_keycode_to_vk(kc: u16) -> Option<u16> {
        static TABLE: OnceLock<[u16; 128]> = OnceLock::new();
        let t = TABLE.get_or_init(|| {
            let mut t = [0u16; 128];
            // Se recorre de mayor a menor para que gane el VK genérico (0x10 sobre 0xA0...).
            for vk in (1u16..=0xFE).rev() {
                if let Some(code) = agentdesk_capture::win::vk_to_macos_keycode(vk) {
                    if (code as usize) < t.len() {
                        t[code as usize] = vk;
                    }
                }
            }
            t
        });
        t.get(kc as usize).copied().filter(|&v| v != 0)
    }

    pub fn ensure_started() {
        STARTED.call_once(|| {
            let _ = std::thread::Builder::new()
                .name("agentdesk-keyboard-grab".into())
                .spawn(|| unsafe {
                    let mask: u64 = (1 << K_CG_EVENT_KEY_DOWN) | (1 << K_CG_EVENT_KEY_UP) | (1 << K_CG_EVENT_FLAGS_CHANGED);
                    let tap = CGEventTapCreate(
                        K_CG_SESSION_EVENT_TAP,
                        K_CG_HEAD_INSERT_EVENT_TAP,
                        K_CG_EVENT_TAP_OPTION_DEFAULT,
                        mask,
                        tap_callback,
                        std::ptr::null_mut(),
                    );
                    if tap.is_null() {
                        // Sin permiso de Accesibilidad: Cmd+Tab y compañía quedan en esta Mac.
                        eprintln!("[teclado] sin permiso de Accesibilidad: no se capturan Cmd+Tab ni Cmd+Espacio");
                        return;
                    }
                    TAP.store(tap, Ordering::Release);
                    let src = CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0);
                    if src.is_null() {
                        return;
                    }
                    CFRunLoopAddSource(CFRunLoopGetCurrent(), src, kCFRunLoopCommonModes);
                    CGEventTapEnable(tap, true);
                    CFRunLoopRun();
                });
        });
    }

    extern "C" fn tap_callback(_proxy: *mut c_void, etype: u32, event: *mut c_void, _user: *mut c_void) -> *mut c_void {
        unsafe {
            if etype == K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT || etype == K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT {
                let tap = TAP.load(Ordering::Acquire);
                if !tap.is_null() {
                    CGEventTapEnable(tap, true);
                }
                return event;
            }
            let kc = CGEventGetIntegerValueField(event, K_CG_KEYBOARD_EVENT_KEYCODE) as u16;
            let flags = CGEventGetFlags(event);
            let mods = LocalMods { alt: flags & FLAG_ALTERNATE != 0, ctrl: flags & FLAG_CONTROL != 0 };
            let swallow = match etype {
                K_CG_EVENT_FLAGS_CHANGED if kc == 0x37 || kc == 0x36 => {
                    // Cmd izquierdo/derecho: apretado o suelto según la marca de Command.
                    handle_key(VK_LWIN, flags & FLAG_COMMAND != 0, mods, true)
                }
                K_CG_EVENT_KEY_DOWN | K_CG_EVENT_KEY_UP => match mac_keycode_to_vk(kc) {
                    Some(vk) => handle_key(vk, etype == K_CG_EVENT_KEY_DOWN, mods, true),
                    None => false,
                },
                _ => false,
            };
            if swallow {
                std::ptr::null_mut()
            } else {
                event
            }
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod imp {
    /// Linux: no hace falta un hilo aparte. En X11 la ventana del visor toma el teclado entero
    /// (ver [`super::set_window_grab`]) y las teclas siguen llegando por GPUI.
    pub fn ensure_started() {}
}

/// Linux con X11: mientras la pantalla remota tiene el foco, la ventana del visor toma el
/// teclado entero (XGrabKeyboard sobre la misma conexión de GPUI), así Super, Super+letra,
/// Alt+Tab y Ctrl+Alt+flechas llegan al visor en vez de al escritorio local y viajan al
/// remoto como cualquier otra tecla. Para salir alcanza con hacer clic en otra ventana.
/// En Wayland el compositor no lo permite: quedan los atajos del menú de la barra.
#[cfg(target_os = "linux")]
pub fn set_window_grab(window: &gpui_kit::Window, on: bool) -> bool {
    use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
    use std::ffi::c_void;
    use std::sync::OnceLock;

    type GrabFn = unsafe extern "C" fn(*mut c_void, u8, u32, u32, u8, u8) -> u32;
    type GrabReplyFn = unsafe extern "C" fn(*mut c_void, u32, *mut *mut c_void) -> *mut u8;
    type UngrabFn = unsafe extern "C" fn(*mut c_void, u32) -> u32;
    type FlushFn = unsafe extern "C" fn(*mut c_void) -> i32;
    struct Xcb {
        grab: GrabFn,
        grab_reply: GrabReplyFn,
        ungrab: UngrabFn,
        flush: FlushFn,
    }
    static XCB: OnceLock<Option<Xcb>> = OnceLock::new();
    let xcb = XCB.get_or_init(|| unsafe {
        let lib = libc::dlopen(c"libxcb.so.1".as_ptr(), libc::RTLD_NOW | libc::RTLD_GLOBAL);
        if lib.is_null() {
            return None;
        }
        let sym = |name: &std::ffi::CStr| libc::dlsym(lib, name.as_ptr());
        let (g, r, u, f) = (
            sym(c"xcb_grab_keyboard"),
            sym(c"xcb_grab_keyboard_reply"),
            sym(c"xcb_ungrab_keyboard"),
            sym(c"xcb_flush"),
        );
        if g.is_null() || r.is_null() || u.is_null() || f.is_null() {
            return None;
        }
        Some(Xcb {
            grab: std::mem::transmute::<*mut c_void, GrabFn>(g),
            grab_reply: std::mem::transmute::<*mut c_void, GrabReplyFn>(r),
            ungrab: std::mem::transmute::<*mut c_void, UngrabFn>(u),
            flush: std::mem::transmute::<*mut c_void, FlushFn>(f),
        })
    });
    let Some(xcb) = xcb else { return false };
    let (Ok(wh), Ok(dh)) = (HasWindowHandle::window_handle(window), HasDisplayHandle::display_handle(window)) else {
        return false;
    };
    let (RawWindowHandle::Xcb(w), RawDisplayHandle::Xcb(d)) = (wh.as_raw(), dh.as_raw()) else {
        return false; // Wayland
    };
    let Some(conn) = d.connection else { return false };
    let conn = conn.as_ptr();
    const CURRENT_TIME: u32 = 0;
    const GRAB_MODE_ASYNC: u8 = 1;
    unsafe {
        if on {
            let cookie = (xcb.grab)(conn, 1, w.window.get(), CURRENT_TIME, GRAB_MODE_ASYNC, GRAB_MODE_ASYNC);
            let reply = (xcb.grab_reply)(conn, cookie, std::ptr::null_mut());
            if reply.is_null() {
                return false;
            }
            // xcb_grab_keyboard_reply_t: response_type, status (0 = GrabSuccess), ...
            let ok = *reply.add(1) == 0;
            libc::free(reply as *mut c_void);
            ok
        } else {
            (xcb.ungrab)(conn, CURRENT_TIME);
            (xcb.flush)(conn);
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc;

    fn keys(rx: &mut mpsc::UnboundedReceiver<DataPacket>) -> Vec<(u16, bool)> {
        let mut out = Vec::new();
        while let Ok(p) = rx.try_recv() {
            if let DataPacket::Input(InputEvent::Key { vk, pressed }) = p {
                out.push((vk, pressed));
            }
        }
        out
    }

    // Un solo test: el estado es global.
    #[test]
    fn grab_rules() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let id = Uuid::new_v4();
        with_state(|st| {
            st.target = Some(GrabTarget { session_id: id, tx, swap_ctrl_cmd: false });
        });
        let none = LocalMods::default();
        // Win+E: Win y E van al remoto, el sistema local no los ve.
        assert!(handle_key(VK_LWIN, true, none, true));
        assert!(handle_key(0x45, true, none, true));
        assert!(handle_key(0x45, false, none, true));
        assert!(handle_key(VK_LWIN, false, none, true));
        assert_eq!(keys(&mut rx), vec![(0x5B, true), (0x45, true), (0x45, false), (0x5B, false)]);
        // Shift con Win sigue pasando por la ventana.
        assert!(handle_key(VK_LWIN, true, none, true));
        assert!(!handle_key(0x10, true, none, true));
        assert!(handle_key(VK_LWIN, false, none, true));
        keys(&mut rx);
        // Alt+Tab.
        let alt = LocalMods { alt: true, ctrl: false };
        assert!(handle_key(0x09, true, alt, true));
        assert!(handle_key(0x09, false, alt, true));
        assert_eq!(keys(&mut rx), vec![(0x09, true), (0x09, false)]);
        // Tab solo y letras normales pasan.
        assert!(!handle_key(0x09, true, none, true));
        assert!(!handle_key(0x41, true, none, true));
        // Si la ventana no está al frente, nada se captura.
        assert!(!handle_key(VK_LWIN, true, none, false));
        // Soltar el foco suelta lo apretado en el remoto.
        assert!(handle_key(0x2C, true, none, true));
        clear_target(id);
        assert_eq!(keys(&mut rx), vec![(0x2C, true), (0x2C, false)]);
        assert!(!handle_key(VK_LWIN, true, none, true));
    }
}
