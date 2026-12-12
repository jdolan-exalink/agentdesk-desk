//! Avisos de las consolas SSH cuando un agente de IA (Claude Code, Codex, opencode,
//! Antigravity…) termina o espera una respuesta: lectura de las notificaciones que los
//! programas mandan por la terminal (OSC 9, OSC 777, OSC 99), reconocimiento de los agentes
//! en la línea de comando, el sonido del sistema y la preferencia de sonido.

use std::sync::atomic::{AtomicU8, Ordering};

/// Largo máximo de una secuencia OSC que se mira (lo demás se descarta).
const MAX_OSC: usize = 4096;

#[derive(Default, Clone, Copy, PartialEq)]
enum St {
    #[default]
    Ground,
    Esc,
    Osc,
    OscEsc,
}

/// Lee las notificaciones de escritorio que los programas mandan por la terminal. La terminal
/// (alacritty) las ignora, así que se buscan en los bytes crudos antes de dibujarlos.
#[derive(Default)]
pub struct OscSniffer {
    st: St,
    buf: Vec<u8>,
}

impl OscSniffer {
    /// Mensajes de notificación encontrados en `data` (una secuencia puede venir partida
    /// entre dos lecturas).
    pub fn feed(&mut self, data: &[u8]) -> Vec<String> {
        let mut out = Vec::new();
        for &b in data {
            match self.st {
                St::Ground => {
                    if b == 0x1b {
                        self.st = St::Esc;
                    }
                }
                St::Esc => {
                    if b == b']' {
                        self.st = St::Osc;
                        self.buf.clear();
                    } else if b == 0x1b {
                        self.st = St::Esc;
                    } else {
                        self.st = St::Ground;
                    }
                }
                St::Osc => match b {
                    0x07 => {
                        self.finish(&mut out);
                    }
                    0x1b => self.st = St::OscEsc,
                    _ => {
                        if self.buf.len() < MAX_OSC {
                            self.buf.push(b);
                        } else {
                            self.st = St::Ground;
                            self.buf.clear();
                        }
                    }
                },
                St::OscEsc => {
                    if b == b'\\' {
                        self.finish(&mut out);
                    } else if b == b']' {
                        // Secuencia cortada y empieza otra.
                        self.st = St::Osc;
                        self.buf.clear();
                    } else {
                        self.st = St::Ground;
                        self.buf.clear();
                    }
                }
            }
        }
        out
    }

    fn finish(&mut self, out: &mut Vec<String>) {
        self.st = St::Ground;
        let payload = String::from_utf8_lossy(&self.buf).into_owned();
        self.buf.clear();
        if let Some(msg) = parse_notification(&payload) {
            out.push(msg);
        }
    }
}

/// Texto de una notificación OSC (`None` si la secuencia es otra cosa: título, colores…).
pub fn parse_notification(payload: &str) -> Option<String> {
    let clean = |s: &str| -> String {
        let t: String = s.chars().filter(|c| !c.is_control()).collect();
        let t = t.trim();
        t.chars().take(200).collect()
    };
    if let Some(rest) = payload.strip_prefix("9;") {
        // OSC 9;4;… (barra de progreso de ConEmu/Windows Terminal) y otros comandos numéricos
        // de ConEmu no son avisos.
        let first = rest.split(';').next().unwrap_or("");
        if rest.contains(';') && !first.is_empty() && first.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        return Some(clean(rest));
    }
    if let Some(rest) = payload.strip_prefix("777;notify;") {
        let (title, body) = rest.split_once(';').unwrap_or((rest, ""));
        let (title, body) = (clean(title), clean(body));
        return Some(match (title.is_empty(), body.is_empty()) {
            (_, true) => title,
            (true, false) => body,
            (false, false) => format!("{title}: {body}"),
        });
    }
    if let Some(rest) = payload.strip_prefix("99;") {
        // Kitty: `99;metadatos;texto`. Las consultas (`p=?`) y los textos en base64 se saltan.
        let (meta, text) = rest.split_once(';').unwrap_or((rest, ""));
        if meta.contains("p=?") || meta.contains("e=1") || meta.contains("p=close") {
            return None;
        }
        return Some(clean(text));
    }
    None
}

/// Programas de IA que se reconocen en la línea de comando (el aviso por silencio solo se
/// usa con ellos, para no avisar por cualquier comando que deje de escribir).
const AGENTS: &[(&str, &str)] = &[
    ("claude", "Claude Code"),
    ("codex", "Codex"),
    ("opencode", "opencode"),
    ("agy", "Antigravity"),
    ("antigravity", "Antigravity"),
    ("gemini", "Gemini"),
    ("aider", "Aider"),
    ("cursor-agent", "Cursor"),
    ("qwen", "Qwen Code"),
    ("crush", "Crush"),
    ("amp", "Amp"),
    ("goose", "Goose"),
    ("copilot", "Copilot"),
];

