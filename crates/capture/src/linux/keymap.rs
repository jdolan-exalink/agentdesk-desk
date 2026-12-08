//! Traducción de códigos de tecla virtuales Win32 (`VK_*`) a X11 KeySym y Linux `evdev`.

/// Mapea un código Win32 Virtual-Key (`vk: u16`) a un X11 KeySym.
pub fn vk_to_x11_keysym(vk: u16) -> Option<u32> {
    match vk {
        0x08 => Some(0xFF08), // VK_BACK -> BackSpace
        0x09 => Some(0xFF09), // VK_TAB -> Tab
        0x0D => Some(0xFF0D), // VK_RETURN -> Return
        0x10 => Some(0xFFE1), // VK_SHIFT -> Shift_L
        0x11 => Some(0xFFE3), // VK_CONTROL -> Control_L
        0x12 => Some(0xFFE9), // VK_MENU -> Alt_L
        0x13 => Some(0xFF13), // VK_PAUSE -> Pause
        0x14 => Some(0xFFE5), // VK_CAPITAL -> Caps_Lock
        0x1B => Some(0xFF1B), // VK_ESCAPE -> Escape
        0x20 => Some(0x0020), // VK_SPACE -> space
        0x21 => Some(0xFF55), // VK_PRIOR -> Page_Up
        0x22 => Some(0xFF56), // VK_NEXT -> Page_Down
        0x23 => Some(0xFF57), // VK_END -> End
        0x24 => Some(0xFF50), // VK_HOME -> Home
        0x25 => Some(0xFF51), // VK_LEFT -> Left
        0x26 => Some(0xFF52), // VK_UP -> Up
        0x27 => Some(0xFF53), // VK_RIGHT -> Right
        0x28 => Some(0xFF54), // VK_DOWN -> Down
        0x2C => Some(0xFF61), // VK_SNAPSHOT -> Print
        0x2D => Some(0xFF63), // VK_INSERT -> Insert
        0x2E => Some(0xFFFF), // VK_DELETE -> Delete
        0x30..=0x39 => Some(vk as u32), // '0'..='9'
        0x41..=0x5A => Some((vk as u32) + 0x20), // 'a'..='z' keysyms
        0x5B => Some(0xFFEB), // VK_LWIN -> Super_L
        0x5C => Some(0xFFEC), // VK_RWIN -> Super_R
        0x5D => Some(0xFF67), // VK_APPS -> Menu
        0x60..=0x69 => Some(0xFFB0 + (vk as u32 - 0x60)), // KP_0..KP_9
        0x6A => Some(0xFFAA), // KP_Multiply
        0x6B => Some(0xFFAB), // KP_Add
        0x6D => Some(0xFFAD), // KP_Subtract
        0x6E => Some(0xFFAE), // KP_Decimal
        0x6F => Some(0xFFAF), // KP_Divide
        0x70..=0x87 => Some(0xFFBE + (vk as u32 - 0x70)), // F1..F24
        0x90 => Some(0xFF7F), // VK_NUMLOCK -> Num_Lock
        0x91 => Some(0xFF14), // VK_SCROLL -> Scroll_Lock
        0xA0 => Some(0xFFE1), // VK_LSHIFT
        0xA1 => Some(0xFFE2), // VK_RSHIFT
        0xA2 => Some(0xFFE3), // VK_LCONTROL
        0xA3 => Some(0xFFE4), // VK_RCONTROL
        0xA4 => Some(0xFFE9), // VK_LMENU (Alt_L)
        0xA5 => Some(0xFE03), // VK_RMENU (ISO_Level3_Shift / AltGr)
        0xA6 => Some(0x1008FF26), // VK_BROWSER_BACK -> XF86Back
        0xA7 => Some(0x1008FF27), // VK_BROWSER_FORWARD -> XF86Forward
        0xAD => Some(0x1008FF12), // VK_VOLUME_MUTE -> XF86AudioMute
        0xAE => Some(0x1008FF11), // VK_VOLUME_DOWN -> XF86AudioLowerVolume
        0xAF => Some(0x1008FF13), // VK_VOLUME_UP -> XF86AudioRaiseVolume
        0xB0 => Some(0x1008FF17), // VK_MEDIA_NEXT_TRACK -> XF86AudioNext
        0xB1 => Some(0x1008FF16), // VK_MEDIA_PREV_TRACK -> XF86AudioPrev
        0xB2 => Some(0x1008FF15), // VK_MEDIA_STOP -> XF86AudioStop
        0xB3 => Some(0x1008FF14), // VK_MEDIA_PLAY_PAUSE -> XF86AudioPlay
        0xBA => Some(0x003B), // VK_OEM_1 (;)
        0xBB => Some(0x003D), // VK_OEM_PLUS (=)
        0xBC => Some(0x002C), // VK_OEM_COMMA (,)
        0xBD => Some(0x002D), // VK_OEM_MINUS (-)
        0xBE => Some(0x002E), // VK_OEM_PERIOD (.)
        0xBF => Some(0x002F), // VK_OEM_2 (/)
        0xC0 => Some(0x0060), // VK_OEM_3 (`)
        0xDB => Some(0x005B), // VK_OEM_4 ([)
        0xDC => Some(0x005C), // VK_OEM_5 (\)
        0xDD => Some(0x005D), // VK_OEM_6 (])
        0xDE => Some(0x0027), // VK_OEM_7 (')
        _ => None,
    }
}

