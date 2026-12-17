//! Equipo + servidor de prueba para la PWA, sin servidor real ni agent-host.
//!
//! `cargo run --example fake_host -- <dist/web> [puerto]` sirve la PWA en
//! `http://127.0.0.1:<puerto>/app/cliente/`, contesta `connect-by-id` y hace de equipo en
//! `/ws/relay/...`: handshake Noise con prueba Ed25519, cuadros HybridTiles (LZ4 + JPEG) y
//! una línea por cada entrada que recibe (`INPUT ...`), para las pruebas automáticas.

use agentdesk_identity::{DeviceIdentity, NoiseHandshake};
use agentdesk_protocol::{ControlMessage, DataPacket, FrameEncoding, MonitorInfo, VideoFrame};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tungstenite::Message;

const SESSION: &str = "/ws/relay/0b6f3f2a-6d2b-4b8e-9a51-6f7c2d0e9a11";
const W: u16 = 320;
const H: u16 = 200;

fn main() {
    let mut args = std::env::args().skip(1);
    let root = PathBuf::from(args.next().expect("uso: fake_host <dist/web> [puerto]"));
    let port = args.next().unwrap_or_else(|| "8787".into());
    let id = Arc::new(DeviceIdentity::generate());
    let listener = TcpListener::bind(format!("127.0.0.1:{port}")).unwrap();
    println!("LISTO http://127.0.0.1:{port}/app/cliente/");
    for stream in listener.incoming().flatten() {
        let (root, id) = (root.clone(), id.clone());
        std::thread::spawn(move || {
            let mut head = [0u8; 512];
            let n = stream.peek(&mut head).unwrap_or(0);
            let line = String::from_utf8_lossy(&head[..n]).lines().next().unwrap_or("").to_string();
            if line.starts_with(&format!("GET {SESSION}")) {
                host(stream, &id);
            } else {
                http(stream, &root, &id);
            }
        });
    }
}

