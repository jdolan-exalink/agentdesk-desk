//! Traducción de teclas del visor (GPUI) a eventos de teclado del equipo remoto.
//!
//! Se mantiene aparte de `viewer.rs` y sin dependencias de GPUI para poder probarla.

use agentdesk_protocol::InputEvent;

pub const VK_SHIFT: u16 = 0x10;
pub const VK_CONTROL: u16 = 0x11;
pub const VK_MENU: u16 = 0x12;
pub const VK_LWIN: u16 = 0x5B;

/// Estado de los modificadores al apretar una tecla (Cmd en Mac y Win en Windows/Linux
/// llegan como `platform` y se mandan como la tecla Win/Super/Cmd del remoto).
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
    matches!(vk, 0x08..=0x2F | 0x5B..=0x5D | 0x70..=0x87 | 0x90 | 0x91 | 0xA6 | 0xA7)
}

fn is_modifier_vk(vk: u16) -> bool {
    matches!(vk, VK_SHIFT | VK_CONTROL | VK_MENU | VK_LWIN | 0x5C | 0xA0..=0xA5)
}

/// Qué mandar al remoto cuando se aprieta una tecla en el visor.
///
/// * `key_char`: el texto que produce la tecla con el teclado local (si produce alguno).
/// * `prefer_character_input`: GPUI avisa que los modificadores forman parte del carácter
///   (AltGr en Windows: AltGr+Q = `@` en el teclado latinoamericano).
pub fn key_down_events(
    key: &str,
    mods: Mods,
    key_char: Option<&str>,
    prefer_character_input: bool,
) -> Vec<InputEvent> {
    let key_ev = |vk: u16, pressed: bool| InputEvent::Key { vk, pressed };
    let mapped = gpui_key_to_vk(key);
    let typed = |s: &str| -> Vec<InputEvent> {
        s.chars()
            .filter(|c| !c.is_control())
            .map(|ch| InputEvent::UnicodeChar { ch })
            .collect()
    };

    // AltGr (Ctrl+Alt en Windows) que produce un carácter: se escribe el carácter, si no el
    // remoto recibe Ctrl+Alt+Q y, con otra distribución de teclado, no sale la `@`.
    if prefer_character_input && !mods.platform {
        if let Some(kc) = key_char.filter(|s| s.chars().any(|c| !c.is_control())) {
            return typed(kc);
        }
    }

    // Atajos (Ctrl+C, Alt+F4, Win+E, Cmd+Shift+4...): GPUI no manda la pulsación de los
    // modificadores solos, así que se reproduce el acorde completo como teclas virtuales.
    if mods.control || mods.alt || mods.platform {
        if let Some((vk, needs_shift)) = mapped {
            if !is_modifier_vk(vk) {
                let mut held: Vec<u16> = Vec::new();
                if mods.control {
                    held.push(VK_CONTROL);
                }
                if mods.alt {
                    held.push(VK_MENU);
                }
                if mods.shift || needs_shift {
                    held.push(VK_SHIFT);
                }
                if mods.platform {
                    held.push(VK_LWIN);
                }
                let mut out: Vec<InputEvent> = held.iter().map(|&k| key_ev(k, true)).collect();
                out.push(key_ev(vk, true));
                out.push(key_ev(vk, false));
                out.extend(held.iter().rev().map(|&k| key_ev(k, false)));
                return out;
            }
        }
    }

    match mapped {
        // Sin modificadores (o solo Shift): las teclas de función, navegación, Enter, Espacio...
        // se mandan como tecla. Antes solo se mandaba la pulsación de los VK < 0x30, así que
        // F1–F12 llegaban solo como "soltar" y el remoto no las veía.
        Some((vk, _)) if is_non_text_vk(vk) && !is_modifier_vk(vk) => vec![key_ev(vk, true)],
        // Texto: se escribe el carácter que produce el teclado local (también al mantener
        // apretada la tecla, para que se repita como en una sesión local).
        _ => key_char.map(typed).unwrap_or_default(),
    }
}

/// Qué mandar al soltar una tecla.
pub fn key_up_events(key: &str) -> Vec<InputEvent> {
    match gpui_key_to_vk(key) {
        Some((vk, _)) if is_non_text_vk(vk) && !is_modifier_vk(vk) => {
            vec![InputEvent::Key { vk, pressed: false }]
        }
        _ => Vec::new(),
    }
}

/// Detecta un toque de la tecla Win/Cmd sola (abre Inicio / Spotlight / Actividades en el
/// remoto). GPUI no entrega pulsaciones de modificadores solos, solo cambios de estado.
#[derive(Default)]
pub struct SuperTap {
    pending: bool,
    last: Mods,
}

impl SuperTap {
    /// Cambio de modificadores. Devuelve los eventos a mandar (el toque de Win) si
    /// corresponde.
    pub fn modifiers_changed(&mut self, now: Mods) -> Vec<InputEvent> {
        let prev = self.last;
        self.last = now;
        let only_super = now.platform && !now.control && !now.alt && !now.shift;
        if !prev.platform && only_super {
            self.pending = true;
            return Vec::new();
        }
        if prev.platform && !now.platform && self.pending {
            self.pending = false;
            return vec![
                InputEvent::Key { vk: VK_LWIN, pressed: true },
                InputEvent::Key { vk: VK_LWIN, pressed: false },
            ];
        }
        if now.control || now.alt || now.shift {
            self.pending = false;
        }
        Vec::new()
    }

