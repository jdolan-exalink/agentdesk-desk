use serde::{Deserialize, Serialize};
use std::net::UdpSocket;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeMode {
    OpenVmsLight,
    DraculaDark,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectionHistoryEntry {
    pub connection_id: String,
    pub hostname: String,
    pub last_connected_unix: i64,
    #[serde(default)]
    pub reconnect_token: Option<String>,
    #[serde(default)]
    pub reconnect_expires_unix: Option<i64>,
}

/// A qué se conectó una entrada de «Recientes».
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RecentTarget {
    /// Equipo de la lista del servidor.
    Device { device_id: uuid::Uuid },
    /// ID suelto (QuickSupport u otro equipo que no está en la lista).
    Code { code: String },
    /// Conexión SSH guardada en esta PC.
    Ssh { id: uuid::Uuid },
    /// Conexión RDP guardada en esta PC.
    Rdp { id: uuid::Uuid },
    /// VM o contenedor de un Proxmox registrado en esta PC.
    Pve { entry: uuid::Uuid, vmid: u32 },
}

/// Una conexión de «Recientes».
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecentConn {
    pub target: RecentTarget,
    /// Nombre al conectar (se muestra el actual si el equipo sigue existiendo).
    pub label: String,
    pub at: i64,
}

impl ConnectionHistoryEntry {
    pub fn is_trust_valid(&self, now_unix: i64) -> bool {
        let within_hour = (now_unix - self.last_connected_unix) < 3600;
        let token_ok = self
            .reconnect_token
            .as_deref()
            .map(|s| !s.is_empty())
            .unwrap_or(false)
            && self.reconnect_expires_unix.unwrap_or(0) > now_unix;
        within_hour && token_ok
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct SavedWindowBounds {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default)]
    pub maximized: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopConfig {
    pub server_url: String,
    pub last_email: String,
    pub dark_mode: bool,
    #[serde(default)]
    pub theme: Option<ThemeMode>,
    #[serde(default)]
    pub connection_history: Vec<ConnectionHistoryEntry>,
    #[serde(default)]
    pub owner_email: String,
    #[serde(default)]
    pub personal_password_set: bool,
    #[serde(default)]
    pub start_with_windows: bool,
    #[serde(default)]
    pub window_bounds: Option<SavedWindowBounds>,
    #[serde(default)]
    pub saved_auth_token: Option<String>,
    #[serde(default)]
    pub saved_auth_server_url: Option<String>,
    /// Libreta en vista árbol (carpetas con sus equipos).
    #[serde(default)]
    pub devices_tree: bool,
    /// Contraseña fija de cada equipo (id → base64 cifrado con DPAPI de este usuario).
    #[serde(default)]
    pub device_passwords: std::collections::HashMap<String, String>,
    /// Color de cada carpeta (id del grupo → "#RRGGBB"). Es preferencia de este equipo.
    #[serde(default)]
    pub group_colors: std::collections::HashMap<String, String>,
    /// Carpetas ordenadas a mano (ids de grupo); las que no están van al final por nombre.
    #[serde(default)]
    pub group_order: Vec<String>,
    /// Ancho de la columna izquierda de Dispositivos en vista de lista.
    #[serde(default = "default_groups_col_w")]
    pub groups_col_w: f32,
    /// Carpetas contraídas en la vista árbol ("none" = Sin grupo).
    #[serde(default)]
    pub tree_collapsed: Vec<String>,
    /// Usuario SSH recordado por servidor Linux (id del equipo → usuario).
    #[serde(default)]
    pub ssh_users: std::collections::HashMap<String, String>,
    #[serde(default)]
    pub windows_session_users: std::collections::HashMap<String, String>,
    /// Último ID de dispositivo que el servidor le dio a este equipo. Si cambia, el equipo
    /// fue borrado (a mano o por 3 meses sin conexión) y se registró de nuevo.
    #[serde(default)]
    pub last_local_device_id: Option<uuid::Uuid>,
    /// Cómo se abre la terminal de cada servidor Linux (id → modo). Sin entrada: directo
    /// si hay una contraseña guardada y, si no, el diálogo. «direct»: entra con el usuario y la contraseña guardados. «login»: la
    /// terminal pide usuario y contraseña (estilo `login:`).
    #[serde(default)]
    pub ssh_open_mode: std::collections::HashMap<String, SshOpenMode>,
    /// Conexiones SSH directas (sin agente: este equipo se conecta a host:puerto).
    #[serde(default)]
    pub direct_ssh: Vec<DirectSsh>,
    /// Conexiones RDP directas (sin agente: este equipo abre el cliente RDP contra host:puerto).
    #[serde(default)]
    pub direct_rdp: Vec<DirectRdp>,
    /// Nodos o clusters de Proxmox VE (por el agente o por SSH directo).
    #[serde(default)]
    pub proxmox: Vec<crate::proxmox::ProxmoxEntry>,
    /// VMs y contenedores de Proxmox favoritos o puestos en carpetas (solo en esta PC).
    #[serde(default)]
    pub pve_pins: Vec<crate::proxmox::PveGuestPin>,
    /// Tilde «Recibir versiones beta»: este equipo baja las betas además de las estables.
    #[serde(default)]
    pub beta_updates: bool,
    /// Tilde «Instalar actualizaciones automáticamente»: cuando hay una versión nueva se
    /// baja e instala sola (sin el clic en «Actualizar y reiniciar»), pero solo si no hay
    /// ninguna sesión abierta en este equipo. Activado por defecto.
    #[serde(default = "default_true")]
    pub auto_install_updates: bool,
    /// Tilde «Usar mi distribución de teclado en el remoto». Destildado (lo normal): el
    /// equipo remoto conserva la suya y no se le cambia nada.
    #[serde(default)]
    pub send_my_layout: bool,
    /// «Recientes»: últimas conexiones de cualquier tipo, la más nueva primero.
    #[serde(default)]
    pub recent: Vec<RecentConn>,
}

fn default_true() -> bool {
    true
}

/// Cómo se abre la terminal SSH de un servidor (se elige en Propiedades).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SshOpenMode {
    /// Entra directo con el usuario y la contraseña guardados.
    Direct,
    /// La terminal pide usuario y contraseña.
    Login,
}

/// Servicio agendado localmente para una conexión `DirectSsh`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LocalServiceEntry {
    pub id: uuid::Uuid,
    pub name: String,
    #[serde(default = "default_http_scheme")]
    pub scheme: String,
    #[serde(default = "default_local_host")]
    pub remote_host: String,
    pub remote_port: u16,
    #[serde(default = "default_root_path")]
    pub path: String,
}

