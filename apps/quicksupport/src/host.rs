use agentdesk_capture::win::{
    clipboard_sequence_number, current_process_private_mb, enumerate_monitors, inject_special_combo,
    try_read_clipboard_paths, read_clipboard_text, write_clipboard_files, write_clipboard_text, WallpaperBlackoutGuard,
    WindowsCapturer,
};
use agentdesk_capture::{
    encode_frame, enumerate_printers, print_file_to_printer, spawn_capture_worker,
    AbrController, ScreenCapturer, WhiteboardOverlay,
};
use agentdesk_capture::{is_voice_packet, AudioPlayer};
use crate::session_panel::PanelCommand;
use agentdesk_identity::DeviceIdentity;
use agentdesk_protocol::{
    AgentToServerMessage, ControlMessage, DataPacket, FileDropTarget, FrameEncoding, QuickRegisterRequest,
    QuickRegisterResponse, RotatePasswordRequest, ServerToAgentMessage,
};
use agentdesk_transport::{
    connect_ws, enumerate_local_mac_and_ips, send_adaptive_packet, send_wol_magic_packets, start_host_p2p_handshake,
    store_received_file_for_target, verify_sha256_hex, P2pUdpChannel, RelayTunnel,
};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use rand::Rng;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{mpsc::Sender, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

pub fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| tokio::runtime::Runtime::new().expect("tokio runtime"))
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub fn desktop_identity_path() -> PathBuf {
    #[cfg(windows)]
    let filename = "quicksupport_identity.dpapi";
    #[cfg(not(windows))]
    let filename = "quicksupport_identity.key";
    crate::app_data_dir().join(filename)
}

fn default_host_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "macOS-QuickSupport"
    } else if cfg!(target_os = "linux") {
        "Linux-QuickSupport"
    } else {
        "Windows-Desktop"
    }
}

fn detect_os_name() -> String {
    #[cfg(target_os = "macos")]
    {
        if let Ok(out) = std::process::Command::new("sw_vers")
            .arg("-productVersion")
            .output()
        {
            if out.status.success() {
                let ver = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !ver.is_empty() {
                    return format!("macOS {ver}");
                }
            }
        }
        return "macOS".into();
    }
    #[cfg(target_os = "linux")]
    {
        if let Ok(raw) = std::fs::read_to_string("/etc/os-release") {
            for line in raw.lines() {
                if let Some(val) = line.strip_prefix("PRETTY_NAME=") {
                    let clean = val.trim().trim_matches('"').trim();
                    if !clean.is_empty() {
                        // Distros como Pop!_OS o Zorin no dicen «Linux»: se agrega.
                        return if clean.to_ascii_lowercase().contains("linux") {
                            clean.to_string()
                        } else {
                            format!("{clean} (Linux)")
                        };
                    }
                }
            }
        }
        return "Linux".into();
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        std::env::consts::OS.to_string()
    }
}

/// The access password the server currently has for this host. Every (re)registration sends
/// it, so it must follow each rotation: it used to stay the startup password forever, and any
/// reconnect to the server quietly brought an old password back.
static CURRENT_ACCESS_PW: Mutex<String> = Mutex::new(String::new());

