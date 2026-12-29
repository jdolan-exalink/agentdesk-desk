//! Acceso desatendido estilo TeamViewer: el cliente se instala en Program Files y deja un
//! servicio de Windows (SYSTEM) que es el host del equipo. Cuando entra una sesión, el
//! servicio lanza `AgentDesk.exe --session-helper` en la sesión de consola activa con un token
//! de SYSTEM: así se ven y se pueden aceptar el UAC, la pantalla de bloqueo y las ventanas de
//! administrador. La interfaz del usuario habla con el servicio por un pipe con nombre.
//!
//! - `install`: `--install` / `--uninstall` (copia, accesos directos, Agregar o quitar
//!   programas, servicio, firewall).
//! - `service`: el servicio (`--service`), su estado y el pipe.
//! - `helper`: lanzar el ayudante de sesión desde el servicio (CreateProcessAsUserW).
//! - `session_ui`: el proceso `--session-helper` (sesión + panel flotante).

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use uuid::Uuid;

#[cfg(windows)]
pub mod drag_probe;
#[cfg(windows)]
pub mod helper;
#[cfg(windows)]
pub mod install;
#[cfg(target_os = "linux")]
#[path = "linux_install.rs"]
pub mod install;
#[cfg(windows)]
pub mod service;
#[cfg(windows)]
pub mod session_ui;
#[cfg(windows)]
pub mod setup_wizard;
#[cfg(unix)]
pub mod unix_ipc;

pub const SERVICE_NAME: &str = "AgentDesk";
pub const SERVICE_DISPLAY_NAME: &str = "AgentDesk (acceso desatendido)";
pub const PIPE_NAME: &str = r"\\.\pipe\AgentDesk.Service";
/// Nombre del exe instalado.
pub const INSTALLED_EXE_NAME: &str = "AgentDesk.exe";

static SERVICE_MODE: AtomicBool = AtomicBool::new(false);

/// Este proceso es el servicio de Windows (`--service`).
pub fn in_service() -> bool {
    SERVICE_MODE.load(Ordering::Relaxed)
}

pub(crate) fn set_service_mode() {
    SERVICE_MODE.store(true, Ordering::Relaxed);
}

fn env_dir(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(fallback))
}

/// `C:\Program Files\AgentDesk` (siempre la de 64 bits).
pub fn install_dir() -> PathBuf {
    let pf = std::env::var_os("ProgramW6432")
        .or_else(|| std::env::var_os("ProgramFiles"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
    pf.join("AgentDesk")
}

pub fn installed_exe() -> PathBuf {
    #[cfg(target_os = "linux")]
    {
        install::installed_exe()
    }
    #[cfg(not(target_os = "linux"))]
    {
        install_dir().join(INSTALLED_EXE_NAME)
    }
}

/// Carpeta de datos del servicio (identidad con ACL restringida).
pub fn data_dir() -> PathBuf {
    #[cfg(windows)]
    {
        env_dir("ProgramData", r"C:\ProgramData").join("AgentDesk")
    }
    #[cfg(unix)]
    {
        unix_ipc::data_dir()
    }
    #[cfg(not(any(windows, unix)))]
    {
        crate::config::app_data_dir()
    }
}

/// Identidad del equipo que usa el servicio. La UI no la lee: le pide el ID
/// y la contraseña al servicio por el pipe/socket, así hay un solo ID por equipo.
pub fn service_identity_path() -> PathBuf {
    #[cfg(windows)]
    let name = "device_identity.dpapi";
    #[cfg(not(windows))]
    let name = "device_identity.key";
    data_dir().join(name)
}

pub fn service_config_path() -> PathBuf {
    data_dir().join("service.json")
}

/// Lo que el servicio necesita saber del usuario que lo instaló.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ServiceConfig {
    pub server_url: String,
    #[serde(default)]
    pub owner_email: String,
}

impl ServiceConfig {
    pub fn load() -> Option<Self> {
        let raw = std::fs::read(service_config_path()).ok()?;
        serde_json::from_slice(&raw).ok()
    }
}

/// Este exe corre desde la carpeta de instalación.
pub fn running_installed() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let a = exe.to_string_lossy().to_ascii_lowercase();
    let b = installed_exe().to_string_lossy().to_ascii_lowercase();
    a == b
}