fn default_http_scheme() -> String {
    "http".into()
}
fn default_local_host() -> String {
    "127.0.0.1".into()
}
fn default_root_path() -> String {
    "/".into()
}

/// Conexión SSH directa guardada. La contraseña va aparte, cifrada (`device_passwords`
/// con la clave `ssh:<id>`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DirectSsh {
    pub id: uuid::Uuid,
    pub name: String,
    pub host: String,
    #[serde(default = "default_ssh_port")]
    pub port: u16,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub services: Vec<LocalServiceEntry>,
    /// Carpeta de la libreta donde se muestra (solo en esta PC). `None`: «SSH directo».
    #[serde(default)]
    pub group: Option<uuid::Uuid>,
}

fn default_ssh_port() -> u16 {
    22
}

impl DirectSsh {
    pub fn secret_key(&self) -> String {
        format!("ssh:{}", self.id)
    }
}

/// Conexión RDP directa guardada (Escritorio remoto de Windows, sin agente; se abre en el
/// cliente RDP integrado). La contraseña
/// va aparte, cifrada (`device_passwords` con la clave `rdp:<id>`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DirectRdp {
    pub id: uuid::Uuid,
    pub name: String,
    pub host: String,
    #[serde(default = "default_rdp_port")]
    pub port: u16,
    /// `usuario`, `DOMINIO\usuario` o `usuario@dominio`. Vacío: lo pide el cliente RDP.
    #[serde(default)]
    pub user: String,
    /// Abrir a pantalla completa (si no, en la pestaña con la resolución de la ventana).
    #[serde(default)]
    pub fullscreen: bool,
    /// Huella SHA-256 del certificado del equipo, fijada en la primera conexión (TOFU).
    #[serde(default)]
    pub cert_fingerprint: Option<String>,
    /// Portapapeles compartido con el equipo (texto, imágenes y archivos).
    #[serde(default = "yes")]
    pub clipboard: bool,
    /// Compartir una carpeta de esta PC, que en el remoto aparece como una unidad más.
    #[serde(default = "yes")]
    pub share_folder: bool,
    /// Carpeta que se comparte; vacía = Descargas.
    #[serde(default)]
    pub shared_folder: Option<String>,
    /// Carpeta de la libreta donde se muestra (solo en esta PC). `None`: «RDP directo».
    #[serde(default)]
    pub group: Option<uuid::Uuid>,
}