    /// Se apretó otra tecla o un botón del mouse: ya no es un toque de Win solo.
    pub fn interrupt(&mut self) {
        self.pending = false;
    }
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

    #[test]
    fn function_keys_send_press_and_release() {
        for n in 1..=12u16 {
            let name = format!("f{n}");
            let down = key_down_events(&name, Mods::default(), None, false);
            assert_eq!(keys(&down), vec![(0x70 + n - 1, true)], "{name}");
            let up = key_up_events(&name);
            assert_eq!(keys(&up), vec![(0x70 + n - 1, false)], "{name}");
        }
        assert_eq!(gpui_key_to_vk("f24"), Some((0x87, false)));
        assert_eq!(gpui_key_to_vk("f25"), None);
    }

    #[test]
    fn shift_function_key_is_a_plain_press() {
        let mods = Mods { shift: true, ..Default::default() };
        let down = key_down_events("f10", mods, None, false);
        assert_eq!(keys(&down), vec![(0x79, true)]);
    }

    #[test]
    fn alt_f4_and_ctrl_f5_are_chords() {
        let alt = Mods { alt: true, ..Default::default() };
        let down = key_down_events("f4", alt, None, false);
        assert_eq!(keys(&down), vec![(0x12, true), (0x73, true), (0x73, false), (0x12, false)]);
        let ctrl = Mods { control: true, ..Default::default() };
        let down = key_down_events("f5", ctrl, None, false);
        assert_eq!(keys(&down), vec![(0x11, true), (0x74, true), (0x74, false), (0x11, false)]);
    }

    #[test]
    fn super_combos_send_win_key() {
        let sup = Mods { platform: true, ..Default::default() };
        let down = key_down_events("e", sup, None, false);
        assert_eq!(keys(&down), vec![(0x5B, true), (0x45, true), (0x45, false), (0x5B, false)]);
        // Win+. (emojis) y Win+Shift+S (recorte) también.
        let down = key_down_events(".", sup, None, false);
        assert_eq!(keys(&down), vec![(0x5B, true), (0xBE, true), (0xBE, false), (0x5B, false)]);
        let sup_shift = Mods { platform: true, shift: true, ..Default::default() };
        let down = key_down_events("s", sup_shift, None, false);
        assert_eq!(
            keys(&down),
            vec![(0x10, true), (0x5B, true), (0x53, true), (0x53, false), (0x5B, false), (0x10, false)]
        );
    }

    #[test]
    fn mac_cmd_shift_digit_reports_the_symbol() {
        // GPUI en Mac informa `cmd-$` (shift = false) para Cmd+Shift+4.
        let sup = Mods { platform: true, ..Default::default() };
        let down = key_down_events("$", sup, None, false);
        assert_eq!(
            keys(&down),
            vec![(0x10, true), (0x5B, true), (0x34, true), (0x34, false), (0x5B, false), (0x10, false)]
        );
    }

    #[test]
    fn altgr_types_the_character() {
        let altgr = Mods { control: true, alt: true, ..Default::default() };
        let down = key_down_events("q", altgr, Some("@"), true);
        assert!(matches!(down.as_slice(), [InputEvent::UnicodeChar { ch: '@' }]));
        // Ctrl+Alt+Supr sigue siendo un acorde.
        let down = key_down_events("delete", altgr, None, false);
        assert_eq!(keys(&down).len(), 6);
    }

    #[test]
    fn plain_text_and_space_are_sent_once() {
        let down = key_down_events("a", Mods::default(), Some("a"), false);
        assert!(matches!(down.as_slice(), [InputEvent::UnicodeChar { ch: 'a' }]));
        assert!(key_up_events("a").is_empty());
        // Espacio: una sola vez (como tecla), no tecla + carácter.
        let down = key_down_events("space", Mods::default(), Some(" "), false);
        assert_eq!(keys(&down), vec![(0x20, true)]);
        assert_eq!(down.len(), 1);
    }

    #[test]
    fn super_tap_alone_opens_start() {
        let mut t = SuperTap::default();
        let sup = Mods { platform: true, ..Default::default() };
        assert!(t.modifiers_changed(sup).is_empty());
        let out = t.modifiers_changed(Mods::default());
        assert_eq!(keys(&out), vec![(0x5B, true), (0x5B, false)]);

        // Win+E no dispara además el toque de Win.
        assert!(t.modifiers_changed(sup).is_empty());
        t.interrupt();
        assert!(t.modifiers_changed(Mods::default()).is_empty());

        // Ctrl+Win tampoco.
        let ctrl = Mods { control: true, ..Default::default() };
        t.modifiers_changed(ctrl);
        t.modifiers_changed(Mods { control: true, platform: true, ..Default::default() });
        t.modifiers_changed(ctrl);
        assert!(t.modifiers_changed(Mods::default()).is_empty());
    }
}