fn http(stream: TcpStream, root: &Path, id: &DeviceIdentity) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut first = String::new();
    reader.read_line(&mut first).unwrap();
    let mut len = 0usize;
    let mut logged_in = false;
    loop {
        let mut l = String::new();
        if reader.read_line(&mut l).unwrap() == 0 || l == "\r\n" {
            break;
        }
        let lower = l.to_ascii_lowercase();
        if let Some(v) = lower.strip_prefix("content-length:") {
            len = v.trim().parse().unwrap_or(0);
        }
        if lower.starts_with("cookie:") && lower.contains("prueba_sesion=1") {
            logged_in = true;
        }
    }
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body).unwrap();
    let mut parts = first.split_whitespace();
    let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or("/"));
    let path = path.split('?').next().unwrap();
    let session_json = || {
        format!(
            r#"{{"relay_ws_path":"{SESSION}","viewer_relay_token":"tok","device_pubkey":"{}","target_hostname":"Equipo de prueba"}}"#,
            id.public_key_hex()
        )
        .into_bytes()
    };
    let json = |code: &'static str, body: &[u8]| (code, "application/json", body.to_vec());
    let (status, ctype, data) = if path == "/api/v1/auth/me" {
        if logged_in {
            json("200 OK", br#"{"email":"tecnico@prueba","display_name":"Tecnico de prueba","role":"admin"}"#)
        } else {
            json("401 Unauthorized", br#"{"error":"unauthorized"}"#)
        }
    } else if path == "/api/v1/address-book" && logged_in {
        json("200 OK", br#"[{"id":"1","device_id":"0b6f3f2a-6d2b-4b8e-9a51-6f7c2d0e9a12","alias":"Servidor de prueba","client_company":"Cliente SA","group_name":"General","is_favorite":true,"device_status":"online","device_public_code":"123 456 789","device_hostname":"srv"},{"id":"2","device_id":"0b6f3f2a-6d2b-4b8e-9a51-6f7c2d0e9a13","alias":"Apagado","client_company":"","group_name":"General","is_favorite":false,"device_status":"offline","device_public_code":"987 654 321","device_hostname":"off"}]"#)
    } else if method == "POST" && path == "/api/v1/sessions" {
        let req = String::from_utf8_lossy(&body);
        println!("SESSIONS {req}");
        if !logged_in {
            json("401 Unauthorized", br#"{"error":"unauthorized"}"#)
        } else if !req.contains("\"device_password\":\"buena\"") {
            json("401 Unauthorized", br#"{"error":"device_password_required"}"#)
        } else {
            ("200 OK", "application/json", session_json())
        }
    } else if method == "PUT" && path.ends_with("/saved-password") {
        println!("SAVED {}", String::from_utf8_lossy(&body));
        json("200 OK", br#"{"ok":true}"#)
    } else if method == "POST" && path == "/api/v1/sessions/connect-by-id" {
        let req = String::from_utf8_lossy(&body);
        println!("API {req}");
        if req.contains("\"password\":\"mala\"") {
            ("401 Unauthorized", "application/json", br#"{"error":"contrasena incorrecta"}"#.to_vec())
        } else {
            ("200 OK", "application/json", session_json())
        }
    } else if let Some(rel) = path.strip_prefix("/app/cliente/") {
        let rel = if rel.is_empty() { "index.html" } else { rel };
        match std::fs::read(root.join(rel)) {
            Ok(d) if !rel.contains("..") => ("200 OK", mime(rel), d),
            _ => ("404 Not Found", "text/plain", b"no".to_vec()),
        }
    } else {
        ("404 Not Found", "text/plain", b"no".to_vec())
    };
    let mut s = stream;
    let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", data.len());
    let _ = s.write_all(&data);
}

fn mime(p: &str) -> &'static str {
    match p.rsplit('.').next().unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript",
        "css" => "text/css",
        "wasm" => "application/wasm",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "webmanifest" => "application/manifest+json",
        _ => "application/octet-stream",
    }
}

fn host(stream: TcpStream, id: &DeviceIdentity) {
    let mut ws = tungstenite::accept(stream).unwrap();
    let mut hs = NoiseHandshake::new_responder().unwrap();
    let m1 = ws.read().unwrap().into_data();
    hs.read_message(&m1).unwrap();
    let proof = id.noise_peer_proof(hs.local_static_public());
    ws.send(Message::binary(hs.write_message(&proof).unwrap())).unwrap();
    let m3 = ws.read().unwrap().into_data();
    hs.read_message(&m3).unwrap();
    let mut ch = hs.into_transport().unwrap();
    println!("HANDSHAKE ok");
    let send = |ws: &mut tungstenite::WebSocket<TcpStream>, ch: &mut agentdesk_identity::NoiseChannel, p: DataPacket| {
        let _ = ws.send(Message::binary(ch.encrypt(&p.encode().unwrap()).unwrap()));
    };
    send(
        &mut ws,
        &mut ch,
        DataPacket::Control(ControlMessage::MonitorList {
            monitors: (0..2)
                .map(|i| MonitorInfo { index: i, name: format!("Pantalla {}", i + 1), width: 320, height: 200, is_primary: i == 0 })
                .collect(),
            active_index: 0,
        }),
    );
    ws.get_mut().set_read_timeout(Some(Duration::from_millis(50))).unwrap();
    let mut seq = 0u64;
    let mut acked = 0u64;
    loop {
        if seq < 3 || acked + 2 > seq {
            seq += 1;
            send(&mut ws, &mut ch, DataPacket::VideoFrame(frame(seq)));
        }
        match ws.read() {
            Ok(Message::Binary(data)) => match DataPacket::decode(&ch.decrypt(&data).unwrap()).unwrap() {
                DataPacket::Input(ev) => println!("INPUT {ev:?}"),
                DataPacket::Control(ControlMessage::FrameAck { seq, .. }) => acked = acked.max(seq),
                DataPacket::Control(ControlMessage::Terminate { reason }) => {
                    println!("TERMINATE {reason}");
                    return;
                }
                DataPacket::Control(c) => println!("CONTROL {c:?}"),
                _ => {}
            },
            Ok(Message::Close(_)) | Err(tungstenite::Error::ConnectionClosed) => {
                println!("CLOSED");
                return;
            }
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::TimedOut => {}
            Err(e) => {
                println!("ERROR {e}");
                return;
            }
        }
        if seq > 200 {
            std::thread::sleep(Duration::from_millis(30));
        }
    }
}

/// Fondo azul (LZ4, BGRA) + un tablero JPEG de 64x64 que se mueve con `seq`.
fn frame(seq: u64) -> VideoFrame {
    let mut payload = vec![0xA1, 0, 2, 0];
    let mut push = |codec: u8, x: u16, y: u16, w: u16, h: u16, data: &[u8]| {
        payload.push(codec);
        for v in [x, y, w, h] {
            payload.extend_from_slice(&v.to_le_bytes());
        }
        payload.extend_from_slice(&(data.len() as u32).to_le_bytes());
        payload.extend_from_slice(data);
    };
    let bg: Vec<u8> = [235u8, 99, 37, 255].repeat(W as usize * H as usize); // BGRA de #2563eb
    push(1, 0, 0, W, H, &lz4_flex::compress_prepend_size(&bg));
    let x = (seq * 4 % (W as u64 - 64)) as u16;
    push(0, x, 68, 64, 64, include_bytes!("tile.jpg"));
    VideoFrame { seq, timestamp_ms: 0, width: W as u32, height: H as u32, encoding: FrameEncoding::HybridTiles, payload }
}