fn current_access_pw() -> String {
    CURRENT_ACCESS_PW.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn set_current_access_pw(pw: &str) {
    *CURRENT_ACCESS_PW.lock().unwrap_or_else(|e| e.into_inner()) = pw.to_string();
}

/// Random single-use access password (8 chars, no look-alike characters).
pub fn generate_access_password() -> String {
    const CHARSET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut rng = rand::thread_rng();
    (0..8)
        .map(|_| CHARSET[rng.gen_range(0..CHARSET.len())] as char)
        .collect()
}

pub enum HostEvent {
    Status(String),
    Registered {
        device_id: Uuid,
        connection_id: String,
        device_token: String,
        password: String,
    },
    PasswordRotated(String),
    /// Someone wants to connect: the local user must accept (true) or reject (false).
    IncomingRequest {
        caller_name: String,
        allow_control: bool,
        allow_clipboard: bool,
        /// Pedido de grabar la sesión en curso (no de entrar).
        recording: bool,
        reply: tokio::sync::oneshot::Sender<bool>,
    },
    IncomingStarted {
        caller_name: String,
        allow_control: bool,
        stop_tx: watch::Sender<bool>,
        chat_tx: mpsc::UnboundedSender<PanelCommand>,
    },
    IncomingChat {
        sender: String,
        text: String,
    },
    IncomingToast(String),
    /// El técnico abrió (true) o cerró su micrófono.
    RemoteVoice(bool),
    /// El técnico graba la sesión (true) o dejó de grabar: el panel lo muestra.
    Recording(bool),
    IncomingEnded,
}

pub fn start_embedded_host(
    server_url: String,
    initial_pw: String,
    owner_email: Option<String>,
    tx: Sender<HostEvent>,
) -> watch::Sender<bool> {
    let (stop_tx, mut stop_rx) = watch::channel(false);
    let server = server_url.trim_end_matches('/').to_string();
    let _ = tx.send(HostEvent::Status(format!("Conectando a {server}…")));

    // Put back a wallpaper left black by a host session that crashed.
    std::thread::spawn(WallpaperBlackoutGuard::restore_leftover);
    runtime().spawn(async move {
        let identity = match DeviceIdentity::load_or_create(&desktop_identity_path()) {
            Ok(id) => id,
            Err(e) => {
                let _ = tx.send(HostEvent::Status(format!("Error identidad DPAPI: {e}")));
                return;
            }
        };
        // SEC-01: cada túnel E2EE firma su clave Noise con esta identidad.
        agentdesk_transport::set_local_identity(identity.clone());

        let host_name = hostname::get()
            .ok()
            .and_then(|s| s.into_string().ok())
            .unwrap_or_else(|| default_host_label().into());
        let os_name = detect_os_name();

        let (screen_w, screen_h) = {
            let cap = WindowsCapturer::new();
            cap.dimensions()
        };

        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(8))
            .build()
            .unwrap_or_default();

        set_current_access_pw(&initial_pw);

        loop {
            if *stop_rx.borrow() {
                break;
            }
            let (mac_addresses, lan_ips) = enumerate_local_mac_and_ips();
            let access_pw = current_access_pw();
            let signed_at_ms = chrono_now_ms();
            let signature =
                hex::encode(identity.sign(
                    agentdesk_protocol::register_proof_message(&identity.public_key_hex(), signed_at_ms).as_bytes(),
                ));

            let reg_res = http
                .post(format!("{server}/api/v1/clients/register"))
                .json(&QuickRegisterRequest {
                    ed25519_pubkey: identity.public_key_hex(),
                    hostname: host_name.clone(),
                    os_name: os_name.clone(),
                    os_arch: std::env::consts::ARCH.to_string(),
                    agent_version: env!("CARGO_PKG_VERSION").to_string(),
                    screen_width: screen_w as i32,
                    screen_height: screen_h as i32,
                    private_mem_mb: current_process_private_mb(),
                    access_password: access_pw.clone(),
                    owner_email: owner_email.clone(),
                    personal_password: None,
                    mac_addresses,
                    lan_ips,
                    signed_at_ms,
                    client_kind: Some("quicksupport".into()),
                    signature,
                })
                .send()
                .await;

            let reg: QuickRegisterResponse = match reg_res {
                Ok(r) if r.status().is_success() => match r.json().await {
                    Ok(parsed) => parsed,
                    Err(e) => {
                        let _ = tx.send(HostEvent::Status(format!("Error registro: {e}")));
                        tokio::select! {
                            _ = tokio::time::sleep(Duration::from_secs(5)) => continue,
                            _ = stop_rx.changed() => break,
                        }
                    }
                },
                Ok(r) => {
                    let _ = tx.send(HostEvent::Status(format!("Registro HTTP {}", r.status())));
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(5)) => continue,
                        _ = stop_rx.changed() => break,
                    }
                }
                Err(_) => {
                    let _ = tx.send(HostEvent::Status(format!("Sin conexión con {server} (reintentando…)")));
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(5)) => continue,
                        _ = stop_rx.changed() => break,
                    }
                }
            };

            let _ = tx.send(HostEvent::Registered {
                device_id: reg.device_id,
                connection_id: reg.connection_id.clone(),
                device_token: reg.device_token.clone(),
                password: access_pw,
            });

            let ws_base = if let Some(rest) = server.strip_prefix("https://") {
                format!("wss://{rest}")
            } else if let Some(rest) = server.strip_prefix("http://") {
                format!("ws://{rest}")
            } else {
                server.clone()
            };
            let ws_url = format!(
                "{ws_base}/ws/agent?device_id={}&token={}&v={}",
                reg.device_id, reg.device_token, env!("CARGO_PKG_VERSION")
            );

            let ws_stream = match connect_ws(&ws_url).await {
                Ok((ws, _)) => ws,
                Err(e) => {
                    let _ = tx.send(HostEvent::Status(format!("Reconectando canal de control ({e})…")));
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(4)) => continue,
                        _ = stop_rx.changed() => break,
                    }
                }
            };

            let (mut ws_tx, mut ws_rx) = ws_stream.split();
            let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel::<AgentToServerMessage>();
            // Política de tareas automáticas (0.2.0+).
            let task_dir: Option<std::path::PathBuf> = None::<std::path::PathBuf>;
            let _ = ctrl_tx.send(agentdesk_rmm::tasks::policy_report(task_dir.as_deref()));
            // QuickSupport siempre le pregunta al usuario local antes de dejar entrar a nadie.
            let _ = ctrl_tx.send(AgentToServerMessage::Capabilities {
                features: vec![agentdesk_protocol::CAP_CONSENT.to_string()],
            });

            let writer = tokio::spawn(async move {
                while let Some(msg) = ctrl_rx.recv().await {
                    if let Ok(txt) = serde_json::to_string(&msg) {
                        if ws_tx.send(Message::Text(txt.into())).await.is_err() {
                            break;
                        }
                    }
                }
            });

            let hb_tx = ctrl_tx.clone();
            let hb_stop = stop_rx.clone();
            agentdesk_protocol::telemetry::enable_forwarding();
            let hb_task = tokio::spawn(async move {
                let mut interval = tokio::time::interval(Duration::from_secs(15));
                loop {
                    if *hb_stop.borrow() {
                        break;
                    }
                    interval.tick().await;
                    let (mac_addresses, lan_ips) = enumerate_local_mac_and_ips();
                    let _ = hb_tx.send(AgentToServerMessage::Heartbeat {
                        screen_width: screen_w as i32,
                        screen_height: screen_h as i32,
                        private_mem_mb: current_process_private_mb(),
                        mac_addresses,
                        lan_ips,
                        idle_secs: agentdesk_capture::hostdiag::user_idle_secs(),
                    });
                    for (role, lines) in agentdesk_protocol::telemetry::drain_for_server() {
                        let _ = hb_tx.send(AgentToServerMessage::Telemetry { role, lines });
                    }
                }
            });

            let mut active_incoming: Option<(Uuid, watch::Sender<bool>)> = None;

            loop {
                tokio::select! {
                    _ = stop_rx.changed() => {
                        if *stop_rx.borrow() {
                            break;
                        }
                    }
                    incoming = ws_rx.next() => {
                        let Some(Ok(msg)) = incoming else { break; };
                        let Message::Text(txt) = msg else { continue; };
                        let Ok(srv_msg) = serde_json::from_str::<ServerToAgentMessage>(&txt) else { continue; };
                        match srv_msg {
                            ServerToAgentMessage::Welcome { public_code, .. } => {
                                let _ = tx.send(HostEvent::Status(format!(
                                    "En línea · Listo para recibir (ID: {public_code})"
                                )));
                            }
                            ServerToAgentMessage::IncomingSession {
                                session_id,
                                technician_name,
                                allow_control,
                                allow_clipboard,
                                relay_path,
                                host_relay_token,
                                ..
                            } => {
                                // QuickSupport never lets anyone in without the local user's OK.
                                let (reply_tx, reply_rx) = tokio::sync::oneshot::channel::<bool>();
                                let _ = tx.send(HostEvent::IncomingRequest {
                                    caller_name: technician_name.clone(),
                                    allow_control,
                                    allow_clipboard,
                                    recording: false,
                                    reply: reply_tx,
                                });
                                let accepted = tokio::select! {
                                    r = tokio::time::timeout(Duration::from_secs(60), reply_rx) => {
                                        matches!(r, Ok(Ok(true)))
                                    }
                                    _ = stop_rx.changed() => false,
                                };
                                let _ = ctrl_tx.send(AgentToServerMessage::SessionConsentResult {
                                    session_id,
                                    accepted,
                                    reason: if accepted { None } else { Some("rejected by local user".into()) },
                                });
                                if !accepted {
                                    let _ = tx.send(HostEvent::Status("Conexión rechazada".into()));
                                    // The single-use password was spent on this attempt.
                                    rotate_access_password(&http, &server, reg.device_id, &reg.device_token, &tx).await;
                                    continue;
                                }
                                if let Some((_, prev_stop)) = active_incoming.take() {
                                    let _ = prev_stop.send(true);
                                }
                                let (sess_stop_tx, sess_stop_rx) = watch::channel(false);
                                let (chat_tx, chat_rx) = mpsc::unbounded_channel::<PanelCommand>();
                                active_incoming = Some((session_id, sess_stop_tx.clone()));
                                let _ = tx.send(HostEvent::IncomingStarted {
                                    caller_name: technician_name.clone(),
                                    allow_control,
                                    stop_tx: sess_stop_tx,
                                    chat_tx,
                                });
                                let relay_url = format!(
                                    "{ws_base}{relay_path}?role=host&token={host_relay_token}"
                                );
                                let tx_sess = tx.clone();
                                let local_label = host_name.clone();
                                let (rot_http, rot_server, rot_id, rot_tok) =
                                    (http.clone(), server.clone(), reg.device_id, reg.device_token.clone());
                                tokio::spawn(async move {
                                    let _ = run_incoming_host_session(
                                        relay_url,
                                        allow_control,
                                        local_label,
                                        tx_sess.clone(),
                                        sess_stop_rx,
                                        chat_rx,
                                    )
                                    .await;
                                    let _ = tx_sess.send(HostEvent::IncomingEnded);
                                    // Rotate by default after every session: the password the
                                    // technician used (and saw) is dead from here on.
                                    rotate_access_password(&rot_http, &rot_server, rot_id, &rot_tok, &tx_sess).await;
                                });
                            }
                            ServerToAgentMessage::TerminateSession { session_id, .. } => {
                                if let Some((cur, stop)) = active_incoming.take() {
                                    if cur == session_id {
                                        let _ = stop.send(true);
                                    }
                                }
                                let _ = tx.send(HostEvent::IncomingEnded);
                            }
                            ServerToAgentMessage::RunDiagnostic { request_id, kind } => {
                                // 0.3.3: la captura de pantalla solo sale durante una sesión aceptada.
                                if kind == "screenshot" && active_incoming.is_none() {
                                    let _ = ctrl_tx.send(AgentToServerMessage::DiagnosticResult {
                                        request_id,
                                        ok: false,
                                        data: serde_json::Value::Null,
                                        screenshot_jpeg_b64: None,
                                        error: Some("la captura de pantalla solo se permite durante una sesión aceptada".into()),
                                    });
                                    continue;
                                }
                                let tx_rep = ctrl_tx.clone();
                                tokio::task::spawn_blocking(move || {
                                    let (ok, data, shot, err) = run_local_diagnostic(&kind);
                                    let _ = tx_rep.send(AgentToServerMessage::DiagnosticResult {
                                        request_id,
                                        ok,
                                        data,
                                        screenshot_jpeg_b64: shot,
                                        error: err,
                                    });
                                });
                            }
                            ServerToAgentMessage::RunCommand { request_id, shell, command, timeout_secs } => {
                                // 0.3.3: QuickSupport es soporte puntual: comandos solo con una sesión aceptada abierta.
                                if active_incoming.is_none() {
                                    let _ = ctrl_tx.send(AgentToServerMessage::CommandResult {
                                        request_id,
                                        ok: false,
                                        exit_code: -1,
                                        stdout: String::new(),
                                        stderr: "QuickSupport solo ejecuta comandos durante una sesión aceptada".into(),
                                        duration_ms: 0,
                                    });
                                    continue;
                                }
                                let tx_rep = ctrl_tx.clone();
                                tokio::task::spawn_blocking(move || {
                                    let res = agentdesk_rmm::execute_shell_command(&shell, &command, timeout_secs);
                                    let _ = tx_rep.send(AgentToServerMessage::CommandResult {
                                        request_id,
                                        ok: res.ok,
                                        exit_code: res.exit_code,
                                        stdout: res.stdout,
                                        stderr: res.stderr,
                                        duration_ms: res.duration_ms,
                                    });
                                });
                            }
                            ServerToAgentMessage::RunTask { request_id, payload, signature, chain, params, timeout_secs } => {
                                let tx_rep = ctrl_tx.clone();
                                let dir = task_dir.clone();
                                tokio::task::spawn_blocking(move || {
                                    let _ = tx_rep.send(agentdesk_rmm::tasks::handle_run_task(
                                        dir.as_deref(),
                                        request_id,
                                        &payload,
                                        signature.as_ref(),
                                        &chain,
                                        &params,
                                        timeout_secs,
                                    ));
                                });
                            }
                            // Túneles SSH y proxy de servicios: deshabilitados en QuickSupport.
                            ServerToAgentMessage::OpenTunnel { .. }
                            | ServerToAgentMessage::OpenProxyTunnel { .. } => {}
                            ServerToAgentMessage::SendWakeOnLan { request_id, mac_addresses, broadcast_ips } => {
                                let tx_rep = ctrl_tx.clone();
                                tokio::task::spawn_blocking(move || {
                                    let sent_count = send_wol_magic_packets(&mac_addresses, &broadcast_ips);
                                    let _ = tx_rep.send(AgentToServerMessage::WolResult {
                                        request_id,
                                        ok: sent_count > 0,
                                        sent_count,
                                        detail: format!("Paquetes UDP enviados en LAN: {sent_count}"),
                                    });
                                });
                            }
                        }
                    }
                }
            }

            if let Some((_, stop)) = active_incoming.take() {
                let _ = stop.send(true);
            }
            hb_task.abort();
            writer.abort();
            if *stop_rx.borrow() {
                break;
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(3)) => {}
                _ = stop_rx.changed() => break,
            }
        }
    });

    stop_tx
}