fn default_rdp_port() -> u16 {
    3389
}

fn yes() -> bool {
    true
}

impl DirectRdp {
    pub fn secret_key(&self) -> String {
        format!("rdp:{}", self.id)
    }
}

/// ¿Se conserva este secreto al limpiar las contraseñas de equipos que ya no están en la
/// lista del servidor? Las claves que son el id de un equipo se conservan si el equipo
/// sigue en la lista; las demás (conexiones directas `rdp:<id>` / `ssh:<id>`) siempre.
pub fn keep_saved_secret(key: &str, alive_devices: &std::collections::HashSet<String>) -> bool {
    key.parse::<uuid::Uuid>().is_err() || alive_devices.contains(key)
}

fn default_groups_col_w() -> f32 {
    crate::group_order::COL_W
}

impl Default for DesktopConfig {
    fn default() -> Self {
        let server_url = "https://agentdesk.dolan.com.ar".to_string();
        Self {
            server_url,
            last_email: String::new(),
            dark_mode: true,
            theme: Some(ThemeMode::DraculaDark),
            connection_history: Vec::new(),
            send_my_layout: false,
            recent: Vec::new(),
            owner_email: String::new(),
            personal_password_set: false,
            start_with_windows: false,
            window_bounds: None,
            saved_auth_token: None,
            saved_auth_server_url: None,
            devices_tree: false,
            device_passwords: Default::default(),
            group_colors: Default::default(),
            group_order: Vec::new(),
            groups_col_w: default_groups_col_w(),
            tree_collapsed: Vec::new(),
            ssh_users: Default::default(),
            windows_session_users: Default::default(),
            last_local_device_id: None,
            ssh_open_mode: Default::default(),
            direct_ssh: Vec::new(),
            direct_rdp: Vec::new(),
            proxmox: Vec::new(),
            pve_pins: Vec::new(),
            beta_updates: false,
            auto_install_updates: true,
        }
    }
}

/// Directorio persistente por usuario para configuración, identidad y logs.
pub fn app_data_dir() -> PathBuf {
    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("AgentDesk")
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Library")
            .join("Application Support")
            .join("AgentDesk")
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from("."))
                    .join(".config")
            })
            .join("agentdesk")
    }
}

/// Cuántas conexiones guarda «Recientes» (la más nueva primero).
pub const HISTORY_MAX: usize = 5;

impl DesktopConfig {
    pub fn config_path() -> PathBuf {
        app_data_dir().join("desktop_config.json")
    }

    pub fn load() -> (Self, PathBuf) {
        let path = Self::config_path();
        if let Ok(raw) = std::fs::read_to_string(&path) {
            let clean = raw.trim_start_matches('\u{feff}');
            if let Ok(mut cfg) = serde_json::from_str::<Self>(clean) {
                cfg.server_url = normalize_server_url(&cfg.server_url);
                // Primera vez con «Recientes» nuevo: se arranca con el historial por ID.
                if cfg.recent.is_empty() {
                    cfg.recent = cfg
                        .connection_history
                        .iter()
                        .take(HISTORY_MAX)
                        .map(|h| RecentConn {
                            target: RecentTarget::Code { code: h.connection_id.clone() },
                            label: h.hostname.clone(),
                            at: h.last_connected_unix,
                        })
                        .collect();
                }
                cfg.recent.truncate(HISTORY_MAX);
                return (cfg, path);
            }
        }
        let cfg = Self::default();
        let _ = cfg.save(&path);
        (cfg, path)
    }

    pub fn is_dark(&self) -> bool {
        match self.theme {
            Some(ThemeMode::DraculaDark) => true,
            Some(ThemeMode::OpenVmsLight) => false,
            None => self.dark_mode,
        }
    }

    pub fn set_dark(&mut self, dark: bool) {
        self.dark_mode = dark;
        self.theme = Some(if dark {
            ThemeMode::DraculaDark
        } else {
            ThemeMode::OpenVmsLight
        });
    }

