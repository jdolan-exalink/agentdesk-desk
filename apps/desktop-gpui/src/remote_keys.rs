//! Traducción del teclado del visor (GPUI) a eventos de teclado del equipo remoto.
//!
//! Modelo (como TeamViewer en modo "traducir"):
//! * Los modificadores (Ctrl, Shift, Alt, Win/Cmd) se reflejan en el remoto en el momento en
//!   que cambian, así funcionan Ctrl+clic, Shift+clic, Shift+flechas mantenido o tocar Win sola.
//! * Las teclas que no escriben (F1–F24, flechas, Enter, Esc...) y las que se aprietan con
//!   Ctrl/Alt/Win/Cmd viajan como teclas virtuales con su pulsación y su liberación.
//! * El texto viaja como caracteres (llega por el canal de escritura de la ventana, así
//!   funcionan las teclas muertas de los acentos, AltGr y los IME), independiente de la
//!   distribución de teclado del remoto.
//!
//! Se mantiene sin dependencias de GPUI para poder probarlo.

use agentdesk_protocol::InputEvent;
use std::collections::BTreeSet;

pub const VK_SHIFT: u16 = 0x10;
pub const VK_CONTROL: u16 = 0x11;
pub const VK_MENU: u16 = 0x12;
pub const VK_LWIN: u16 = 0x5B;

/// Modificadores del teclado local (Cmd en Mac y Win en Windows/Linux llegan como `platform`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    pub platform: bool,
}

/// Nombre de tecla de GPUI → tecla virtual (códigos VK de Windows, que el host de cada SO
/// traduce a su teclado). Devuelve además si hace falta Shift: en Mac, con Cmd apretado,
/// GPUI informa `cmd-$` en vez de `cmd-shift-4`.
pub fn gpui_key_to_vk(key: &str) -> Option<(u16, bool)> {
    let k = key.to_ascii_lowercase();
    let vk = match k.as_str() {
        "enter" => 0x0D,
        "tab" => 0x09,
        "backspace" => 0x08,
        "escape" => 0x1B,
        "space" => 0x20,
        "delete" => 0x2E,
        "insert" => 0x2D,
        "home" => 0x24,
        "end" => 0x23,
        "pageup" => 0x21,
        "pagedown" => 0x22,
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        "shift" => VK_SHIFT,
        "control" => VK_CONTROL,
        "alt" => VK_MENU,
        "platform" | "cmd" | "super" | "win" => VK_LWIN,
        "menu" => 0x5D,
        "capslock" => 0x14,
        "pause" => 0x13,
        "printscreen" => 0x2C,
        "numlock" => 0x90,
        "scrolllock" => 0x91,
        "back" => 0xA6,
        "forward" => 0xA7,
        // Puntuación (posición de un teclado US, igual que los VK_OEM de Windows).
        ";" => 0xBA,
        "=" => 0xBB,
        "," => 0xBC,
        "-" => 0xBD,
        "." => 0xBE,
        "/" => 0xBF,
        "`" => 0xC0,
        "[" => 0xDB,
        "\\" => 0xDC,
        "]" => 0xDD,
        "'" => 0xDE,
        s if s.len() >= 2 && s.starts_with('f') && s[1..].chars().all(|c| c.is_ascii_digit()) => {
            let n: u16 = s[1..].parse().ok()?;
            if !(1..=24).contains(&n) {
                return None;
            }
            0x70 + n - 1
        }
        s if s.len() == 1 => {
            let b = s.as_bytes()[0];
            if b.is_ascii_lowercase() {
                (b - b'a' + 0x41) as u16
            } else if b.is_ascii_digit() {
                b as u16
            } else {
                // Símbolo con Shift de un teclado US (Mac con Cmd: `cmd-$` = Cmd+Shift+4).
                let base = match b {
                    b'!' => b'1',
                    b'@' => b'2',
                    b'#' => b'3',
                    b'$' => b'4',
                    b'%' => b'5',
                    b'^' => b'6',
                    b'&' => b'7',
                    b'*' => b'8',
                    b'(' => b'9',
                    b')' => b'0',
                    b'_' => b'-',
                    b'+' => b'=',
                    b'{' => b'[',
                    b'}' => b']',
                    b'|' => b'\\',
                    b':' => b';',
                    b'"' => b'\'',
                    b'<' => b',',
                    b'>' => b'.',
                    b'?' => b'/',
                    b'~' => b'`',
                    _ => return None,
                };
                let (vk, _) = gpui_key_to_vk(&(base as char).to_string())?;
                return Some((vk, true));
            }
        }
        _ => return None,
    };
    Some((vk, false))
}