/// Pedidos de la UI al servicio (una línea JSON por conexión, una respuesta).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum PipeRequest {
    Status,
    /// Nueva contraseña aleatoria.
    Rotate,
    /// Fija (Some) o borra (None) la contraseña personal del equipo.
    PersonalPassword { password: Option<String> },
    /// Buscar, verificar e instalar la versión nueva (la descarga y la firma las valida el servicio).
    Update,
    /// La persona frente al equipo aceptó o rechazó el pedido de conexión `pending_consent`.
    Consent { session_id: Uuid, accept: bool },
    /// Ctrl+Alt+Supr real para la sesión en curso (lo genera el servicio: Windows no lo
    /// acepta de otros procesos).
    SecureAttention,
    /// Dejar este equipo a nombre de la cuenta que inició sesión en la app (el servicio
    /// tiene el token del equipo; la app le pasa la sesión del usuario).
    ClaimOwner { user_token: String },
    /// Registros de conexión y rendimiento de la app o del ayudante de sesión: solo el servicio
    /// está conectado al servidor y los puede mandar.
    Telemetry { groups: Vec<(String, Vec<String>)> },
    /// El ayudante de sesión recibió una conexión invertida para que la abra la app del usuario.
    /// `key` es la que el servicio le dio al lanzarlo: ningún otro programa puede ofrecer una.
    SwitchOffer { offer: agentdesk_protocol::SwitchOffer, key: String },
    /// La app va a abrir la conexión invertida `pending_switch`.
    SwitchClaim { session_id: Uuid },
    /// Cortar la sesión entrante `session_id` (la app terminó una conexión invertida).
    EndIncoming { session_id: Uuid },
}

/// Tope de un pedido por el pipe (los registros juntan hasta unos 600 renglones).
pub const PIPE_MAX_REQUEST: u64 = 1024 * 1024;

/// Hay una sesión entrante atendida por el servicio (lo actualiza el sondeo de cada 2 s).
static SERVICE_IN_SESSION: AtomicBool = AtomicBool::new(false);

pub fn service_in_session() -> bool {
    SERVICE_IN_SESSION.load(std::sync::atomic::Ordering::Relaxed)
}

/// Le pasa al servicio los registros juntados en este proceso; si no los toma, quedan para el
/// próximo intento.
pub fn forward_telemetry() {
    use agentdesk_protocol::telemetry::{drain_for_server, enqueue};
    let groups = drain_for_server();
    if groups.is_empty() {
        return;
    }
    let delivered = pipe_call(&PipeRequest::Telemetry { groups: groups.clone() })
        .is_ok_and(|st| st.message.as_deref() == Some(TELEMETRY_OK));
    if !delivered {
        enqueue(groups);
    }
}

const TELEMETRY_OK: &str = "telemetry";

