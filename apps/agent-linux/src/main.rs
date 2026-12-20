//! Agente AgentDesk para servidores Linux.
//!
//! Sin pantalla: se registra como equipo `kind = "server"`, mantiene el canal
//! `/ws/agent`, responde diagnósticos (inventario, métricas, servicios, logs),
//! ejecuta comandos aprobados y abre túneles SSH por el relay (`OpenTunnel`):
//! se une como "host" y copia bytes entre el relay y 127.0.0.1:22.
//!
//! Archivos (todos solo root): /etc/agentdesk/agent.json (credenciales del
//! equipo) y /etc/agentdesk/agent-identity.key (clave ed25519).

mod menu;
mod proxmox;

use agentdesk_identity::DeviceIdentity;
use agentdesk_protocol::{AgentToServerMessage, EnrollDeviceRequest, EnrollDeviceResponse, ServerToAgentMessage};
use anyhow::{bail, Context};
use clap::{Parser, Subcommand};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

#[derive(Parser)]
#[command(name = "agentdesk-agent", version, about = "Agente AgentDesk para servidores Linux")]
struct Cli {
    /// Carpeta de configuración.
    #[arg(long, default_value = "/etc/agentdesk", global = true)]
    dir: PathBuf,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Da de alta este servidor en AgentDesk (con token entra directo a un grupo).
    Enroll {
        #[arg(long)]
        server: String,
        #[arg(long, conflicts_with = "token_file")]
        token: Option<String>,
        #[arg(long)]
        token_file: Option<PathBuf>,
        /// Sin token: lee la contraseña de acceso de stdin (vacía = se genera una).
        #[arg(long)]
        password_stdin: bool,
    },
    /// Corre el agente (lo usa el servicio systemd).
    Run,
    /// Muestra el servidor y el ID de este equipo (alias: `id`).
    #[command(alias = "id")]
    Status,
    /// Fija (o quita) la contraseña de acceso de este servidor. Sin opciones la pide.
    Password {
        /// Leer la contraseña de la entrada estándar (para scripts).
        #[arg(long)]
        stdin: bool,
        /// Quitar la contraseña.
        #[arg(long, conflicts_with = "stdin")]
        clear: bool,
    },
    /// Actualiza el agente a la versión que publica el servidor.
    Update,
    /// Muestra o cambia qué tareas automáticas acepta este servidor.
    Tasks {
        /// signed (solo firmadas por un admin, por defecto) | all | off
        #[arg(long)]
        policy: Option<String>,
        /// Olvidar los firmantes (si se perdió la clave del admin).
        #[arg(long)]
        reset_signers: bool,
    },
    /// Imprime un diagnóstico en JSON (inventory, metrics, proxmox…), para revisar a mano.
    #[command(hide = true)]
    Diag { kind: String },
    /// Desinstala el agente de este servidor (servicio, binario y configuración).
    Uninstall {
        /// No pedir confirmación.
        #[arg(long, short = 'y')]
        yes: bool,
    },
}

fn default_true() -> bool {
    true
}
fn default_ssh_port() -> u16 {
    22
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct AgentConfig {
    server_url: String,
    device_id: Option<Uuid>,
    device_token: Option<String>,
    public_code: Option<String>,
    /// Permite abrir SSH desde AgentDesk (túnel a 127.0.0.1:ssh_port).
    #[serde(default = "default_true")]
    allow_ssh: bool,
    #[serde(default = "default_ssh_port")]
    ssh_port: u16,
    /// Se actualiza solo cuando el servidor publica una versión nueva.
    #[serde(default = "default_true")]
    auto_update: bool,
    /// Se fijó una contraseña de acceso desde este agente.
    #[serde(default)]
    has_password: bool,
}

impl AgentConfig {
    fn path(dir: &Path) -> PathBuf {
        dir.join("agent.json")
    }

    fn load(dir: &Path) -> anyhow::Result<Self> {
        let raw = match std::fs::read_to_string(Self::path(dir)) {
            Ok(r) => r,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                bail!("sin permiso para leer {}: ejecutalo con sudo", Self::path(dir).display())
            }
            Err(_) => bail!("este servidor no tiene el agente dado de alta (no hay {})", Self::path(dir).display()),
        };
        Ok(serde_json::from_str(&raw)?)
    }

    fn save(&self, dir: &Path) -> anyhow::Result<()> {
        std::fs::create_dir_all(dir)?;
        let p = Self::path(dir);
        let tmp = p.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        restrict(&tmp);
        std::fs::rename(&tmp, &p)?;
        Ok(())
    }
}

/// Deja un archivo legible solo por su dueño (root).
fn restrict(p: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = p;
}

fn normalize_server_url(raw: &str) -> String {
    let t = raw.trim().trim_end_matches('/');
    if t.starts_with("http://") || t.starts_with("https://") {
        t.to_string()
    } else {
        format!("https://{t}")
    }
}

fn ws_base(server: &str) -> String {
    if let Some(rest) = server.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = server.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        server.to_string()
    }
}