    pub fn record_history(
        &mut self,
        connection_id: String,
        hostname: String,
        now_unix: i64,
        reconnect_token: Option<String>,
        reconnect_expires_unix: Option<i64>,
    ) {
        let norm = normalize_conn_code(&connection_id);
        self.connection_history
            .retain(|h| normalize_conn_code(&h.connection_id) != norm);
        self.connection_history.insert(
            0,
            ConnectionHistoryEntry {
                connection_id,
                hostname,
                last_connected_unix: now_unix,
                reconnect_token,
                reconnect_expires_unix,
            },
        );
        self.connection_history.truncate(20);
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(path, json).map_err(|e| e.to_string())
    }

    pub fn set_saved_auth(&mut self, token: String, server_url: String) {
        self.saved_auth_token = Some(token);
        self.saved_auth_server_url = Some(normalize_server_url(&server_url));
    }

    pub fn clear_saved_auth(&mut self) {
        self.saved_auth_token = None;
        self.saved_auth_server_url = None;
    }

    pub fn saved_auth_for_server(&self, server_url: &str) -> Option<String> {
        let tok = self.saved_auth_token.as_deref()?.trim();
        if tok.is_empty() {
            return None;
        }
        let target = normalize_server_url(server_url);
        if let Some(saved_url) = self.saved_auth_server_url.as_deref() {
            if normalize_server_url(saved_url) != target {
                return None;
            }
        }
        Some(tok.to_string())
    }
}

pub fn normalize_conn_code(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_uppercase()
}

pub fn normalize_server_url(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return DesktopConfig::default().server_url;
    }
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_string()
    } else {
        format!("http://{trimmed}")
    }
}

pub fn detect_lan_ip() -> Option<String> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("8.8.8.8:80").ok()?;
    let addr = sock.local_addr().ok()?;
    let ip = addr.ip().to_string();
    if ip == "127.0.0.1" || ip == "0.0.0.0" {
        None
    } else {
        Some(ip)
    }
}

pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn fmt_elapsed(secs: i64) -> String {
    let m = secs.max(0) / 60;
    if m < 1 {
        "hace instantes".to_string()
    } else if m < 60 {
        format!("hace {m} min")
    } else {
        format!("hace {} h {} min", m / 60, m % 60)
    }
}

#[cfg(windows)]
fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Alta/baja del inicio automático escribiendo la clave HKCU\...\Run con la API
/// del registro (sin lanzar reg.exe oculto, que los antivirus marcan como heurística).
#[cfg(windows)]
pub fn set_windows_autostart(enabled: bool) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
    };

    let subkey = to_wide(r"Software\Microsoft\Windows\CurrentVersion\Run");
    let value_name = to_wide("AgentDeskDesktop");
    let mut hkey = HKEY::default();
    unsafe {
        let rc = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        );
        if rc.is_err() {
            return Err(format!("No se pudo abrir la clave Run ({:?})", rc));
        }
        let result = if enabled {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            // Arranca minimizado en la bandeja al iniciar Windows.
            let data = to_wide(&format!("\"{}\" --minimized", exe.display()));
            let bytes = std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 2);
            let rc = RegSetValueExW(hkey, PCWSTR(value_name.as_ptr()), 0, REG_SZ, Some(bytes));
            if rc.is_err() {
                Err(format!("No se pudo escribir el inicio automático ({:?})", rc))
            } else {
                Ok(())
            }
        } else {
            let rc = RegDeleteValueW(hkey, PCWSTR(value_name.as_ptr()));
            if rc.is_err() && rc != ERROR_FILE_NOT_FOUND {
                Err(format!("No se pudo quitar el inicio automático ({:?})", rc))
            } else {
                Ok(())
            }
        };
        let _ = RegCloseKey(hkey);
        result
    }
}

