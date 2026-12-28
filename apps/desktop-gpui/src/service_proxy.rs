//! Proxy de servicios agendados por equipo y lanzador popup web (Opción A).
//!
//! - Equipos gestionados (Windows, Linux, macOS): túnel TCP multiplexado E2EE
//!   (`Noise_XX`) a través de `POST /api/v1/devices/{id}/service-tunnel` y
//!   `agentdesk_transport::proxy::run_proxy_viewer`.
//! - Conexiones `DirectSsh` (sin agente): port forwarding SSH local mediante
//!   `russh::client::Handle::channel_open_direct_tcpip`.
//! - Popup web (Opción A): abre Edge / Chrome / Brave / Chromium en modo `--app=`
//!   (ventana limpia sin barra de pestañas ni marcadores), con fallback a `cx.open_url`.

use crate::ai_config::field_label;
use crate::config::LocalServiceEntry;
use crate::ssh::{known_fingerprint, remember_fingerprint, valid_ssh_user};
use crate::ssh_term::connect_direct_ssh_handle;
use crate::theme::Palette;
use crate::ui::*;
use crate::Client;
use agentdesk_protocol::{
    DeviceServiceDto, OpenServiceTunnelRequest, ServiceTunnelResponse, UpsertDeviceServiceRequest,
};
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::path::PathBuf;
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use uuid::Uuid;

pub const SERVICE_PRESETS: &[(&str, &str, u16, &str)] = &[
    ("Frigate", "http", 5000, "/"),
    ("Portainer", "https", 9443, "/"),
    ("Proxmox", "https", 8006, "/"),
    ("Home Assistant", "http", 8123, "/"),
    ("Web / IIS", "http", 80, "/"),
];

#[derive(Clone)]
pub struct ActiveServiceTunnel {
    pub id: Uuid,
    pub target_key: String,
    pub device_id: Option<Uuid>,
    pub device_name: String,
    pub service_name: String,
    pub scheme: String,
    pub remote_host: String,
    pub remote_port: u16,
    pub path: String,
    pub local_port: u16,
    pub session_id: Option<Uuid>,
    pub server_url: String,
    pub auth_token: String,
    pub stop_tx: watch::Sender<bool>,
}

impl ActiveServiceTunnel {
    pub fn local_url(&self) -> String {
        if self.scheme.eq_ignore_ascii_case("tcp") {
            format!("127.0.0.1:{}", self.local_port)
        } else {
            let p = if self.path.is_empty() {
                "/"
            } else if self.path.starts_with('/') {
                self.path.as_str()
            } else {
                "/"
            };
            format!("{}://127.0.0.1:{}{}", self.scheme, self.local_port, p)
        }
    }
}

#[derive(Clone)]
pub enum ServicePopupTarget {
    Device {
        device_id: Uuid,
        hostname: String,
        online: bool,
    },
    DirectSsh {
        id: Uuid,
        name: String,
    },
}

impl ServicePopupTarget {
    pub fn title(&self) -> &str {
        match self {
            Self::Device { hostname, .. } => hostname,
            Self::DirectSsh { name, .. } => name,
        }
    }

    pub fn key(&self) -> String {
        match self {
            Self::Device { device_id, .. } => format!("dev:{device_id}"),
            Self::DirectSsh { id, .. } => format!("ssh:{id}"),
        }
    }
}

#[derive(Clone)]
pub struct ServiceItem {
    pub id: Option<Uuid>,
    pub name: String,
    pub scheme: String,
    pub remote_host: String,
    pub remote_port: u16,
    pub path: String,
}

impl From<DeviceServiceDto> for ServiceItem {
    fn from(d: DeviceServiceDto) -> Self {
        Self {
            id: Some(d.id),
            name: d.name,
            scheme: d.scheme,
            remote_host: d.remote_host,
            remote_port: d.remote_port,
            path: d.path,
        }
    }
}

impl From<&LocalServiceEntry> for ServiceItem {
    fn from(s: &LocalServiceEntry) -> Self {
        Self {
            id: Some(s.id),
            name: s.name.clone(),
            scheme: s.scheme.clone(),
            remote_host: s.remote_host.clone(),
            remote_port: s.remote_port,
            path: s.path.clone(),
        }
    }
}

#[derive(Clone)]
pub struct PendingLaunch {
    pub service_id: Option<Uuid>,
    pub name: String,
    pub scheme: String,
    pub remote_host: String,
    pub remote_port: u16,
    pub path: String,
}

pub struct ServicePopupState {
    pub target: ServicePopupTarget,
    pub services: Vec<ServiceItem>,
    pub loading: bool,
    pub busy: bool,
    pub status: String,
    pub needs_device_pw: bool,
    pub pw_in: Entity<InputState>,
    pub save_pw: bool,
    pub needs_ssh_auth: bool,
    pub ssh_user_in: Entity<InputState>,
    pub ssh_pw_in: Entity<InputState>,
    pub show_adhoc: bool,
    pub adhoc_scheme: String,
    pub adhoc_host_in: Entity<InputState>,
    pub adhoc_port_in: Entity<InputState>,
    pub adhoc_path_in: Entity<InputState>,
    pub pending_launch: Option<PendingLaunch>,
    /// Servicio con el "¿Eliminar?" a la vista (segundo clic confirma).
    pub confirm_delete: Option<Uuid>,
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

fn terminate_remote_session(base: String, tok: String, sid: Uuid) {
    if base.is_empty() || tok.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        let _ = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .and_then(|c| {
                c.post(format!("{base}/api/v1/sessions/{sid}/terminate"))
                    .bearer_auth(tok)
                    .send()
            });
    });
}

fn web_proxy_profile_dir() -> PathBuf {
    crate::config::app_data_dir().join("web-proxy-profile")
}