fn chrono_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

/// Pushes a fresh random password to the server (a few retries) and shows it locally.
async fn rotate_access_password(
    http: &reqwest::Client,
    server: &str,
    device_id: Uuid,
    device_token: &str,
    tx: &Sender<HostEvent>,
) {
    let new_pw = generate_access_password();
    // Remember it first: if the HTTP call fails and we re-register later, the server gets this
    // fresh password, never the one that was just used.
    set_current_access_pw(&new_pw);
    for attempt in 0..4u64 {
        let res = http
            .post(format!("{server}/api/v1/clients/password"))
            .header("x-device-token", device_token)
            .json(&RotatePasswordRequest {
                device_id,
                new_password: new_pw.clone(),
            })
            .send()
            .await;
        if matches!(&res, Ok(r) if r.status().is_success()) {
            let _ = tx.send(HostEvent::PasswordRotated(new_pw));
            return;
        }
        tokio::time::sleep(Duration::from_secs(2 + attempt * 3)).await;
    }
    let _ = tx.send(HostEvent::Status(
        "No se pudo renovar la contraseña; se enviará al reconectar".into(),
    ));
}

pub fn rotate_password_async(
    server_url: String,
    device_id: Uuid,
    device_token: String,
    new_password: String,
    tx: Sender<HostEvent>,
) {
    let base = server_url.trim_end_matches('/').to_string();
    runtime().spawn(async move {
        let http = reqwest::Client::new();
        let res = http
            .post(format!("{base}/api/v1/clients/password"))
            .header("x-device-token", device_token)
            .json(&RotatePasswordRequest {
                device_id,
                new_password: new_password.clone(),
            })
            .send()
            .await;
        match res {
            Ok(r) if r.status().is_success() => {
                set_current_access_pw(&new_password);
                let _ = tx.send(HostEvent::PasswordRotated(new_password));
            }
            Ok(r) => {
                let _ = tx.send(HostEvent::Status(format!(
                    "No se pudo rotar la contraseña (HTTP {})",
                    r.status()
                )));
            }
            Err(e) => {
                let _ = tx.send(HostEvent::Status(format!("Error rotando contraseña: {e}")));
            }
        }
    });
}