/// "Ubuntu 24.04.1 LTS" (de /etc/os-release) o "Linux <kernel>".
fn os_pretty_name() -> String {
    if let Ok(s) = std::fs::read_to_string("/etc/os-release") {
        for line in s.lines() {
            if let Some(v) = line.strip_prefix("PRETTY_NAME=") {
                let v = v.trim().trim_matches('"');
                if !v.is_empty() {
                    return if v.to_ascii_lowercase().contains("linux") { v.to_string() } else { format!("{v} (Linux)") };
                }
            }
        }
    }
    "Linux".to_string()
}

fn host_name() -> String {
    hostname::get()
        .ok()
        .and_then(|s| s.into_string().ok())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "servidor-linux".into())
}

/// MACs (para Wake-on-LAN desde otros equipos) e IPv4 de la LAN.
fn lan_info() -> (Vec<String>, Vec<String>) {
    let mut macs = Vec::new();
    if let Ok(rd) = std::fs::read_dir("/sys/class/net") {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name == "lo" || name.starts_with("docker") || name.starts_with("veth") || name.starts_with("br-") {
                continue;
            }
            if let Ok(mac) = std::fs::read_to_string(e.path().join("address")) {
                let mac = mac.trim().to_ascii_uppercase();
                if !mac.is_empty() && mac != "00:00:00:00:00:00" {
                    macs.push(mac);
                }
            }
        }
    }
    let ips = std::process::Command::new("hostname")
        .arg("-I")
        .output()
        .ok()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .split_whitespace()
                .filter(|ip| ip.contains('.') && !ip.starts_with("127.") && !ip.starts_with("172.17."))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    (macs, ips)
}

fn rss_mb() -> f64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmRSS:"))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|kb| kb.parse::<f64>().ok())
        })
        .map(|kb| kb / 1024.0)
        .unwrap_or(0.0)
}

async fn enroll(dir: &Path, server: &str, token: Option<String>) -> anyhow::Result<()> {
    let server = normalize_server_url(server);
    let identity = DeviceIdentity::load_or_create(&dir.join("agent-identity.key"))?;
    restrict(&dir.join("agent-identity.key"));
    let (mac_addresses, lan_ips) = lan_info();
    let resp = reqwest::Client::new()
        .post(format!("{server}/api/v1/devices/enroll"))
        .json(&EnrollDeviceRequest {
            enrollment_token: token,
            support_code: None,
            ed25519_pubkey: identity.public_key_hex(),
            hostname: host_name(),
            os_name: os_pretty_name(),
            os_arch: std::env::consts::ARCH.to_string(),
            agent_version: env!("CARGO_PKG_VERSION").to_string(),
            kind: "server".into(),
            screen_width: 0,
            screen_height: 0,
            private_mem_mb: rss_mb(),
            mac_addresses,
            lan_ips,
        })
        .send()
        .await
        .context("no pude conectar con el servidor AgentDesk")?;
    if !resp.status().is_success() {
        let code = resp.status();
        let body = resp.text().await.unwrap_or_default();
        bail!("el servidor rechazó el alta ({code}): {body}");
    }
    let r: EnrollDeviceResponse = resp.json().await?;
    let mut cfg = AgentConfig::load(dir).unwrap_or_else(|_| AgentConfig { allow_ssh: true, ssh_port: 22, auto_update: true, ..Default::default() });
    cfg.server_url = server;
    cfg.device_id = Some(r.device_id);
    cfg.device_token = Some(r.device_token);
    cfg.public_code = Some(r.public_code.clone());
    cfg.save(dir)?;
    println!("Alta correcta. ID de este servidor en AgentDesk: {}", r.public_code);
    Ok(())
}

/// Contraseña de acceso legible (sin 0/O ni 1/l) para mostrar al instalar.
fn random_password(len: usize) -> anyhow::Result<String> {
    const ABC: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut buf = vec![0u8; len];
    std::io::Read::read_exact(&mut std::fs::File::open("/dev/urandom")?, &mut buf)?;
    Ok(buf.iter().map(|b| ABC[*b as usize % ABC.len()] as char).collect())
}

fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Alta sin token (`curl … | sudo sh`): se registra como cualquier equipo, probando que
/// tiene la clave privada, y queda sin grupo hasta que un técnico lo agrega por ID y
/// contraseña. La contraseña de acceso es la fija del equipo; si no viene, se genera.
async fn register_open(dir: &Path, server: &str, password: Option<String>) -> anyhow::Result<()> {
    let server = normalize_server_url(server);
    let password = match password {
        Some(p) if p.chars().count() < 8 => bail!("la contraseña necesita al menos 8 caracteres"),
        Some(p) => p,
        None => random_password(8)?,
    };
    let identity = DeviceIdentity::load_or_create(&dir.join("agent-identity.key"))?;
    restrict(&dir.join("agent-identity.key"));
    let (mac_addresses, lan_ips) = lan_info();
    let signed_at_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default();
    let signature = hex_lower(&identity.sign(
        agentdesk_protocol::register_proof_message(&identity.public_key_hex(), signed_at_ms).as_bytes(),
    ));
    let resp = reqwest::Client::new()
        .post(format!("{server}/api/v1/clients/register"))
        .json(&agentdesk_protocol::QuickRegisterRequest {
            ed25519_pubkey: identity.public_key_hex(),
            hostname: host_name(),
            os_name: os_pretty_name(),
            os_arch: std::env::consts::ARCH.to_string(),
            agent_version: env!("CARGO_PKG_VERSION").to_string(),
            screen_width: 0,
            screen_height: 0,
            private_mem_mb: rss_mb(),
            // La de un solo uso no se usa en servidores: se fija una larga que nadie ve.
            access_password: random_password(24)?,
            owner_email: None,
            personal_password: Some(password.clone()),
            mac_addresses,
            lan_ips,
            signed_at_ms,
            signature,
            client_kind: Some("server".into()),
        })
        .send()
        .await
        .context("no pude conectar con el servidor AgentDesk")?;
    if !resp.status().is_success() {
        let code = resp.status();
        let body = resp.text().await.unwrap_or_default();
        bail!("el servidor rechazó el alta ({code}): {body}");
    }
    let r: agentdesk_protocol::QuickRegisterResponse = resp.json().await?;
    let mut cfg = AgentConfig::load(dir).unwrap_or_else(|_| AgentConfig { allow_ssh: true, ssh_port: 22, auto_update: true, ..Default::default() });
    cfg.server_url = server;
    cfg.device_id = Some(r.device_id);
    cfg.device_token = Some(r.device_token);
    cfg.public_code = Some(r.connection_id.clone());
    cfg.has_password = true;
    cfg.save(dir)?;
    println!("ID={}", r.connection_id);
    println!("PASSWORD={password}");
    Ok(())
}

fn run_diagnostic(kind: &str) -> serde_json::Value {
    match kind {
        "inventory" => agentdesk_rmm::collect_inventory(),
        "metrics" => agentdesk_rmm::collect_metrics(),
        "services" => agentdesk_rmm::collect_services(),
        "events" | "logs" => agentdesk_rmm::collect_logs(),
        "health" => agentdesk_rmm::collect_health(),
        "live" => agentdesk_rmm::collect_live(),
        "preventive" => agentdesk_rmm::collect_preventive(),
        "resources" => agentdesk_rmm::collect_hardware_resources(),
        "proxmox" => proxmox::report(),
        _ => serde_json::json!({
            "inventory": agentdesk_rmm::collect_inventory(),
            "metrics": agentdesk_rmm::collect_metrics(),
            "services": agentdesk_rmm::collect_services(),
            "logs": agentdesk_rmm::collect_logs(),
        }),
    }
}

/// Copia bytes entre 127.0.0.1:`port` y el relay hasta que una punta cierre.
async fn run_tunnel(url: String, port: u16) -> anyhow::Result<()> {
    let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .with_context(|| format!("no hay nada escuchando en 127.0.0.1:{port}"))?;
    let _ = tcp.set_nodelay(true);
    let (ws, _) = ws_connect(url.as_str()).await.context("relay")?;
    let (mut wtx, mut wrx) = ws.split();
    let (mut tr, mut tw) = tcp.into_split();
    let up = async move {
        let mut buf = vec![0u8; 32 * 1024];
        loop {
            let n = tr.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            wtx.send(Message::Binary(buf[..n].to_vec().into())).await?;
        }
        let _ = wtx.send(Message::Close(None)).await;
        anyhow::Ok(())
    };
    let down = async move {
        while let Some(msg) = wrx.next().await {
            match msg? {
                Message::Binary(b) => tw.write_all(&b).await?,
                Message::Close(_) => break,
                _ => {}
            }
        }
        let _ = tw.shutdown().await;
        anyhow::Ok(())
    };
    tokio::select! {
        r = up => r?,
        r = down => r?,
    }
    Ok(())
}