/// Nombre del agente de IA que arranca la línea `line` (la línea del cursor al apretar Enter,
/// con el prompt delante), si hay uno.
pub fn agent_in_line(line: &str) -> Option<&'static str> {
    // Lo escrito después del prompt (`$ `, `# `, `% `, `> `, `❯ `).
    let cmd = ["$ ", "# ", "% ", "> ", "❯ "]
        .iter()
        .filter_map(|p| line.rfind(p).map(|i| i + p.len()))
        .max()
        .map(|i| &line[i..])
        .unwrap_or(line);
    for tok in cmd.split(|c: char| c.is_whitespace() || c == ';' || c == '&' || c == '|').filter(|t| !t.is_empty()).take(4) {
        // `npx codex`, `sudo claude`, `~/.local/bin/claude`…
        let base = tok.rsplit('/').next().unwrap_or(tok).trim_start_matches('@');
        let base = base.split('@').next().unwrap_or(base);
        if let Some((_, name)) = AGENTS.iter().find(|(cmd, _)| base.eq_ignore_ascii_case(cmd)) {
            return Some(name);
        }
        if !matches!(base, "sudo" | "npx" | "bunx" | "pnpx" | "uvx" | "env" | "time" | "nohup" | "exec") {
            break;
        }
    }
    None
}

/// Sonido de aviso: 0 = sin leer, 1 = activado, 2 = desactivado.
static SOUND: AtomicU8 = AtomicU8::new(0);

fn pref_path() -> std::path::PathBuf {
    crate::config::DesktopConfig::config_path().with_file_name("ssh_avisos.json")
}

/// ¿Suena el aviso cuando un agente termina? (activado salvo que se haya apagado).
pub fn sound_enabled() -> bool {
    match SOUND.load(Ordering::Relaxed) {
        1 => true,
        2 => false,
        _ => {
            let on = std::fs::read_to_string(pref_path())
                .ok()
                .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
                .and_then(|v| v.get("sonido").and_then(|b| b.as_bool()))
                .unwrap_or(true);
            SOUND.store(if on { 1 } else { 2 }, Ordering::Relaxed);
            on
        }
    }
}

pub fn set_sound_enabled(on: bool) {
    SOUND.store(if on { 1 } else { 2 }, Ordering::Relaxed);
    let _ = std::fs::write(pref_path(), serde_json::json!({ "sonido": on }).to_string());
}

/// Suena el aviso del sistema (sin bloquear).
pub fn play_sound() {
    #[cfg(windows)]
    {
        use windows::core::w;
        use windows::Win32::Foundation::HMODULE;
        use windows::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC, SND_NODEFAULT};
        unsafe {
            let _ = PlaySoundW(w!("SystemNotification"), HMODULE::default(), SND_ALIAS | SND_ASYNC | SND_NODEFAULT);
        }
    }
    #[cfg(target_os = "macos")]
    std::thread::spawn(|| {
        let _ = std::process::Command::new("afplay").arg("/System/Library/Sounds/Glass.aiff").status();
    });
    #[cfg(target_os = "linux")]
    std::thread::spawn(|| {
        use std::process::{Command, Stdio};
        let quiet = |c: &mut Command| c.stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
        if quiet(Command::new("canberra-gtk-play").args(["-i", "complete"])) {
            return;
        }
        for f in ["/usr/share/sounds/freedesktop/stereo/complete.oga", "/usr/share/sounds/freedesktop/stereo/bell.oga"] {
            if std::path::Path::new(f).exists() && (quiet(Command::new("paplay").arg(f)) || quiet(Command::new("pw-play").arg(f))) {
                return;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osc_notifications() {
        let mut s = OscSniffer::default();
        assert_eq!(s.feed(b"hola \x1b]9;Codex termino\x07 chau"), vec!["Codex termino".to_string()]);
        // Partida en dos lecturas y con ST.
        assert!(s.feed(b"\x1b]777;notify;Claude Code;Esperando").is_empty());
        assert_eq!(s.feed(b" tu respuesta\x1b\\"), vec!["Claude Code: Esperando tu respuesta".to_string()]);
        // Barra de progreso y título: nada.
        assert!(s.feed(b"\x1b]9;4;1;50\x07\x1b]0;titulo\x07\x1b]2;otro\x1b\\").is_empty());
        assert_eq!(s.feed(b"\x1b]99;i=1:d=0;Listo\x1b\\"), vec!["Listo".to_string()]);
        assert!(s.feed(b"\x1b]99;i=1:p=?;\x1b\\").is_empty());
    }

    #[test]
    fn agents_in_command_line() {
        assert_eq!(agent_in_line("juan@srv:~/app$ claude"), Some("Claude Code"));
        assert_eq!(agent_in_line("root@srv:~# npx @openai/codex@latest"), Some("Codex"));
        assert_eq!(agent_in_line("❯ opencode run"), Some("opencode"));
        assert_eq!(agent_in_line("$ sudo -E agy"), None);
        assert_eq!(agent_in_line("juan@srv:~$ agy"), Some("Antigravity"));
        assert_eq!(agent_in_line("juan@srv:~$ ~/.local/bin/claude --resume"), Some("Claude Code"));
        assert_eq!(agent_in_line("juan@srv:~$ ls claude"), None);
        assert_eq!(agent_in_line("juan@srv:~$ vim codex.md"), None);
    }
}