fn run_local_diagnostic(kind: &str) -> (bool, serde_json::Value, Option<String>, Option<String>) {
    match kind {
        "inventory" => (true, agentdesk_rmm::collect_inventory(), None, None),
        "metrics" => (true, agentdesk_rmm::collect_metrics(), None, None),
        "resources" => (true, agentdesk_rmm::collect_hardware_resources(), None, None),
        "services" => (true, agentdesk_rmm::collect_services(), None, None),
        "services_full" => (true, agentdesk_rmm::collect_services_full(), None, None),
        "software" => (true, agentdesk_rmm::collect_software(), None, None),
        "events" => (true, agentdesk_rmm::collect_recent_events(), None, None),
        "logs" => (true, agentdesk_rmm::collect_logs(), None, None),
        "health" => (true, agentdesk_rmm::collect_health(), None, None),
        "live" => (true, agentdesk_rmm::collect_live(), None, None),
        "preventive" => (true, agentdesk_rmm::collect_preventive(), None, None),
        "screenshot" => {
            let mut cap = WindowsCapturer::new();
            match cap
                .capture_rgba()
                .and_then(|raw| encode_frame(&raw, FrameEncoding::Jpeg, 65))
            {
                Ok(jpg) => (
                    true,
                    serde_json::json!({ "captured": true }),
                    Some(B64.encode(jpg)),
                    None,
                ),
                Err(e) => (false, serde_json::json!({}), None, Some(e.to_string())),
            }
        }
        _ => (
            true,
            serde_json::json!({
                "inventory": agentdesk_rmm::collect_inventory(),
                "metrics": agentdesk_rmm::collect_metrics(),
                "resources": agentdesk_rmm::collect_hardware_resources(),
                "services": agentdesk_rmm::collect_services(),
                "events": agentdesk_rmm::collect_recent_events(),
            }),
            None,
            None,
        ),
    }
}

fn session_action(action: &str) -> DataPacket {
    DataPacket::Control(ControlMessage::SessionAction { action: action.into(), target_user: None, delay_secs: None })
}

struct PendingHostUpload {
    filename: String,
    expected_sha256: String,
    target: FileDropTarget,
    data: Vec<u8>,
}