#[cfg(target_os = "macos")]
pub fn set_windows_autostart(enabled: bool) -> Result<(), String> {
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "HOME no definido".to_string())?;
    let dir = PathBuf::from(home).join("Library").join("LaunchAgents");
    let plist_path = dir.join("com.exalink.agentdesk.desktop.plist");
    if enabled {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let exe_esc = exe
            .to_string_lossy()
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.exalink.agentdesk.desktop</string>
    <key>ProgramArguments</key>
    <array>
        <string>{exe_esc}</string>
        <string>--minimized</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <false/>
</dict>
</plist>
"#
        );
        std::fs::write(&plist_path, plist).map_err(|e| e.to_string())
    } else {
        if plist_path.exists() {
            std::fs::remove_file(&plist_path).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn set_windows_autostart(enabled: bool) -> Result<(), String> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".config"))
        })
        .ok_or_else(|| "HOME no definido".to_string())?;
    let dir = base.join("autostart");
    let desktop_path = dir.join("agentdesk.desktop");
    if enabled {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let content = format!(
            "[Desktop Entry]\nType=Application\nName=AgentDesk\nExec=\"{}\" --minimized\nX-GNOME-Autostart-enabled=true\n",
            exe.display()
        );
        std::fs::write(&desktop_path, content).map_err(|e| e.to_string())
    } else {
        if desktop_path.exists() {
            std::fs::remove_file(&desktop_path).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

#[cfg(not(any(windows, unix)))]
pub fn set_windows_autostart(_enabled: bool) -> Result<(), String> {
    Ok(())
}

/// Instala el servicio AgentDeskHost pidiendo elevación UAC de forma visible:
/// abre una consola elevada (ShellExecute "runas") que ejecuta sc.exe y queda a la
/// vista unos segundos. Sin scripts temporales ni PowerShell oculto.
#[cfg(windows)]
pub fn install_host_service_elevated(server_url: &str, enroll_token: &str) -> Result<String, String> {
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let host_exe = exe
        .parent()
        .map(|p| p.join("agentdesk-host.exe"))
        .unwrap_or_else(|| PathBuf::from("agentdesk-host.exe"));
    if !host_exe.exists() {
        return Err(format!("No se encontró {}", host_exe.display()));
    }
    let token = enroll_token.trim();
    if token.is_empty() {
        return Err("Pegá un token de enrolamiento (Dispositivos → Generar token)".into());
    }
    let server = server_url.trim();
    let safe = |s: &str| {
        !s.is_empty()
            && s
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || ":/._-[]%?=".contains(c))
    };
    let token_ok = token
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    if !safe(server) || !token_ok {
        return Err("La URL del servidor o el token contienen caracteres no válidos".into());
    }

    // The token never goes in the service command line (its ImagePath is readable by every
    // local user): it is written to a one-shot file only SYSTEM and Administrators can read;
    // the service enrolls with it on first start and deletes it.
    // sc.exe interpreta \" como comilla literal dentro de binPath=.
    let bin_path = format!(
        "\"\\\"{}\\\" --service --server {} --auto-accept\"",
        host_exe.display(),
        server,
    );
    let tok_file = r#""%ProgramData%\AgentDesk\host-enroll.token""#;
    let params = format!(
        "/c \"echo Instalando el servicio AgentDeskHost... & sc.exe stop AgentDeskHost >nul 2>&1 & sc.exe delete AgentDeskHost >nul 2>&1 & timeout /t 2 /nobreak >nul & (if not exist \"%ProgramData%\\AgentDesk\" mkdir \"%ProgramData%\\AgentDesk\") & (echo {token})> {tok_file} & icacls {tok_file} /inheritance:r /grant:r *S-1-5-18:F *S-1-5-32-544:F >nul & sc.exe create AgentDeskHost binPath= {bin_path} start= auto DisplayName= \"AgentDesk Host (acceso desatendido)\" & sc.exe start AgentDeskHost & timeout /t 5\""
    );
    let verb = to_wide("runas");
    let file = to_wide("cmd.exe");
    let params_w = to_wide(&params);
    let res = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR(params_w.as_ptr()),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    // ShellExecuteW devuelve un valor > 32 si tuvo éxito.
    if res.0 as isize > 32 {
        Ok("Se pidió permiso de administrador para instalar el servicio AgentDeskHost".into())
    } else {
        Err("Se canceló la elevación UAC o no se pudo iniciar la instalación".into())
    }
}

#[cfg(not(windows))]
pub fn install_host_service_elevated(_server_url: &str, _enroll_token: &str) -> Result<String, String> {
    Err("Solo soportado en Windows".into())
}

#[cfg(test)]
mod tests {
    #[test]
    fn device_list_cleanup_keeps_direct_connection_secrets() {
        let alive_id = uuid::Uuid::new_v4().to_string();
        let gone_id = uuid::Uuid::new_v4().to_string();
        let alive: std::collections::HashSet<String> = [alive_id.clone()].into_iter().collect();
        assert!(super::keep_saved_secret(&alive_id, &alive));
        assert!(!super::keep_saved_secret(&gone_id, &alive));
        assert!(super::keep_saved_secret(&format!("rdp:{gone_id}"), &alive));
        assert!(super::keep_saved_secret(&format!("ssh:{gone_id}"), &alive));
    }

    #[test]
    fn device_password_roundtrip_is_encrypted() {
        let mut c = super::DesktopConfig::default();
        let id = uuid::Uuid::new_v4();
        c.set_device_password(id, Some("clave-fija-123"));
        let stored = c.device_passwords.get(&id.to_string()).cloned().unwrap();
        assert!(!stored.contains("clave-fija-123"));
        assert_eq!(c.device_password(id).as_deref(), Some("clave-fija-123"));
        c.set_device_password(id, None);
        assert!(c.device_password(id).is_none());
    }

    use super::DesktopConfig;

    #[test]
    fn saved_auth_persists_matches_normalized_server_and_clears() {
        let mut cfg = DesktopConfig::default();
        assert!(cfg.saved_auth_for_server("http://127.0.0.1:8080").is_none());

        cfg.set_saved_auth("tok-123".into(), "127.0.0.1:8080/".into());
        assert_eq!(
            cfg.saved_auth_for_server("http://127.0.0.1:8080"),
            Some("tok-123".to_string())
        );
        assert!(cfg.saved_auth_for_server("http://192.168.1.50:8080").is_none());

        cfg.clear_saved_auth();
        assert!(cfg.saved_auth_for_server("http://127.0.0.1:8080").is_none());
    }

    #[test]
    fn legacy_desktop_config_deserializes_without_saved_auth() {
        let raw = r#"{
            "server_url": "http://127.0.0.1:8080",
            "last_email": "juan@dolan.com.ar",
            "dark_mode": true
        }"#;
        let cfg: DesktopConfig = serde_json::from_str(raw).unwrap();
        assert_eq!(cfg.last_email, "juan@dolan.com.ar");
        assert!(cfg.saved_auth_token.is_none());
        assert!(cfg.saved_auth_server_url.is_none());
    }
}

