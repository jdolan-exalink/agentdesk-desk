//! Portapapeles Linux (texto y archivos `text/uri-list`) con secuencia XFixes.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Once;
use x11rb::connection::Connection;
use x11rb::protocol::xfixes::{ConnectionExt as _, SelectionEventMask};
use x11rb::protocol::xproto::ConnectionExt as _;
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;

static CLIP_SEQ: AtomicU32 = AtomicU32::new(1);
static CLIP_WATCHER: Once = Once::new();

fn is_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
}

fn ensure_clipboard_watcher() {
    CLIP_WATCHER.call_once(|| {
        if is_wayland() {
            return;
        }
        std::thread::spawn(|| {
            let Ok((conn, screen_num)) = RustConnection::connect(None) else {
                return;
            };
            if conn
                .xfixes_query_version(4, 0)
                .ok()
                .and_then(|c| c.reply().ok())
                .is_none()
            {
                return;
            }
            let Some(atom_reply) = conn
                .intern_atom(false, b"CLIPBOARD")
                .ok()
                .and_then(|c| c.reply().ok())
            else {
                return;
            };
            let root = conn.setup().roots[screen_num].root;
            if conn
                .xfixes_select_selection_input(
                    root,
                    atom_reply.atom,
                    SelectionEventMask::SET_SELECTION_OWNER,
                )
                .ok()
                .and_then(|c| c.check().ok())
                .is_none()
            {
                return;
            }
            let _ = conn.flush();
            while let Ok(ev) = conn.wait_for_event() {
                if matches!(ev, Event::XfixesSelectionNotify(_)) {
                    CLIP_SEQ.fetch_add(1, Ordering::Relaxed);
                }
            }
        });
    });
}

pub fn clipboard_sequence_number() -> u32 {
    ensure_clipboard_watcher();
    CLIP_SEQ.load(Ordering::Relaxed)
}

fn run_read_cmd(program: &str, args: &[&str]) -> Option<Vec<u8>> {
    let out = Command::new(program)
        .args(args)
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if out.status.success() {
        Some(out.stdout)
    } else {
        None
    }
}

fn run_write_cmd(program: &str, args: &[&str], data: &[u8]) -> bool {
    let Ok(mut child) = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(data);
    }
    child.wait().map(|s| s.success()).unwrap_or(false)
}

pub fn read_clipboard_text() -> Option<String> {
    let bytes = if is_wayland() {
        run_read_cmd("wl-paste", &["--no-newline"])
    } else {
        run_read_cmd("xclip", &["-o", "-selection", "clipboard"])
            .or_else(|| run_read_cmd("xsel", &["-ob"]))
    }?;
    let s = String::from_utf8(bytes).ok()?;
    if s.is_empty() || s.len() > 262_144 {
        None
    } else {
        Some(s)
    }
}

pub fn write_clipboard_text(text: &str) -> bool {
    let ok = if is_wayland() {
        run_write_cmd("wl-copy", &[], text.as_bytes())
    } else {
        run_write_cmd("xclip", &["-i", "-selection", "clipboard"], text.as_bytes())
            || run_write_cmd("xsel", &["-ib"], text.as_bytes())
    };
    if ok {
        CLIP_SEQ.fetch_add(1, Ordering::Relaxed);
    }
    ok
}

pub(crate) fn percent_decode_path(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            ) {
                out.push(((h << 4) | l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(crate) fn percent_encode_uri_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len() + 16);
    out.push_str("file://");
    for b in path.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char);
            }
            _ => {
                out.push_str(&format!("%{:02X}", b));
            }
        }
    }
    out
}

pub(crate) fn parse_uri_list(text: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if let Some(rest) = t.strip_prefix("file://") {
            // Quitar posible hostname (file://localhost/...)
            let path_part = if rest.starts_with('/') {
                rest
            } else if let Some(idx) = rest.find('/') {
                &rest[idx..]
            } else {
                continue;
            };
            out.push(PathBuf::from(percent_decode_path(path_part)));
        }
    }
    out
}

pub(crate) fn format_uri_list(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .filter_map(|p| p.to_str())
        .map(percent_encode_uri_path)
        .collect::<Vec<_>>()
        .join("\r\n")
}

/// Archivos y carpetas copiados (text/uri-list), sin tope de tamaño.
pub fn try_read_clipboard_paths() -> Option<Vec<PathBuf>> {
    let bytes = if is_wayland() {
        run_read_cmd("wl-paste", &["-t", "text/uri-list"])
    } else {
        run_read_cmd(
            "xclip",
            &["-o", "-selection", "clipboard", "-t", "text/uri-list"],
        )
    };
    let Some(bytes) = bytes else {
        return Some(Vec::new());
    };
    let text = String::from_utf8_lossy(&bytes);
    Some(
        parse_uri_list(&text)
            .into_iter()
            .take(crate::CLIPBOARD_MAX_PATHS)
            .filter(|p| p.exists())
            .collect(),
    )
}

pub fn read_clipboard_files() -> Vec<PathBuf> {
    crate::legacy_clipboard_files(&try_read_clipboard_paths().unwrap_or_default())
}

pub fn write_clipboard_files(paths: &[PathBuf]) -> bool {
    if paths.is_empty() {
        return false;
    }
    let body = format_uri_list(paths);
    let ok = if is_wayland() {
        run_write_cmd("wl-copy", &["-t", "text/uri-list"], body.as_bytes())
    } else {
        run_write_cmd(
            "xclip",
            &["-i", "-selection", "clipboard", "-t", "text/uri-list"],
            body.as_bytes(),
        )
    };
    if ok {
        CLIP_SEQ.fetch_add(1, Ordering::Relaxed);
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_list_roundtrip_handles_spaces_and_utf8() {
        let orig = vec![
            PathBuf::from("/tmp/hola mundo.txt"),
            PathBuf::from("/home/juan/año nuevo.pdf"),
        ];
        let formatted = format_uri_list(&orig);
        assert!(formatted.contains("file:///tmp/hola%20mundo.txt"));
        assert!(formatted.contains("file:///home/juan/a%C3%B1o%20nuevo.pdf"));
        let parsed = parse_uri_list(&formatted);
        assert_eq!(parsed, orig);
    }
}