async fn run_incoming_host_session(
    relay_url: String,
    allow_control: bool,
    local_label: String,
    host_ev_tx: Sender<HostEvent>,
    mut stop_rx: watch::Receiver<bool>,
    mut chat_rx: mpsc::UnboundedReceiver<PanelCommand>,
) -> anyhow::Result<()> {
    let t_sess = std::time::Instant::now();
    agentdesk_protocol::telemetry::tlog("host", "incoming session: connecting to relay");
    // La distribución de teclado del técnico ("Layout:…") vuelve a la del usuario al terminar.
    let _layout_guard = agentdesk_capture::KeyboardLayoutGuard;
    let mut tunnel = match RelayTunnel::connect(&relay_url, false).await {
        Ok(t) => t,
        Err(e) => {
            agentdesk_protocol::telemetry::tlog(
                "host",
                format!(
                    "relay/E2EE connect FAILED after {} ms: {e}",
                    t_sess.elapsed().as_millis()
                ),
            );
            return Err(e.into());
        }
    };
    agentdesk_protocol::telemetry::tlog(
        "host",
        format!("relay + Noise E2EE ready in {} ms", t_sess.elapsed().as_millis()),
    );
    let mut net_send = agentdesk_protocol::telemetry::Stat::default();
    let mut net_report = std::time::Instant::now();
    let mut net_udp_frames = 0u32;
    let mut perf = agentdesk_protocol::perf::HostPerf::new(&relay_url);
    let _wallpaper_guard = WallpaperBlackoutGuard::activate_in_background();

    let monitors = enumerate_monitors();
    let _ = tunnel
        .send_packet(&DataPacket::Control(ControlMessage::MonitorList {
            monitors,
            active_index: 0,
        }))
        .await;

    let (pkt_tx, mut pkt_rx) = mpsc::channel::<DataPacket>(2);
    let (cursor_tx, mut cursor_rx) = mpsc::channel::<DataPacket>(4);
    let (audio_tx, mut audio_rx) = mpsc::channel::<DataPacket>(12);
    let abr = std::sync::Arc::new(std::sync::Mutex::new(AbrController::new()));
    let monitor_idx = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let keyframe_req = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let codec_pref = std::sync::Arc::new(std::sync::atomic::AtomicU8::new(0));
    let audio_enabled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));

    spawn_capture_worker(
        stop_rx.clone(),
        abr.clone(),
        monitor_idx.clone(),
        keyframe_req.clone(),
        codec_pref.clone(),
        pkt_tx,
        cursor_tx,
    );
    // Voz: el micrófono local lo abre el panel; la voz del técnico va a su propio reproductor.
    let mic_enabled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    // Opus cuando el visor lo anuncia ("audio-opus"); hasta entonces IMA-ADPCM.
    let audio_codec = agentdesk_capture::AudioCodecSel::new();
    agentdesk_capture::spawn_voice_capture_worker_with(stop_rx.clone(), mic_enabled.clone(), audio_codec.clone(), audio_tx.clone());
    agentdesk_capture::spawn_audio_capture_worker_with(stop_rx.clone(), audio_enabled.clone(), audio_codec.clone(), audio_tx);
    let mut voice_player: Option<AudioPlayer> = None;
    let mut last_voice_rx: Option<std::time::Instant> = None;
    // Audio del equipo pedido por el visor; se silencia mientras hay voz para no hacer eco.
    let mut audio_wanted = true;
    // "Pausar control" del panel: el técnico sigue viendo pero no mueve mouse ni teclado.
    let mut control_paused = false;

    let whiteboard = WhiteboardOverlay::new();
    // Flecha del técnico sobre la pantalla (opción del panel).
    let remote_pointer = agentdesk_capture::RemotePointer::new();
    let mut show_pointer = false;
    let mut injector = agentdesk_capture::RemoteInputInjector::new();
    if let Some(text) = injector.startup_notice() {
        let _ = tunnel
            .send_packet(&DataPacket::Control(ControlMessage::Chat {
                sender: "AgentDesk".into(),
                text,
            }))
            .await;
    }
    // The hardware snapshot shells out to PowerShell/WMI (seconds, far longer on domain-joined
    // servers). It must never run inside the session loop: while it ran, video, input and the
    // whiteboard all stopped, and the viewer polls it every 10 s.
    let (hw_tx, mut hw_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    // Pantalla de bloqueo o de inicio de sesión de Windows, para el visor que preguntó.
    let mut winlogon = agentdesk_capture::winlogon::LogonHost::new(|| Err("QuickSupport no corre como servicio".into()));
    let hw_busy = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    // Arrastrar del remoto al local: la consulta al Explorador corre aparte.
    let (drag_tx, mut drag_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<String>>();
    let mut pending_print_jobs: std::collections::VecDeque<(Uuid, Option<String>)> = std::collections::VecDeque::new();
    let mut uploads: HashMap<Uuid, PendingHostUpload> = HashMap::new();
    let mut udp_ch: Option<P2pUdpChannel> = None;
    let mut p2p_ep_rx: Option<tokio::sync::oneshot::Receiver<Vec<String>>> = None;
    let mut p2p_ch_rx: Option<tokio::sync::oneshot::Receiver<P2pUdpChannel>> = None;
    let mut p2p_meta: Option<([u8; 16], [u8; 32])> = None;
    let mut udp_buf = vec![0u8; 2048];
    let mut ka_tick = tokio::time::interval(Duration::from_secs(1));
    // The viewer pings every 2 s. If nothing arrives for 30 s it is gone (window killed,
    // network dropped) and the relay keeps our socket open, so end the session here instead of
    // showing "sesión activa" forever.
    let mut last_peer_rx = std::time::Instant::now();
    let mut clip_tick = tokio::time::interval(Duration::from_millis(250));
    let mut last_clip_seq = clipboard_sequence_number();
    let mut last_clip_text = read_clipboard_text().unwrap_or_default();
    // Explorador de archivos v2: solo se activa si el visor saluda con "fs2".
    // Grabación: solo con el sí de la persona frente al equipo, que puede retirarlo.
    let mut recording = false;
    let mut rec_consent: Option<tokio::sync::oneshot::Receiver<bool>> = None;
    let (mut fs, mut fs_out, mut fs_ev) =
        agentdesk_transport::fs::FsEngine::new(agentdesk_transport::fs::FsRole::Host { allow: allow_control });

    // Mientras un cuadro grande se escribe en una conexión lenta, el mouse y el teclado del
    // técnico se aplican apenas llegan; el resto de lo que llega espera en `early_rx` y se
    // procesa en el orden de siempre. Antes no se leía nada hasta terminar el cuadro.
    let mut early_rx: std::collections::VecDeque<DataPacket> = std::collections::VecDeque::new();
    macro_rules! send_reading {
        ($pkt:expr) => {{
            let mut chat_out: Vec<String> = Vec::new();
            let sent = tokio::time::timeout(
                Duration::from_secs(15),
                agentdesk_transport::send_adaptive_packet_reading(&mut tunnel, &mut udp_ch, $pkt, |p| {
                    last_peer_rx = std::time::Instant::now();
                    match p {
                        DataPacket::Input(ev) => {
                            if show_pointer { if let agentdesk_protocol::InputEvent::MouseMoveNorm { x, y } = &ev { remote_pointer.move_to(*x, *y); } }
                            if allow_control && !control_paused {
                                if let Some(text) = injector.inject(&ev) {
                                    chat_out.push(text);
                                }
                            }
                        }
                        DataPacket::Control(ControlMessage::FrameAck { seq, decode_ms }) => {
                            abr.lock().unwrap().on_ack_measured(seq, decode_ms);
                        }
                        other => early_rx.push_back(other),
                    }
                }),
            )
            .await;
            for text in chat_out {
                let _ = tunnel.send_packet(&DataPacket::Control(ControlMessage::Chat { sender: "AgentDesk".into(), text })).await;
            }
            matches!(sent, Ok(Ok(())))
        }};
    }
    loop {
        tokio::select! {
            biased;
            _ = stop_rx.changed() => {
                if *stop_rx.borrow() {
                    let _ = tunnel.send_packet(&DataPacket::Control(ControlMessage::Terminate {
                        reason: "closed locally".into(),
                    })).await;
                    break;
                }
            }
            Some(cmd) = chat_rx.recv() => {
                let notice = |text: &str| DataPacket::Control(ControlMessage::Chat { sender: "AgentDesk".into(), text: text.into() });
                match cmd {
                    PanelCommand::Chat(chat_msg) => {
                        let _ = tunnel.send_packet(&DataPacket::Control(ControlMessage::Chat {
                            sender: local_label.clone(),
                            text: chat_msg,
                        })).await;
                    }
                    PanelCommand::Mic(on) => {
                        mic_enabled.store(on, std::sync::atomic::Ordering::Relaxed);
                        let _ = tunnel.send_packet(&notice(if on {
                            "El usuario abrió su micrófono: ya te puede hablar."
                        } else {
                            "El usuario cerró su micrófono."
                        })).await;
                    }
                    PanelCommand::Draw(on) => {
                        whiteboard.set_local_draw(on);
                        if on {
                            let _ = tunnel.send_packet(&notice("El usuario está dibujando en su pantalla (trazos naranjas).")).await;
                        }
                    }
                    PanelCommand::ClearBoard => {
                        whiteboard.clear();
                        let _ = tunnel.send_packet(&DataPacket::Control(ControlMessage::WhiteboardClear)).await;
                    }
                    PanelCommand::ShowPointer(on) => {
                        show_pointer = on;
                        if !on {
                            remote_pointer.hide();
                        }
                    }
                    PanelCommand::StopRecording => {
                        if recording {
                            recording = false;
                            let _ = tunnel.send_packet(&session_action(agentdesk_protocol::RECORD_REVOKE_ACTION)).await;
                            let _ = host_ev_tx.send(HostEvent::Recording(false));
                        }
                    }
                    PanelCommand::PauseControl(paused) => {
                        control_paused = paused;
                        let _ = tunnel.send_packet(&notice(if paused {
                            "El usuario pausó tu control: seguís viendo la pantalla."
                        } else {
                            "El usuario te devolvió el control."
                        })).await;
                    }
                }
            }
            _ = clip_tick.tick() => {
                let seq = clipboard_sequence_number();
                // `None` = otro proceso tiene el portapapeles abierto (Explorer recién copiando,
                // historial de Windows, rdpclip): no se marca como visto y se reintenta en el próximo tick.
                let paths = if seq != last_clip_seq { try_read_clipboard_paths() } else { None };
                if let Some(paths) = paths {
                    last_clip_seq = seq;
                    if !paths.is_empty() && fs.peer_ready && allow_control {
                        // Archivos y carpetas, en streaming con progreso y sin tope de tamaño.
                        fs.push(Uuid::new_v4(), paths, agentdesk_protocol::FsDest::Clipboard, agentdesk_protocol::FsConflict::Overwrite);
                    } else if !paths.is_empty() {
                        // Par viejo sin explorador v2: solo archivos sueltos hasta 64 MB.
                        let files = agentdesk_capture::legacy_clipboard_files(&paths);
                        if let Ok(n) = tunnel.send_files_to_target(&files, FileDropTarget::Clipboard).await {
                            if n > 0 {
                                let _ = host_ev_tx.send(HostEvent::IncomingToast(format!("Archivo(s) copiados al portapapeles remoto ({n})")));
                            }
                        }
                    } else if let Some(txt) = read_clipboard_text() {
                        if !txt.is_empty() && txt != last_clip_text {
                            last_clip_text = txt.clone();
                            let _ = tunnel.send_packet(&DataPacket::Control(ControlMessage::ClipboardText { text: txt })).await;
                        }
                    }
                }
            }
            rec_res = async {
                match rec_consent.as_mut() {
                    Some(rx) => rx.await,
                    None => std::future::pending().await,
                }
            } => {
                rec_consent = None;
                recording = matches!(rec_res, Ok(true));
                let action = if recording { agentdesk_protocol::RECORD_ALLOW_ACTION } else { agentdesk_protocol::RECORD_DENY_ACTION };
                let _ = tunnel.send_packet(&session_action(action)).await;
                if recording {
                    let _ = host_ev_tx.send(HostEvent::Recording(true));
                }
            }
            p2p_res = async {
                match p2p_ep_rx.as_mut() {
                    Some(rx) => rx.await,
                    None => std::future::pending().await,
                }
            } => {
                p2p_ep_rx = None;
                // A failed P2P attempt drops the sender. Matching `Some(..)` used to leave the
                // receiver in place, the next loop polled it again and tokio panicked ("called
                // after complete"), killing the whole session task: frozen image, no input.
                let Ok(my_eps) = p2p_res else { continue };
                if let Some((session_nonce, p2p_key)) = p2p_meta {
                    let _ = tunnel.send_packet(&DataPacket::Control(ControlMessage::P2pOffer {
                        session_nonce,
                        p2p_key,
                        endpoints: my_eps,
                    })).await;
                }
            }
            p2p_res = async {
                match p2p_ch_rx.as_mut() {
                    Some(rx) => rx.await,
                    None => std::future::pending().await,
                }
            } => {
                p2p_ch_rx = None;
                // A failed P2P attempt drops the sender. Matching `Some(..)` used to leave the
                // receiver in place, the next loop polled it again and tokio panicked ("called
                // after complete"), killing the whole session task: frozen image, no input.
                let Ok(ch) = p2p_res else { continue };
                let addr_str = ch.peer_addr().to_string();
                agentdesk_protocol::telemetry::tlog("host", format!("P2P UDP ready with {addr_str} after {} ms", t_sess.elapsed().as_millis()));
                udp_ch = Some(ch);
                keyframe_req.store(true, std::sync::atomic::Ordering::Relaxed);
                let _ = tunnel.send_packet(&DataPacket::Control(ControlMessage::P2pReady {
                    remote_addr: addr_str,
                })).await;
            }
            udp_recv = async {
                match udp_ch.as_ref() {
                    Some(ch) => ch.socket().recv_from(&mut udp_buf).await.ok(),
                    None => std::future::pending().await,
                }
            } => {
                if let Some((n, _)) = udp_recv {
                    last_peer_rx = std::time::Instant::now();
                    if let Some(pkt) = udp_ch.as_mut().and_then(|c| c.try_feed_datagram(&udp_buf[..n])) {
                        match pkt {
                            DataPacket::Audio(ap) if is_voice_packet(&ap) => {
                                last_voice_rx = Some(std::time::Instant::now());
                                voice_player.get_or_insert_with(AudioPlayer::new).push(ap);
                            }
                            DataPacket::Input(ev) => {
                                if show_pointer { if let agentdesk_protocol::InputEvent::MouseMoveNorm { x, y } = &ev { remote_pointer.move_to(*x, *y); } }
                                if allow_control && !control_paused {
                                    if let Some(text) = injector.inject(&ev) {
                                        let _ = tunnel.send_packet(&DataPacket::Control(ControlMessage::Chat { sender: "AgentDesk".into(), text })).await;
                                    }
                                }
                            }
                            DataPacket::Control(ControlMessage::Ping { ts_ms }) => {
                                let _ = send_adaptive_packet(&mut tunnel, &mut udp_ch, &DataPacket::Control(ControlMessage::Pong { ts_ms })).await;
                            }
                            DataPacket::Control(ControlMessage::FrameAck { seq, decode_ms }) => {
                                abr.lock().unwrap().on_ack_measured(seq, decode_ms);
                            }
                            _ => {}
                        }
                    }
                }
            }
            _ = ka_tick.tick() => {
                // Con voz activa no se manda el audio del equipo: llevaría la voz del técnico de vuelta (eco).
                let voice_active = mic_enabled.load(std::sync::atomic::Ordering::Relaxed)
                    || last_voice_rx.is_some_and(|t| t.elapsed() < Duration::from_secs(3));
                audio_enabled.store(audio_wanted && !voice_active, std::sync::atomic::Ordering::Relaxed);
                if last_peer_rx.elapsed() > std::time::Duration::from_secs(30) {
                    agentdesk_capture::hostdiag::log("session ended: no packets from the viewer for 30 s");
                    break;
                }
                if let Some(ch) = udp_ch.as_mut() {
                    ch.maybe_send_keepalive().await;
                    if !ch.is_alive() {
                        agentdesk_protocol::telemetry::tlog("host", "P2P UDP went silent; back to relay");
                        udp_ch = None;
                    }
                }
            }
            Some(cur_pkt) = cursor_rx.recv(), if early_rx.is_empty() => {
                if !send_reading!(&cur_pkt) { // viewer not reading for 15 s = gone
                    break;
                }
            }
            Some(audio_pkt) = audio_rx.recv(), if early_rx.is_empty() => {
                if !send_reading!(&audio_pkt) { // viewer not reading for 15 s = gone
                    break;
                }
            }
            Some(pkt) = winlogon.recv() => {
                let _ = tunnel.send_packet(&pkt).await;
            }
            Some(resources_json) = hw_rx.recv() => {
                let _ = tunnel.send_packet(&DataPacket::Control(ControlMessage::HardwareResourcesSnapshot { resources_json })).await;
            }
            Some(paths) = drag_rx.recv() => {
                let _ = tunnel.send_packet(&DataPacket::Control(ControlMessage::DragSelection { paths })).await;
            }
            incoming = async {
                match early_rx.pop_front() {
                    Some(p) => Ok(p),
                    None => tunnel.recv_packet().await,
                }
            } => {
                last_peer_rx = std::time::Instant::now();
                match incoming {
                    Ok(DataPacket::Audio(ap)) if is_voice_packet(&ap) => {
                        last_voice_rx = Some(std::time::Instant::now());
                        voice_player.get_or_insert_with(AudioPlayer::new).push(ap);
                    }
                    Ok(DataPacket::Input(ev)) => {
                        if show_pointer { if let agentdesk_protocol::InputEvent::MouseMoveNorm { x, y } = &ev { remote_pointer.move_to(*x, *y); } }
                        if allow_control && !control_paused {
                            if let Some(text) = injector.inject(&ev) {
                                let _ = tunnel.send_packet(&DataPacket::Control(ControlMessage::Chat { sender: "AgentDesk".into(), text })).await;
                            }
                        }
                    }
                    Ok(DataPacket::Control(ControlMessage::Ping { ts_ms })) => {
                        let _ = send_adaptive_packet(&mut tunnel, &mut udp_ch, &DataPacket::Control(ControlMessage::Pong { ts_ms })).await;
                    }
                    Ok(DataPacket::Control(ControlMessage::FrameAck { seq, decode_ms })) => {
                        abr.lock().unwrap().on_ack_measured(seq, decode_ms);
                    }
                    Ok(DataPacket::Control(ControlMessage::RequestKeyframe)) => {
                        keyframe_req.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                    Ok(DataPacket::Control(ControlMessage::SetQuality { jpeg_quality, max_fps })) => {
                        abr.lock().unwrap().set_legacy_quality(jpeg_quality, max_fps);
                        keyframe_req.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                    Ok(DataPacket::Control(ControlMessage::StreamPolicy { max_width, jpeg_quality, max_fps, auto_adapt })) => {
                        abr.lock().unwrap().set_policy(max_width, jpeg_quality, max_fps, auto_adapt);
                        keyframe_req.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                    Ok(DataPacket::Control(ControlMessage::P2pOffer { session_nonce, p2p_key, endpoints })) => {
                        p2p_meta = Some((session_nonce, p2p_key));
                        let (ep_rx, ch_rx) = start_host_p2p_handshake(relay_url.clone(), session_nonce, p2p_key, endpoints);
                        p2p_ep_rx = Some(ep_rx);
                        p2p_ch_rx = Some(ch_rx);
                    }
                    Ok(DataPacket::Control(ControlMessage::SelectMonitor { index })) => {
                        monitor_idx.store(index, std::sync::atomic::Ordering::Relaxed);
                        whiteboard.set_monitor(index);
                        remote_pointer.set_monitor(index);
                        injector.set_monitor(index);
                    }
                    Ok(DataPacket::Control(ControlMessage::AudioControl { enabled })) => {
                        audio_wanted = enabled;
                        audio_enabled.store(enabled, std::sync::atomic::Ordering::Relaxed);
                    }
                    Ok(DataPacket::Control(ControlMessage::VideoCodecPolicy { preference })) => {
                        let v = match preference {
                            agentdesk_protocol::VideoCodecPreference::Auto => 0,
                            agentdesk_protocol::VideoCodecPreference::HardwareH264 => 1,
                            agentdesk_protocol::VideoCodecPreference::HybridTiles => 2,
                        };
                        codec_pref.store(v, std::sync::atomic::Ordering::Relaxed);
                        keyframe_req.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                    Ok(DataPacket::Control(ControlMessage::WhiteboardToggle { active })) => {
                        whiteboard.set_visible(active);
                    }
                    Ok(DataPacket::Control(ControlMessage::WhiteboardStroke(stroke))) => {
                        whiteboard.add_stroke(stroke);
                    }
                    Ok(DataPacket::Control(ControlMessage::WhiteboardUndo)) => {
                        whiteboard.undo();
                    }
                    Ok(DataPacket::Control(ControlMessage::WhiteboardClear)) => {
                        whiteboard.clear();
                    }
                    Ok(DataPacket::Control(ControlMessage::RequestPrinters)) => {
                        let printers = tokio::task::spawn_blocking(enumerate_printers)
                            .await
                            .unwrap_or_default();
                        let _ = tunnel
                            .send_packet(&DataPacket::Control(ControlMessage::PrinterList { printers }))
                            .await;
                    }
                    Ok(DataPacket::Control(ControlMessage::RemotePrintJob {
                        job_id,
                        printer_name,
                        ..
                    })) => {
                        pending_print_jobs.push_back((job_id, printer_name));
                    }
                    Ok(DataPacket::Control(ControlMessage::ClipboardText { text })) => {
                        if allow_control {
                            write_clipboard_text(&text);
                            last_clip_text = text;
                            last_clip_seq = clipboard_sequence_number();
                        }
                    }
                    Ok(DataPacket::Control(ControlMessage::Chat { sender, text })) => {
                        let _ = host_ev_tx.send(HostEvent::IncomingChat { sender, text });
                    }
                    Ok(DataPacket::Control(ControlMessage::SpecialKey { combo })) => {
                        if allow_control && !control_paused {
                            inject_special_combo(&combo);
                        }
                    }
                    Ok(DataPacket::Control(ControlMessage::RequestHardwareResources)) => {
                        if !hw_busy.swap(true, std::sync::atomic::Ordering::AcqRel) {
                            let (hw_done_tx, busy) = (hw_tx.clone(), hw_busy.clone());
                            tokio::task::spawn_blocking(move || {
                                let hw = agentdesk_rmm::collect_hardware_resources();
                                busy.store(false, std::sync::atomic::Ordering::Release);
                                let _ = hw_done_tx.send(hw.to_string());
                            });
                        }
                    }
                    Ok(DataPacket::Control(ControlMessage::SessionAction { action, .. })) if action == "voice_on" || action == "voice_off" => {
                        let _ = host_ev_tx.send(HostEvent::RemoteVoice(action == "voice_on"));
                    }
                    Ok(DataPacket::Control(ControlMessage::SessionAction { action, .. })) if action == agentdesk_protocol::RECORD_REQUEST_ACTION => {
                        if recording {
                            let _ = tunnel.send_packet(&session_action(agentdesk_protocol::RECORD_ALLOW_ACTION)).await;
                        } else if rec_consent.is_none() {
                            // Misma tarjeta Aceptar/Rechazar que para entrar; sin respuesta en 60 s, no.
                            let (reply, reply_rx) = tokio::sync::oneshot::channel::<bool>();
                            let (otx, orx) = tokio::sync::oneshot::channel();
                            rec_consent = Some(orx);
                            let _ = host_ev_tx.send(HostEvent::IncomingRequest {
                                caller_name: "El técnico".into(),
                                allow_control,
                                allow_clipboard: false,
                                recording: true,
                                reply,
                            });
                            tokio::spawn(async move {
                                let ok = matches!(tokio::time::timeout(Duration::from_secs(60), reply_rx).await, Ok(Ok(true)));
                                let _ = otx.send(ok);
                            });
                        }
                    }
                    Ok(DataPacket::Control(ControlMessage::SessionAction { action, .. })) if action == agentdesk_protocol::RECORD_STOP_ACTION => {
                        if recording {
                            recording = false;
                            let _ = host_ev_tx.send(HostEvent::Recording(false));
                        }
                    }
                    Ok(DataPacket::Control(ControlMessage::SessionAction { action, target_user, .. })) if action.starts_with("winlogon-") => {
                        winlogon.handle(&action, target_user.as_deref(), allow_control, allow_control && !control_paused);
                    }
                    Ok(DataPacket::Control(ControlMessage::SessionAction { action, .. })) if action == agentdesk_protocol::AUDIO_OPUS_ACTION => {
                        audio_codec.set_opus(true);
                        // Este host también reproduce Opus (la voz del técnico).
                        let _ = tunnel.send_packet(&DataPacket::Control(ControlMessage::SessionAction {
                            action: agentdesk_protocol::AUDIO_OPUS_ACTION.into(),
                            target_user: None,
                            delay_secs: None,
                        })).await;
                    }
                    Ok(DataPacket::Control(ControlMessage::SessionAction { action, .. })) if action == "fs2" => {
                        fs.accept_hello();
                    }
                    Ok(DataPacket::Control(ControlMessage::SessionAction { action, .. })) if action == agentdesk_protocol::DRAG_OUT_ACTION => {
                        if allow_control && !control_paused {
                            // Arrastre que el técnico sacó del visor: cancelarlo acá (Esc) y
                            // contestar qué se arrastraba.
                            for pressed in [true, false] {
                                let _ = injector.inject(&agentdesk_protocol::InputEvent::Key { vk: 0x1B, pressed });
                            }
                            let tx = drag_tx.clone();
                            tokio::task::spawn_blocking(move || {
                                #[cfg(windows)]
                                let paths: Vec<String> = agentdesk_capture::shell_drag::dragged_selection()
                                    .into_iter()
                                    .map(|p| p.to_string_lossy().into_owned())
                                    .collect();
                                #[cfg(not(windows))]
                                let paths: Vec<String> = Vec::new();
                                let _ = tx.send(paths);
                            });
                        } else {
                            let _ = drag_tx.send(Vec::new());
                        }
                    }
                    Ok(DataPacket::Control(m)) if agentdesk_transport::fs::FsEngine::is_fs_message(&m) => {
                        fs.handle(m);
                    }
                    Ok(DataPacket::Control(ControlMessage::SessionAction { action, .. })) if action == agentdesk_protocol::P2P_STOP_ACTION => {
                        agentdesk_protocol::telemetry::tlog("host", "the viewer reports video loss on P2P UDP; back to relay");
                        udp_ch = None;
                        keyframe_req.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                    Ok(DataPacket::Control(ControlMessage::SessionAction { action, target_user, delay_secs })) => {
                        if allow_control {
                            match action.as_str() {
                                "reboot" => {
                                    let delay = delay_secs.unwrap_or(5).clamp(2, 120);
                                    let _ = tunnel.send_packet(&DataPacket::Control(ControlMessage::RebootPending {
                                        delay_secs: delay,
                                        reason: "Reinicio remoto solicitado".into(),
                                    })).await;
                                    let _ = tokio::task::spawn_blocking(move || agentdesk_rmm::trigger_reboot(delay)).await;
                                }
                                "lock" => {
                                    let _ = tokio::task::spawn_blocking(agentdesk_rmm::lock_workstation).await;
                                }
                                "signout" | "switch_user" => {
                                    let sid = target_user.clone();
                                    let _ = tokio::task::spawn_blocking(move || agentdesk_rmm::sign_out_windows_user(sid.as_deref())).await;
                                }
                                "list_users" => {
                                    if !hw_busy.swap(true, std::sync::atomic::Ordering::AcqRel) {
                                        let (hw_done_tx, busy) = (hw_tx.clone(), hw_busy.clone());
                                        tokio::task::spawn_blocking(move || {
                                            let hw = agentdesk_rmm::collect_hardware_resources();
                                            busy.store(false, std::sync::atomic::Ordering::Release);
                                            let _ = hw_done_tx.send(hw.to_string());
                                        });
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    Ok(DataPacket::Control(ControlMessage::FileOffer { transfer_id, filename, size_bytes, sha256 })) => {
                        if size_bytes <= 64 * 1024 * 1024 && uploads.len() < 8 {
                            uploads.insert(transfer_id, PendingHostUpload {
                                filename,
                                expected_sha256: sha256,
                                target: FileDropTarget::Downloads,
                                data: Vec::with_capacity((size_bytes as usize).min(1 << 20)),
                            });
                        }
                    }
                    Ok(DataPacket::Control(ControlMessage::FileOfferEx { transfer_id, filename, size_bytes, sha256, target })) => {
                        if size_bytes <= 64 * 1024 * 1024 && uploads.len() < 8 {
                            uploads.insert(transfer_id, PendingHostUpload {
                                filename,
                                expected_sha256: sha256,
                                target,
                                data: Vec::with_capacity((size_bytes as usize).min(1 << 20)),
                            });
                        }
                    }
                    Ok(DataPacket::Control(ControlMessage::FileChunk { transfer_id, data, eof, .. })) => {
                        if let Some(up) = uploads.get_mut(&transfer_id) {
                            if up.data.len() + data.len() <= 64 * 1024 * 1024 { up.data.extend_from_slice(&data); }
                            if eof {
                                let finished = uploads.remove(&transfer_id).unwrap();
                                let (ok, msg) = if !verify_sha256_hex(&finished.expected_sha256, &finished.data) {
                                    (false, format!("SHA-256 inválido para {}", finished.filename))
                                } else {
                                    match store_received_file_for_target(finished.target, transfer_id, &finished.filename, &finished.data) {
                                        Ok(dest_path) => {
                                            if finished.target == FileDropTarget::Clipboard {
                                                let _ = write_clipboard_files(&[dest_path.clone()]);
                                                last_clip_seq = clipboard_sequence_number();
                                                (true, format!("Archivo copiado al portapapeles remoto: {}", finished.filename))
                                            } else if finished.target == FileDropTarget::RemotePrint {
                                                let (job_id, printer_hint) = pending_print_jobs
                                                    .pop_front()
                                                    .unwrap_or((transfer_id, None));
                                                let p_clone = dest_path.clone();
                                                let hint_clone = printer_hint.clone();
                                                let print_res = tokio::task::spawn_blocking(move || {
                                                    print_file_to_printer(&p_clone, hint_clone.as_deref())
                                                })
                                                .await
                                                .unwrap_or_else(|e| Err(e.to_string()));
                                                let (p_ok, p_msg) = match print_res {
                                                    Ok(m) => {
                                                        let _ = host_ev_tx.send(HostEvent::IncomingToast(m.clone()));
                                                        (true, m)
                                                    }
                                                    Err(e) => (false, e),
                                                };
                                                let _ = tunnel
                                                    .send_packet(&DataPacket::Control(ControlMessage::RemotePrintResult {
                                                        job_id,
                                                        ok: p_ok,
                                                        message: p_msg.clone(),
                                                    }))
                                                    .await;
                                                (p_ok, p_msg)
                                            } else {
                                                let note = format!("Recibido en {}", dest_path.display());
                                                let _ = host_ev_tx.send(HostEvent::IncomingToast(note.clone()));
                                                (true, note)
                                            }
                                        }
                                        Err(e) => (false, format!("Error archivo: {e}")),
                                    }
                                };
                                let _ = tunnel.send_packet(&DataPacket::Control(ControlMessage::FileAck {
                                    transfer_id,
                                    ok,
                                    message: msg,
                                })).await;
                            }
                        }
                    }
                    Ok(DataPacket::Control(ControlMessage::Terminate { .. })) | Err(_) => break,
                    _ => {}
                }
            }
            Some(pkt) = pkt_rx.recv(), if early_rx.is_empty() => {
                let t_send = std::time::Instant::now();
                let via_udp = udp_ch.as_ref().map(|c| c.is_alive()).unwrap_or(false);
                if !send_reading!(&pkt) { // viewer not reading for 15 s = gone
                    agentdesk_protocol::telemetry::tlog("host", "video send failed; ending session");
                    break;
                }
                net_send.add(t_send.elapsed().as_secs_f64() * 1000.0);
                perf.sent(t_send.elapsed().as_secs_f64() * 1000.0, via_udp);
                if via_udp {
                    net_udp_frames += 1;
                }
                if net_report.elapsed() >= Duration::from_secs(2) {
                    let st = net_send.take();
                    agentdesk_protocol::telemetry::tlog_local("host", format!(
                        "net: {} video frames, {} via P2P UDP, socket send avg {:.1} ms max {:.1} ms (slow sends here also delay mouse/keyboard)",
                        st.n, net_udp_frames, st.avg(), st.max
                    ));
                    net_udp_frames = 0;
                    net_report = std::time::Instant::now();
                }
            }
            Some(ev) = fs_ev.recv() => {
                if let agentdesk_transport::fs::FsEvent::Finished { incoming: true, ok: true, dest: agentdesk_protocol::FsDest::Dir(dir), message, .. } = &ev {
                    let _ = host_ev_tx.send(HostEvent::IncomingToast(format!("{message} en {dir}")));
                }
                if let agentdesk_transport::fs::FsEvent::Finished { incoming: true, ok: true, dest: agentdesk_protocol::FsDest::Clipboard, top_level, .. } = ev {
                    let _ = write_clipboard_files(&top_level);
                    last_clip_seq = clipboard_sequence_number();
                }
            }
            // Último: los bloques de archivo solo usan el hueco que dejan video y entrada.
            Some(fs_pkt) = fs_out.recv(), if early_rx.is_empty() => {
                if !send_reading!(&fs_pkt) {
                    break;
                }
            }
        }
    }

    // A peer that stopped reading would block the close handshake forever.
    let _ = tokio::time::timeout(Duration::from_secs(3), tunnel.close()).await;
    Ok(())
}