/// Mapea un código Win32 Virtual-Key (`vk: u16`) a un Linux `evdev` keycode (`KEY_*`).
pub fn vk_to_evdev(vk: u16) -> Option<u16> {
    match vk {
        0x08 => Some(14),  // KEY_BACKSPACE
        0x09 => Some(15),  // KEY_TAB
        0x0D => Some(28),  // KEY_ENTER
        0x10 | 0xA0 => Some(42), // KEY_LEFTSHIFT
        0xA1 => Some(54),  // KEY_RIGHTSHIFT
        0x11 | 0xA2 => Some(29), // KEY_LEFTCTRL
        0xA3 => Some(97),  // KEY_RIGHTCTRL
        0x12 | 0xA4 => Some(56), // KEY_LEFTALT
        0xA5 => Some(100), // KEY_RIGHTALT
        0x14 => Some(58),  // KEY_CAPSLOCK
        0x1B => Some(1),   // KEY_ESC
        0x20 => Some(57),  // KEY_SPACE
        0x21 => Some(104), // KEY_PAGEUP
        0x22 => Some(109), // KEY_PAGEDOWN
        0x23 => Some(107), // KEY_END
        0x24 => Some(102), // KEY_HOME
        0x25 => Some(105), // KEY_LEFT
        0x26 => Some(103), // KEY_UP
        0x27 => Some(106), // KEY_RIGHT
        0x28 => Some(108), // KEY_DOWN
        0x2C => Some(99),  // KEY_SYSRQ
        0x2D => Some(110), // KEY_INSERT
        0x2E => Some(111), // KEY_DELETE
        0x30 => Some(11),  // KEY_0
        0x31..=0x39 => Some(2 + (vk - 0x31)), // KEY_1..KEY_9
        0x41 => Some(30),  // A
        0x42 => Some(48),  // B
        0x43 => Some(46),  // C
        0x44 => Some(32),  // D
        0x45 => Some(18),  // E
        0x46 => Some(33),  // F
        0x47 => Some(34),  // G
        0x48 => Some(35),  // H
        0x49 => Some(23),  // I
        0x4A => Some(36),  // J
        0x4B => Some(37),  // K
        0x4C => Some(38),  // L
        0x4D => Some(50),  // M
        0x4E => Some(49),  // N
        0x4F => Some(24),  // O
        0x50 => Some(25),  // P
        0x51 => Some(16),  // Q
        0x52 => Some(19),  // R
        0x53 => Some(31),  // S
        0x54 => Some(20),  // T
        0x55 => Some(22),  // U
        0x56 => Some(47),  // V
        0x57 => Some(17),  // W
        0x58 => Some(45),  // X
        0x59 => Some(21),  // Y
        0x5A => Some(44),  // Z
        0x5B => Some(125), // KEY_LEFTMETA
        0x5C => Some(126), // KEY_RIGHTMETA
        0x5D => Some(127), // KEY_COMPOSE
        0x60 => Some(82),  // KP0
        0x61 => Some(79),  // KP1
        0x62 => Some(80),  // KP2
        0x63 => Some(81),  // KP3
        0x64 => Some(75),  // KP4
        0x65 => Some(76),  // KP5
        0x66 => Some(77),  // KP6
        0x67 => Some(71),  // KP7
        0x68 => Some(72),  // KP8
        0x69 => Some(73),  // KP9
        0x6A => Some(55),  // KPASTERISK
        0x6B => Some(78),  // KPPLUS
        0x6D => Some(74),  // KPMINUS
        0x6E => Some(83),  // KPDOT
        0x6F => Some(98),  // KPSLASH
        0x70..=0x79 => Some(59 + (vk - 0x70)), // F1..F10
        0x7A => Some(87),  // F11
        0x7B => Some(88),  // F12
        0x7C..=0x87 => Some(183 + (vk - 0x7C)), // F13..F24
        0xA6 => Some(158), // KEY_BACK
        0xA7 => Some(159), // KEY_FORWARD
        0xAD => Some(113), // KEY_MUTE
        0xAE => Some(114), // KEY_VOLUMEDOWN
        0xAF => Some(115), // KEY_VOLUMEUP
        0xB0 => Some(163), // KEY_NEXTSONG
        0xB1 => Some(165), // KEY_PREVIOUSSONG
        0xB2 => Some(166), // KEY_STOPCD
        0xB3 => Some(164), // KEY_PLAYPAUSE
        0x90 => Some(69),  // KEY_NUMLOCK
        0x91 => Some(70),  // KEY_SCROLLLOCK
        0xBA => Some(39),  // KEY_SEMICOLON
        0xBB => Some(13),  // KEY_EQUAL
        0xBC => Some(51),  // KEY_COMMA
        0xBD => Some(12),  // KEY_MINUS
        0xBE => Some(52),  // KEY_DOT
        0xBF => Some(53),  // KEY_SLASH
        0xC0 => Some(41),  // KEY_GRAVE
        0xDB => Some(26),  // KEY_LEFTBRACE
        0xDC => Some(43),  // KEY_BACKSLASH
        0xDD => Some(27),  // KEY_RIGHTBRACE
        0xDE => Some(40),  // KEY_APOSTROPHE
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_common_keys_to_x11_and_evdev() {
        assert_eq!(vk_to_x11_keysym(0x0D), Some(0xFF0D));
        assert_eq!(vk_to_x11_keysym(0x41), Some(b'a' as u32));
        assert_eq!(vk_to_x11_keysym(0x7B), Some(0xFFC9));
        assert_eq!(vk_to_x11_keysym(0x5B), Some(0xFFEB));

        assert_eq!(vk_to_evdev(0x0D), Some(28));
        assert_eq!(vk_to_evdev(0x41), Some(30));
        assert_eq!(vk_to_evdev(0x7B), Some(88));
        assert_eq!(vk_to_evdev(0x5B), Some(125));
    }
}
