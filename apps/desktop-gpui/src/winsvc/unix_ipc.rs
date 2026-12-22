//! Servicio desatendido POSIX (`launchd` en macOS, reutilizable con `systemd` en Linux)
//! sobre Unix Domain Socket usando el mismo contrato JSON `PipeRequest` / `PipeStatus`.

use super::{service_config_path, PipeRequest, PipeStatus, ServiceConfig};
use crate::host::{generate_access_password, start_embedded_host, HostEvent};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader as AsyncBufReader};
use tokio::net::UnixListener;
use tokio::sync::watch;
use uuid::Uuid;

#[cfg(target_os = "macos")]
const LAUNCHD_LABEL: &str = "com.exalink.agentdesk.host";
#[cfg(target_os = "macos")]
const LAUNCHD_DAEMON_PLIST: &str = "/Library/LaunchDaemons/com.exalink.agentdesk.host.plist";
const SYSTEM_SOCK_PATH: &str = "/var/run/agentdesk.sock";

static STATE: Mutex<Option<PipeStatus>> = Mutex::new(None);
static REG: Mutex<Option<(Uuid, String)>> = Mutex::new(None);
static SHUTDOWN: OnceLock<watch::Sender<bool>> = OnceLock::new();

fn with_state<R>(f: impl FnOnce(&mut PipeStatus) -> R) -> R {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let st = g.get_or_insert_with(|| PipeStatus {
        version: env!("CARGO_PKG_VERSION").into(),
        status: "Iniciando…".into(),
        ..Default::default()
    });
    f(st)
}

fn is_root() -> bool {
    std::env::var_os("USER").is_some_and(|u| u == "root")
        || std::process::Command::new("id")
            .arg("-u")
            .output()
            .ok()
            .is_some_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "0")
}

#[cfg(target_os = "macos")]
fn user_launch_agent_plist() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(|h| PathBuf::from(h).join("Library/LaunchAgents").join(format!("{LAUNCHD_LABEL}.plist")))
}

pub fn data_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        if Path::new(LAUNCHD_DAEMON_PLIST).exists() || is_root() {
            return PathBuf::from("/Library/Application Support/AgentDesk");
        }
        crate::config::app_data_dir()
    }
    #[cfg(not(target_os = "macos"))]
    {
        if is_root() || Path::new("/etc/systemd/system/agentdesk.service").exists() {
            return PathBuf::from("/var/lib/agentdesk");
        }
        crate::config::app_data_dir()
    }
}

pub fn socket_path() -> PathBuf {
    if Path::new(SYSTEM_SOCK_PATH).exists() || is_root() {
        PathBuf::from(SYSTEM_SOCK_PATH)
    } else {
        crate::config::app_data_dir().join("service.sock")
    }
}

pub fn service_installed() -> bool {
    #[cfg(target_os = "macos")]
    {
        Path::new(LAUNCHD_DAEMON_PLIST).exists()
            || user_launch_agent_plist().is_some_and(|p| p.exists())
    }
    #[cfg(not(target_os = "macos"))]
    {
        if Path::new("/etc/systemd/system/agentdesk.service").exists() {
            return true;
        }
        std::env::var_os("HOME").is_some_and(|h| {
            PathBuf::from(h)
                .join(".config/systemd/user/agentdesk.service")
                .exists()
        })
    }
}

pub fn pipe_call(req: &PipeRequest) -> Result<PipeStatus, String> {
    let sock = socket_path();
    let mut stream = UnixStream::connect(&sock).map_err(|e| e.to_string())?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(6)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(6)));
    let mut line = serde_json::to_string(req).map_err(|e| e.to_string())?;
    line.push('\n');
    stream.write_all(line.as_bytes()).map_err(|e| e.to_string())?;
    let mut resp = String::new();
    BufReader::new(stream)
        .read_line(&mut resp)
        .map_err(|e| e.to_string())?;
    serde_json::from_str(resp.trim()).map_err(|e| e.to_string())
}

fn svc_log(msg: &str) {
    let dir = data_dir().join("logs");
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("service.log"))
    {
        let ts = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
        let _ = writeln!(f, "{ts} {msg}");
    }
}