async fn handle(
    msg: ServerToAgentMessage,
    cfg: &AgentConfig,
    dir: &Path,
    tx: &mpsc::UnboundedSender<AgentToServerMessage>,
    proxy_tunnels: &Arc<Mutex<HashMap<Uuid, watch::Sender<bool>>>>,
) {
    match msg {
        ServerToAgentMessage::RunTask { request_id, payload, signature, chain, params, timeout_secs } => {
            let (tx, dir) = (tx.clone(), dir.to_path_buf());
            tokio::spawn(async move {
                tracing::info!(%request_id, task = %payload.name, "tarea automática");
                let rep = tokio::task::spawn_blocking(move || {
                    agentdesk_rmm::tasks::handle_run_task(
                        Some(&dir),
                        request_id,
                        &payload,
                        signature.as_ref(),
                        &chain,
                        &params,
                        timeout_secs,
                    )
                })
                .await;
                if let Ok(rep) = rep {
                    let _ = tx.send(rep);
                }
            });
        }
        ServerToAgentMessage::Welcome { public_code, .. } => {
            tracing::info!(%public_code, "conectado al canal de control");
        }
        ServerToAgentMessage::IncomingSession { session_id, .. } => {
            let _ = tx.send(AgentToServerMessage::SessionConsentResult {
                session_id,
                accepted: false,
                reason: Some("Servidor Linux sin escritorio: usá el botón SSH".into()),
            });
        }
        ServerToAgentMessage::TerminateSession { session_id, .. } => {
            if let Some(stop) = proxy_tunnels.lock().ok().and_then(|mut m| m.remove(&session_id)) {
                let _ = stop.send(true);
            }
        }
        ServerToAgentMessage::RunDiagnostic { request_id, kind } => {
            let tx = tx.clone();
            tokio::spawn(async move {
                let res = tokio::task::spawn_blocking(move || run_diagnostic(&kind)).await;
                let (ok, data, error) = match res {
                    Ok(d) => (true, d, None),
                    Err(e) => (false, serde_json::json!({}), Some(e.to_string())),
                };
                let _ = tx.send(AgentToServerMessage::DiagnosticResult {
                    request_id,
                    ok,
                    data,
                    screenshot_jpeg_b64: None,
                    error,
                });
            });
        }
        ServerToAgentMessage::RunCommand { request_id, shell, command, timeout_secs } => {
            let tx = tx.clone();
            tokio::spawn(async move {
                tracing::info!(%request_id, "ejecutando comando aprobado");
                let r = tokio::task::spawn_blocking(move || {
                    agentdesk_rmm::execute_shell_command(&shell, &command, timeout_secs)
                })
                .await;
                let r = r.unwrap_or_else(|e| agentdesk_rmm::CommandExecResult {
                    ok: false,
                    exit_code: -1,
                    stdout: String::new(),
                    stderr: e.to_string(),
                    duration_ms: 0,
                });
                let _ = tx.send(AgentToServerMessage::CommandResult {
                    request_id,
                    ok: r.ok,
                    exit_code: r.exit_code,
                    stdout: r.stdout,
                    stderr: r.stderr,
                    duration_ms: r.duration_ms,
                });
            });
        }
        ServerToAgentMessage::SendWakeOnLan { request_id, .. } => {
            let _ = tx.send(AgentToServerMessage::WolResult {
                request_id,
                ok: false,
                sent_count: 0,
                detail: "el agente Linux todavía no envía Wake-on-LAN".into(),
            });
        }
        ServerToAgentMessage::OpenTunnel { session_id, relay_path, host_relay_token, target_port } => {
            if !cfg.allow_ssh || target_port != cfg.ssh_port {
                tracing::warn!(%session_id, target_port, "túnel rechazado (SSH deshabilitado o puerto no permitido)");
                return;
            }
            let url = format!("{}{}?role=host&token={}", ws_base(&cfg.server_url), relay_path, host_relay_token);
            tokio::spawn(async move {
                tracing::info!(%session_id, "túnel SSH abierto");
                match run_tunnel(url, target_port).await {
                    Ok(()) => tracing::info!(%session_id, "túnel SSH cerrado"),
                    Err(e) => tracing::warn!(%session_id, error = %e, "túnel SSH con error"),
                }
            });
        }
        ServerToAgentMessage::OpenProxyTunnel {
            session_id,
            relay_path,
            host_relay_token,
            target_host,
            target_port,
        } => {
            let url = format!("{}{}?role=host&token={}", ws_base(&cfg.server_url), relay_path, host_relay_token);
            let (stop_tx, stop_rx) = watch::channel(false);
            if let Ok(mut map) = proxy_tunnels.lock() {
                map.insert(session_id, stop_tx);
            }
            let tunnels = proxy_tunnels.clone();
            tokio::spawn(async move {
                tracing::info!(%session_id, %target_host, target_port, "túnel proxy E2EE abierto");
                if let Err(e) = agentdesk_transport::proxy::run_proxy_host(&url, target_host, target_port, stop_rx).await {
                    tracing::warn!(%session_id, error = %e, "túnel proxy E2EE con error");
                } else {
                    tracing::info!(%session_id, "túnel proxy E2EE cerrado");
                }
                if let Ok(mut map) = tunnels.lock() {
                    map.remove(&session_id);
                }
            });
        }
    }
}

/// Versión que publica el servidor (línea VERSION="x" del instalador).
async fn server_agent_version(server: &str) -> Option<String> {
    let txt = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .ok()?
        .get(format!("{server}/dist/install-agent.sh"))
        .send()
        .await
        .ok()?
        .text()
        .await
        .ok()?;
    parse_script_version(&txt)
}

fn parse_script_version(script: &str) -> Option<String> {
    script
        .lines()
        .find_map(|l| l.trim().strip_prefix("VERSION=\""))
        .map(|v| v.trim_end_matches('"').to_string())
        .filter(|v| !v.is_empty() && !v.contains("__"))
}

