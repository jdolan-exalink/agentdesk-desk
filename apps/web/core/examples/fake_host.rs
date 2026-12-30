//! Equipo + servidor de prueba para la PWA, sin servidor real ni agent-host.
//!
//! `cargo run --example fake_host -- <dist/web> [puerto]` sirve la PWA en
//! `http://127.0.0.1:<puerto>/app/cliente/`, contesta `connect-by-id` y hace de equipo en
//! `/ws/relay/...`: handshake Noise con prueba Ed25519, cuadros HybridTiles (LZ4 + JPEG) y
//! una línea por cada entrada que recibe (`INPUT ...`), para las pruebas automáticas.

use agentdesk_identity::{DeviceIdentity, NoiseHandshake};
use agentdesk_transport::fs::{FsEngine, FsRole};
use agentdesk_protocol::{ControlMessage, DataPacket, FrameEncoding, MonitorInfo, VideoFrame};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tungstenite::Message;

const SESSION: &str = "/ws/relay/0b6f3f2a-6d2b-4b8e-9a51-6f7c2d0e9a11";
/// Túnel SSH de prueba: el relay copia bytes al sshd de FAKE_SSH_ADDR (como el agente Linux).
const SSH_TUNNEL: &str = "/ws/relay/0b6f3f2a-6d2b-4b8e-9a51-6f7c2d0e9a55";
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
            } else if line.starts_with(&format!("GET {SSH_TUNNEL}")) {
                ssh_tunnel(stream);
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
    let mut technician = false;
    loop {
        let mut l = String::new();
        if reader.read_line(&mut l).unwrap() == 0 || l == "\r\n" {
            break;
        }
        let lower = l.to_ascii_lowercase();
        if let Some(v) = lower.strip_prefix("content-length:") {
            len = v.trim().parse().unwrap_or(0);
        }
        if lower.starts_with("cookie:") && (lower.contains("prueba_sesion=1") || lower.contains("prueba_sesion=2")) {
            logged_in = true;
            technician = lower.contains("prueba_sesion=2");
        }
    }
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body).unwrap();
    let mut parts = first.split_whitespace();
    let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or("/"));
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let session_json = || {
        format!(
            r#"{{"relay_ws_path":"{SESSION}","viewer_relay_token":"tok","device_pubkey":"{}","target_hostname":"Equipo de prueba"}}"#,
            id.public_key_hex()
        )
        .into_bytes()
    };
    let json = |code: &'static str, body: &[u8]| (code, "application/json", body.to_vec());
    let (status, ctype, data) = if path == "/api/v1/auth/me" {
        if logged_in && technician {
            json("200 OK", br#"{"id":"u1","email":"tecnico@prueba","display_name":"Tecnico de prueba","role":"technician"}"#)
        } else if logged_in {
            json("200 OK", br#"{"id":"u1","email":"tecnico@prueba","display_name":"Tecnico de prueba","role":"admin"}"#)
        } else {
            json("401 Unauthorized", br#"{"error":"unauthorized"}"#)
        }
    } else if logged_in && path == "/api/v1/devices/lookup" {
        println!("LOOKUP {query}");
        match query.trim_start_matches("connection_id=") {
            "101202303" => json("200 OK", r#"{"exists":true,"hostname":"PC-CONTADURIA","os_name":"Windows 11","kind":"desktop","online":true,"only_random":true,"saved":null}"#.as_bytes()),
            // Como un servidor anterior, que no tiene esta ruta.
            "404404404" => json("404 Not Found", b"{}"),
            _ => json("200 OK", br#"{"exists":false,"hostname":"","os_name":"","kind":"","online":false,"only_random":false,"saved":null}"#),
        }
    } else if logged_in && path.starts_with("/api/v1/") && !path.starts_with("/api/v1/sessions") && !path.ends_with("/saved-password") {
        let (code, out) = account(method, &path["/api/v1/".len()..], &body);
        (code, "application/json", out.into_bytes())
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
    } else if method == "POST" && path == "/api/v1/auth/logout" {
        println!("LOGOUT");
        json("200 OK", br#"{"ok":true}"#)
    } else if method == "PUT" && path.ends_with("/saved-password") {
        let req = String::from_utf8_lossy(&body);
        println!("SAVED {path} {req}");
        if req.contains("\"password\":\"mala\"") {
            json("400 Bad Request", "{\"error\":\"no es la contraseña del equipo; no se guardó\"}".as_bytes())
        } else {
            json("200 OK", br#"{"ok":true}"#)
        }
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
    // La misma CSP que el servidor real (web_client.rs): un estilo en línea rompería en producción.
    let csp = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; img-src 'self' blob: data:; connect-src 'self' ws: wss:; manifest-src 'self'; worker-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";
    let mut s = stream;
    let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Security-Policy: {csp}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", data.len());
    let _ = s.write_all(&data);
}

/// Cuenta de prueba en memoria: equipos, grupos (carpetas) y libreta, con las mismas rutas
/// que el servidor. Cada cambio se imprime como `MUT <método> <ruta> <cuerpo>`.
fn state() -> &'static Mutex<Value> {
    static S: OnceLock<Mutex<Value>> = OnceLock::new();
    S.get_or_init(|| {
        let ago = |h: i64| format!("2026-12-17T{:02}:00:00Z", (10 - h).max(0));
        let dev = |n: u8, host: &str, code: &str, os: &str, kind: &str, ck: &str, status: &str, idle: u64, group: Value, ver: &str| {
            json!({"id": format!("0b6f3f2a-6d2b-4b8e-9a51-6f7c2d0e9a{n:02}"), "hostname": host, "public_code": code, "os_name": os,
                "os_arch": "x86_64", "kind": kind, "client_kind": ck, "status": status, "idle_secs": idle, "last_heartbeat_at": ago(3),
                "group_id": group, "agent_version": ver, "owner_email": "tecnico@prueba", "icon_kind": "", "accent_color": "",
                "lan_ips": ["192.168.1.20"], "mac_addresses": ["AA:BB:CC:00:11:22"], "has_personal_password": true, "managed": true})
        };
        Mutex::new(json!({
            "groups": [
                {"id": "g1", "name": "General", "description": "", "owner_user_id": "u1", "owner_email": "tecnico@prueba", "my_permission": "full_control", "device_count": 2},
                {"id": "g2", "name": "Clientes", "description": "", "owner_user_id": "u1", "owner_email": "tecnico@prueba", "my_permission": "full_control", "device_count": 1},
                {"id": "g3", "name": "Soporte externo", "description": "", "owner_user_id": "u2", "owner_email": "otro@prueba", "my_permission": "read_only", "device_count": 1}
            ],
            "devices": [
                dev(12, "srv", "123 456 789", "Windows 11 Pro", "desktop", "agentdesk", "online", 0, json!("g1"), "0.4.5"),
                dev(13, "off", "987 654 321", "Ubuntu 24.04", "server", "agentdesk", "offline", 0, json!("g1"), "0.4.1"),
                dev(14, "mac-diseño", "555 111 222", "macOS 15.2", "desktop", "quicksupport", "online", 900, json!("g2"), "0.4.5"),
                dev(15, "contable", "444 333 222", "Windows 10", "desktop", "agentdesk", "online", 0, Value::Null, "0.4.4"),
                dev(16, "nas", "777 888 999", "Debian 12", "server", "agentdesk", "online", 0, json!("g3"), "0.4.5")
            ],
            "ssh": {},
            "book": [
                {"id": "1", "device_id": "0b6f3f2a-6d2b-4b8e-9a51-6f7c2d0e9a12", "alias": "Servidor de prueba", "client_company": "Cliente SA", "group_name": "General", "is_favorite": true, "device_status": "online", "device_public_code": "123 456 789", "device_hostname": "srv"},
                {"id": "2", "device_id": "0b6f3f2a-6d2b-4b8e-9a51-6f7c2d0e9a13", "alias": "Apagado", "client_company": "", "group_name": "General", "is_favorite": false, "device_status": "offline", "device_public_code": "987 654 321", "device_hostname": "off"}
            ],
            "next": 100
        }))
    })
}

/// Lo que el servidor cuenta del usuario de Windows guardado: nunca la contraseña.
fn win_dto(c: &Value) -> Value {
    json!({"username": c["username"], "auto_sign_in": c["auto"] == true, "auto_paused": c["paused"] == true})
}

fn account(method: &str, path: &str, body: &[u8]) -> (&'static str, String) {
    let mut st = state().lock().unwrap();
    let req: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    if method != "GET" {
        println!("MUT {method} {path} {}", String::from_utf8_lossy(body));
    }
    let seg: Vec<&str> = path.split('/').collect();
    let find = |list: &mut Value, id: &str| -> Option<usize> { list.as_array().unwrap().iter().position(|x| x["id"] == id) };
    let ok = ("200 OK", "{\"ok\":true}".to_string());
    match (method, seg.as_slice()) {
        ("GET", ["devices"]) => ("200 OK", st["devices"].to_string()),
        ("GET", ["groups"]) => ("200 OK", st["groups"].to_string()),
        ("GET", ["address-book"]) => ("200 OK", st["book"].to_string()),
        ("PATCH", ["devices", id, "group"]) => {
            let i = find(&mut st["devices"], id).unwrap();
            st["devices"][i]["group_id"] = req["group_id"].clone();
            ok
        }
        ("PATCH", ["devices", id, "appearance"]) => {
            let i = find(&mut st["devices"], id).unwrap();
            st["devices"][i]["icon_kind"] = req["icon_kind"].clone();
            st["devices"][i]["accent_color"] = req["accent_color"].clone();
            ok
        }
        ("DELETE", ["devices", id]) => {
            let i = find(&mut st["devices"], id).unwrap();
            st["devices"].as_array_mut().unwrap().remove(i);
            ok
        }
        ("POST", ["devices", _, "force-update"]) => ok,
        ("POST", ["devices", "assign"]) => {
            let mut d = st["devices"][0].clone();
            let first = !st["devices"].as_array().unwrap().iter().any(|x| x["hostname"] == "nuevo");
            d["id"] = json!(format!("0b6f3f2a-6d2b-4b8e-9a51-6f7c2d0e9a{}", if first { 17 } else { 18 }));
            d["hostname"] = json!(if first { "nuevo" } else { "segundo" });
            d["public_code"] = req["connection_id"].clone();
            d["group_id"] = req["group_id"].clone();
            st["devices"].as_array_mut().unwrap().push(d.clone());
            ("200 OK", json!({"device": d, "address_book_entry": null}).to_string())
        }
        ("POST", ["groups"]) => {
            let n = st["next"].as_u64().unwrap();
            st["next"] = json!(n + 1);
            let g = json!({"id": format!("g{n}"), "name": req["name"], "description": req["description"], "owner_user_id": "u1",
                "owner_email": "tecnico@prueba", "my_permission": "full_control", "device_count": 0});
            st["groups"].as_array_mut().unwrap().push(g.clone());
            ("200 OK", g.to_string())
        }
        ("PATCH", ["groups", id]) => {
            let i = find(&mut st["groups"], id).unwrap();
            st["groups"][i]["name"] = req["name"].clone();
            ok
        }
        ("POST", ["groups", id, "shares"]) => {
            let i = find(&mut st["groups"], id).unwrap();
            let email = req["user_email"].as_str().unwrap_or("").to_string();
            let shares = st["groups"][i]["shares"].as_array().cloned().unwrap_or_default();
            let mut shares: Vec<Value> = shares.into_iter().filter(|s| s["user_email"] != email.as_str()).collect();
            shares.push(json!({"user_id": format!("u-{email}"), "user_email": email, "user_display_name": "", "permission": req["permission"]}));
            st["groups"][i]["shares"] = json!(shares);
            ok
        }
        ("DELETE", ["groups", id, "shares", uid]) => {
            let i = find(&mut st["groups"], id).unwrap();
            let shares = st["groups"][i]["shares"].as_array().cloned().unwrap_or_default();
            st["groups"][i]["shares"] = json!(shares.into_iter().filter(|s| s["user_id"] != *uid).collect::<Vec<_>>());
            ok
        }
        ("DELETE", ["groups", id]) => {
            let i = find(&mut st["groups"], id).unwrap();
            st["groups"].as_array_mut().unwrap().remove(i);
            for d in st["devices"].as_array_mut().unwrap() {
                if d["group_id"] == *id {
                    d["group_id"] = Value::Null;
                }
            }
            ok
        }
        ("POST", ["address-book"]) => {
            let n = st["next"].as_u64().unwrap();
            st["next"] = json!(n + 1);
            let mut e = req.clone();
            e["id"] = json!(n.to_string());
            st["book"].as_array_mut().unwrap().push(e.clone());
            ("200 OK", e.to_string())
        }
        ("PATCH", ["address-book", id]) => {
            let i = find(&mut st["book"], id).unwrap();
            for (k, v) in req.as_object().unwrap() {
                st["book"][i][k] = v.clone();
            }
            ok
        }
        ("DELETE", ["address-book", id]) => {
            let i = find(&mut st["book"], id).unwrap();
            st["book"].as_array_mut().unwrap().remove(i);
            ok
        }
        ("POST", ["devices", _, "ssh"]) => (
            "200 OK",
            json!({"session_id": "0b6f3f2a-6d2b-4b8e-9a51-6f7c2d0e9a55", "relay_path": SSH_TUNNEL, "viewer_relay_token": "tok", "public_code": "777 888 999"}).to_string(),
        ),
        ("POST", ["sessions", _, "terminate"]) => ok,
        ("GET", ["devices", _, "windows-credential"]) => {
            let c = &st["win"];
            ("200 OK", if c.is_null() { Value::Null } else { win_dto(c) }.to_string())
        }
        ("PUT", ["devices", _, "windows-credential"]) => {
            let pw = if req["password"].is_null() { st["win"]["password"].clone() } else { req["password"].clone() };
            let auto = req["auto_sign_in"].as_bool().or(st["win"]["auto"].as_bool()).unwrap_or(false);
            let paused = req["password"].is_null() && st["win"]["paused"] == true;
            st["win"] = json!({"username": req["username"], "password": pw, "auto": auto, "paused": paused});
            ("200 OK", win_dto(&st["win"]).to_string())
        }
        ("POST", ["devices", _, "windows-credential", "use"]) => {
            let auto = req["auto"] == true;
            println!("LOGON use auto={auto}");
            if auto && (st["win"]["auto"] != true || st["win"]["paused"] == true) {
                ("409 Conflict", json!({"error": "en pausa"}).to_string())
            } else {
                if auto {
                    st["win"]["paused"] = json!(true);
                }
                ("200 OK", json!({"username": st["win"]["username"], "password": st["win"]["password"]}).to_string())
            }
        }
        ("POST", ["devices", _, "windows-credential", "rearm"]) => {
            println!("LOGON rearm");
            st["win"]["paused"] = json!(false);
            ok
        }
        ("DELETE", ["devices", _, "windows-credential"]) => {
            st["win"] = Value::Null;
            ok
        }
        ("GET", ["devices", _, "ssh-credentials"]) => {
            let list: Vec<Value> = st["ssh"].as_object().map(|m| m.iter().map(|(u, p)| json!({"username": u, "has_password": !p.is_null(), "last_used_at": null})).collect()).unwrap_or_default();
            ("200 OK", json!(list).to_string())
        }
        ("PUT", ["devices", _, "ssh-credentials"]) => {
            let u = req["username"].as_str().unwrap_or("").to_string();
            st["ssh"][u] = req["password"].clone();
            ok
        }
        ("POST", ["devices", _, "ssh-credentials", "reveal"]) => {
            let u = req["username"].as_str().unwrap_or("").to_string();
            match st["ssh"].get(&u).and_then(|p| p.as_str()) {
                Some(p) => ("200 OK", json!({"username": u, "password": p}).to_string()),
                None => ("404 Not Found", "{\"error\":\"sin contraseña guardada\"}".to_string()),
            }
        }
        _ => ("404 Not Found", "{\"error\":\"not_found\"}".to_string()),
    }
}

/// Relay del túnel SSH: WebSocket (bytes binarios) <-> TCP al sshd de prueba.
fn ssh_tunnel(stream: TcpStream) {
    let mut ws = tungstenite::accept(stream).unwrap();
    let addr = std::env::var("FAKE_SSH_ADDR").unwrap_or_else(|_| "127.0.0.1:2222".into());
    let Ok(mut tcp) = TcpStream::connect(&addr) else {
        println!("SSH sin sshd en {addr}");
        return;
    };
    println!("SSH TUNEL abierto");
    tcp.set_read_timeout(Some(Duration::from_millis(15))).unwrap();
    ws.get_mut().set_read_timeout(Some(Duration::from_millis(15))).unwrap();
    let mut buf = vec![0u8; 32 * 1024];
    loop {
        match ws.read() {
            Ok(Message::Binary(b)) => {
                if tcp.write_all(&b).is_err() {
                    break;
                }
            }
            Ok(Message::Close(_)) | Err(tungstenite::Error::ConnectionClosed) => break,
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::TimedOut => {}
            Err(_) => break,
        }
        match tcp.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if ws.send(Message::binary(buf[..n].to_vec())).is_err() {
                    break;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::TimedOut => {}
            Err(_) => break,
        }
    }
    println!("SSH TUNEL cerrado");
    let _ = ws.close(None);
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
    // Explorador de archivos con el motor real de los hosts (con control: atiende todo).
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let _rt = rt.enter();
    let (mut fs, mut fs_out, _fs_ev) = FsEngine::new(FsRole::Host { allow: true });
    let mut seq = 0u64;
    let mut acked = 0u64;
    // FAKE_LOCKED=1: Windows bloqueado como lo muestra un agente viejo (aviso «Winlogon» por
    // chat y pantalla negra) hasta que llega una tecla.
    let mut black = std::env::var_os("FAKE_LOCKED").is_some();
    if black {
        let text = "\u{26A0} Control remoto: el escritorio activo es «Winlogon» y AgentDesk está en «Default».".to_string();
        send(&mut ws, &mut ch, DataPacket::Control(ControlMessage::Chat { sender: "AgentDesk".into(), text }));
    }
    // FAKE_LOGON=1: Windows bloqueado con SRV01\vero en pantalla; entra con la contraseña "win-buena".
    use agentdesk_protocol::winlogon::*;
    let mut logon = LogonState {
        screen: if std::env::var_os("FAKE_LOGON").is_some() { LogonScreen::Locked } else { LogonScreen::Desktop },
        user: "SRV01\\vero".into(),
        asks_user: false,
        can_type: true,
    };
    let logon_msg = |action: &str, json: String| {
        DataPacket::Control(ControlMessage::SessionAction { action: action.into(), target_user: Some(json), delay_secs: None })
    };
    // Audio: un La (440 Hz) en IMA-ADPCM, o en Opus si el visor lo anuncia.
    let mut opus: Option<agentdesk_opus::Encoder> = None;
    // H.264 de prueba (FAKE_H264 = archivo Annex B con AUD): se usa si el visor pide Auto.
    let h264_aus = std::env::var("FAKE_H264").ok().and_then(|p| std::fs::read(p).ok()).map(split_aus).unwrap_or_default();
    let mut h264 = false;
    let mut h264_at = 0usize;
    let mut audio_on = true;
    let (mut audio_seq, mut audio_n, mut audio_last) = (0u64, 0u64, std::time::Instant::now());
    loop {
        if seq < 3 || acked + 2 > seq {
            seq += 1;
            if h264 && !h264_aus.is_empty() {
                let payload = h264_aus[h264_at % h264_aus.len()].clone();
                h264_at += 1;
                let f = VideoFrame { seq, timestamp_ms: 0, width: 320, height: 200, encoding: FrameEncoding::H264AnnexB, payload };
                send(&mut ws, &mut ch, DataPacket::VideoFrame(f));
            } else {
                send(&mut ws, &mut ch, DataPacket::VideoFrame(if black { black_frame(seq) } else { frame(seq) }));
            }
        }
        match ws.read() {
            Ok(Message::Binary(data)) => match DataPacket::decode(&ch.decrypt(&data).unwrap()).unwrap() {
                DataPacket::Input(ev) => {
                    println!("INPUT {ev:?}");
                    black &= !matches!(ev, agentdesk_protocol::InputEvent::Key { .. });
                }
                DataPacket::Control(ControlMessage::FrameAck { seq, .. }) => acked = acked.max(seq),
                DataPacket::Control(ControlMessage::Terminate { reason }) => {
                    println!("TERMINATE {reason}");
                    return;
                }
                DataPacket::Control(ControlMessage::SessionAction { action, .. }) if action == "fs2" => {
                    println!("FS hello");
                    fs.accept_hello();
                }
                DataPacket::Control(c) if FsEngine::is_fs_message(&c) => {
                    if !matches!(c, ControlMessage::FsData { .. }) {
                        println!("FS {c:?}");
                    }
                    fs.handle(c);
                }
                DataPacket::Control(ControlMessage::VideoCodecPolicy { preference }) => {
                    h264 = preference != agentdesk_protocol::VideoCodecPreference::HybridTiles && !h264_aus.is_empty();
                    h264_at = 0;
                    println!("VIDEO {preference:?} h264={h264}");
                }
                DataPacket::Control(ControlMessage::RequestKeyframe) => {
                    h264_at = 0;
                    println!("CONTROL RequestKeyframe");
                }
                DataPacket::Control(ControlMessage::SessionAction { action, .. }) if action == "audio-opus" => {
                    println!("AUDIO opus");
                    opus = agentdesk_opus::Encoder::new(48000, 2, agentdesk_opus::Profile::System).ok();
                }
                DataPacket::Control(ControlMessage::AudioControl { enabled }) => {
                    println!("AUDIO enabled={enabled}");
                    audio_on = enabled;
                }
                DataPacket::Control(ControlMessage::Chat { sender, text }) => {
                    println!("CHAT {sender}: {text}");
                    send(&mut ws, &mut ch, DataPacket::Control(ControlMessage::Chat { sender: "Vero".into(), text: format!("recibido: {text}") }));
                }
                DataPacket::Control(ControlMessage::RequestHardwareResources) => {
                    println!("CONTROL RequestHardwareResources");
                    let hw = json!({
                        "hostname": "PC-PRUEBA", "os_caption": "Microsoft Windows 11 Pro", "uptime_hours": 50.5,
                        "collected_at": "2026-12-17T21:00:00Z",
                        "cpu": {"name": "Intel Core i5", "cores": 6, "load_pct": 23.0},
                        "ram": {"total_gb": 16.0, "used_gb": 13.5, "free_gb": 2.5, "load_pct": 84.4},
                        "disks": [{"drive": "C:", "label": "Sistema", "total_gb": 476.0, "free_gb": 20.0, "used_pct": 95.8, "status": "critical"}],
                        "gpus": [{"name": "Intel UHD 630", "vram_gb": 1.0}],
                        "windows_sessions": [{"username": "vero", "session_name": "console", "id": "1", "state": "Active"}],
                        "rdp_disconnect_limit_min": null
                    });
                    send(&mut ws, &mut ch, DataPacket::Control(ControlMessage::HardwareResourcesSnapshot { resources_json: hw.to_string() }));
                }
                DataPacket::Control(ControlMessage::SessionAction { action, .. }) if action == WINLOGON_HELLO_ACTION && std::env::var_os("FAKE_LOCKED").is_none() => {
                    println!("LOGON hello");
                    send(&mut ws, &mut ch, logon_msg(WINLOGON_STATE_ACTION, serde_json::to_string(&logon).unwrap()));
                }
                DataPacket::Control(ControlMessage::SessionAction { action, target_user, .. }) if action == WINLOGON_SIGNIN_ACTION => {
                    let c: LogonCredentials = serde_json::from_str(&target_user.unwrap()).unwrap();
                    println!("LOGON signin {} {} force={}", c.username, c.password, c.force);
                    if c.password == "win-lenta" {
                        std::thread::sleep(Duration::from_secs(4)); // Windows tarda en contestar
                    }
                    let outcome = match plan_logon(&logon, &c.username, c.force) {
                        Err(why) => why,
                        Ok(_) if c.password == "win-buena" => LogonOutcome::Ok,
                        Ok(_) => LogonOutcome::Rejected,
                    };
                    if outcome == LogonOutcome::Ok {
                        logon.screen = LogonScreen::Desktop;
                        send(&mut ws, &mut ch, logon_msg(WINLOGON_STATE_ACTION, serde_json::to_string(&logon).unwrap()));
                    }
                    let res = LogonResult { outcome, user: if outcome == LogonOutcome::OtherUser { logon.user.clone() } else { String::new() } };
                    send(&mut ws, &mut ch, logon_msg(WINLOGON_RESULT_ACTION, serde_json::to_string(&res).unwrap()));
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
        let frames = (audio_last.elapsed().as_micros() * 48 / 1000) as usize;
        if frames >= 960 {
            audio_last = std::time::Instant::now();
            let pcm: Vec<i16> = (0..frames)
                .flat_map(|i| {
                    let v = (((audio_n + i as u64) as f32 / 48000.0 * 440.0 * std::f32::consts::TAU).sin() * 8000.0) as i16;
                    [v, v]
                })
                .collect();
            audio_n += frames as u64;
            if audio_on {
                let (codec, payload) = match opus.as_mut() {
                    Some(enc) => (agentdesk_protocol::AudioCodec::Opus, enc.push(&pcm)),
                    None => (agentdesk_protocol::AudioCodec::ImaAdpcm, ima_adpcm(&pcm)),
                };
                if !payload.is_empty() {
                    audio_seq += 1;
                    let pkt = agentdesk_protocol::AudioPacket { seq: audio_seq, sample_rate: 48000, channels: 2, codec, payload };
                    send(&mut ws, &mut ch, DataPacket::Audio(pkt));
                }
            }
        }
        while let Ok(Some(p)) = rt.block_on(async { tokio::time::timeout(Duration::from_millis(2), fs_out.recv()).await }) {
            send(&mut ws, &mut ch, p);
        }
        if seq > 200 {
            std::thread::sleep(Duration::from_millis(30));
        }
    }
}

/// Fondo azul (LZ4, BGRA) + un tablero JPEG de 64x64 que se mueve con `seq`.
/// Cuadro completamente negro (lo que manda un agente que no pudo capturar).
fn black_frame(seq: u64) -> VideoFrame {
    let data = lz4_flex::compress_prepend_size(&[0u8, 0, 0, 255].repeat(W as usize * H as usize));
    let mut payload = vec![0xA1, 0, 1, 0, 1];
    for v in [0, 0, W, H] {
        payload.extend_from_slice(&v.to_le_bytes());
    }
    payload.extend_from_slice(&(data.len() as u32).to_le_bytes());
    payload.extend_from_slice(&data);
    VideoFrame { seq, timestamp_ms: 0, width: W as u32, height: H as u32, encoding: FrameEncoding::HybridTiles, payload }
}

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

/// IMA-ADPCM estéreo como `agentdesk-capture` (cabecera de 8 bytes + un byte por muestra).
fn ima_adpcm(pcm: &[i16]) -> Vec<u8> {
    const IDX: [i8; 16] = [-1, -1, -1, -1, 2, 4, 6, 8, -1, -1, -1, -1, 2, 4, 6, 8];
    const STEP: [i32; 89] = [
        7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66, 73, 80, 88, 97, 107,
        118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449, 494, 544, 598, 658, 724, 796, 876, 963,
        1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272, 2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894,
        6484, 7132, 7845, 8630, 9493, 10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794,
        32767,
    ];
    let step = |i: usize| STEP[i];
    let enc = |s: i16, p: &mut i32, i: &mut usize| -> u8 {
        let st = step(*i);
        let mut diff = s as i32 - *p;
        let mut code = 0u8;
        if diff < 0 {
            code = 8;
            diff = -diff;
        }
        let mut delta = st >> 3;
        if diff >= st {
            code |= 4;
            diff -= st;
            delta += st;
        }
        if diff >= st >> 1 {
            code |= 2;
            diff -= st >> 1;
            delta += st >> 1;
        }
        if diff >= st >> 2 {
            code |= 1;
            delta += st >> 2;
        }
        *p = if code & 8 != 0 { *p - delta } else { *p + delta }.clamp(-32768, 32767);
        *i = (*i as i32 + IDX[code as usize] as i32).clamp(0, 88) as usize;
        code
    };
    let (mut pl, mut pr, mut il, mut ir) = (pcm[0] as i32, pcm[1] as i32, 0usize, 0usize);
    let mut out = Vec::with_capacity(8 + pcm.len() / 2);
    out.extend_from_slice(&(pl as i16).to_le_bytes());
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&(pr as i16).to_le_bytes());
    out.extend_from_slice(&[0, 0]);
    for p in pcm[2..].chunks_exact(2) {
        let a = enc(p[0], &mut pl, &mut il);
        let b = enc(p[1], &mut pr, &mut ir);
        out.push(a | (b << 4));
    }
    out
}

/// Corta un flujo Annex B en unidades de acceso (cada una empieza con un AUD, NAL 9).
fn split_aus(data: Vec<u8>) -> Vec<Vec<u8>> {
    let mut cuts = vec![];
    for i in 0..data.len().saturating_sub(4) {
        if data[i..i + 4] == [0, 0, 0, 1] && data[i + 4] & 0x1f == 9 {
            cuts.push(i);
        }
    }
    cuts.push(data.len());
    cuts.windows(2).map(|w| data[w[0]..w[1]].to_vec()).collect()
}