fn consume_host_events(rx: std::sync::mpsc::Receiver<HostEvent>) {
    while let Ok(ev) = rx.recv() {
        match ev {
            HostEvent::Status(s) => with_state(|st| st.status = s),
            HostEvent::Registered {
                device_id,
                connection_id,
                device_token,
                password,
            } => {
                *REG.lock().unwrap_or_else(|e| e.into_inner()) = Some((device_id, device_token));
                with_state(|st| {
                    st.device_id = Some(device_id);
                    st.status = format!("En línea (ID: {connection_id})");
                    st.connection_id = connection_id;
                    if !st.in_session {
                        st.password = password;
                    }
                });
            }
            HostEvent::PasswordRotated(pw) => with_state(|st| st.password = pw),
            HostEvent::IncomingStarted { session_id, caller_name, stop_tx, .. } => with_state(|st| {
                super::set_incoming(Some((session_id, stop_tx)));
                st.in_session = true;
                st.password.clear();
                st.status = format!("Sesión entrante activa con {caller_name}");
            }),
            HostEvent::IncomingEnded => with_state(|st| {
                super::set_incoming(None);
                st.in_session = false;
                st.status = "Sesión entrante finalizada".into();
            }),
            HostEvent::IncomingChat { .. }
            | HostEvent::IncomingToast(_)
            | HostEvent::RemoteVoice(_)
            | HostEvent::Recording(_)
            | HostEvent::MacPermissionsNeeded
            | HostEvent::ConsentRequested(_)
            | HostEvent::SwitchRequested(_)
            | HostEvent::ConsentClosed(_) => {}
        }
    }
}

async fn handle_request(
    req: PipeRequest,
    server: String,
    tx: std::sync::mpsc::Sender<HostEvent>,
) -> PipeStatus {
    let snapshot = || PipeStatus {
        pending_consent: crate::host::pending_consent(),
        pending_switch: crate::host::pending_switch(),
        ..with_state(|st| st.clone())
    };
    let reg = REG.lock().unwrap_or_else(|e| e.into_inner()).clone();
    match req {
        PipeRequest::Status => snapshot(),
        PipeRequest::Telemetry { groups } => super::take_telemetry(groups),
        PipeRequest::Consent { session_id, accept } => {
            let ok = crate::host::answer_consent(session_id, accept);
            PipeStatus {
                error: (!ok).then(|| "El pedido de conexión ya no está pendiente".to_string()),
                ..snapshot()
            }
        }
        PipeRequest::SwitchClaim { session_id } => PipeStatus {
            error: (!crate::host::claim_switch(session_id)).then(|| "La conexión invertida ya no está pendiente".to_string()),
            ..snapshot()
        },
        PipeRequest::EndIncoming { session_id } => PipeStatus {
            error: (!super::end_incoming(session_id)).then(|| "Esa sesión ya terminó".to_string()),
            ..snapshot()
        },
        // Acá la sesión corre en el propio servicio: no hay ayudante que la ofrezca.
        PipeRequest::SwitchOffer { .. } => PipeStatus { error: Some("no soportado".into()), ..snapshot() },
        PipeRequest::Rotate => {
            let Some((did, tok)) = reg else {
                return PipeStatus {
                    error: Some("El equipo todavía no está registrado".into()),
                    ..snapshot()
                };
            };
            let npw = generate_access_password();
            crate::host::rotate_password_async(server, did, tok, npw, tx);
            tokio::time::sleep(Duration::from_millis(1200)).await;
            snapshot()
        }
        PipeRequest::PersonalPassword { password } => {
            let Some((did, tok)) = reg else {
                return PipeStatus {
                    error: Some("El equipo todavía no está registrado".into()),
                    ..snapshot()
                };
            };
            if password.as_ref().is_some_and(|p| p.len() < 4 || p.len() > 128) {
                return PipeStatus {
                    error: Some("La contraseña fija debe tener entre 4 y 128 caracteres".into()),
                    ..snapshot()
                };
            }
            let res = reqwest::Client::new()
                .post(format!("{server}/api/v1/clients/personal-password"))
                .header("x-device-token", tok)
                .json(&agentdesk_protocol::SetPersonalPasswordRequest {
                    device_id: did,
                    personal_password: password,
                })
                .timeout(Duration::from_secs(10))
                .send()
                .await
                .and_then(|r| r.error_for_status());
            match res {
                Ok(_) => PipeStatus {
                    message: Some("ok".into()),
                    ..snapshot()
                },
                Err(e) => PipeStatus {
                    error: Some(e.to_string()),
                    ..snapshot()
                },
            }
        }
        PipeRequest::ClaimOwner { user_token } => {
            let Some((did, tok)) = reg else {
                return PipeStatus { error: Some("El equipo todavía no está registrado".into()), ..snapshot() };
            };
            match crate::host::claim_own_device(&server, did, &tok, &user_token).await {
                Ok(owned) => PipeStatus { message: Some(if owned { "ok" } else { "otro dueño" }.into()), ..snapshot() },
                Err(e) => PipeStatus { error: Some(e), ..snapshot() },
            }
        }
        PipeRequest::Update => PipeStatus {
            message: Some("Descargá o aplicá actualizaciones desde la app AgentDesk".into()),
            ..snapshot()
        },
        PipeRequest::SecureAttention => PipeStatus {
            error: Some("Ctrl+Alt+Supr solo existe en Windows".into()),
            ..snapshot()
        },
    }
}