/// Teclas que no escriben texto (F1–F24, flechas, Enter, Esc, Impr Pant...): van como tecla
/// virtual con su pulsación y su liberación, nunca como carácter.
pub fn is_non_text_vk(vk: u16) -> bool {
    matches!(vk, 0x08..=0x2F | 0x5B..=0x5D | 0x70..=0x87 | 0x90 | 0x91 | 0xA6..=0xB7)
}

pub fn is_modifier_vk(vk: u16) -> bool {
    matches!(vk, VK_SHIFT | VK_CONTROL | VK_MENU | VK_LWIN | 0x5C | 0xA0..=0xA5)
}

/// Estado del teclado del remoto visto desde el visor: qué modificadores y qué teclas
/// dejamos apretadas allá, para soltarlas siempre (cambio de ventana, pausa, fin de sesión).
#[derive(Debug, Default)]
pub struct RemoteKeyboard {
    /// Modificadores apretados en el remoto (ya traducidos: Ctrl/Shift/Alt/Win del remoto).
    remote: Mods,
    /// Teclas (no modificadores) apretadas en el remoto.
    pressed: BTreeSet<u16>,
    /// Intercambiar Ctrl y Cmd/Win (Mac controlando Windows/Linux o al revés).
    pub swap_ctrl_cmd: bool,
    /// El visor corre en Mac: AppKit no avisa cuándo se suelta una tecla apretada con Cmd.
    pub mac_viewer: bool,
}

impl RemoteKeyboard {
    pub fn new(mac_viewer: bool) -> Self {
        Self { mac_viewer, ..Default::default() }
    }

    /// Modificadores locales → los del remoto (con el intercambio Ctrl ⇄ Cmd si está activo).
    fn translate(&self, local: Mods) -> Mods {
        if self.swap_ctrl_cmd {
            Mods { control: local.platform, platform: local.control, ..local }
        } else {
            local
        }
    }

    fn sync_to(&mut self, want: Mods, out: &mut Vec<InputEvent>) {
        let pairs = [
            (self.remote.control, want.control, VK_CONTROL),
            (self.remote.shift, want.shift, VK_SHIFT),
            (self.remote.alt, want.alt, VK_MENU),
            (self.remote.platform, want.platform, VK_LWIN),
        ];
        // Primero se sueltan y después se aprietan, para no armar combinaciones de paso.
        for &(had, has, vk) in &pairs {
            if had && !has {
                out.push(InputEvent::Key { vk, pressed: false });
            }
        }
        for &(had, has, vk) in &pairs {
            if !had && has {
                out.push(InputEvent::Key { vk, pressed: true });
            }
        }
        self.remote = want;
    }

    /// Cambiaron los modificadores locales: reflejarlos en el remoto.
    pub fn modifiers_changed(&mut self, local: Mods) -> Vec<InputEvent> {
        let mut out = Vec::new();
        let want = self.translate(local);
        // Al soltar los modificadores, en Mac no llega el "soltar" de la tecla que se apretó
        // con Cmd: se sueltan acá para que no quede trabada.
        if !local.platform && !local.control && !local.alt {
            for vk in std::mem::take(&mut self.pressed) {
                out.push(InputEvent::Key { vk, pressed: false });
            }
        }
        self.sync_to(want, &mut out);
        out
    }