/// Clave pública de releases (la misma con la que se firman los manifiestos del cliente).
const RELEASE_PUBKEY_HEX: &str = "64299d5e222291646ab16c088d14553d205086b046ac7695ac5a74ccf766c249";
const MAX_AGENT_BYTES: usize = 128 * 1024 * 1024;

/// 0.3.3: actualización verificada. Ya no se corre `curl | sh` como root: se baja el índice
/// firmado (`SHA256SUMS.json`), se comprueba la firma con la clave de releases, se baja el
/// binario y solo si el SHA-256 coincide reemplaza al actual. Después hay que reiniciar el
/// servicio (systemd lo levanta solo si el proceso termina: `Restart=always`).
async fn verified_self_update(server: &str, version: &str) -> anyhow::Result<()> {
    use agentdesk_identity::release::SignedSums;
    let http = reqwest::Client::builder().timeout(Duration::from_secs(120)).build()?;
    let file = format!("agentdesk-agent-v{version}-linux-x64");
    let idx: SignedSums = http
        .get(format!("{server}/downloads/SHA256SUMS.json"))
        .send()
        .await?
        .error_for_status()
        .map_err(|e| anyhow::anyhow!("el servidor no publica el índice firmado: {e}"))?
        .json()
        .await?;
    let sums = idx.verify(RELEASE_PUBKEY_HEX).map_err(|e| anyhow::anyhow!("índice de descargas con firma inválida: {e}"))?;
    let entry = sums
        .files
        .iter()
        .find(|f| f.filename == file)
        .ok_or_else(|| anyhow::anyhow!("{file} no está en el índice firmado"))?;
    let bytes = http.get(format!("{server}/dist/agent/{file}")).send().await?.error_for_status()?.bytes().await?;
    if bytes.is_empty() || bytes.len() > MAX_AGENT_BYTES {
        bail!("tamaño del binario inválido");
    }
    if entry.size_bytes != 0 && entry.size_bytes != bytes.len() as u64 {
        bail!("el tamaño no coincide con el índice firmado");
    }
    let got = agentdesk_identity::sha256_hex(&bytes);
    if !got.eq_ignore_ascii_case(entry.sha256.trim()) {
        bail!("el binario descargado no coincide con el firmado (sha256 {got})");
    }
    let exe = std::env::current_exe()?;
    let tmp = exe.with_extension("new");
    std::fs::write(&tmp, &bytes)?;
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
    }
    std::fs::rename(&tmp, &exe)?;
    tracing::info!(version, "agente actualizado (firma y sha256 verificados)");
    Ok(())
}

/// Reinicia el servicio unos segundos después, fuera de este proceso: si lo pidió el propio
/// agente (actualización a pedido desde la consola), primero alcanza a responder.
fn restart_service() {
    let delayed = std::process::Command::new("systemd-run")
        .args(["--on-active=3", "--unit", "agentdesk-agent-restart", "--collect", "--quiet", "systemctl", "restart", "agentdesk-agent"])
        .status()
        .is_ok_and(|s| s.success());
    if !delayed {
        let _ = std::process::Command::new("systemctl").args(["restart", "--no-block", "agentdesk-agent"]).status();
    }
}

/// Auto-actualización: al minuto de arrancar y cada 6 h compara con el servidor.
fn spawn_auto_update(server: String) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(60)).await;
        loop {
            if let Some(v) = server_agent_version(&server).await {
                if v != env!("CARGO_PKG_VERSION") {
                    tracing::info!(nueva = %v, actual = env!("CARGO_PKG_VERSION"), "actualizando el agente");
                    match verified_self_update(&server, &v).await {
                        // El servicio se reinicia solo al terminar el proceso (Restart=always).
                        Ok(()) => std::process::exit(0),
                        Err(e) => tracing::warn!(error = %e, "actualización rechazada"),
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(6 * 3600)).await;
        }
    });
}

fn uninstall(dir: &Path) -> anyhow::Result<()> {
    let sh = |c: &str| {
        let _ = std::process::Command::new("sh").args(["-c", c]).status();
    };
    sh("systemctl disable --now agentdesk-agent >/dev/null 2>&1");
    sh("rm -f /etc/systemd/system/agentdesk-agent.service && systemctl daemon-reload");
    for f in ["agent.json", "agent-identity.key", "enroll.token"] {
        let _ = std::fs::remove_file(dir.join(f));
    }
    let _ = std::fs::remove_dir(dir);
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::fs::remove_file(exe);
    }
    let _ = std::fs::remove_file("/usr/local/bin/agentdesk-agent");
    Ok(())
}