#[cfg(windows)]
fn find_chromium_app_browser() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    for env_key in ["ProgramFiles(x86)", "ProgramFiles", "LocalAppData"] {
        if let Some(root) = std::env::var_os(env_key).map(PathBuf::from) {
            candidates.push(root.join("Microsoft/Edge/Application/msedge.exe"));
            candidates.push(root.join("Google/Chrome/Application/chrome.exe"));
            candidates.push(root.join("BraveSoftware/Brave-Browser/Application/brave.exe"));
        }
    }
    if let Some(p) = candidates.into_iter().find(|p| p.exists()) {
        return Some(p);
    }
    for exe in ["msedge", "chrome", "brave"] {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        if let Ok(out) = std::process::Command::new("where")
            .arg(exe)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        {
            if out.status.success() {
                if let Some(line) = String::from_utf8_lossy(&out.stdout).lines().next() {
                    let p = PathBuf::from(line.trim());
                    if p.exists() {
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn find_chromium_app_browser() -> Option<PathBuf> {
    let apps = [
        "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
    ];
    for path in apps {
        let p = PathBuf::from(path);
        if p.exists() {
            return Some(p);
        }
    }
    for bin in ["google-chrome", "chromium", "brave-browser", "microsoft-edge"] {
        if let Ok(out) = std::process::Command::new("which").arg(bin).output() {
            if out.status.success() {
                if let Some(line) = String::from_utf8_lossy(&out.stdout).lines().next() {
                    let p = PathBuf::from(line.trim());
                    if p.exists() {
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}

#[cfg(all(not(windows), not(target_os = "macos")))]
fn find_chromium_app_browser() -> Option<PathBuf> {
    for bin in [
        "microsoft-edge",
        "google-chrome",
        "chromium",
        "chromium-browser",
        "brave-browser",
    ] {
        if let Ok(out) = std::process::Command::new("which").arg(bin).output() {
            if out.status.success() {
                if let Some(line) = String::from_utf8_lossy(&out.stdout).lines().next() {
                    let p = PathBuf::from(line.trim());
                    if p.exists() {
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}

/// Opción A: abre el servicio en una ventana limpia `--app=` de Edge/Chrome/Brave/Chromium
/// con perfil aislado para que siempre aparezca como popup independiente.
/// Si no encuentra ningún navegador compatible, hace fallback al navegador del sistema.
pub fn open_web_popup(url: &str, cx: &mut App) {
    if let Some(browser) = find_chromium_app_browser() {
        let profile_dir = web_proxy_profile_dir();
        let _ = std::fs::create_dir_all(&profile_dir);
        let mut cmd = std::process::Command::new(browser);
        cmd.arg(format!("--app={url}"))
            .arg("--window-size=1280,820")
            .arg("--new-window")
            .arg(format!("--user-data-dir={}", profile_dir.display()));
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        if cmd.spawn().is_ok() {
            return;
        }
    }
    cx.open_url(url);
}

pub(crate) fn open_tunnel_target(scheme: &str, url: &str, cx: &mut App) -> Option<String> {
    if scheme.eq_ignore_ascii_case("tcp") {
        cx.write_to_clipboard(ClipboardItem::new_string(url.to_string()));
        Some(format!("Túnel TCP listo en {url} (copiado al portapapeles)"))
    } else {
        open_web_popup(url, cx);
        None
    }
}

pub fn fetch_device_services_blocking(base: &str, tok: &str, device_id: Uuid) -> Result<Vec<ServiceItem>, String> {
    let r = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|e| e.to_string())?
        .get(format!("{base}/api/v1/devices/{device_id}/services"))
        .bearer_auth(tok)
        .send()
        .map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("HTTP {}", r.status()));
    }
    let list = r.json::<Vec<DeviceServiceDto>>().map_err(|e| e.to_string())?;
    Ok(list.into_iter().map(ServiceItem::from).collect())
}

/// Activa la ventana principal de AgentDesk y abre el popup de servicios en el destino indicado.
/// Es una función libre (no `&mut Client`) para evitar doble préstamo en callbacks de GPUI.
pub fn focus_main_and_open_service_popup(
    weak: &WeakEntity<crate::Client>,
    target: ServicePopupTarget,
    force_pw_prompt: bool,
    cx: &mut App,
) {
    let Some(client) = weak.upgrade() else { return };
    let (main_win, main_hwnd) = {
        let c = client.read(cx);
        (c.main_window, c.main_hwnd)
    };
    #[cfg(windows)]
    if let Some(hwnd) = main_hwnd {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_SHOW};
        unsafe {
            let _ = ShowWindow(HWND(hwnd as *mut _), SW_SHOW);
        }
    }
    #[cfg(not(windows))]
    let _ = main_hwnd;

    cx.activate(true);
    if let Some(win) = main_win {
        let client_c = client.clone();
        let target_c = target.clone();
        let res = win.update(cx, |_, window, cx| {
            window.activate_window();
            let _ = client_c.update(cx, |this, cx| match &target_c {
                ServicePopupTarget::Device { device_id, .. } => {
                    this.open_service_popup_for_device(*device_id, window, cx);
                    if force_pw_prompt {
                        if let Some(pop) = &mut this.service_popup {
                            pop.needs_device_pw = true;
                        }
                        cx.notify();
                    }
                }
                ServicePopupTarget::DirectSsh { id, .. } => {
                    this.open_service_popup_for_direct_ssh(*id, window, cx);
                    if force_pw_prompt {
                        if let Some(pop) = &mut this.service_popup {
                            pop.needs_ssh_auth = true;
                        }
                        cx.notify();
                    }
                }
            });
        });
        if res.is_ok() {
            return;
        }
    }
    // Fallback si aún no hay ventana principal disponible en ese instante.
    if let Some(w) = cx.windows().into_iter().find_map(|w| w.downcast::<crate::Client>()) {
        let _ = w.update(cx, |this, window, cx| {
            window.activate_window();
            match &target {
                ServicePopupTarget::Device { device_id, .. } => {
                    this.open_service_popup_for_device(*device_id, window, cx);
                    if force_pw_prompt {
                        if let Some(pop) = &mut this.service_popup {
                            pop.needs_device_pw = true;
                        }
                        cx.notify();
                    }
                }
                ServicePopupTarget::DirectSsh { id, .. } => {
                    this.open_service_popup_for_direct_ssh(*id, window, cx);
                    if force_pw_prompt {
                        if let Some(pop) = &mut this.service_popup {
                            pop.needs_ssh_auth = true;
                        }
                        cx.notify();
                    }
                }
            }
        });
    }
}

pub fn normalize_service_inputs(
    name: &str,
    scheme: &str,
    host: &str,
    port_txt: &str,
    path: &str,
) -> Result<(String, String, String, u16, String), String> {
    let name = name.trim().to_string();
    if name.is_empty() || name.chars().count() > 64 {
        return Err("Escribí un nombre para el servicio (1–64 caracteres).".into());
    }
    let scheme = scheme.trim().to_ascii_lowercase();
    if !matches!(scheme.as_str(), "http" | "https" | "tcp") {
        return Err("Esquema inválido (http, https o tcp).".into());
    }
    let port: u16 = port_txt
        .trim()
        .parse()
        .ok()
        .filter(|&p| p > 0)
        .ok_or_else(|| "Puerto inválido (1–65535).".to_string())?;
    let host_in = if host.trim().is_empty() { "127.0.0.1" } else { host.trim() };
    let host = agentdesk_transport::proxy::is_allowed_proxy_target(host_in, port)?;
    let path = if scheme == "tcp" {
        String::new()
    } else {
        let p = path.trim();
        if p.is_empty() {
            "/".to_string()
        } else if p.chars().any(char::is_whitespace) || p.len() > 256 {
            return Err("Ruta inválida.".into());
        } else if p.starts_with('/') {
            p.to_string()
        } else {
            format!("/{p}")
        }
    };
    Ok((name, scheme, host, port, path))
}

#[derive(Clone)]
struct TunnelSnapshot {
    id: Uuid,
    target_key: String,
    remote_host: String,
    remote_port: u16,
    local_url: String,
}

static ACTIVE_TUNNEL_SNAPSHOT: std::sync::Mutex<Vec<TunnelSnapshot>> = std::sync::Mutex::new(Vec::new());

/// Devuelve la lista actual de túneles activos para `target_key` desde una copia thread-safe
/// (permite leerla desde ventanas hijas durante el render sin tomar préstamo de `Client`).
pub fn active_tunnels_for_key(target_key: &str) -> Vec<(Uuid, String, u16, String)> {
    ACTIVE_TUNNEL_SNAPSHOT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|t| t.target_key == target_key)
        .map(|t| (t.id, t.remote_host.clone(), t.remote_port, t.local_url.clone()))
        .collect()
}

impl Client {
    pub(crate) fn sync_tunnel_snapshot(&self) {
        let snap: Vec<TunnelSnapshot> = self
            .active_tunnels
            .iter()
            .map(|t| TunnelSnapshot {
                id: t.id,
                target_key: t.target_key.clone(),
                remote_host: t.remote_host.clone(),
                remote_port: t.remote_port,
                local_url: t.local_url(),
            })
            .collect();
        *ACTIVE_TUNNEL_SNAPSHOT.lock().unwrap_or_else(|e| e.into_inner()) = snap;
    }

    pub fn drain_tunnel_ends(&mut self, mut rx: mpsc::UnboundedReceiver<Uuid>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            while let Some(tid) = rx.recv().await {
                let ok = this
                    .update(cx, |this, cx| {
                        this.active_tunnels.retain(|t| t.id != tid);
                        this.sync_tunnel_snapshot();
                        cx.notify();
                    })
                    .is_ok();
                if !ok {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn close_service_tunnel(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if let Some(pos) = self.active_tunnels.iter().position(|t| t.id == id) {
            let t = self.active_tunnels.remove(pos);
            self.sync_tunnel_snapshot();
            let _ = t.stop_tx.send(true);
            if let Some(sid) = t.session_id {
                terminate_remote_session(t.server_url, t.auth_token, sid);
            }
            cx.notify();
        }
    }

    pub fn close_all_service_tunnels(&mut self, cx: &mut Context<Self>) {
        for t in self.active_tunnels.drain(..) {
            let _ = t.stop_tx.send(true);
            if let Some(sid) = t.session_id {
                terminate_remote_session(t.server_url, t.auth_token, sid);
            }
        }
        self.sync_tunnel_snapshot();
        cx.notify();
    }

    pub fn cleanup_tunnels_on_drop(&mut self) {
        for t in self.active_tunnels.drain(..) {
            let _ = t.stop_tx.send(true);
            if let Some(sid) = t.session_id {
                terminate_remote_session(t.server_url, t.auth_token, sid);
            }
        }
        self.sync_tunnel_snapshot();
    }

    pub fn open_service_popup_for_device(
        &mut self,
        device_id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dev) = self.devices.iter().find(|d| d.id == device_id).cloned() else { return };
        let hostname = self
            .agenda
            .iter()
            .find(|a| a.device_id == Some(device_id))
            .map(|a| a.alias.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| dev.hostname.clone());
        let online = dev.status.to_lowercase().contains("online");
        self.dev_ctx_menu = None;
        self.grp_ctx_menu = None;

        let mk = |window: &mut Window, cx: &mut Context<Self>, ph: &'static str, val: &str, mask: bool| {
            cx.new(|cx| {
                let mut st = InputState::new(window, cx).placeholder(ph);
                if !val.is_empty() {
                    st = st.default_value(val.to_string());
                }
                if mask {
                    st = st.masked(true);
                }
                st
            })
        };

        self.service_popup = Some(ServicePopupState {
            target: ServicePopupTarget::Device {
                device_id,
                hostname,
                online,
            },
            services: Vec::new(),
            loading: true,
            busy: false,
            status: if online {
                String::new()
            } else {
                "Este equipo está desconectado: no se puede abrir un túnel ahora.".into()
            },
            needs_device_pw: false,
            pw_in: mk(window, cx, "Contraseña de acceso del equipo", "", true),
            save_pw: true,
            needs_ssh_auth: false,
            ssh_user_in: mk(window, cx, "Usuario SSH", "", false),
            ssh_pw_in: mk(window, cx, "Contraseña SSH", "", true),
            show_adhoc: false,
            adhoc_scheme: "http".into(),
            adhoc_host_in: mk(window, cx, "127.0.0.1 o IP LAN", "127.0.0.1", false),
            adhoc_port_in: mk(window, cx, "Ej. 5000", "", false),
            adhoc_path_in: mk(window, cx, "/ (opcional)", "/", false),
            pending_launch: None,
            confirm_delete: None,
        });
        cx.notify();

        let Some(tok) = self.auth.as_ref().map(|a| a.token.clone()) else { return };
        let base = self.base_url(cx);
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { fetch_device_services_blocking(&base, &tok, device_id) })
                .await;
            this.update(cx, |this, cx| {
                if let Some(pop) = &mut this.service_popup {
                    if matches!(pop.target, ServicePopupTarget::Device { device_id: d, .. } if d == device_id) {
                        pop.loading = false;
                        match res {
                            Ok(list) => {
                                pop.services = list;
                                if pop.services.is_empty() {
                                    pop.show_adhoc = true;
                                }
                            }
                            Err(e) => {
                                pop.status = format!("No se pudieron cargar los servicios: {e}");
                            }
                        }
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn open_service_popup_for_direct_ssh(
        &mut self,
        ssh_id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.cfg.direct_ssh.iter().find(|e| e.id == ssh_id).cloned() else { return };
        let name = if entry.name.trim().is_empty() {
            entry.host.clone()
        } else {
            entry.name.clone()
        };
        let services: Vec<ServiceItem> = entry.services.iter().map(ServiceItem::from).collect();
        let mk = |window: &mut Window, cx: &mut Context<Self>, ph: &'static str, val: &str, mask: bool| {
            cx.new(|cx| {
                let mut st = InputState::new(window, cx).placeholder(ph);
                if !val.is_empty() {
                    st = st.default_value(val.to_string());
                }
                if mask {
                    st = st.masked(true);
                }
                st
            })
        };
        let empty_services = services.is_empty();
        self.service_popup = Some(ServicePopupState {
            target: ServicePopupTarget::DirectSsh { id: ssh_id, name },
            services,
            loading: false,
            busy: false,
            status: String::new(),
            needs_device_pw: false,
            pw_in: mk(window, cx, "Contraseña", "", true),
            save_pw: true,
            needs_ssh_auth: false,
            ssh_user_in: mk(window, cx, "Usuario SSH", &entry.user, false),
            ssh_pw_in: mk(window, cx, "Contraseña SSH", "", true),
            show_adhoc: empty_services,
            adhoc_scheme: "http".into(),
            adhoc_host_in: mk(window, cx, "127.0.0.1 o IP LAN", "127.0.0.1", false),
            adhoc_port_in: mk(window, cx, "Ej. 5000", "", false),
            adhoc_path_in: mk(window, cx, "/ (opcional)", "/", false),
            pending_launch: None,
            confirm_delete: None,
        });
        cx.notify();
    }

    pub(crate) fn try_reopen_existing_tunnel(
        &self,
        target_key: &str,
        remote_host: &str,
        remote_port: u16,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let existing = self.active_tunnels.iter().find(|t| {
            t.target_key == target_key && t.remote_host == remote_host && t.remote_port == remote_port
        })?;
        let url = existing.local_url();
        let note = open_tunnel_target(&existing.scheme, &url, cx);
        Some(note.unwrap_or_else(|| format!("Abierto en {url}")))
    }

    fn launch_service_item(&mut self, item: PendingLaunch, cx: &mut Context<Self>) {
        let Some(target) = self.service_popup.as_ref().map(|p| p.target.clone()) else { return };
        let target_key = target.key();

        // Si ya hay un túnel vivo para este mismo destino, simplemente reabrimos su popup.
        if let Some(msg) = self.try_reopen_existing_tunnel(&target_key, &item.remote_host, item.remote_port, cx) {
            if let Some(pop) = &mut self.service_popup {
                pop.status = msg;
            }
            cx.notify();
            return;
        }

        match target {
            ServicePopupTarget::Device { device_id, hostname, online } => {
                if !online {
                    if let Some(pop) = &mut self.service_popup {
                        pop.status = "El equipo está desconectado.".into();
                    }
                    cx.notify();
                    return;
                }
                let typed_pw = self
                    .service_popup
                    .as_ref()
                    .map(|p| p.pw_in.read(cx).value().trim().to_string())
                    .filter(|s| !s.is_empty());
                let save_pw = self.service_popup.as_ref().is_some_and(|p| p.save_pw);
                let device_password = typed_pw.clone().or_else(|| self.cfg.device_password(device_id));
                self.start_device_service_tunnel(
                    device_id,
                    hostname,
                    item,
                    device_password,
                    save_pw,
                    typed_pw,
                    None,
                    cx,
                );
            }
            ServicePopupTarget::DirectSsh { id, name } => {
                let typed_user = self
                    .service_popup
                    .as_ref()
                    .map(|p| p.ssh_user_in.read(cx).value().trim().to_string())
                    .filter(|s| !s.is_empty());
                let typed_pw = self
                    .service_popup
                    .as_ref()
                    .map(|p| p.ssh_pw_in.read(cx).value().to_string())
                    .filter(|s| !s.is_empty());
                let save_pw = self.service_popup.as_ref().is_some_and(|p| p.save_pw);
                self.start_direct_ssh_service_tunnel(id, name, item, typed_user, typed_pw, save_pw, None, cx);
            }
        }
    }

    pub fn quick_launch_device_service(
        &mut self,
        device_id: Uuid,
        hostname: String,
        item: PendingLaunch,
        override_device_pw: Option<String>,
        on_done: Box<dyn FnOnce(Result<String, (bool, String)>, &mut App)>,
        cx: &mut Context<Self>,
    ) {
        let key = format!("dev:{device_id}");
        if let Some(msg) = self.try_reopen_existing_tunnel(&key, &item.remote_host, item.remote_port, cx) {
            cx.spawn(async move |_, cx| {
                let _ = cx.update(|cx| on_done(Ok(msg), cx));
            })
            .detach();
            return;
        }
        let device_password = override_device_pw
            .filter(|s| !s.trim().is_empty())
            .or_else(|| self.cfg.device_password(device_id));
        self.start_device_service_tunnel(
            device_id,
            hostname,
            item,
            device_password,
            false,
            None,
            Some(on_done),
            cx,
        );
    }

    pub fn quick_launch_direct_ssh_service(
        &mut self,
        ssh_id: Uuid,
        name: String,
        item: PendingLaunch,
        override_user: Option<String>,
        override_pw: Option<String>,
        on_done: Box<dyn FnOnce(Result<String, (bool, String)>, &mut App)>,
        cx: &mut Context<Self>,
    ) {
        let key = format!("ssh:{ssh_id}");
        if let Some(msg) = self.try_reopen_existing_tunnel(&key, &item.remote_host, item.remote_port, cx) {
            cx.spawn(async move |_, cx| {
                let _ = cx.update(|cx| on_done(Ok(msg), cx));
            })
            .detach();
            return;
        }
        self.start_direct_ssh_service_tunnel(
            ssh_id,
            name,
            item,
            override_user.filter(|s| !s.trim().is_empty()),
            override_pw.filter(|s| !s.is_empty()),
            false,
            Some(on_done),
            cx,
        );
    }

    fn start_device_service_tunnel(
        &mut self,
        device_id: Uuid,
        hostname: String,
        item: PendingLaunch,
        device_password: Option<String>,
        save_pw: bool,
        typed_pw: Option<String>,
        on_done: Option<Box<dyn FnOnce(Result<String, (bool, String)>, &mut App)>>,
        cx: &mut Context<Self>,
    ) {
        let Some(tok) = self.auth.as_ref().map(|a| a.token.clone()) else {
            if let Some(cb) = on_done {
                cx.spawn(async move |_, cx| {
                    let _ = cx.update(|cx| cb(Err((false, "Iniciá sesión en AgentDesk para abrir túneles.".into())), cx));
                })
                .detach();
            }
            return;
        };

        if let Some(pop) = &mut self.service_popup {
            pop.busy = true;
            pop.status = format!("Abriendo túnel hacia {}…", item.name);
            pop.pending_launch = Some(item.clone());
        }
        cx.notify();

        let base = self.base_url(cx);
        let ended_tx = self.tunnel_ended_tx.clone();
        let req_body = OpenServiceTunnelRequest {
            device_password,
            service_id: item.service_id,
            remote_host: Some(item.remote_host.clone()),
            remote_port: Some(item.remote_port),
        };

        cx.spawn(async move |this, cx| {
            let res: Result<(ServiceTunnelResponse, u16, Uuid, watch::Sender<bool>), (bool, String)> = cx
                .background_executor()
                .spawn(async move {
                    let http = reqwest::blocking::Client::builder()
                        .timeout(Duration::from_secs(20))
                        .build()
                        .map_err(|e| (false, e.to_string()))?;
                    let r = http
                        .post(format!("{base}/api/v1/devices/{device_id}/service-tunnel"))
                        .bearer_auth(&tok)
                        .json(&req_body)
                        .send()
                        .map_err(|e| (false, e.to_string()))?;
                    if !r.status().is_success() {
                        let status = r.status();
                        let txt = r.text().unwrap_or_default();
                        let msg = serde_json::from_str::<serde_json::Value>(&txt)
                            .ok()
                            .and_then(|v| v.get("error").and_then(|s| s.as_str()).map(str::to_string))
                            .unwrap_or(txt);
                        let need_pw = status == reqwest::StatusCode::UNAUTHORIZED
                            || msg.contains("device_password_required")
                            || msg.contains("incorrecta");
                        let nice = if msg.contains("device_password_required") {
                            "Este equipo tiene contraseña de acceso: escribila abajo para abrir el túnel.".into()
                        } else {
                            msg
                        };
                        return Err((need_pw, nice));
                    }
                    let resp: ServiceTunnelResponse = r.json().map_err(|e| (false, e.to_string()))?;

                    let std_listener = std::net::TcpListener::bind("127.0.0.1:0")
                        .map_err(|e| (false, format!("No se pudo abrir puerto local: {e}")))?;
                    std_listener
                        .set_nonblocking(true)
                        .map_err(|e| (false, format!("Error configurando socket local: {e}")))?;
                    let local_port = std_listener
                        .local_addr()
                        .map_err(|e| (false, e.to_string()))?
                        .port();

                    let tunnel_id = Uuid::new_v4();
                    let sid = resp.session_id;
                    let ws_url = format!("{}{}?role=viewer&token={}", ws_base(&base), resp.relay_path, resp.viewer_relay_token);
                    let (stop_tx, stop_rx) = watch::channel(false);
                    let (base_end, tok_end) = (base.clone(), tok.clone());

                    crate::host::runtime().spawn(async move {
                        let listener = match tokio::net::TcpListener::from_std(std_listener) {
                            Ok(l) => l,
                            Err(_) => {
                                let _ = ended_tx.send(tunnel_id);
                                return;
                            }
                        };
                        let _ = agentdesk_transport::proxy::run_proxy_viewer(&ws_url, listener, stop_rx).await;
                        let _ = ended_tx.send(tunnel_id);
                        terminate_remote_session(base_end, tok_end, sid);
                    });

                    Ok((resp, local_port, tunnel_id, stop_tx))
                })
                .await;

            let mut cb_outcome: Option<Result<String, (bool, String)>> = None;
            this.update(cx, |this, cx| {
                match res {
                    Ok((resp, local_port, tunnel_id, stop_tx)) => {
                        if let Some(pw) = typed_pw {
                            if save_pw {
                                this.cfg.set_device_password(device_id, Some(&pw));
                                let _ = this.cfg.save(&this.config_path);
                            }
                        }
                        let tunnel = ActiveServiceTunnel {
                            id: tunnel_id,
                            target_key: format!("dev:{device_id}"),
                            device_id: Some(device_id),
                            device_name: hostname,
                            service_name: item.name,
                            scheme: item.scheme.clone(),
                            remote_host: resp.target_host,
                            remote_port: resp.target_port,
                            path: item.path,
                            local_port,
                            session_id: Some(resp.session_id),
                            server_url: this.base_url(cx),
                            auth_token: this.auth.as_ref().map(|a| a.token.clone()).unwrap_or_default(),
                            stop_tx,
                        };
                        let url = tunnel.local_url();
                        this.active_tunnels.push(tunnel);
                        this.sync_tunnel_snapshot();
                        let note = open_tunnel_target(&item.scheme, &url, cx);
                        let done_msg = note.unwrap_or_else(|| format!("Túnel activo en {url}"));
                        if let Some(pop) = &mut this.service_popup {
                            pop.busy = false;
                            pop.needs_device_pw = false;
                            pop.pending_launch = None;
                            pop.status = done_msg.clone();
                        }
                        cb_outcome = Some(Ok(done_msg));
                        this.load_sessions(cx);
                    }
                    Err((need_pw, msg)) => {
                        if let Some(pop) = &mut this.service_popup {
                            pop.busy = false;
                            if need_pw {
                                pop.needs_device_pw = true;
                            }
                            pop.status = msg.clone();
                        }
                        cb_outcome = Some(Err((need_pw, msg)));
                    }
                }
                cx.notify();
            })
            .ok();
            if let (Some(cb), Some(outcome)) = (on_done, cb_outcome) {
                let _ = cx.update(|cx| cb(outcome, cx));
            }
        })
        .detach();
    }

    fn start_direct_ssh_service_tunnel(
        &mut self,
        ssh_id: Uuid,
        name: String,
        item: PendingLaunch,
        override_user: Option<String>,
        override_pw: Option<String>,
        save_pw: bool,
        on_done: Option<Box<dyn FnOnce(Result<String, (bool, String)>, &mut App)>>,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.cfg.direct_ssh.iter().find(|e| e.id == ssh_id).cloned() else {
            if let Some(cb) = on_done {
                cx.spawn(async move |_, cx| {
                    let _ = cx.update(|cx| cb(Err((false, "Entrada SSH no encontrada.".into())), cx));
                })
                .detach();
            }
            return;
        };
        let user = override_user.unwrap_or_else(|| entry.user.clone());
        if !valid_ssh_user(&user) {
            let msg = "Indicá el usuario SSH para abrir el túnel.".to_string();
            if let Some(pop) = &mut self.service_popup {
                pop.needs_ssh_auth = true;
                pop.status = msg.clone();
            }
            cx.notify();
            if let Some(cb) = on_done {
                cx.spawn(async move |_, cx| {
                    let _ = cx.update(|cx| cb(Err((true, msg)), cx));
                })
                .detach();
            }
            return;
        }
        let password = override_pw.clone().or_else(|| self.cfg.secret(&entry.secret_key()));

        let addr = if entry.host.contains(':') && !entry.host.starts_with('[') {
            format!("[{}]:{}", entry.host, entry.port)
        } else {
            format!("{}:{}", entry.host, entry.port)
        };
        let fp_label = format!("{}:{}", entry.host, entry.port);
        let known_fp = known_fingerprint(&fp_label);

        if let Some(pop) = &mut self.service_popup {
            pop.busy = true;
            pop.status = format!("Conectando SSH para {}…", item.name);
            pop.pending_launch = Some(item.clone());
        }
        cx.notify();

        let ended_tx = self.tunnel_ended_tx.clone();
        let (rhost, rport) = (item.remote_host.clone(), item.remote_port);
        let user_c = user.clone();
        let pw_c = password.clone();
        cx.spawn(async move |this, cx| {
            let res: Result<(u16, Uuid, watch::Sender<bool>), (bool, String)> = cx
                .background_executor()
                .spawn(async move {
                    let std_listener = std::net::TcpListener::bind("127.0.0.1:0")
                        .map_err(|e| (false, format!("No se pudo abrir puerto local: {e}")))?;
                    std_listener
                        .set_nonblocking(true)
                        .map_err(|e| (false, format!("Error configurando socket local: {e}")))?;
                    let local_port = std_listener
                        .local_addr()
                        .map_err(|e| (false, e.to_string()))?
                        .port();

                    let tunnel_id = Uuid::new_v4();
                    let (stop_tx, stop_rx) = watch::channel(false);
                    let rt = crate::host::runtime();
                    let handle = rt
                        .block_on(connect_direct_ssh_handle(
                            &addr,
                            &user_c,
                            pw_c.as_deref(),
                            known_fp,
                            move |fp| remember_fingerprint(&fp_label, &fp),
                        ))
                        .map_err(|e| {
                            if e == "auth_failed" {
                                (
                                    true,
                                    if pw_c.is_some() {
                                        "Usuario o contraseña SSH incorrectos.".into()
                                    } else {
                                        format!("Ingresá la contraseña SSH de {user_c}.")
                                    },
                                )
                            } else {
                                (false, e)
                            }
                        })?;

                    rt.spawn(async move {
                        let listener = match tokio::net::TcpListener::from_std(std_listener) {
                            Ok(l) => l,
                            Err(_) => {
                                let _ = ended_tx.send(tunnel_id);
                                return;
                            }
                        };
                        let session = std::sync::Arc::new(handle);
                        let mut stop = stop_rx;
                        loop {
                            if *stop.borrow() {
                                break;
                            }
                            tokio::select! {
                                _ = stop.changed() => {
                                    if *stop.borrow() {
                                        break;
                                    }
                                }
                                accepted = listener.accept() => {
                                    let Ok((mut tcp, peer)) = accepted else { break };
                                    let _ = tcp.set_nodelay(true);
                                    let sess = session.clone();
                                    let host = rhost.clone();
                                    let mut conn_stop = stop.clone();
                                    tokio::spawn(async move {
                                        let Ok(ch) = sess
                                            .channel_open_direct_tcpip(host, rport as u32, "127.0.0.1", peer.port() as u32)
                                            .await
                                        else {
                                            return;
                                        };
                                        let mut stream = ch.into_stream();
                                        tokio::select! {
                                            _ = tokio::io::copy_bidirectional(&mut tcp, &mut stream) => {}
                                            _ = conn_stop.changed() => {}
                                        }
                                    });
                                }
                            }
                        }
                        let _ = session.disconnect(russh::Disconnect::ByApplication, "", "").await;
                        let _ = ended_tx.send(tunnel_id);
                    });

                    Ok((local_port, tunnel_id, stop_tx))
                })
                .await;

            let mut cb_outcome: Option<Result<String, (bool, String)>> = None;
            this.update(cx, |this, cx| {
                match res {
                    Ok((local_port, tunnel_id, stop_tx)) => {
                        if save_pw {
                            if let Some(pw) = override_pw {
                                if let Some(e) = this.cfg.direct_ssh.iter_mut().find(|e| e.id == ssh_id) {
                                    if e.user.is_empty() {
                                        e.user = user.clone();
                                    }
                                }
                                this.cfg.set_secret(&entry.secret_key(), Some(&pw));
                                let _ = this.cfg.save(&this.config_path);
                            }
                        }
                        let tunnel = ActiveServiceTunnel {
                            id: tunnel_id,
                            target_key: format!("ssh:{ssh_id}"),
                            device_id: None,
                            device_name: name,
                            service_name: item.name,
                            scheme: item.scheme.clone(),
                            remote_host: item.remote_host,
                            remote_port: item.remote_port,
                            path: item.path,
                            local_port,
                            session_id: None,
                            server_url: String::new(),
                            auth_token: String::new(),
                            stop_tx,
                        };
                        let url = tunnel.local_url();
                        this.active_tunnels.push(tunnel);
                        this.sync_tunnel_snapshot();
                        let note = open_tunnel_target(&item.scheme, &url, cx);
                        let done_msg = note.unwrap_or_else(|| format!("Túnel activo en {url}"));
                        if let Some(pop) = &mut this.service_popup {
                            pop.busy = false;
                            pop.needs_ssh_auth = false;
                            pop.pending_launch = None;
                            pop.status = done_msg.clone();
                        }
                        cb_outcome = Some(Ok(done_msg));
                    }
                    Err((need_auth, msg)) => {
                        if let Some(pop) = &mut this.service_popup {
                            pop.busy = false;
                            if need_auth {
                                pop.needs_ssh_auth = true;
                            }
                            pop.status = msg.clone();
                        }
                        cb_outcome = Some(Err((need_auth, msg)));
                    }
                }
                cx.notify();
            })
            .ok();
            if let (Some(cb), Some(outcome)) = (on_done, cb_outcome) {
                let _ = cx.update(|cx| cb(outcome, cx));
            }
        })
        .detach();
    }

    pub fn load_edit_device_services(&mut self, did: Uuid, cx: &mut Context<Self>) {
        self.edit_services.clear();
        self.edit_services_loading = true;
        self.edit_svc_status.clear();
        let Some(tok) = self.auth.as_ref().map(|a| a.token.clone()) else {
            self.edit_services_loading = false;
            return;
        };
        let base = self.base_url(cx);
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let r = reqwest::blocking::Client::builder()
                        .timeout(Duration::from_secs(12))
                        .build()
                        .ok()?
                        .get(format!("{base}/api/v1/devices/{did}/services"))
                        .bearer_auth(tok)
                        .send()
                        .ok()?;
                    if !r.status().is_success() {
                        return None;
                    }
                    r.json::<Vec<DeviceServiceDto>>().ok()
                })
                .await;
            this.update(cx, |this, cx| {
                if this.editing_device.as_ref().is_some_and(|(d, _, _)| *d == Some(did)) {
                    this.edit_services_loading = false;
                    if let Some(list) = res {
                        this.edit_services = list;
                    }
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn add_edit_device_service(&mut self, did: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tok) = self.auth.as_ref().map(|a| a.token.clone()) else { return };
        let name = self.edit_svc_name_in.read(cx).value();
        let host = self.edit_svc_host_in.read(cx).value();
        let port = self.edit_svc_port_in.read(cx).value();
        let path = self.edit_svc_path_in.read(cx).value();
        let scheme = self.edit_svc_scheme.clone();

        let (name, scheme, remote_host, remote_port, path) =
            match normalize_service_inputs(&name, &scheme, &host, &port, &path) {
                Ok(v) => v,
                Err(e) => {
                    self.edit_svc_status = e;
                    cx.notify();
                    return;
                }
            };

        let base = self.base_url(cx);
        let editing = self.edit_svc_editing;
        self.edit_svc_status = "Guardando servicio…".into();
        cx.notify();

        let req = UpsertDeviceServiceRequest {
            name,
            scheme,
            remote_host,
            remote_port,
            path,
        };
        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let c = reqwest::blocking::Client::builder()
                        .timeout(Duration::from_secs(15))
                        .build()
                        .map_err(|e| e.to_string())?;
                    let rb = match editing {
                        Some(sid) => c.patch(format!("{base}/api/v1/devices/{did}/services/{sid}")),
                        None => c.post(format!("{base}/api/v1/devices/{did}/services")),
                    };
                    let r = rb
                        .bearer_auth(tok)
                        .json(&req)
                        .send()
                        .map_err(|e| e.to_string())?;
                    if !r.status().is_success() {
                        let t = r.text().unwrap_or_default();
                        let msg = serde_json::from_str::<serde_json::Value>(&t)
                            .ok()
                            .and_then(|v| v.get("error").and_then(|s| s.as_str()).map(str::to_string))
                            .unwrap_or(t);
                        return Err(msg);
                    }
                    r.json::<DeviceServiceDto>().map_err(|e| e.to_string())
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                match res {
                    Ok(svc) => {
                        if let Some(slot) = this.edit_services.iter_mut().find(|s| s.id == svc.id) {
                            *slot = svc;
                            this.edit_svc_status = "Cambios guardados.".into();
                        } else {
                            this.edit_services.push(svc);
                            this.edit_svc_status = "Servicio guardado en la agenda.".into();
                        }
                        this.reset_edit_service_form(window, cx);
                    }
                    Err(e) => {
                        this.edit_svc_status = format!("Error: {e}");
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Vacía el formulario de servicios de Propiedades y vuelve al modo "Agregar".
    fn reset_edit_service_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.edit_svc_editing = None;
        self.edit_svc_scheme = "http".into();
        self.edit_svc_name_in.update(cx, |st, cx| st.set_value("", window, cx));
        self.edit_svc_host_in.update(cx, |st, cx| st.set_value("127.0.0.1", window, cx));
        self.edit_svc_port_in.update(cx, |st, cx| st.set_value("", window, cx));
        self.edit_svc_path_in.update(cx, |st, cx| st.set_value("/", window, cx));
    }

    /// Carga un servicio agendado en el formulario de Propiedades para editarlo.
    pub fn begin_edit_device_service(&mut self, svc: &ServiceItem, window: &mut Window, cx: &mut Context<Self>) {
        self.edit_svc_editing = svc.id;
        self.edit_svc_scheme = svc.scheme.clone();
        let path = if svc.path.is_empty() { "/".to_string() } else { svc.path.clone() };
        self.edit_svc_name_in.update(cx, |st, cx| st.set_value(svc.name.clone(), window, cx));
        self.edit_svc_host_in.update(cx, |st, cx| st.set_value(svc.remote_host.clone(), window, cx));
        self.edit_svc_port_in.update(cx, |st, cx| st.set_value(svc.remote_port.to_string(), window, cx));
        self.edit_svc_path_in.update(cx, |st, cx| st.set_value(path, window, cx));
        self.edit_svc_status = format!("Editando «{}». Cambiá los datos y tocá Guardar.", svc.name);
        cx.notify();
    }

    fn delete_edit_device_service(&mut self, did: Uuid, sid: Uuid, cx: &mut Context<Self>) {
        let Some(tok) = self.auth.as_ref().map(|a| a.token.clone()) else { return };
        let base = self.base_url(cx);
        if self.edit_svc_editing == Some(sid) {
            self.edit_svc_editing = None;
        }
        self.edit_services.retain(|s| s.id != sid);
        self.edit_svc_status.clear();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let ok = cx
                .background_executor()
                .spawn(async move {
                    reqwest::blocking::Client::builder()
                        .timeout(Duration::from_secs(12))
                        .build()
                        .ok()
                        .and_then(|c| {
                            c.delete(format!("{base}/api/v1/devices/{did}/services/{sid}"))
                                .bearer_auth(tok)
                                .send()
                                .ok()
                        })
                        .is_some_and(|r| r.status().is_success())
                })
                .await;
            this.update(cx, |this, cx| {
                if !ok {
                    this.edit_svc_status = "No se pudo eliminar el servicio.".into();
                    this.load_edit_device_services(did, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Lápiz en el popup de servicios: abre el editor (Propiedades del equipo o
    /// diálogo del SSH directo) con ese servicio cargado en el formulario.
    fn edit_popup_service(&mut self, svc: &ServiceItem, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pop) = self.service_popup.take() else { return };
        match pop.target {
            ServicePopupTarget::Device { device_id, hostname, .. } => {
                self.start_edit_device(Some(device_id), None, hostname, window, cx);
                self.begin_edit_device_service(svc, window, cx);
            }
            ServicePopupTarget::DirectSsh { id, .. } => {
                let Some(sid) = svc.id else { return };
                self.open_direct_ssh_dialog(Some(id), window, cx);
                let entry = crate::config::LocalServiceEntry {
                    id: sid,
                    name: svc.name.clone(),
                    scheme: svc.scheme.clone(),
                    remote_host: svc.remote_host.clone(),
                    remote_port: svc.remote_port,
                    path: svc.path.clone(),
                };
                self.begin_edit_direct_ssh_service(&entry, window, cx);
            }
        }
        cx.notify();
    }

    /// Papelera confirmada en el popup de servicios: borra en el servidor (equipo)
    /// o en la config local (SSH directo) y lo saca de la lista.
    fn delete_popup_service(&mut self, sid: Uuid, cx: &mut Context<Self>) {
        let Some(pop) = self.service_popup.as_mut() else { return };
        pop.confirm_delete = None;
        let removed = pop.services.iter().position(|s| s.id == Some(sid)).map(|i| pop.services.remove(i));
        let target = pop.target.clone();
        match target {
            ServicePopupTarget::DirectSsh { id, .. } => {
                if let Some(e) = self.cfg.direct_ssh.iter_mut().find(|e| e.id == id) {
                    e.services.retain(|s| s.id != sid);
                }
                let ok = self.cfg.save(&self.config_path).is_ok();
                if let Some(pop) = &mut self.service_popup {
                    pop.status = if ok { "Servicio eliminado.".into() } else { "No se pudo guardar la configuración.".into() };
                }
                cx.notify();
            }
            ServicePopupTarget::Device { device_id: did, .. } => {
                let Some(tok) = self.auth.as_ref().map(|a| a.token.clone()) else { return };
                let base = self.base_url(cx);
                if let Some(pop) = &mut self.service_popup {
                    pop.status = "Eliminando servicio…".into();
                }
                cx.notify();
                cx.spawn(async move |this, cx| {
                    let ok = cx
                        .background_executor()
                        .spawn(async move {
                            reqwest::blocking::Client::builder()
                                .timeout(Duration::from_secs(12))
                                .build()
                                .ok()
                                .and_then(|c| {
                                    c.delete(format!("{base}/api/v1/devices/{did}/services/{sid}"))
                                        .bearer_auth(tok)
                                        .send()
                                        .ok()
                                })
                                .is_some_and(|r| r.status().is_success())
                        })
                        .await;
                    this.update(cx, |this, cx| {
                        if let Some(pop) = &mut this.service_popup {
                            if pop.target.key() == format!("dev:{did}") {
                                if ok {
                                    pop.status = "Servicio eliminado.".into();
                                } else {
                                    pop.status = "No se pudo eliminar el servicio.".into();
                                    if let Some(svc) = removed {
                                        pop.services.push(svc);
                                    }
                                }
                            }
                        }
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
        }
    }

    /// Sección "SERVICIOS WEB / PROXY" dentro de Propiedades de cualquier equipo gestionado.
    pub fn render_edit_services_section(&mut self, did: Uuid, p: Palette, cx: &mut Context<Self>) -> Div {
        let section_head_lbl = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_xs()
            .font_semibold()
            .text_color(rgb(p.muted))
            .child(Icon::new(IconName::Globe).size(px(13.)).text_color(rgb(p.accent)))
            .child("SERVICIOS WEB / PROXY");

        let mut list_box = div().flex().flex_col().gap(px(5.));
        if self.edit_services_loading {
            list_box = list_box.child(div().text_xs().text_color(rgb(p.faint)).child("Cargando servicios…"));
        } else if self.edit_services.is_empty() {
            list_box = list_box.child(
                div()
                    .text_xs()
                    .text_color(rgb(p.faint))
                    .child("Sin servicios agendados. Agregá puertos como Frigate :5000 o cámaras LAN para abrirlos en 1 clic."),
            );
        } else {
            for svc in self.edit_services.clone() {
                let sid = svc.id;
                let editing_this = self.edit_svc_editing == Some(sid);
                let item = ServiceItem::from(svc.clone());
                let addr = if svc.scheme == "tcp" {
                    format!("tcp://{}:{}", svc.remote_host, svc.remote_port)
                } else {
                    format!("{}://{}:{}{}", svc.scheme, svc.remote_host, svc.remote_port, svc.path)
                };
                list_box = list_box.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(if editing_this { p.accent } else { p.border }))
                        .bg(rgb(if editing_this { p.active } else { p.canvas }))
                        .child(Icon::new(IconName::Globe).size(px(14.)).text_color(rgb(p.accent)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().text_xs().font_semibold().truncate().child(svc.name))
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .font_family(MONO)
                                        .text_color(rgb(p.faint))
                                        .truncate()
                                        .child(addr),
                                ),
                        )
                        .child(
                            icon_btn_sm(
                                SharedString::from(format!("ed-svc-edit-{sid}")),
                                IconName::Pencil,
                                "Editar servicio",
                                editing_this,
                                p,
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.begin_edit_device_service(&item, window, cx);
                            })),
                        )
                        .child(
                            icon_btn_sm(
                                SharedString::from(format!("ed-svc-del-{sid}")),
                                IconName::Trash,
                                "Eliminar servicio",
                                false,
                                p,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.delete_edit_device_service(did, sid, cx);
                            })),
                        ),
                );
            }
        }

        let mut presets = div().flex().flex_wrap().gap(px(5.));
        for (i, &(pname, pscheme, pport, ppath)) in SERVICE_PRESETS.iter().enumerate() {
            presets = presets.child(
                div()
                    .id(("ed-svc-pre", i))
                    .px(px(8.))
                    .py(px(3.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(rgb(p.border))
                    .bg(rgb(p.raised))
                    .cursor_pointer()
                    .text_size(px(11.))
                    .text_color(rgb(p.muted))
                    .hover(|s| s.text_color(rgb(p.text)).border_color(rgb(p.accent)))
                    .child(format!("{pname} :{pport}"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.edit_svc_scheme = pscheme.to_string();
                        this.edit_svc_name_in.update(cx, |st, cx| st.set_value(pname, window, cx));
                        this.edit_svc_host_in.update(cx, |st, cx| st.set_value("127.0.0.1", window, cx));
                        this.edit_svc_port_in.update(cx, |st, cx| st.set_value(pport.to_string(), window, cx));
                        this.edit_svc_path_in.update(cx, |st, cx| st.set_value(ppath, window, cx));
                        cx.notify();
                    })),
            );
        }

        let scheme_chip = |id: &'static str, label: &'static str, on: bool| {
            div()
                .id(id)
                .px(px(8.))
                .h(px(28.))
                .flex()
                .items_center()
                .rounded(px(7.))
                .border_1()
                .border_color(rgb(if on { p.accent } else { p.border }))
                .bg(rgb(if on { p.active } else { p.raised }))
                .text_xs()
                .text_color(rgb(if on { p.text } else { p.muted }))
                .cursor_pointer()
                .child(label)
        };

        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(section_head_lbl)
            .child(list_box)
            .child(presets)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().flex_1().child(Input::new(&self.edit_svc_name_in)))
                    .child(
                        scheme_chip("ed-svc-http", "http", self.edit_svc_scheme == "http").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.edit_svc_scheme = "http".into();
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        scheme_chip("ed-svc-https", "https", self.edit_svc_scheme == "https").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.edit_svc_scheme = "https".into();
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        scheme_chip("ed-svc-tcp", "tcp", self.edit_svc_scheme == "tcp").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.edit_svc_scheme = "tcp".into();
                                cx.notify();
                            },
                        )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().flex_1().child(Input::new(&self.edit_svc_host_in)))
                    .child(div().w(px(76.)).child(Input::new(&self.edit_svc_port_in)))
                    .when(self.edit_svc_scheme != "tcp", |d| {
                        d.child(div().w(px(90.)).child(Input::new(&self.edit_svc_path_in)))
                    })
                    .child(
                        ghost_btn(
                            "ed-svc-add",
                            Some(if self.edit_svc_editing.is_some() { IconName::Check } else { IconName::Plus }),
                            if self.edit_svc_editing.is_some() { "Guardar" } else { "Agregar" },
                            p,
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.add_edit_device_service(did, window, cx);
                        })),
                    )
                    .when(self.edit_svc_editing.is_some(), |d| {
                        d.child(icon_btn_sm("ed-svc-cancel", IconName::X, "Cancelar edición", false, p).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.reset_edit_service_form(window, cx);
                                this.edit_svc_status.clear();
                                cx.notify();
                            }),
                        ))
                    }),
            )
            .when(!self.edit_svc_status.is_empty(), |d| {
                d.child(div().text_xs().text_color(rgb(p.muted)).child(self.edit_svc_status.clone()))
            })
    }

    /// Popup selector de servicios agendados del equipo + prueba ad-hoc de puerto.
    pub fn render_service_popup(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let pop = self.service_popup.as_ref()?;
        let target_key = pop.target.key();
        let target_title = pop.target.title().to_string();
        let is_device = matches!(pop.target, ServicePopupTarget::Device { .. });
        let is_online = match pop.target {
            ServicePopupTarget::Device { online, .. } => online,
            ServicePopupTarget::DirectSsh { .. } => true,
        };
        let services = pop.services.clone();
        let loading = pop.loading;
        let busy = pop.busy;
        let status = pop.status.clone();
        let needs_device_pw = pop.needs_device_pw;
        let save_pw = pop.save_pw;
        let needs_ssh_auth = pop.needs_ssh_auth;
        let show_adhoc = pop.show_adhoc;
        let adhoc_scheme = pop.adhoc_scheme.clone();
        let pw_in = pop.pw_in.clone();
        let ssh_user_in = pop.ssh_user_in.clone();
        let ssh_pw_in = pop.ssh_pw_in.clone();
        let adhoc_host_in = pop.adhoc_host_in.clone();
        let adhoc_port_in = pop.adhoc_port_in.clone();
        let adhoc_path_in = pop.adhoc_path_in.clone();
        let has_pending = pop.pending_launch.is_some();
        let confirm_delete = pop.confirm_delete;

        let active_here: Vec<ActiveServiceTunnel> = self
            .active_tunnels
            .iter()
            .filter(|t| t.target_key == target_key)
            .cloned()
            .collect();

        let mut list = div().flex().flex_col().gap(px(6.));
        if loading {
            list = list.child(div().text_xs().text_color(rgb(p.muted)).child("Cargando servicios agendados…"));
        } else if services.is_empty() {
            list = list.child(
                div()
                    .text_xs()
                    .text_color(rgb(p.muted))
                    .child("Este equipo todavía no tiene servicios guardados. Podés probar un puerto abajo o agendarlos en Propiedades."),
            );
        } else {
            for (idx, svc) in services.into_iter().enumerate() {
                let active = active_here
                    .iter()
                    .find(|t| t.remote_host == svc.remote_host && t.remote_port == svc.remote_port)
                    .cloned();
                let addr_desc = if svc.scheme == "tcp" {
                    format!("tcp://{}:{}", svc.remote_host, svc.remote_port)
                } else {
                    format!("{}://{}:{}{}", svc.scheme, svc.remote_host, svc.remote_port, svc.path)
                };
                let launch = PendingLaunch {
                    service_id: svc.id,
                    name: svc.name.clone(),
                    scheme: svc.scheme.clone(),
                    remote_host: svc.remote_host.clone(),
                    remote_port: svc.remote_port,
                    path: svc.path.clone(),
                };
                let mut row = div()
                    .id(("svc-pop-item", idx))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(12.))
                    .py(px(9.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(if active.is_some() { p.accent } else { p.border }))
                    .bg(rgb(if active.is_some() { p.active } else { p.canvas }))
                    .child(Icon::new(IconName::Globe).size(px(16.)).text_color(rgb(p.accent)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_sm().font_semibold().truncate().child(svc.name.clone()))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .font_family(MONO)
                                    .text_color(rgb(p.muted))
                                    .truncate()
                                    .child(if let Some(a) = &active {
                                        format!("{addr_desc}  →  {}", a.local_url())
                                    } else {
                                        addr_desc
                                    }),
                            ),
                    );
                if let Some(sid) = svc.id {
                    if confirm_delete == Some(sid) {
                        row = row
                            .child(
                                div()
                                    .id(("svc-del-yes", idx))
                                    .px(px(10.))
                                    .h(px(30.))
                                    .flex()
                                    .items_center()
                                    .gap(px(5.))
                                    .rounded(px(8.))
                                    .bg(rgb(p.danger))
                                    .text_color(rgb(0xffffff))
                                    .text_xs()
                                    .font_semibold()
                                    .cursor_pointer()
                                    .child(Icon::new(IconName::Trash).size(px(13.)))
                                    .child("Eliminar")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.delete_popup_service(sid, cx);
                                    })),
                            )
                            .child(
                                icon_btn_sm(SharedString::from(format!("svc-del-no-{idx}")), IconName::X, "No eliminar", false, p)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(pop) = &mut this.service_popup {
                                            pop.confirm_delete = None;
                                        }
                                        cx.notify();
                                    })),
                            );
                        list = list.child(row);
                        continue;
                    }
                    let edit_item = svc.clone();
                    row = row
                        .child(
                            icon_btn_sm(SharedString::from(format!("svc-edit-{idx}")), IconName::Pencil, "Editar servicio", false, p)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.edit_popup_service(&edit_item, window, cx);
                                })),
                        )
                        .child(
                            icon_btn_sm(SharedString::from(format!("svc-del-{idx}")), IconName::Trash, "Eliminar servicio", false, p)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(pop) = &mut this.service_popup {
                                        pop.confirm_delete = Some(sid);
                                    }
                                    cx.notify();
                                })),
                        );
                }
                if let Some(act) = active {
                    let act_id = act.id;
                    let act_url = act.local_url();
                    let act_scheme = act.scheme.clone();
                    row = row
                        .child(
                            icon_btn_sm(
                                SharedString::from(format!("svc-open-{idx}")),
                                IconName::ExternalLink,
                                "Abrir popup",
                                true,
                                p,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(note) = open_tunnel_target(&act_scheme, &act_url, cx) {
                                    if let Some(pop) = &mut this.service_popup {
                                        pop.status = note;
                                    }
                                    cx.notify();
                                }
                            })),
                        )
                        .child(
                            icon_btn_sm(
                                SharedString::from(format!("svc-stop-{idx}")),
                                IconName::X,
                                "Cerrar túnel",
                                false,
                                p,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.close_service_tunnel(act_id, cx);
                            })),
                        );
                } else {
                    row = row.child(
                        primary_btn(
                            SharedString::from(format!("svc-go-{idx}")),
                            Some(IconName::ExternalLink),
                            if busy { "…" } else { "Abrir" },
                            p,
                        )
                        .h(px(30.))
                        .px(px(10.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !busy && is_online {
                                this.launch_service_item(launch.clone(), cx);
                            }
                        })),
                    );
                }
                list = list.child(row);
            }
        }

        let scheme_chip = |id: &'static str, label: &'static str, on: bool| {
            div()
                .id(id)
                .px(px(8.))
                .h(px(28.))
                .flex()
                .items_center()
                .rounded(px(7.))
                .border_1()
                .border_color(rgb(if on { p.accent } else { p.border }))
                .bg(rgb(if on { p.active } else { p.raised }))
                .text_xs()
                .text_color(rgb(if on { p.text } else { p.muted }))
                .cursor_pointer()
                .child(label)
        };

        let header = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(34.))
                    .rounded(px(9.))
                    .bg(rgba((p.accent << 8) | 0x22))
                    .text_color(rgb(p.accent))
                    .child(Icon::new(IconName::Globe).size(px(18.))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().text_base().font_semibold().truncate().child(format!("Servicios · {target_title}")))
                    .child(div().text_xs().text_color(rgb(p.muted)).child(if is_device {
                        "Túnel E2EE sobre AgentDesk: solo vive mientras esté abierto acá."
                    } else {
                        "Port forwarding SSH local: solo vive mientras esté abierto acá."
                    })),
            )
            .when_some(
                match self.service_popup.as_ref().map(|s| &s.target) {
                    Some(ServicePopupTarget::Device { device_id, hostname, .. }) => Some((*device_id, hostname.clone())),
                    _ => None,
                },
                |d, (did, hname)| {
                    d.child(
                        icon_btn_sm("svc-pop-cfg", IconName::Settings2, "Configurar servicios en Propiedades", false, p)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.service_popup = None;
                                this.start_edit_device(Some(did), None, hname.clone(), window, cx);
                            })),
                    )
                },
            )
            .when_some(
                match self.service_popup.as_ref().map(|s| &s.target) {
                    Some(ServicePopupTarget::DirectSsh { id, .. }) => Some(*id),
                    _ => None,
                },
                |d, ssh_id| {
                    d.child(
                        icon_btn_sm("svc-pop-cfg-ssh", IconName::Settings2, "Editar servicios SSH", false, p)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.service_popup = None;
                                this.open_direct_ssh_dialog(Some(ssh_id), window, cx);
                            })),
                    )
                },
            )
            .child(icon_btn_sm("svc-pop-close", IconName::X, "Cerrar", false, p).on_click(cx.listener(|this, _, _, cx| {
                this.service_popup = None;
                cx.notify();
            })));

        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x0000_0088))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.service_popup = None;
                        cx.notify();
                    }),
                )
                .child(
                    floating(p)
                        .id("service-popup-modal")
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .w(px(470.))
                        .max_h(relative(0.88))
                        .p(px(20.))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(header)
                        .child(div().id("svc-pop-scroll").max_h(px(260.)).overflow_y_scroll().child(list))
                        .when(needs_device_pw, |d| {
                            d.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.))
                                    .p(px(10.))
                                    .rounded(px(9.))
                                    .border_1()
                                    .border_color(rgb(p.border))
                                    .bg(rgb(p.canvas))
                                    .child(field_label("Contraseña de acceso del cliente", p))
                                    .child(Input::new(&pw_in).mask_toggle().prefix(Icon::new(IconName::Lock).size(px(15.))))
                                    .child(
                                        check_row("svc-save-pw", "Guardar contraseña cifrada en esta PC", save_pw, p)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                if let Some(pop) = &mut this.service_popup {
                                                    pop.save_pw = !pop.save_pw;
                                                }
                                                cx.notify();
                                            })),
                                    )
                                    .when(has_pending, |d| {
                                        d.child(
                                            primary_btn("svc-retry-pw", Some(IconName::ExternalLink), "Conectar y abrir", p)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    let pending = this.service_popup.as_ref().and_then(|p| p.pending_launch.clone());
                                                    if let Some(item) = pending {
                                                        this.launch_service_item(item, cx);
                                                    }
                                                })),
                                        )
                                    }),
                            )
                        })
                        .when(needs_ssh_auth, |d| {
                            d.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.))
                                    .p(px(10.))
                                    .rounded(px(9.))
                                    .border_1()
                                    .border_color(rgb(p.border))
                                    .bg(rgb(p.canvas))
                                    .child(field_label("Credenciales SSH para el túnel", p))
                                    .child(Input::new(&ssh_user_in).prefix(Icon::new(IconName::User).size(px(15.))))
                                    .child(Input::new(&ssh_pw_in).mask_toggle().prefix(Icon::new(IconName::Lock).size(px(15.))))
                                    .when(has_pending, |d| {
                                        d.child(
                                            primary_btn("svc-retry-ssh", Some(IconName::ExternalLink), "Conectar y abrir", p)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    let pending = this.service_popup.as_ref().and_then(|p| p.pending_launch.clone());
                                                    if let Some(item) = pending {
                                                        this.launch_service_item(item, cx);
                                                    }
                                                })),
                                        )
                                    }),
                            )
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    ghost_btn(
                                        "svc-toggle-adhoc",
                                        Some(if show_adhoc { IconName::ChevronUp } else { IconName::Plus }),
                                        "Probar puerto sin agendar",
                                        p,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(pop) = &mut this.service_popup {
                                            pop.show_adhoc = !pop.show_adhoc;
                                        }
                                        cx.notify();
                                    })),
                                ),
                        )
                        .when(show_adhoc, |d| {
                            d.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.))
                                    .p(px(10.))
                                    .rounded(px(9.))
                                    .border_1()
                                    .border_color(rgb(p.border))
                                    .bg(rgb(p.canvas))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.))
                                            .child(
                                                scheme_chip("svc-ah-http", "http", adhoc_scheme == "http").on_click(cx.listener(
                                                    |this, _, _, cx| {
                                                        if let Some(pop) = &mut this.service_popup {
                                                            pop.adhoc_scheme = "http".into();
                                                        }
                                                        cx.notify();
                                                    },
                                                )),
                                            )
                                            .child(
                                                scheme_chip("svc-ah-https", "https", adhoc_scheme == "https").on_click(cx.listener(
                                                    |this, _, _, cx| {
                                                        if let Some(pop) = &mut this.service_popup {
                                                            pop.adhoc_scheme = "https".into();
                                                        }
                                                        cx.notify();
                                                    },
                                                )),
                                            )
                                            .child(
                                                scheme_chip("svc-ah-tcp", "tcp", adhoc_scheme == "tcp").on_click(cx.listener(
                                                    |this, _, _, cx| {
                                                        if let Some(pop) = &mut this.service_popup {
                                                            pop.adhoc_scheme = "tcp".into();
                                                        }
                                                        cx.notify();
                                                    },
                                                )),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.))
                                            .child(div().flex_1().child(Input::new(&adhoc_host_in)))
                                            .child(div().w(px(78.)).child(Input::new(&adhoc_port_in)))
                                            .when(adhoc_scheme != "tcp", |d| {
                                                d.child(div().w(px(86.)).child(Input::new(&adhoc_path_in)))
                                            }),
                                    )
                                    .child(
                                        primary_btn("svc-ah-go", Some(IconName::ExternalLink), "Probar ahora", p)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let Some(pop) = &this.service_popup else { return };
                                                let host = pop.adhoc_host_in.read(cx).value();
                                                let port = pop.adhoc_port_in.read(cx).value();
                                                let path = pop.adhoc_path_in.read(cx).value();
                                                let scheme = pop.adhoc_scheme.clone();
                                                match normalize_service_inputs("Prueba rápida", &scheme, &host, &port, &path) {
                                                    Ok((_, scheme, remote_host, remote_port, path)) => {
                                                        let item = PendingLaunch {
                                                            service_id: None,
                                                            name: format!("{remote_host}:{remote_port}"),
                                                            scheme,
                                                            remote_host,
                                                            remote_port,
                                                            path,
                                                        };
                                                        if is_online {
                                                            this.launch_service_item(item, cx);
                                                        }
                                                    }
                                                    Err(e) => {
                                                        if let Some(pop) = &mut this.service_popup {
                                                            pop.status = e;
                                                        }
                                                        cx.notify();
                                                    }
                                                }
                                            })),
                                    ),
                            )
                        })
                        .when(!status.is_empty(), |d| {
                            d.child(div().text_xs().text_color(rgb(p.warning)).child(status))
                        }),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn tunnel_snapshot_filters_by_target_key() {
        let a = Uuid::from_u128(1);
        let b = Uuid::from_u128(2);
        {
            let mut g = ACTIVE_TUNNEL_SNAPSHOT.lock().unwrap_or_else(|e| e.into_inner());
            *g = vec![
                TunnelSnapshot {
                    id: a,
                    target_key: "dev:alpha".into(),
                    remote_host: "127.0.0.1".into(),
                    remote_port: 5000,
                    local_url: "http://127.0.0.1:41001/".into(),
                },
                TunnelSnapshot {
                    id: b,
                    target_key: "ssh:beta".into(),
                    remote_host: "192.168.1.10".into(),
                    remote_port: 8006,
                    local_url: "https://127.0.0.1:41002/".into(),
                },
            ];
        }
        let dev = active_tunnels_for_key("dev:alpha");
        assert_eq!(dev.len(), 1);
        assert_eq!(dev[0].0, a);
        assert_eq!(dev[0].2, 5000);
        assert!(active_tunnels_for_key("dev:missing").is_empty());
        ACTIVE_TUNNEL_SNAPSHOT.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}