pub fn take_telemetry(groups: Vec<(String, Vec<String>)>) -> PipeStatus {
    use agentdesk_protocol::telemetry::{enqueue, sanitize};
    enqueue(sanitize(groups));
    PipeStatus { message: Some(TELEMETRY_OK.into()), ..Default::default() }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PipeStatus {
    pub device_id: Option<Uuid>,
    pub connection_id: String,
    pub password: String,
    pub status: String,
    pub in_session: bool,
    pub version: String,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    /// Conexión que espera que el usuario acepte (la UI muestra la ventana y contesta con
    /// `PipeRequest::Consent`).
    #[serde(default)]
    pub pending_consent: Option<crate::host::ConsentRequest>,
    /// Conexión invertida que la app tiene que abrir (la toma con `PipeRequest::SwitchClaim`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_switch: Option<agentdesk_protocol::SwitchOffer>,
}

/// Cliente del pipe (bloqueante). `None` si el servicio no está o no responde.
#[cfg(windows)]
pub fn pipe_call(req: &PipeRequest) -> Result<PipeStatus, String> {
    use std::io::{BufRead, BufReader, Write};
    let mut last_err = String::new();
    for _ in 0..5 {
        match std::fs::OpenOptions::new().read(true).write(true).open(PIPE_NAME) {
            Ok(mut f) => {
                let mut line = serde_json::to_string(req).map_err(|e| e.to_string())?;
                line.push('\n');
                f.write_all(line.as_bytes()).map_err(|e| e.to_string())?;
                let mut resp = String::new();
                BufReader::new(f).read_line(&mut resp).map_err(|e| e.to_string())?;
                return serde_json::from_str(resp.trim()).map_err(|e| e.to_string());
            }
            // ERROR_PIPE_BUSY (231): todas las instancias ocupadas, reintentar.
            Err(e) if e.raw_os_error() == Some(231) => {
                last_err = e.to_string();
                std::thread::sleep(std::time::Duration::from_millis(150));
            }
            Err(e) => return Err(e.to_string()),
        }
    }
    Err(last_err)
}

#[cfg(unix)]
pub fn pipe_call(req: &PipeRequest) -> Result<PipeStatus, String> {
    unix_ipc::pipe_call(req)
}

#[cfg(not(any(windows, unix)))]
pub fn pipe_call(_req: &PipeRequest) -> Result<PipeStatus, String> {
    Err("no soportado".into())
}

/// El servicio está instalado en este equipo (aunque esté detenido).
#[cfg(windows)]
pub fn service_installed() -> bool {
    use windows_service::service::ServiceAccess;
    use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
    let Ok(mgr) = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT) else {
        return false;
    };
    mgr.open_service(SERVICE_NAME, ServiceAccess::QUERY_STATUS).is_ok()
}

#[cfg(unix)]
pub fn service_installed() -> bool {
    unix_ipc::service_installed()
}

#[cfg(not(any(windows, unix)))]
pub fn service_installed() -> bool {
    false
}

/// La UI no debe abrir su propio host: el servicio es el host del equipo.
pub fn ui_should_use_service() -> bool {
    (cfg!(windows) || cfg!(unix)) && !in_service() && service_installed()
}

pub fn console_session_id() -> Option<u32> {
    #[cfg(windows)]
    {
        use windows::Win32::System::RemoteDesktop::WTSGetActiveConsoleSessionId;
        let id = unsafe { WTSGetActiveConsoleSessionId() };
        (id != u32::MAX).then_some(id)
    }
    #[cfg(not(windows))]
    None
}

#[cfg(windows)]
mod rdp;

pub fn windows_sessions() -> Vec<agentdesk_protocol::WindowsSession> {
    #[cfg(windows)]
    return rdp::list();
    #[cfg(not(windows))]
    Vec::new()
}

/// Sesión entrante: en el servicio se delega al ayudante en el escritorio del usuario; en la
/// UI portable corre dentro del proceso como siempre.
pub async fn run_session(
    caller_name: String,
    relay_url: String,
    allow_control: bool,
    local_label: String,
    windows_console_session: Option<u32>,
    windows_rdp_session: Option<agentdesk_protocol::WindowsSessionKey>,
    tx: std::sync::mpsc::Sender<crate::host::HostEvent>,
    stop_rx: tokio::sync::watch::Receiver<bool>,
    chat_rx: tokio::sync::mpsc::UnboundedReceiver<crate::session_panel::PanelCommand>,
) -> anyhow::Result<()> {
    #[cfg(windows)]
    if in_service() {
        let _ = chat_rx;
        return helper::run_helper_session(
            caller_name, relay_url, allow_control, local_label, windows_console_session, windows_rdp_session, tx, stop_rx,
        ).await;
    }
    let _ = (caller_name, windows_console_session, windows_rdp_session);
    crate::host::run_incoming_host_session(relay_url, allow_control, local_label, tx, stop_rx, chat_rx).await
}

