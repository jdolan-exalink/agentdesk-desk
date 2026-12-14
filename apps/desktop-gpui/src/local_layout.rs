//! Distribución de teclado del técnico, como identificador de Windows (KLID, p. ej.
//! "0000080A" = Español Latinoamérica). El visor se la manda al equipo remoto
//! ("Layout:KLID") para que use la misma mientras dure la sesión.

use std::sync::atomic::{AtomicBool, Ordering};

/// ¿Se le manda al remoto la distribución del técnico? Apagado (lo normal), se respeta la del
/// equipo remoto: no se le cambia nada y cada tecla se escribe según su distribución.
static SEND_MY_LAYOUT: AtomicBool = AtomicBool::new(false);

pub fn set_send_my_layout(on: bool) {
    SEND_MY_LAYOUT.store(on, Ordering::Relaxed);
}

pub fn send_my_layout() -> bool {
    SEND_MY_LAYOUT.load(Ordering::Relaxed)
}

/// Distribución de teclado activa en este equipo.
pub fn current_klid() -> Option<String> {
    imp::current()
}

/// Identificador de distribución de macOS (com.apple.keylayout.X) → KLID de Windows.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn klid_for_mac_id(id: &str) -> Option<&'static str> {
    let name = id.rsplit('.').next().unwrap_or(id);
    Some(match name {
        "US" | "ABC" => "00000409",
        "USInternational-PC" | "USExtended" => "00020409",
        "British" | "British-PC" => "00000809",
        "LatinAmerican" => "0000080A",
        "Spanish" | "Spanish-ISO" => "0000040A",
        "Brazilian" | "Brazilian-ABNT2" | "Brazilian-Pro" => "00000416",
        "Portuguese" => "00000816",
        "French" | "French-PC" => "0000040C",
        "German" => "00000407",
        "Italian" | "Italian-Pro" => "00000410",
        "Dvorak" => "00010409",
        _ => return None,
    })
}

/// Distribución de XKB (Linux: "latam", "es", "us(intl)"...) → KLID de Windows.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn klid_for_xkb(layout: &str) -> Option<&'static str> {
    let l = layout.trim().trim_matches(|c| c == '\'' || c == '"');
    let (base, variant) = match l.split_once('(') {
        Some((b, v)) => (b, v.trim_end_matches(')')),
        None => match l.split_once('+') {
            Some((b, v)) => (b, v),
            None => (l, ""),
        },
    };
    Some(match (base, variant) {
        ("us", "intl" | "alt-intl") => "00020409",
        ("us", "dvorak") => "00010409",
        ("us", _) => "00000409",
        ("latam", _) => "0000080A",
        ("es", _) => "0000040A",
        ("gb", _) => "00000809",
        ("br", _) => "00000416",
        ("pt", _) => "00000816",
        ("fr", _) => "0000040C",
        ("de", _) => "00000407",
        ("it", _) => "00000410",
        _ => return None,
    })
}

#[cfg(windows)]
mod imp {
    pub fn current() -> Option<String> {
        use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyboardLayoutNameW;
        let mut buf = [0u16; 9];
        unsafe { GetKeyboardLayoutNameW(&mut buf) }.ok()?;
        let s = String::from_utf16_lossy(&buf[..8]);
        (s.len() == 8 && s.chars().all(|c| c.is_ascii_hexdigit())).then(|| s.to_ascii_uppercase())
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::{c_char, c_void};

    #[link(name = "Carbon", kind = "framework")]
    extern "C" {
        fn TISCopyCurrentKeyboardLayoutInputSource() -> *mut c_void;
        fn TISGetInputSourceProperty(source: *mut c_void, key: *const c_void) -> *const c_void;
        static kTISPropertyInputSourceID: *const c_void;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFStringGetCString(s: *const c_void, buf: *mut c_char, size: isize, encoding: u32) -> bool;
        fn CFRelease(p: *const c_void);
    }

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

    pub fn current() -> Option<String> {
        unsafe {
            let src = TISCopyCurrentKeyboardLayoutInputSource();
            if src.is_null() {
                return None;
            }
            let id = TISGetInputSourceProperty(src, kTISPropertyInputSourceID);
            let mut buf = [0 as c_char; 256];
            let ok = !id.is_null() && CFStringGetCString(id, buf.as_mut_ptr(), buf.len() as isize, K_CF_STRING_ENCODING_UTF8);
            CFRelease(src);
            if !ok {
                return None;
            }
            let s = std::ffi::CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned();
            super::klid_for_mac_id(&s).map(str::to_string)
        }
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    /// Leerla lanza un programa: se guarda unos segundos.
    static CACHE: Mutex<Option<(Instant, Option<String>)>> = Mutex::new(None);

    pub fn current() -> Option<String> {
        let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, v)) = c.as_ref() {
            if at.elapsed() < Duration::from_secs(10) {
                return v.clone();
            }
        }
        let v = read_layout().and_then(|l| super::klid_for_xkb(&l)).map(str::to_string);
        *c = Some((Instant::now(), v.clone()));
        v
    }

    fn run(cmd: &str, args: &[&str]) -> Option<String> {
        let out = std::process::Command::new(cmd).args(args).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// Primera distribución configurada: GNOME (gsettings), KDE (kxkbrc) o X11 (setxkbmap).
    fn read_layout() -> Option<String> {
        if let Some(out) = run("gsettings", &["get", "org.gnome.desktop.input-sources", "sources"]) {
            // [('xkb', 'latam'), ('xkb', 'us')]
            if let Some(first) = out.split("('xkb', '").nth(1) {
                if let Some(l) = first.split('\'').next() {
                    return Some(l.to_string());
                }
            }
        }
        if let Some(home) = std::env::var_os("HOME") {
            let path = std::path::Path::new(&home).join(".config/kxkbrc");
            if let Ok(text) = std::fs::read_to_string(path) {
                if let Some(line) = text.lines().find(|l| l.starts_with("LayoutList=")) {
                    if let Some(l) = line["LayoutList=".len()..].split(',').next().filter(|l| !l.is_empty()) {
                        return Some(l.to_string());
                    }
                }
            }
        }
        let out = run("setxkbmap", &["-query"])?;
        let line = out.lines().find(|l| l.starts_with("layout:"))?;
        let layout = line["layout:".len()..].trim().split(',').next()?.to_string();
        let variant = out
            .lines()
            .find(|l| l.starts_with("variant:"))
            .and_then(|l| l["variant:".len()..].trim().split(',').next().map(str::to_string))
            .unwrap_or_default();
        Some(if variant.is_empty() { layout } else { format!("{layout}({variant})") })
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
mod imp {
    pub fn current() -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_mac_and_xkb_layouts() {
        assert_eq!(klid_for_mac_id("com.apple.keylayout.LatinAmerican"), Some("0000080A"));
        assert_eq!(klid_for_mac_id("com.apple.keylayout.Spanish-ISO"), Some("0000040A"));
        assert_eq!(klid_for_mac_id("com.apple.keylayout.Klingon"), None);
        assert_eq!(klid_for_xkb("latam"), Some("0000080A"));
        assert_eq!(klid_for_xkb("us(intl)"), Some("00020409"));
        assert_eq!(klid_for_xkb("us+intl"), Some("00020409"));
        assert_eq!(klid_for_xkb("'es'"), Some("0000040A"));
        assert_eq!(klid_for_xkb("xx"), None);
    }
}