async fn ipc_server(sock_path: PathBuf, server: String, tx: std::sync::mpsc::Sender<HostEvent>) {
    if let Some(parent) = sock_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::remove_file(&sock_path);
    let listener = match UnixListener::bind(&sock_path) {
        Ok(l) => l,
        Err(e) => {
            svc_log(&format!("unix socket bind {}: {e}", sock_path.display()));
            return;
        }
    };
    let mode = if sock_path == Path::new(SYSTEM_SOCK_PATH) {
        0o660
    } else {
        0o600
    };
    let _ = std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(mode));

    loop {
        let Ok((stream, _)) = listener.accept().await else {
            tokio::time::sleep(Duration::from_millis(200)).await;
            continue;
        };
        let (server, tx) = (server.clone(), tx.clone());
        tokio::spawn(async move {
            let (rd, mut wr) = stream.into_split();
            let mut line = String::new();
            let mut reader = AsyncBufReader::new(rd.take(super::PIPE_MAX_REQUEST));
            let read = tokio::time::timeout(Duration::from_secs(5), reader.read_line(&mut line)).await;
            if !matches!(read, Ok(Ok(n)) if n > 0 && n as u64 <= super::PIPE_MAX_REQUEST && line.ends_with('\n')) {
                return;
            }
            let resp = match serde_json::from_str::<PipeRequest>(line.trim()) {
                Ok(req) => handle_request(req, server, tx).await,
                Err(e) => with_state(|st| PipeStatus {
                    error: Some(format!("pedido inválido: {e}")),
                    ..st.clone()
                }),
            };
            if let Ok(mut out) = serde_json::to_string(&resp) {
                out.push('\n');
                let _ = wr.write_all(out.as_bytes()).await;
                let _ = wr.flush().await;
            }
        });
    }
}