    /// Se apretó una tecla. Devuelve los eventos para el remoto y si la tecla quedó
    /// atendida acá. `false` significa que es texto: tiene que seguir hasta el canal de
    /// escritura de la ventana (que resuelve acentos, AltGr e IME) y llegará por [`Self::text`].
    pub fn key_down(
        &mut self,
        key: &str,
        local: Mods,
        key_char: Option<&str>,
        prefer_character_input: bool,
    ) -> (Vec<InputEvent>, bool) {
        let mut out = Vec::new();
        let printable = key_char.is_some_and(|s| s.chars().any(|c| !c.is_control()));
        let mapped = gpui_key_to_vk(key);
        let non_text = mapped.is_some_and(|(vk, _)| is_non_text_vk(vk));
        let chord = local.control || local.alt || local.platform;

        // AltGr en Windows (Ctrl+Alt) u Option en Mac que producen un carácter: es texto.
        let altgr_text = prefer_character_input && !local.platform && printable;
        let option_text = self.mac_viewer && local.alt && !local.control && !local.platform && printable;
        if !non_text && (!chord || altgr_text || option_text) {
            return (out, false);
        }

        let Some((vk, needs_shift)) = mapped else {
            return (out, false);
        };
        if is_modifier_vk(vk) {
            // Los modificadores se manejan por `modifiers_changed`.
            return (out, true);
        }
        // Los modificadores tienen que estar en el remoto antes que la tecla (por si el
        // aviso de cambio de modificadores todavía no llegó).
        let mut want = self.translate(local);
        let extra_shift = needs_shift && !want.shift;
        want.shift = want.shift || needs_shift;
        self.sync_to(want, &mut out);
        out.push(InputEvent::Key { vk, pressed: true });
        if self.mac_viewer && local.platform {
            // AppKit no entrega el "soltar" de las teclas apretadas con Cmd.
            out.push(InputEvent::Key { vk, pressed: false });
        } else {
            self.pressed.insert(vk);
        }
        if extra_shift {
            let mut back = self.remote;
            back.shift = false;
            self.sync_to(back, &mut out);
        }
        (out, true)
    }

    /// Se soltó una tecla.
    pub fn key_up(&mut self, key: &str) -> Vec<InputEvent> {
        match gpui_key_to_vk(key) {
            Some((vk, _)) if self.pressed.remove(&vk) => vec![InputEvent::Key { vk, pressed: false }],
            _ => Vec::new(),
        }
    }

    /// Texto escrito (desde el canal de escritura de la ventana o "escribir portapapeles").
    /// Si en el remoto quedaron Ctrl/Alt/Win apretados (AltGr = Ctrl+Alt) se sueltan mientras
    /// se escribe, para que el carácter no se convierta en un atajo.
    pub fn text(&mut self, s: &str) -> Vec<InputEvent> {
        let mut out = Vec::new();
        let held = self.remote;
        let clean = Mods { shift: held.shift, ..Mods::default() };
        let need_release = held != clean;
        if need_release {
            self.sync_to(clean, &mut out);
        }
        let mut prev_cr = false;
        for ch in s.chars() {
            match ch {
                '\r' => {
                    prev_cr = true;
                    push_tap(&mut out, 0x0D);
                    continue;
                }
                '\n' if prev_cr => {}
                '\n' => push_tap(&mut out, 0x0D),
                '\t' => push_tap(&mut out, 0x09),
                c if c.is_control() => {}
                c => out.push(InputEvent::UnicodeChar { ch: c }),
            }
            prev_cr = false;
        }
        if need_release {
            self.sync_to(held, &mut out);
        }
        out
    }

    /// Suelta todo lo que dejamos apretado en el remoto (la ventana perdió el foco, se pausó
    /// el control o terminó la sesión).
    pub fn release_all(&mut self) -> Vec<InputEvent> {
        let mut out: Vec<InputEvent> = std::mem::take(&mut self.pressed)
            .into_iter()
            .map(|vk| InputEvent::Key { vk, pressed: false })
            .collect();
        self.sync_to(Mods::default(), &mut out);
        out
    }

    /// Acorde completo armado desde la barra (Win+R, Win+D...): aprieta y suelta, sin tocar
    /// lo que el usuario tenga apretado.
    pub fn chord(vks: &[u16]) -> Vec<InputEvent> {
        let mut out: Vec<InputEvent> = vks.iter().map(|&vk| InputEvent::Key { vk, pressed: true }).collect();
        out.extend(vks.iter().rev().map(|&vk| InputEvent::Key { vk, pressed: false }));
        out
    }
}

fn push_tap(out: &mut Vec<InputEvent>, vk: u16) {
    out.push(InputEvent::Key { vk, pressed: true });
    out.push(InputEvent::Key { vk, pressed: false });
}

/// ¿El nombre del sistema operativo remoto es macOS?
pub fn is_mac_os_name(os_name: &str) -> bool {
    let o = os_name.to_ascii_lowercase();
    o.contains("mac") || o.contains("darwin") || o.contains("os x")
}