/// La UI contesta un pedido de confirmación: al host de este mismo proceso si es suyo o, si
/// no, al servicio instalado.
pub fn answer_consent(session_id: Uuid, accept: bool) {
    if crate::host::answer_consent(session_id, accept) {
        return;
    }
    std::thread::spawn(move || {
        let _ = pipe_call(&PipeRequest::Consent { session_id, accept });
    });
}

/// Clave que el servicio le pasó a este ayudante de sesión (solo en ese proceso).
#[cfg(windows)]
pub static HELPER_KEY: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// El host recibió una conexión invertida: se la pasa a la app del usuario (la de este proceso,
/// o la que habla con el servicio) y dice si la abrió. Nunca se abre en el ayudante, que corre
/// como SYSTEM.
pub async fn deliver_switch(
    offer: agentdesk_protocol::SwitchOffer,
    tx: &std::sync::mpsc::Sender<crate::host::HostEvent>,
) -> bool {
    #[cfg(windows)]
    if let Some(key) = HELPER_KEY.get().cloned() {
        return tokio::task::spawn_blocking(move || pipe_call(&PipeRequest::SwitchOffer { offer, key }))
            .await
            .is_ok_and(|r| r.is_ok_and(|st| st.error.is_none()));
    }
    crate::host::offer_switch(offer, Some(tx), crate::host::SWITCH_CLAIM_TIMEOUT).await
}

/// La app toma la conexión invertida del host de este proceso o, si no, la del servicio
/// (bloqueante).
pub fn claim_switch(session_id: Uuid) -> bool {
    crate::host::claim_switch(session_id)
        || (ui_should_use_service()
            && pipe_call(&PipeRequest::SwitchClaim { session_id }).is_ok_and(|st| st.error.is_none()))
}

/// Sesión entrante que atiende el servicio, para que la app la pueda cortar.
static INCOMING: std::sync::Mutex<Option<(Uuid, tokio::sync::watch::Sender<bool>)>> = std::sync::Mutex::new(None);

fn set_incoming(session: Option<(Uuid, tokio::sync::watch::Sender<bool>)>) {
    *INCOMING.lock().unwrap_or_else(|e| e.into_inner()) = session;
}

fn end_incoming(session_id: Uuid) -> bool {
    let g = INCOMING.lock().unwrap_or_else(|e| e.into_inner());
    g.as_ref().is_some_and(|(id, stop)| *id == session_id && stop.send(true).is_ok())
}