pub fn run_service() {
    super::set_service_mode();
    // Versión nueva que no arranca: se restaura la anterior y systemd/launchd la reinician.
    if crate::updater::update_guard(false) {
        svc_log("actualización fallida: se restauró la versión anterior");
        std::process::exit(1);
    }
    svc_log(&format!("unix service start v{}", env!("CARGO_PKG_VERSION")));

    let svc_cfg = ServiceConfig::load().unwrap_or_else(|| {
        let (dcfg, _) = crate::config::DesktopConfig::load();
        ServiceConfig {
            server_url: dcfg.server_url,
            owner_email: dcfg.owner_email,
        }
    });
    let server = crate::config::normalize_server_url(if svc_cfg.server_url.trim().is_empty() {
        "https://agentdesk.dolan.com.ar"
    } else {
        svc_cfg.server_url.trim()
    });
    let owner = Some(svc_cfg.owner_email.trim().to_string()).filter(|s| !s.is_empty());

    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    let _ = SHUTDOWN.set(shutdown_tx.clone());

    let (tx, rx) = std::sync::mpsc::channel::<HostEvent>();
    let host_stop = start_embedded_host(server.clone(), generate_access_password(), owner, tx.clone());
    std::thread::spawn(move || consume_host_events(rx));

    let sock_path = socket_path();
    crate::host::runtime().spawn(ipc_server(sock_path.clone(), server, tx));

    crate::host::runtime().block_on(async {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async {
                while !*shutdown_rx.borrow() {
                    if shutdown_rx.changed().await.is_err() {
                        break;
                    }
                }
            } => {}
        }
    });
    let _ = host_stop.send(true);
    let _ = std::fs::remove_file(&sock_path);
    svc_log("unix service stop");
}

#[cfg(target_os = "macos")]
fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(target_os = "macos")]
pub fn cli_install_agent(args: &[String]) -> i32 {
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("error current_exe: {e}");
            return 1;
        }
    };
    let arg_val = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };

    let (dcfg, _) = crate::config::DesktopConfig::load();
    let cfg = ServiceConfig {
        server_url: arg_val("--server").unwrap_or(dcfg.server_url),
        owner_email: arg_val("--owner").unwrap_or(dcfg.owner_email),
    };
    let cfg_path = service_config_path();
    if let Some(parent) = cfg_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_vec_pretty(&cfg) {
        let _ = std::fs::write(&cfg_path, json);
    }

    let plist_path = if is_root() {
        PathBuf::from(LAUNCHD_DAEMON_PLIST)
    } else if let Some(p) = user_launch_agent_plist() {
        p
    } else {
        eprintln!("no se pudo determinar la ruta de LaunchAgents");
        return 1;
    };
    if let Some(parent) = plist_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let log_dir = data_dir().join("logs");
    let _ = std::fs::create_dir_all(&log_dir);
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LAUNCHD_LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{exe}</string>
        <string>--service</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>
    <key>StandardOutPath</key>
    <string>{stdout}</string>
    <key>StandardErrorPath</key>
    <string>{stderr}</string>
</dict>
</plist>
"#,
        exe = xml_escape(&exe.to_string_lossy()),
        stdout = xml_escape(&log_dir.join("launchd.out.log").to_string_lossy()),
        stderr = xml_escape(&log_dir.join("launchd.err.log").to_string_lossy()),
    );
    if let Err(e) = std::fs::write(&plist_path, plist) {
        eprintln!("error escribiendo {}: {e}", plist_path.display());
        return 1;
    }

    let plist_str = plist_path.to_string_lossy().to_string();
    let _ = std::process::Command::new("launchctl")
        .args(["unload", "-w", &plist_str])
        .output();
    let ok = std::process::Command::new("launchctl")
        .args(["load", "-w", &plist_str])
        .status()
        .is_ok_and(|s| s.success());
    if ok {
        println!("Agente launchd instalado: {}", plist_path.display());
        0
    } else {
        eprintln!("Plist escrito en {}, pero launchctl load devolvió error", plist_path.display());
        1
    }
}

#[cfg(target_os = "macos")]
pub fn cli_uninstall_agent() -> i32 {
    let mut removed = false;
    for candidate in [
        Some(PathBuf::from(LAUNCHD_DAEMON_PLIST)),
        user_launch_agent_plist(),
    ]
    .into_iter()
    .flatten()
    {
        if candidate.exists() {
            let s = candidate.to_string_lossy().to_string();
            let _ = std::process::Command::new("launchctl")
                .args(["unload", "-w", &s])
                .output();
            if std::fs::remove_file(&candidate).is_ok() {
                removed = true;
            }
        }
    }
    let _ = std::fs::remove_file(socket_path());
    if removed {
        println!("Agente launchd desinstalado");
    } else {
        println!("No había agente launchd instalado");
    }
    0
}
