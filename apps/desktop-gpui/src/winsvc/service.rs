//! `AgentDesk.exe --service`: servicio de Windows (LocalSystem) que es el host del equipo.
//! Se registra en el servidor con la identidad de `%ProgramData%\AgentDesk`, atiende las
//! sesiones lanzando el ayudante en el escritorio del usuario y le contesta a la UI por el pipe.

use super::{data_dir, service_identity_path, PipeRequest, PipeStatus, ServiceConfig, SERVICE_NAME};
use crate::host::{generate_access_password, start_embedded_host, HostEvent};
use std::ffi::OsString;
use std::io::Write;
use std::os::windows::io::AsRawHandle;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::watch;
use uuid::Uuid;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Pipes::GetNamedPipeClientSessionId;
use windows_service::service::{
    ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
use windows_service::{define_windows_service, service_dispatcher};

define_windows_service!(ffi_service_main, service_main);

pub fn svc_log(msg: &str) {
    let dir = data_dir().join("logs");
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("service.log")) {
        let ts = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
        let _ = writeln!(f, "{ts} {msg}");
    }
}

/// Punto de entrada de `--service`. Devuelve cuando el servicio se detiene.
pub fn dispatch() {
    super::set_service_mode();
    // Una versión nueva que no arranca: se vuelve a la anterior y el administrador de
    // servicios la levanta de nuevo (reinicio en fallo).
    if crate::updater::update_guard(false) {
        svc_log("actualización fallida: se restauró la versión anterior");
        std::process::exit(1);
    }
    if let Err(e) = service_dispatcher::start(SERVICE_NAME, ffi_service_main) {
        svc_log(&format!("service_dispatcher::start: {e} (¿se ejecutó fuera del administrador de servicios?)"));
    }
}

/// Estado que ve la UI.
static STATE: Mutex<Option<PipeStatus>> = Mutex::new(None);
/// Credenciales del registro (no salen del servicio).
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

pub fn current_connection_id() -> String {
    with_state(|st| st.connection_id.clone())
}

fn set_status(handle: &service_control_handler::ServiceStatusHandle, state: ServiceState, code: u32) {
    let accept = if state == ServiceState::Running {
        ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN
    } else {
        ServiceControlAccept::empty()
    };
    let _ = handle.set_service_status(ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted: accept,
        exit_code: if code == 0 { ServiceExitCode::Win32(0) } else { ServiceExitCode::ServiceSpecific(code) },
        checkpoint: 0,
        wait_hint: Duration::from_secs(10),
        process_id: None,
    });
}

fn service_main(_args: Vec<OsString>) {
    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    let _ = SHUTDOWN.set(shutdown_tx.clone());
    let handle = match service_control_handler::register(SERVICE_NAME, move |control| match control {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            let _ = shutdown_tx.send(true);
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    }) {
        Ok(h) => h,
        Err(e) => {
            svc_log(&format!("register control handler: {e}"));
            return;
        }
    };
    set_status(&handle, ServiceState::Running, 0);
    svc_log(&format!("service start v{}", env!("CARGO_PKG_VERSION")));

    import_plain_identity();
    let cfg = ServiceConfig::load().unwrap_or_default();
    let server = crate::config::normalize_server_url(if cfg.server_url.trim().is_empty() {
        "https://agentdesk.dolan.com.ar"
    } else {
        cfg.server_url.trim()
    });
    let owner = Some(cfg.owner_email.trim().to_string()).filter(|s| !s.is_empty());

    let (tx, rx) = std::sync::mpsc::channel::<HostEvent>();
    let host_stop = start_embedded_host(server.clone(), generate_access_password(), owner, tx.clone());
    std::thread::spawn(move || consume_host_events(rx));
    crate::host::runtime().spawn(pipe_server(server, tx));

    crate::host::runtime().block_on(async {
        while !*shutdown_rx.borrow() {
            if shutdown_rx.changed().await.is_err() {
                break;
            }
        }
    });
    let _ = host_stop.send(true);
    svc_log("service stop");
    std::thread::sleep(Duration::from_millis(500));
    set_status(&handle, ServiceState::Stopped, 0);
}