impl DesktopConfig {
    /// Contraseña guardada para un equipo (descifrada), si hay.
    pub fn device_password(&self, device_id: uuid::Uuid) -> Option<String> {
        self.secret(&device_id.to_string())
    }

    /// Hay una contraseña guardada para el equipo (sin descifrarla: sirve para la lista).
    pub fn has_device_password(&self, device_id: uuid::Uuid) -> bool {
        self.device_passwords.contains_key(&device_id.to_string())
    }

    /// Guarda (cifrada) o borra (`None`/vacía) la contraseña de un equipo.
    pub fn set_device_password(&mut self, device_id: uuid::Uuid, pw: Option<&str>) {
        self.set_secret(&device_id.to_string(), pw)
    }

    pub fn ssh_mode(&self, device_id: uuid::Uuid) -> Option<SshOpenMode> {
        self.ssh_open_mode.get(&device_id.to_string()).copied()
    }

    pub fn set_ssh_mode(&mut self, device_id: uuid::Uuid, mode: Option<SshOpenMode>) {
        match mode {
            Some(m) => {
                self.ssh_open_mode.insert(device_id.to_string(), m);
            }
            None => {
                self.ssh_open_mode.remove(&device_id.to_string());
            }
        }
    }

    /// Secreto guardado (descifrado) por clave.
    pub fn secret(&self, key: &str) -> Option<String> {
        use base64::Engine as _;
        let b = self.device_passwords.get(key)?;
        let raw = base64::engine::general_purpose::STANDARD.decode(b).ok()?;
        let plain = agentdesk_identity::unprotect_local_secret(&raw)?;
        String::from_utf8(plain).ok().filter(|s| !s.is_empty())
    }

    /// Guarda (cifrado) o borra (`None`/vacío) un secreto.
    pub fn set_secret(&mut self, key: &str, pw: Option<&str>) {
        use base64::Engine as _;
        let key = key.to_string();
        // Se guarda tal cual: en Windows una contraseña puede empezar o terminar con espacios.
        match pw.filter(|s| !s.trim().is_empty()) {
            Some(pw) => {
                if let Some(enc) = agentdesk_identity::protect_local_secret(pw.as_bytes()) {
                    self.device_passwords.insert(key, base64::engine::general_purpose::STANDARD.encode(enc));
                }
            }
            None => {
                self.device_passwords.remove(&key);
            }
        }
    }
}