async fn set_password(dir: &Path, pw: Option<String>) -> anyhow::Result<()> {
    let cfg = AgentConfig::load(dir)?;
    let (Some(device_id), Some(token)) = (cfg.device_id, cfg.device_token.clone()) else {
        bail!("este servidor no está dado de alta");
    };
    if let Some(p) = &pw {
        if p.chars().count() < 4 {
            bail!("la contraseña necesita al menos 4 caracteres");
        }
    }
    let r = reqwest::Client::new()
        .post(format!("{}/api/v1/clients/personal-password", cfg.server_url))
        .header("x-device-token", token)
        .json(&agentdesk_protocol::SetPersonalPasswordRequest { device_id, personal_password: pw.clone() })
        .send()
        .await
        .context("no pude conectar con el servidor")?;
    if !r.status().is_success() {
        bail!("el servidor rechazó el cambio: {}", r.text().await.unwrap_or_default());
    }
    println!("{}", if pw.is_some() { "Contraseña de acceso fijada." } else { "Contraseña de acceso quitada." });
    let mut cfg = cfg;
    cfg.has_password = pw.is_some();
    let _ = cfg.save(dir);
    Ok(())
}

async fn prompt_and_set_password(dir: &Path) -> anyhow::Result<()> {
    let a = read_secret_line("Contraseña de acceso para este servidor (mín. 4): ")?;
    if a.is_empty() {
        bail!("contraseña vacía: no se cambió nada");
    }
    let b = read_secret_line("Repetila: ")?;
    if a != b {
        bail!("las contraseñas no coinciden");
    }
    set_password(dir, Some(a)).await
}

async fn update_now(dir: &Path) -> anyhow::Result<()> {
    let cfg = AgentConfig::load(dir)?;
    match server_agent_version(&cfg.server_url).await {
        Some(v) if v == env!("CARGO_PKG_VERSION") => {
            println!("Ya tenés la última versión ({v}).");
            Ok(())
        }
        Some(v) => {
            println!("Actualizando de {} a {v} en segundo plano…", env!("CARGO_PKG_VERSION"));
            println!("Si estás conectado por SSH desde AgentDesk, la conexión se corta unos segundos y se reconecta sola.");
            verified_self_update(&cfg.server_url, &v).await?;
            restart_service();
            println!("Listo: firma verificada y servicio reiniciado.");
            Ok(())
        }
        None => bail!("no pude consultar la versión en {}", cfg.server_url),
    }
}

fn read_secret_line(prompt: &str) -> anyhow::Result<String> {
    use std::io::Write;
    // Sin eco cuando hay terminal (stty); si no, lectura normal.
    let tty = std::fs::OpenOptions::new().read(true).write(true).open("/dev/tty");
    let mut out: Box<dyn Write> = match &tty {
        Ok(t) => Box::new(t.try_clone()?),
        Err(_) => Box::new(std::io::stderr()),
    };
    write!(out, "{prompt}")?;
    out.flush()?;
    let _ = std::process::Command::new("stty").arg("-echo").stdin(std::process::Stdio::inherit()).status();
    let mut line = String::new();
    match tty {
        Ok(t) => {
            use std::io::BufRead;
            std::io::BufReader::new(t).read_line(&mut line)?;
        }
        Err(_) => {
            std::io::stdin().read_line(&mut line)?;
        }
    }
    let _ = std::process::Command::new("stty").arg("echo").stdin(std::process::Stdio::inherit()).status();
    writeln!(out)?;
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}