/// UI con el servicio instalado: en lugar de abrir su propio host, le pregunta al servicio el
/// ID, la contraseña y el estado cada 2 s y los publica como `HostEvent` (misma pantalla).
pub fn start_service_poller(
    tx: std::sync::mpsc::Sender<crate::host::HostEvent>,
) -> tokio::sync::watch::Sender<bool> {
    use crate::host::HostEvent;
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    std::thread::spawn(move || {
        let mut last: Option<PipeStatus> = None;
        let mut failures = 0u32;
        agentdesk_protocol::telemetry::enable_forwarding();
        let mut telemetry_at = std::time::Instant::now();
        while !*stop_rx.borrow() {
            if telemetry_at.elapsed() >= std::time::Duration::from_secs(15) {
                telemetry_at = std::time::Instant::now();
                forward_telemetry();
            }
            match pipe_call(&PipeRequest::Status) {
                Ok(st) => {
                    failures = 0;
                    SERVICE_IN_SESSION.store(st.in_session, std::sync::atomic::Ordering::Relaxed);
                    if last.as_ref() != Some(&st) {
                        if let Some(did) = st.device_id {
                            let changed_ids = last.as_ref().map_or(true, |l| {
                                l.device_id != st.device_id || l.connection_id != st.connection_id || l.password != st.password
                            });
                            if changed_ids && !st.connection_id.is_empty() {
                                let _ = tx.send(HostEvent::Registered {
                                    device_id: did,
                                    connection_id: st.connection_id.clone(),
                                    device_token: String::new(),
                                    password: st.password.clone(),
                                });
                            }
                        }
                        let prev_consent = last.as_ref().and_then(|l| l.pending_consent.clone());
                        if st.pending_consent != prev_consent {
                            if let Some(prev) = prev_consent {
                                let _ = tx.send(HostEvent::ConsentClosed(prev.session_id));
                            }
                            if let Some(req) = st.pending_consent.clone() {
                                let _ = tx.send(HostEvent::ConsentRequested(req));
                            }
                        }
                        if st.pending_switch != last.as_ref().and_then(|l| l.pending_switch.clone()) {
                            if let Some(offer) = st.pending_switch.clone() {
                                let _ = tx.send(HostEvent::SwitchRequested(offer));
                            }
                        }
                        let _ = tx.send(HostEvent::Status(format!("{} · servicio", st.status)));
                        last = Some(st);
                    }
                }
                Err(e) => {
                    failures += 1;
                    if failures == 3 {
                        let _ = tx.send(HostEvent::Status(format!(
                            "El servicio AgentDesk no responde ({e}). Reintentando…{}",
                            if cfg!(windows) { " Si sigue así, usá «Reparar» en Ajustes → General y Windows." } else { "" }
                        )));
                        last = None;
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
    });
    stop_tx
}

/// Instalación en curso desde la UI (botón deshabilitado).
pub static INSTALL_BUSY: AtomicBool = AtomicBool::new(false);

/// `service_installed()` cacheado 3 s (se consulta al dibujar Ajustes).
pub fn service_installed_cached() -> bool {
    use std::sync::Mutex;
    static CACHE: Mutex<Option<(std::time::Instant, bool)>> = Mutex::new(None);
    let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((t, v)) = *g {
        if t.elapsed() < std::time::Duration::from_secs(3) {
            return v;
        }
    }
    let v = service_installed();
    *g = Some((std::time::Instant::now(), v));
    v
}

/// Instalar en este equipo (Ajustes y doble clic del setup). Se puede apagar con
/// AGENTDESK_INSTALLER=0.
pub fn installer_enabled() -> bool {
    cfg!(any(windows, target_os = "linux")) && !std::env::var("AGENTDESK_INSTALLER").is_ok_and(|v| v == "0")
}

#[cfg(test)]
mod telemetry_tests {
    use super::*;

    #[test]
    fn only_the_named_incoming_session_is_ended() {
        let (tx, rx) = tokio::sync::watch::channel(false);
        set_incoming(Some((Uuid::from_u128(1), tx)));
        assert!(!end_incoming(Uuid::from_u128(2)));
        assert!(!*rx.borrow());
        assert!(end_incoming(Uuid::from_u128(1)));
        assert!(*rx.borrow());
        set_incoming(None);
        assert!(!end_incoming(Uuid::from_u128(1)));
    }

    /// Lo que arma la app llega a la cola del servicio tal cual pasa por el pipe (una línea).
    #[test]
    fn records_reach_the_service_queue() {
        let req = PipeRequest::Telemetry { groups: vec![("perf".into(), vec!["{\"rx\":1}\nx".into()]), ("otro".into(), vec!["no".into()])] };
        let line = serde_json::to_string(&req).unwrap();
        assert!(!line.contains('\n'));
        agentdesk_protocol::telemetry::enable_forwarding();
        let Ok(PipeRequest::Telemetry { groups }) = serde_json::from_str(&line) else { panic!("pedido") };
        assert_eq!(take_telemetry(groups).message.as_deref(), Some(TELEMETRY_OK));
        let got = agentdesk_protocol::telemetry::drain_for_server();
        assert!(got.iter().any(|(r, l)| r == "perf" && l.iter().any(|x| x.contains("rx"))));
        assert!(got.iter().all(|(r, _)| r != "otro"));
    }
}