/// El instalador deja la identidad del usuario en claro (archivo con ACL solo SYSTEM y
/// Administradores) para conservar el mismo ID; acá se vuelve a cifrar con DPAPI de SYSTEM.
fn import_plain_identity() {
    let path = service_identity_path();
    let Ok(raw) = std::fs::read(&path) else { return };
    let is_plain = serde_json::from_slice::<serde_json::Value>(&raw)
        .ok()
        .is_some_and(|v| v.get("ed25519_seed_hex").is_some());
    if !is_plain {
        return;
    }
    match agentdesk_identity::protect_local_secret(&raw) {
        Some(prot) => {
            let tmp = path.with_extension("tmp");
            if std::fs::write(&tmp, &prot).is_ok() && std::fs::rename(&tmp, &path).is_ok() {
                svc_log("identity imported and protected with DPAPI");
            }
        }
        None => svc_log("identity import: DPAPI failed, kept as is"),
    }
}

fn consume_host_events(rx: std::sync::mpsc::Receiver<HostEvent>) {
    while let Ok(ev) = rx.recv() {
        match ev {
            HostEvent::Status(s) => with_state(|st| st.status = s),
            HostEvent::Registered { device_id, connection_id, device_token, password } => {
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
                // La contraseña era de un solo uso: no se muestra mientras alguien mira.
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

/// Pipe para la UI. DACL: SYSTEM y Administradores total; usuarios interactivos leer/escribir.
/// Nada de red (PIPE_REJECT_REMOTE_CLIENTS). No hay ningún comando que inyecte input ni ejecute
/// algo pedido por el cliente: solo estado, contraseñas y "buscar actualización firmada".
async fn pipe_server(server: String, tx: std::sync::mpsc::Sender<HostEvent>) {
    use tokio::net::windows::named_pipe::ServerOptions;
    let mut sd = PipeSecurity::new();
    let mut first = true;
    loop {
        let created = unsafe {
            ServerOptions::new()
                .first_pipe_instance(first)
                .reject_remote_clients(true)
                .create_with_security_attributes_raw(super::PIPE_NAME, sd.attrs())
        };
        let srv = match created {
            Ok(s) => s,
            Err(e) => {
                svc_log(&format!("pipe create: {e}"));
                tokio::time::sleep(Duration::from_secs(5)).await;
                continue;
            }
        };
        first = false;
        if srv.connect().await.is_err() {
            continue;
        }
        let (server, tx) = (server.clone(), tx.clone());
        tokio::spawn(async move {
            let mut session_id = 0;
            // Windows identifies the pipe client. The request cannot choose its session ID.
            let client_session = unsafe { GetNamedPipeClientSessionId(HANDLE(srv.as_raw_handle()), &mut session_id) }
                .ok()
                .map(|_| session_id);
            let (rd, mut wr) = tokio::io::split(srv);
            let mut line = String::new();
            let mut reader = BufReader::new(rd.take(super::PIPE_MAX_REQUEST));
            let read = tokio::time::timeout(Duration::from_secs(5), reader.read_line(&mut line)).await;
            if !matches!(read, Ok(Ok(n)) if n > 0 && n as u64 <= super::PIPE_MAX_REQUEST && line.ends_with('\n')) {
                return;
            }
            let resp = match serde_json::from_str::<PipeRequest>(line.trim()) {
                Ok(req) => handle_request(req, server, tx, client_session).await,
                Err(e) => with_state(|st| PipeStatus { error: Some(format!("pedido inválido: {e}")), ..st.clone() }),
            };
            if let Ok(mut out) = serde_json::to_string(&resp) {
                out.push('\n');
                let _ = wr.write_all(out.as_bytes()).await;
                let _ = wr.flush().await;
            }
        });
    }
}

fn consent_for_console(
    pending: Option<crate::host::ConsentRequest>,
    client_session: Option<u32>,
    current_console: Option<u32>,
) -> Option<crate::host::ConsentRequest> {
    pending.filter(|req| {
        client_session.is_some()
            && client_session == current_console
            && client_session == req.windows_console_session
    })
}

#[cfg(test)]
mod consent_tests {
    use super::*;

    #[test]
    fn consent_is_visible_only_in_the_original_console_session() {
        let request = crate::host::ConsentRequest {
            session_id: Uuid::new_v4(),
            caller_name: "Técnico".into(),
            allow_control: true,
            recording: false,
            windows_console_session: Some(2),
        };
        assert_eq!(consent_for_console(Some(request.clone()), Some(2), Some(2)), Some(request.clone()));
        for (client, console) in [(Some(3), Some(2)), (None, Some(2)), (Some(2), None), (Some(3), Some(3))] {
            assert!(consent_for_console(Some(request.clone()), client, console).is_none());
        }
    }
}

async fn handle_request(
    req: PipeRequest,
    server: String,
    tx: std::sync::mpsc::Sender<HostEvent>,
    client_session: Option<u32>,
) -> PipeStatus {
    let pending_consent = || consent_for_console(crate::host::pending_consent(), client_session, super::console_session_id());
    // La conexión invertida abre el control de otra PC: solo la ve la app de la consola.
    let at_console = client_session.is_some() && client_session == super::console_session_id();
    let snapshot = || PipeStatus {
        pending_consent: pending_consent(),
        pending_switch: at_console.then(crate::host::pending_switch).flatten(),
        ..with_state(|st| st.clone())
    };
    let reg = REG.lock().unwrap_or_else(|e| e.into_inner()).clone();
    match req {
        PipeRequest::Status => snapshot(),
        PipeRequest::Telemetry { groups } => super::take_telemetry(groups),
        PipeRequest::Consent { session_id, accept } => {
            let ok = pending_consent().is_some_and(|req| req.session_id == session_id)
                && crate::host::answer_consent(session_id, accept);
            PipeStatus {
                error: (!ok).then(|| "El pedido de conexión ya no está pendiente".to_string()),
                ..snapshot()
            }
        }
        PipeRequest::SwitchOffer { offer, key } => {
            let ok = super::helper::is_helper_key(&key)
                && crate::host::offer_switch(offer, None, crate::host::SWITCH_CLAIM_TIMEOUT).await;
            PipeStatus { error: (!ok).then(|| "nadie abrió la conexión invertida".to_string()), ..Default::default() }
        }
        PipeRequest::SwitchClaim { session_id } => {
            let ok = at_console && crate::host::claim_switch(session_id);
            PipeStatus { error: (!ok).then(|| "La conexión invertida ya no está pendiente".to_string()), ..snapshot() }
        }
        PipeRequest::EndIncoming { session_id } => {
            let ok = at_console && super::end_incoming(session_id);
            PipeStatus { error: (!ok).then(|| "Esa sesión ya terminó".to_string()), ..snapshot() }
        }
        PipeRequest::SecureAttention => {
            // Solo con una sesión remota en curso (la pide el ayudante de esa sesión).
            if !with_state(|st| st.in_session) {
                return PipeStatus { error: Some("No hay una sesión remota en curso".into()), ..snapshot() };
            }
            let policy = tokio::task::spawn_blocking(|| {
                let policy = agentdesk_capture::win::ensure_software_sas_policy();
                agentdesk_capture::win::send_secure_attention(false);
                policy
            })
            .await
            .ok()
            .flatten();
            svc_log(&format!(
                "Ctrl+Alt+Supr enviado por el servicio (SoftwareSASGeneration={policy:?}, sesión pedido={client_session:?}, consola={:?})",
                super::console_session_id()
            ));
            if policy.is_some_and(|v| v & 1 == 0) {
                return PipeStatus {
                    error: Some("La directiva SoftwareSASGeneration (GPO) no permite Ctrl+Alt+Supr por software".into()),
                    ..snapshot()
                };
            }
            PipeStatus { message: Some("ok".into()), ..snapshot() }
        }
        PipeRequest::Rotate => {
            let Some((did, tok)) = reg else {
                return PipeStatus { error: Some("El equipo todavía no está registrado".into()), ..snapshot() };
            };
            let npw = generate_access_password();
            crate::host::rotate_password_async(server, did, tok, npw, tx);
            // La UI ve la nueva en el próximo estado.
            tokio::time::sleep(Duration::from_millis(1200)).await;
            snapshot()
        }
        PipeRequest::PersonalPassword { password } => {
            let Some((did, tok)) = reg else {
                return PipeStatus { error: Some("El equipo todavía no está registrado".into()), ..snapshot() };
            };
            if password.as_ref().is_some_and(|p| p.len() < 4 || p.len() > 128) {
                return PipeStatus { error: Some("La contraseña fija debe tener entre 4 y 128 caracteres".into()), ..snapshot() };
            }
            let res = reqwest::Client::new()
                .post(format!("{server}/api/v1/clients/personal-password"))
                .header("x-device-token", tok)
                .json(&agentdesk_protocol::SetPersonalPasswordRequest { device_id: did, personal_password: password })
                .timeout(Duration::from_secs(10))
                .send()
                .await
                .and_then(|r| r.error_for_status());
            match res {
                Ok(_) => PipeStatus { message: Some("ok".into()), ..snapshot() },
                Err(e) => PipeStatus { error: Some(e.to_string()), ..snapshot() },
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
        PipeRequest::Update => {
            let res = tokio::task::spawn_blocking(move || apply_update(&server)).await;
            match res {
                Ok(Ok(Some(v))) => {
                    // Responder primero; después reiniciar el servicio con el exe nuevo.
                    tokio::spawn(async {
                        tokio::time::sleep(Duration::from_millis(800)).await;
                        restart_self();
                    });
                    PipeStatus { message: Some(format!("Actualizado a v{v}")), ..snapshot() }
                }
                Ok(Ok(None)) => PipeStatus { message: Some("Ya tenés la última versión".into()), ..snapshot() },
                Ok(Err(e)) => PipeStatus { error: Some(e), ..snapshot() },
                Err(e) => PipeStatus { error: Some(e.to_string()), ..snapshot() },
            }
        }
    }
}

/// Busca la versión nueva, la descarga y verifica (firma ed25519 del manifiesto + SHA-256) y
/// la pone en lugar del exe instalado. Devuelve la versión instalada.
pub(crate) fn apply_update(server: &str) -> Result<Option<String>, String> {
    let Some(info) = crate::updater::fetch_update(server)? else { return Ok(None) };
    let dir = data_dir().join("updates");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let progress = std::sync::atomic::AtomicU64::new(0);
    let new_exe = crate::updater::download_verified_to(&dir, server, &info, &progress)?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    crate::updater::swap_in(&exe, &new_exe).map_err(|e| match e {
        crate::updater::InstallError::NoPermission => "sin permiso sobre la carpeta de instalación".to_string(),
        crate::updater::InstallError::Other(e) => e,
    })?;
    svc_log(&format!("updated to v{}", info.version));
    Ok(Some(info.version))
}

/// Un servicio no puede arrancarse a sí mismo: deja un proceso aparte que lo vuelve a iniciar
/// cuando este termine, y se detiene.
pub(crate) fn restart_self() {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let _ = std::process::Command::new("cmd.exe")
        .args(["/c", &format!("ping -n 4 127.0.0.1 >nul & sc.exe start {SERVICE_NAME}")])
        .creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW)
        .spawn();
    if let Some(tx) = SHUTDOWN.get() {
        let _ = tx.send(true);
    }
}

/// Descriptor de seguridad del pipe (vive mientras el servidor lo use).
struct PipeSecurity {
    sd: windows::Win32::Security::PSECURITY_DESCRIPTOR,
    sa: windows::Win32::Security::SECURITY_ATTRIBUTES,
}

unsafe impl Send for PipeSecurity {}

impl PipeSecurity {
    fn new() -> Self {
        use windows::core::PCWSTR;
        use windows::Win32::Security::Authorization::{
            ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
        };
        // SY/BA: todo; IU (usuarios interactivos): leer y escribir.
        let sddl: Vec<u16> = "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU)"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut sd = windows::Win32::Security::PSECURITY_DESCRIPTOR::default();
        unsafe {
            let _ = ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(sddl.as_ptr()),
                SDDL_REVISION_1,
                &mut sd,
                None,
            );
        }
        Self {
            sd,
            sa: windows::Win32::Security::SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<windows::Win32::Security::SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd.0,
                bInheritHandle: false.into(),
            },
        }
    }

    fn attrs(&mut self) -> *mut core::ffi::c_void {
        if self.sd.0.is_null() {
            // Sin descriptor queda la DACL por defecto (los usuarios solo leen: la UI no podrá pedir nada).
            return std::ptr::null_mut();
        }
        &mut self.sa as *mut _ as *mut core::ffi::c_void
    }
}