/// ¿El equipo remoto es Linux? (`os_name` lo informa el host: "Linux", "Ubuntu 24.04", "CachyOS"...)
pub fn is_linux_os_name(os_name: &str) -> bool {
    let o = os_name.to_ascii_lowercase();
    [
        "linux", "ubuntu", "debian", "fedora", "arch", "cachyos", "mint", "manjaro", "suse", "rhel",
        "centos", "rocky", "alma", "pop!_os", "elementary", "kali", "nixos", "endeavour", "zorin",
    ]
    .iter()
    .any(|d| o.contains(d))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(evs: &[InputEvent]) -> Vec<(u16, bool)> {
        evs.iter()
            .filter_map(|e| match e {
                InputEvent::Key { vk, pressed } => Some((*vk, *pressed)),
                _ => None,
            })
            .collect()
    }

    fn chars(evs: &[InputEvent]) -> String {
        evs.iter()
            .filter_map(|e| match e {
                InputEvent::UnicodeChar { ch } => Some(*ch),
                _ => None,
            })
            .collect()
    }

    const NONE: Mods = Mods { control: false, alt: false, shift: false, platform: false };
    const CTRL: Mods = Mods { control: true, ..NONE };
    const ALT: Mods = Mods { alt: true, ..NONE };
    const SHIFT: Mods = Mods { shift: true, ..NONE };
    const SUPER: Mods = Mods { platform: true, ..NONE };

    #[test]
    fn function_keys_send_press_and_release() {
        let mut kb = RemoteKeyboard::new(false);
        for n in 1..=12u16 {
            let name = format!("f{n}");
            let (down, handled) = kb.key_down(&name, NONE, None, false);
            assert!(handled);
            assert_eq!(keys(&down), vec![(0x70 + n - 1, true)], "{name}");
            assert_eq!(keys(&kb.key_up(&name)), vec![(0x70 + n - 1, false)], "{name}");
        }
        assert_eq!(gpui_key_to_vk("f24"), Some((0x87, false)));
        assert_eq!(gpui_key_to_vk("f25"), None);
    }

    #[test]
    fn modifiers_follow_the_local_keyboard() {
        let mut kb = RemoteKeyboard::new(false);
        // Ctrl apretado (Ctrl+clic), Shift sumado, todo suelto.
        assert_eq!(keys(&kb.modifiers_changed(CTRL)), vec![(0x11, true)]);
        assert_eq!(keys(&kb.modifiers_changed(Mods { shift: true, ..CTRL })), vec![(0x10, true)]);
        assert_eq!(keys(&kb.modifiers_changed(NONE)), vec![(0x11, false), (0x10, false)]);
    }

    #[test]
    fn shift_arrows_keep_shift_held() {
        let mut kb = RemoteKeyboard::new(false);
        kb.modifiers_changed(SHIFT);
        let (down, _) = kb.key_down("left", SHIFT, None, false);
        assert_eq!(keys(&down), vec![(0x25, true)]);
        // Repetición al mantener.
        let (again, _) = kb.key_down("left", SHIFT, None, false);
        assert_eq!(keys(&again), vec![(0x25, true)]);
        assert_eq!(keys(&kb.key_up("left")), vec![(0x25, false)]);
        assert_eq!(keys(&kb.modifiers_changed(NONE)), vec![(0x10, false)]);
    }

    #[test]
    fn super_combos_and_super_tap() {
        let mut kb = RemoteKeyboard::new(false);
        // Win sola: abre Inicio en el remoto.
        let mut seq = kb.modifiers_changed(SUPER);
        seq.extend(kb.modifiers_changed(NONE));
        assert_eq!(keys(&seq), vec![(0x5B, true), (0x5B, false)]);
        // Win+E.
        kb.modifiers_changed(SUPER);
        let (down, handled) = kb.key_down("e", SUPER, None, false);
        assert!(handled);
        assert_eq!(keys(&down), vec![(0x45, true)]);
        assert_eq!(keys(&kb.key_up("e")), vec![(0x45, false)]);
        assert_eq!(keys(&kb.modifiers_changed(NONE)), vec![(0x5B, false)]);
    }

    #[test]
    fn modifiers_are_pressed_even_if_the_change_event_is_late() {
        let mut kb = RemoteKeyboard::new(false);
        let (down, _) = kb.key_down("f4", ALT, None, false);
        assert_eq!(keys(&down), vec![(0x12, true), (0x73, true)]);
        kb.key_up("f4");
        assert_eq!(keys(&kb.modifiers_changed(NONE)), vec![(0x12, false)]);
    }

    #[test]
    fn mac_cmd_keys_are_released_right_away() {
        let mut kb = RemoteKeyboard::new(true);
        kb.modifiers_changed(SUPER);
        let (down, _) = kb.key_down("c", SUPER, None, false);
        assert_eq!(keys(&down), vec![(0x43, true), (0x43, false)]);
        assert!(kb.key_up("c").is_empty());
        // Cmd+Shift+4 llega como `cmd-$`.
        let (down, _) = kb.key_down("$", SUPER, None, false);
        assert_eq!(keys(&down), vec![(0x10, true), (0x34, true), (0x34, false), (0x10, false)]);
    }

    #[test]
    fn text_goes_through_the_input_channel() {
        let mut kb = RemoteKeyboard::new(false);
        let (down, handled) = kb.key_down("a", NONE, Some("a"), false);
        assert!(!handled && down.is_empty());
        // Con Shift también es texto ("A").
        let (_, handled) = kb.key_down("a", SHIFT, Some("A"), false);
        assert!(!handled);
        // El espacio va como tecla (una sola vez).
        let (down, handled) = kb.key_down("space", NONE, Some(" "), false);
        assert!(handled);
        assert_eq!(keys(&down), vec![(0x20, true)]);
    }

    #[test]
    fn altgr_text_releases_ctrl_alt_while_typing() {
        let mut kb = RemoteKeyboard::new(false);
        let altgr = Mods { control: true, alt: true, ..NONE };
        kb.modifiers_changed(altgr);
        let (_, handled) = kb.key_down("q", altgr, Some("@"), true);
        assert!(!handled);
        let typed = kb.text("@");
        assert_eq!(chars(&typed), "@");
        assert_eq!(
            keys(&typed),
            vec![(0x11, false), (0x12, false), (0x11, true), (0x12, true)]
        );
        // Ctrl+Alt+Supr sigue siendo un atajo.
        let (down, handled) = kb.key_down("delete", altgr, None, false);
        assert!(handled);
        assert_eq!(keys(&down), vec![(0x2E, true)]);
    }

    #[test]
    fn mac_option_characters_are_text() {
        let mut kb = RemoteKeyboard::new(true);
        let (_, handled) = kb.key_down("2", ALT, Some("@"), false);
        assert!(!handled);
        // En Windows/Linux Alt+letra es un atajo (menús).
        let mut kb = RemoteKeyboard::new(false);
        let (down, handled) = kb.key_down("f", ALT, Some("f"), false);
        assert!(handled);
        assert_eq!(keys(&down), vec![(0x12, true), (0x46, true)]);
    }

    #[test]
    fn swap_ctrl_cmd() {
        let mut kb = RemoteKeyboard::new(true);
        kb.swap_ctrl_cmd = true;
        // Cmd+C en la Mac → Ctrl+C en Windows.
        assert_eq!(keys(&kb.modifiers_changed(SUPER)), vec![(0x11, true)]);
        let (down, _) = kb.key_down("c", SUPER, None, false);
        assert_eq!(keys(&down), vec![(0x43, true), (0x43, false)]);
        assert_eq!(keys(&kb.modifiers_changed(NONE)), vec![(0x11, false)]);
    }

    #[test]
    fn release_all_frees_everything() {
        let mut kb = RemoteKeyboard::new(false);
        kb.modifiers_changed(CTRL);
        kb.key_down("f5", CTRL, None, false);
        let out = kb.release_all();
        assert_eq!(keys(&out), vec![(0x74, false), (0x11, false)]);
        assert!(kb.release_all().is_empty());
    }

    #[test]
    fn typed_newlines_become_enter() {
        let mut kb = RemoteKeyboard::new(false);
        let out = kb.text("a\r\nb\tc");
        assert_eq!(chars(&out), "abc");
        assert_eq!(keys(&out), vec![(0x0D, true), (0x0D, false), (0x09, true), (0x09, false)]);
    }

    #[test]
    fn mac_os_name() {
        assert!(is_mac_os_name("macOS 15.1"));
        assert!(!is_mac_os_name("Windows 11"));
    }
}