async fn run(dir: &Path) -> anyhow::Result<()> {
    let cfg = AgentConfig::load(dir)?;
    let (Some(device_id), Some(token)) = (cfg.device_id, cfg.device_token.clone()) else {
        bail!("este servidor no está dado de alta: corré el comando de instalación de AgentDesk");
    };
    let url = format!(
        "{}/ws/agent?device_id={device_id}&token={token}&v={}",
        ws_base(&cfg.server_url),
        env!("CARGO_PKG_VERSION")
    );
    tracing::info!(server = %cfg.server_url, code = cfg.public_code.as_deref().unwrap_or("?"), "agente AgentDesk iniciado");
    if cfg.auto_update {
        spawn_auto_update(cfg.server_url.clone());
    }
    let mut backoff = 2u64;
    loop {
        match ws_connect(url.as_str()).await {
            Ok((ws, _)) => {
                backoff = 2;
                let (mut ws_tx, mut ws_rx) = ws.split();
                let (tx, mut rx) = mpsc::unbounded_channel::<AgentToServerMessage>();
                let _ = tx.send(agentdesk_rmm::tasks::policy_report(Some(dir)));
                let _ = tx.send(AgentToServerMessage::Capabilities {
                    features: {
                        let mut f = vec![agentdesk_protocol::CAP_SERVICE_PROXY.to_string()];
                        // El servidor le pide el informe de Proxmox solo a los nodos.
                        if proxmox::available() {
                            f.push("proxmox".to_string());
                        }
                        f
                    },
                });
                let proxy_tunnels: Arc<Mutex<HashMap<Uuid, watch::Sender<bool>>>> = Arc::new(Mutex::new(HashMap::new()));
                let writer = tokio::spawn(async move {
                    while let Some(m) = rx.recv().await {
                        let Ok(txt) = serde_json::to_string(&m) else { continue };
                        if ws_tx.send(Message::Text(txt.into())).await.is_err() {
                            break;
                        }
                    }
                });
                let hb_tx = tx.clone();
                let heartbeat = tokio::spawn(async move {
                    let mut iv = tokio::time::interval(Duration::from_secs(10));
                    loop {
                        iv.tick().await;
                        let (mac_addresses, lan_ips) = tokio::task::spawn_blocking(lan_info).await.unwrap_or_default();
                        if hb_tx
                            .send(AgentToServerMessage::Heartbeat {
                                screen_width: 0,
                                screen_height: 0,
                                private_mem_mb: rss_mb(),
                                mac_addresses,
                                lan_ips,
                                idle_secs: None,
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                });
                while let Some(Ok(msg)) = ws_rx.next().await {
                    match msg {
                        Message::Text(txt) => {
                            if let Ok(m) = serde_json::from_str::<ServerToAgentMessage>(&txt) {
                                handle(m, &cfg, dir, &tx, &proxy_tunnels).await;
                            }
                        }
                        Message::Close(_) => break,
                        _ => {}
                    }
                }
                if let Ok(mut map) = proxy_tunnels.lock() {
                    for (_, stop) in map.drain() {
                        let _ = stop.send(true);
                    }
                }
                heartbeat.abort();
                writer.abort();
                tracing::warn!("canal de control cerrado; reconectando");
            }
            Err(e) => tracing::warn!(error = %e, "no pude conectar con el servidor"),
        }
        tokio::time::sleep(Duration::from_secs(backoff)).await;
        backoff = (backoff * 2).min(60);
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("agentdesk_agent=info")),
        )
        .with_ansi(false)
        .init();
    let cli = Cli::parse();
    let interactive = std::fs::File::open("/dev/tty").is_ok() && std::env::var_os("INVOCATION_ID").is_none();
    let cmd = match cli.cmd {
        Some(c) => c,
        None if interactive => {
            let dir = cli.dir.clone();
            let handle = tokio::runtime::Handle::current();
            return tokio::task::spawn_blocking(move || menu::run_menu(&dir, &handle)).await?;
        }
        None => Cmd::Run,
    };
    match cmd {
        Cmd::Enroll { server, token, token_file, password_stdin } => {
            // Sin token el servidor queda dado de alta sin grupo: se agrega al cliente
            // por ID y contraseña, como cualquier equipo. Con token entra directo al grupo.
            let token = match (token, token_file) {
                (Some(t), _) => Some(t),
                (None, Some(f)) => Some(std::fs::read_to_string(&f).with_context(|| format!("leyendo {}", f.display()))?),
                (None, None) => None,
            }
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
            match token {
                Some(t) => enroll(&cli.dir, &server, Some(t)).await,
                None => {
                    let mut pw = String::new();
                    if password_stdin {
                        std::io::stdin().read_line(&mut pw)?;
                    }
                    let pw = pw.trim_end_matches(['\r', '\n']).to_string();
                    register_open(&cli.dir, &server, if pw.is_empty() { None } else { Some(pw) }).await
                }
            }
        }
        Cmd::Password { stdin, clear } => {
            if clear {
                return set_password(&cli.dir, None).await;
            }
            if stdin {
                let mut l = String::new();
                std::io::stdin().read_line(&mut l)?;
                let pw = l.trim_end_matches(['\r', '\n']).to_string();
                if pw.is_empty() {
                    bail!("contraseña vacía (usá --clear para quitarla)");
                }
                return set_password(&cli.dir, Some(pw)).await;
            }
            prompt_and_set_password(&cli.dir).await
        }
        Cmd::Update => update_now(&cli.dir).await,
        Cmd::Uninstall { yes } => {
            if !yes {
                use std::io::Write;
                print!("¿Desinstalar el agente AgentDesk de este servidor? [s/N] ");
                let _ = std::io::stdout().flush();
                let mut line = String::new();
                let _ = std::io::stdin().read_line(&mut line);
                if !matches!(line.trim().to_ascii_lowercase().as_str(), "s" | "si" | "sí" | "y" | "yes") {
                    println!("Cancelado.");
                    return Ok(());
                }
            }
            let code = AgentConfig::load(&cli.dir).ok().and_then(|c| c.public_code);
            uninstall(&cli.dir)?;
            println!("Agente desinstalado.");
            if let Some(c) = code {
                println!("Si no lo vas a usar más, borrá el equipo {c} desde AgentDesk.");
            }
            Ok(())
        }
        Cmd::Diag { kind } => {
            println!("{}", serde_json::to_string_pretty(&run_diagnostic(&kind))?);
            Ok(())
        }
        Cmd::Status => {
            let cfg = AgentConfig::load(&cli.dir)?;
            println!("Servidor:  {}", cfg.server_url);
            println!("ID:        {}", cfg.public_code.as_deref().unwrap_or("(sin alta)"));
            println!("Sistema:   {}", os_pretty_name());
            println!("SSH:       {}", if cfg.allow_ssh { format!("permitido (puerto {})", cfg.ssh_port) } else { "deshabilitado".into() });
            println!("Versión:   {}{}", env!("CARGO_PKG_VERSION"), if cfg.auto_update { " (se actualiza sola)" } else { "" });
            println!("Servicio:  {}", std::process::Command::new("systemctl").args(["is-active", "agentdesk-agent"]).output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default());
            Ok(())
        }
        Cmd::Run => run(&cli.dir).await,
        Cmd::Tasks { policy, reset_signers } => {
            use agentdesk_rmm::tasks::TaskTrust;
            if let Some(p) = policy.as_deref() {
                TaskTrust::set_policy(&cli.dir, p).map_err(anyhow::Error::msg)?;
            }
            if reset_signers {
                TaskTrust::reset_signers(&cli.dir)?;
                println!("Firmantes olvidados: el próximo firmante de la organización queda como raíz.");
            }
            let t = TaskTrust::load(&cli.dir);
            let pol = match t.policy.as_str() {
                "all" => "todas (cualquier tarea que mande el servidor)",
                "off" => "apagadas",
                _ => "solo tareas firmadas de la biblioteca",
            };
            println!("Tareas:     {pol}");
            for s in &t.signers {
                println!("Firmante:   {} ({}…)", s.name, s.pubkey.chars().take(12).collect::<String>());
            }
            if t.signers.is_empty() {
                println!("Firmantes:  ninguno todavía (el primero que firme queda como raíz)");
            }
            if policy.is_some() {
                let _ = std::process::Command::new("systemctl").args(["restart", "agentdesk-agent"]).status();
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        assert_eq!(normalize_server_url("agentdesk.example.com/"), "https://agentdesk.example.com");
        assert_eq!(ws_base("http://192.168.99.8:8080"), "ws://192.168.99.8:8080");
        assert_eq!(ws_base("https://a.b"), "wss://a.b");
    }

    #[test]
    fn config_defaults_allow_ssh() {
        let c: AgentConfig = serde_json::from_str(r#"{"server_url":"https://x","device_id":null,"device_token":null,"public_code":null}"#).unwrap();
        assert!(c.allow_ssh);
        assert_eq!(c.ssh_port, 22);
        assert!(c.auto_update);
        assert_eq!(parse_script_version("set -eu\nVERSION=\"0.1.20\"\n").as_deref(), Some("0.1.20"));
        assert_eq!(parse_script_version("VERSION=\"__AGENTDESK_VERSION__\""), None);
    }

    #[tokio::test]
    async fn tunnel_pipes_bytes() {
        // Eco TCP local + relay falso (websocket) que reenvía lo que recibe.
        let echo = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = echo.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut s, _) = echo.accept().await.unwrap();
            let mut buf = [0u8; 64];
            let n = s.read(&mut buf).await.unwrap();
            s.write_all(&buf[..n]).await.unwrap();
        });
        let relay = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let raddr = relay.local_addr().unwrap();
        let (got_tx, mut got_rx) = mpsc::unbounded_channel::<Vec<u8>>();
        tokio::spawn(async move {
            let (s, _) = relay.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(s).await.unwrap();
            ws.send(Message::Binary(b"hola".to_vec().into())).await.unwrap();
            while let Some(Ok(m)) = ws.next().await {
                if let Message::Binary(b) = m {
                    got_tx.send(b.to_vec()).unwrap();
                    break;
                }
            }
        });
        let url = format!("ws://{raddr}/ws/relay/x?role=host&token=t");
        tokio::spawn(run_tunnel(url, port));
        let got = tokio::time::timeout(Duration::from_secs(5), got_rx.recv()).await.unwrap().unwrap();
        assert_eq!(got, b"hola");
    }
}

/// 0.3.3: conecta el WebSocket mandando el token en `Authorization: Bearer` en vez de la URL
/// (no queda en logs de proxies). Los servidores desde la 0.3.3 lo leen de ahí.
async fn ws_connect(
    url: &str,
) -> Result<
    (
        tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
        tokio_tungstenite::tungstenite::handshake::client::Response,
    ),
    tokio_tungstenite::tungstenite::Error,
> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let (clean, token) = split_token(url);
    let mut req = clean.as_str().into_client_request()?;
    if let Some(t) = token {
        if let Ok(v) = format!("Bearer {t}").parse() {
            req.headers_mut().insert("authorization", v);
        }
    }
    tokio_tungstenite::connect_async(req).await
}

fn split_token(url: &str) -> (String, Option<String>) {
    let Some((base, query)) = url.split_once('?') else { return (url.to_string(), None) };
    let mut token = None;
    let rest: Vec<&str> = query
        .split('&')
        .filter(|kv| match kv.strip_prefix("token=") {
            Some(t) if token.is_none() => {
                token = Some(t.to_string());
                false
            }
            _ => true,
        })
        .collect();
    let clean = if rest.is_empty() { base.to_string() } else { format!("{base}?{}", rest.join("&")) };
    (clean, token.filter(|t| !t.is_empty()))
}
