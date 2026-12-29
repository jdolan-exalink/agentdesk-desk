#![cfg_attr(windows, windows_subsystem = "windows")]

mod agenda_dup;
mod agenda_ui;
mod ai_config;
mod ai_context_ui;
mod ai_copilot;
mod calendar_ui;
mod client_type;
mod config;
mod device_menu;
mod consent_ui;
mod direct_ssh;
mod direct_rdp;
mod proxmox;
mod proxmox_pins;
mod proxmox_reports;
mod proxmox_services;
mod proxmox_scripts;
mod proxmox_tools;
mod proxmox_ui;
mod vnc_engine;
mod rdp_addr;
mod rdp_channels;
mod rdp_engine;
mod rdp_license;
mod rdp_view;
mod term_auth;
mod file_browser;
mod host;
mod group_order;
mod health_view;
mod md;
mod insights_ui;
mod pages;
mod session_panel;
mod session_restore;
mod session_switcher;
mod session_tabs;
mod recent;
#[cfg(windows)]
mod taskbar_tabs;
mod scripts_ui;
mod shell;
mod sso_ui;
mod ssh;
mod sftp_files;
mod ssh_persist;
mod ssh_signals;
mod ssh_term;
mod theme;
mod tickets_ui;
mod os_icons;
mod owner_claim;
mod peer_trust;
mod quick_menu;
mod keyboard_grab;
mod local_layout;
mod remote_keys;
mod reports_ui;
mod rmm_views;
mod service_proxy;
mod session_info;
mod side_switch;
mod ui;
mod updater;
mod viewer;
mod winsvc;
mod tray_cleanup;
mod mac_perms_ui;
#[cfg(unix)]
mod unix_instance;
#[cfg(any(windows, target_os = "linux"))]
mod install_ui;
#[cfg(target_os = "linux")]
mod linux_tray;

use agentdesk_protocol::{
    AddressBookEntryDto, AiChatMessageDto, AiChatRequest, AiChatResponse,
    AiChatSessionSummaryDto, AiExecuteActionRequest, AiProposedActionDto, AiSettingsDto,
    AuditEventDto, AuthResponse, AuthUserInfo, ChangePasswordRequest,
    ClientLookupResponse, CreateEnrollmentResponse,
    CreateSessionRequest, CreateSessionResponse, CreateUserRequest, DeviceDto, DeviceGroupDto,
    DirectConnectRequest, DirectConnectResponse, DocPageDto, LoginRequest, MfaSetupResponse,
    MfaVerifyRequest, ResolveTicketRequest, RmmCommandDto, RunCommandRequest, RunDiagnosticRequest,
    SessionDto, SetPersonalPasswordRequest, SupportTicketDto, UpdateAiSettingsRequest,
    UpsertAddressBookRequest, UserDto,
};
use config::{normalize_conn_code, normalize_server_url, now_unix, DesktopConfig, SavedWindowBounds};
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::input::{Input, InputEvent, InputState};

#[derive(Debug, Clone, serde::Deserialize)]
pub struct DeviceAlertDto {
    pub id: uuid::Uuid,
    pub severity: String,
    pub status: String,
    pub summary: String,
    pub current_value: f64,
    pub threshold: f64,
    pub unit: String,
}
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Icon, Sizable, Theme, ThemeMode};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use host::{runtime, start_embedded_host, HostEvent};
use session_panel::{FloatingPanelLaunch, FloatingSessionPanel, PanelEvent};
use rand::Rng;
use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use theme::{extract_resources, Palette, DARK, LIGHT};
use tokio::sync::watch;
use uuid::Uuid;
use viewer::{ReconnectTarget, RemoteSession, ViewerEndedNotice, ViewerLaunch};

/// El equipo destino es Linux (servidores del agente o un escritorio Linux): su terminal es bash.
/// Terminal remota con bash (Linux y macOS); Windows usa PowerShell/CMD.
pub(crate) fn uses_bash_shell(os_name: &str, kind: &str) -> bool {
    let lo = os_name.to_ascii_lowercase();
    is_linux_os(os_name, kind) || lo.contains("macos") || lo.contains("mac os") || lo.contains("darwin")
}

pub(crate) fn is_linux_os(os_name: &str, kind: &str) -> bool {
    if kind.eq_ignore_ascii_case("server") {
        return true;
    }
    let lo = os_name.to_ascii_lowercase();
    if lo.contains("windows") || lo.contains("macos") || lo.contains("darwin") {
        return false;
    }
    [
        "linux", "ubuntu", "debian", "fedora", "cachyos", "arch", "omarchy", "mint", "pop",
        "manjaro", "opensuse", "suse", "alpine", "rocky", "alma", "centos", "elementary",
        "zorin", "endeavour", "garuda", "kali",
    ]
    .iter()
    .any(|k| lo.contains(k))
}

fn startup_log(message: &str) {
    let log_dirs = [
        crate::config::app_data_dir().join("logs"),
        std::env::temp_dir().join("AgentDesk").join("logs"),
    ];
    for log_dir in log_dirs {
        if std::fs::create_dir_all(&log_dir).is_err() {
            continue;
        }
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log_dir.join("desktop-gpui-startup.log"))
        {
            use std::io::Write;
            let _ = writeln!(file, "{message}");
            return;
        }
    }
}

pub(crate) fn apply_theme(cx: &mut App, mode: ThemeMode) {
    Theme::change(mode, None, cx);
    let pal = if matches!(mode, ThemeMode::Dark) { DARK } else { LIGHT };
    Theme::update(cx, |theme| {
        theme.font_family = "Inter".into();
        theme.font_size = px(14.);
        theme.mono_font_family = ui::MONO.into();
        // Alinear los componentes (inputs, botones, foco) con los tokens de la maqueta.
        let c = &mut theme.colors;
        c.primary = rgb(pal.accent).into();
        c.primary_hover = rgb(pal.accent).into();
        c.primary_active = rgb(pal.accent).into();
        c.primary_foreground = rgb(0xFFFFFF).into();
        c.ring = rgb(pal.accent).into();
        c.caret = rgb(pal.accent).into();
        c.background = rgb(pal.canvas).into();
        c.foreground = rgb(pal.text).into();
        c.border = rgb(pal.border).into();
        c.input = rgb(pal.line2).into();
        c.muted = rgb(pal.raised).into();
        c.muted_foreground = rgb(pal.muted).into();
        c.popover = rgb(pal.panel).into();
        c.popover_foreground = rgb(pal.text).into();
        c.accent = rgb(pal.raised).into();
        c.accent_foreground = rgb(pal.text).into();
        c.selection = rgba((pal.accent << 8) | 0x40).into();
        c.success = rgb(pal.success).into();
        c.warning = rgb(pal.warning).into();
        c.danger = rgb(pal.danger).into();
    });
}

/// Icono del systray del cliente usando el logo oficial azul de AgentDesk (32x32).
fn build_client_tray_rgba() -> Vec<u8> {
    image::load_from_memory(include_bytes!("../../../logos/agentdesk-icono.png"))
        .expect("logo AgentDesk válido")
        .resize_exact(32, 32, image::imageops::FilterType::Lanczos3)
        .to_rgba8()
        .into_raw()
}

pub(crate) fn load_brand_logo_image(png_bytes: &[u8]) -> Arc<RenderImage> {
    let mut img_buf = image::load_from_memory(png_bytes)
        .expect("logo AgentDesk válido")
        .resize_exact(64, 64, image::imageops::FilterType::Lanczos3)
        .to_rgba8();
    // GPUI espera orden de canales BGRA en RenderImage
    for px in img_buf.pixels_mut() {
        px.0.swap(0, 2);
    }
    Arc::new(RenderImage::new(vec![image::Frame::new(img_buf)]))
}

#[cfg(windows)]
pub(crate) fn apply_win32_window_branding(window: &mut Window, title: &str) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        LoadImageW, SendMessageW, SetClassLongPtrW, SetWindowTextW, GCLP_HICON, GCLP_HICONSM,
        ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_DEFAULTCOLOR, WM_SETICON,
    };
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::Win32(h) = handle.as_raw() else {
        return None;
    };
    let hwnd_val = h.hwnd.get() as isize;
    let hwnd = HWND(hwnd_val as *mut _);
    let title_wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let _ = SetWindowTextW(hwnd, PCWSTR(title_wide.as_ptr()));
        if let Ok(hmod) = GetModuleHandleW(None) {
            if let Ok(hbig) = LoadImageW(hmod, PCWSTR(1 as *const u16), IMAGE_ICON, 32, 32, LR_DEFAULTCOLOR) {
                let _ = SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_BIG as usize), LPARAM(hbig.0 as isize));
                let _ = SetClassLongPtrW(hwnd, GCLP_HICON, hbig.0 as isize);
            }
            if let Ok(hsmall) = LoadImageW(hmod, PCWSTR(1 as *const u16), IMAGE_ICON, 16, 16, LR_DEFAULTCOLOR) {
                let _ = SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_SMALL as usize), LPARAM(hsmall.0 as isize));
                let _ = SetClassLongPtrW(hwnd, GCLP_HICONSM, hsmall.0 as isize);
            }
        }
    }
    Some(hwnd_val)
}

/// Ventana principal (Windows), para saber al reabrir después de actualizar si estaba oculta.
pub static MAIN_HWND: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// `true` si la ventana principal está oculta en la bandeja o minimizada: al reabrirse tras
/// actualizar, el cliente vuelve igual (con `--minimized`) en vez de saltar al frente.
pub fn main_window_hidden() -> bool {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindowVisible};
        let hwnd = MAIN_HWND.load(std::sync::atomic::Ordering::Relaxed);
        if hwnd == 0 {
            return true;
        }
        let hwnd = HWND(hwnd as *mut _);
        unsafe { !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() }
    }
    #[cfg(not(windows))]
    false
}

#[cfg(windows)]
fn focus_existing_window(title: &str) {
    use windows::core::PCWSTR;
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, SetForegroundWindow, ShowWindow, SW_RESTORE,
    };
    let wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    if let Ok(hwnd) = unsafe { FindWindowW(PCWSTR::null(), PCWSTR(wide.as_ptr())) } {
        unsafe {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

#[cfg(windows)]
fn spawn_client_tray(
    window_handle: isize,
    ready: std::sync::Arc<std::sync::atomic::AtomicBool>,
    allow_quit: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    use std::sync::atomic::Ordering;
    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetMessageW, PostMessageW, SetForegroundWindow, ShowWindow,
        TranslateMessage, MSG, SW_RESTORE, WM_CLOSE,
    };

    std::thread::spawn(move || {
        let mut built = None;
        let mut last_err = String::new();
        // Al iniciar sesión (sobre todo por Escritorio remoto) la barra de tareas puede tardar
        // en estar lista: se reintenta hasta 2 minutos antes de rendirse.
        const TRAY_ATTEMPTS: u32 = 60;
        for attempt in 0..TRAY_ATTEMPTS {
            let menu = Menu::new();
            let item_open = MenuItem::new("Abrir AgentDesk", true, None);
            let item_quit = MenuItem::new("Salir completamente", true, None);
            let _ = menu.append(&item_open);
            let _ = menu.append(&PredefinedMenuItem::separator());
            let _ = menu.append(&item_quit);
            let id_open = item_open.id().clone();
            let id_quit = item_quit.id().clone();

            let Ok(icon) = tray_icon::Icon::from_rgba(build_client_tray_rgba(), 32, 32) else {
                startup_log("tray: icon creation failed");
                return;
            };
            match TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_menu_on_left_click(false)
                .with_tooltip("AgentDesk — Cliente remoto")
                .with_icon(icon)
                .build()
            {
                Ok(tray) => {
                    built = Some((tray, id_open, id_quit));
                    break;
                }
                Err(error) => {
                    last_err = error.to_string();
                    if attempt + 1 < TRAY_ATTEMPTS {
                        std::thread::sleep(Duration::from_secs(2));
                    }
                }
            }
        }
        let Some((_tray, id_open, id_quit)) = built else {
            startup_log(&format!("tray: registration failed after retries: {last_err}"));
            return;
        };
        ready.store(true, Ordering::Relaxed);
        startup_log("tray: registered");

        let menu_allow_quit = allow_quit.clone();
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            let hwnd = HWND(window_handle as *mut _);
            if event.id == id_quit {
                menu_allow_quit.store(true, Ordering::Relaxed);
                unsafe {
                    let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            } else if event.id == id_open {
                unsafe {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                    let _ = SetForegroundWindow(hwnd);
                }
            }
        }));

        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                }
            ) {
                let hwnd = HWND(window_handle as *mut _);
                unsafe {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                    let _ = SetForegroundWindow(hwnd);
                }
            }
        }));

        unsafe {
            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Home,
    Devices,
    Support,
    Sessions,
    Agenda,
    Calendar,
    Monitoring,
    Automation,
    Ai,
    Reports,
    UsersMfa,
    Settings,
}

impl Page {
    fn label(self) -> &'static str {
        match self {
            Self::Home => "Inicio",
            Self::Devices => "Dispositivos",
            Self::Support => "Soporte",
            Self::Sessions => "Historial de sesiones",
            Self::Agenda => "Ordenadores y contactos",
            Self::Calendar => "Calendario",
            Self::Monitoring => "Alertas y terminal",
            Self::Automation => "Automatización",
            Self::Ai => "AgentDesk AI",
            Self::Reports => "Informes",
            Self::UsersMfa => "Usuarios y MFA",
            Self::Settings => "Ajustes",
        }
    }
}

#[derive(Clone)]
pub struct IncomingControl {
    pub session_id: Uuid,
    pub caller_name: String,
    pub allow_control: bool,
    pub stop_tx: watch::Sender<bool>,
}

fn generate_access_password() -> String {
    const CHARSET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut rng = rand::thread_rng();
    (0..8)
        .map(|_| CHARSET[rng.gen_range(0..CHARSET.len())] as char)
        .collect()
}

#[derive(Clone)]
pub struct DeviceContextMenu {
    pub pos: Point<Pixels>,
    pub device_id: Option<Uuid>,
    pub agenda_id: Option<Uuid>,
    pub history_idx: Option<usize>,
    pub hostname: String,
    pub connection_id: String,
    pub submenu: Option<&'static str>,
    /// Conexión directa (SSH o RDP guardada en esta PC) en vez de un equipo del servidor.
    pub direct: Option<(crate::client_type::ClientType, Uuid)>,
}

#[derive(Clone)]
pub struct GroupContextMenu {
    pub pos: Point<Pixels>,
    pub group_id: Uuid,
    pub group_name: String,
    pub my_permission: String,
}

#[derive(Clone)]
pub enum GroupModalMode {
    Create,
    Edit(Uuid),
}

#[derive(Clone)]
pub struct ConnectAuthPopup {
    pub connection_id: String,
    pub hostname: String,
    pub allow_control: bool,
    pub error: Option<String>,
    pub busy: bool,
    /// Conexión a un equipo gestionado (agenda / lista de equipos): la contraseña se envía
    /// con la sesión gestionada en vez de la conexión por ID.
    pub managed: Option<ManagedConnect>,
    /// Además de la contraseña, la persona frente al equipo tiene que aceptar.
    pub consent: bool,
}

#[derive(Clone)]
pub struct ManagedConnect {
    pub device_id: Uuid,
    pub ticket_id: Option<Uuid>,
    pub label: String,
    pub panel: Option<&'static str>,
    /// Además de la contraseña, la persona frente al equipo tiene que aceptar.
    pub consent: bool,
    pub windows_session: Option<agentdesk_protocol::WindowsSessionKey>,
}

#[derive(Clone, PartialEq, Eq)]
pub enum OcSelection {
    Group(Uuid),
    Device(Uuid),
    Agenda(Uuid),
    Recent(usize),
}

pub struct Client {
    pub cfg: DesktopConfig,
    pub config_path: std::path::PathBuf,
    pub main_hwnd: Option<isize>,
    pub main_window: Option<AnyWindowHandle>,
    pub incoming_panel_tx: Option<Sender<PanelEvent>>,
    /// Ventanas "¿Aceptás la conexión?" abiertas (sesión → bandera para cerrarla).
    pub consent_windows: Vec<(Uuid, std::sync::Arc<std::sync::atomic::AtomicBool>)>,
    pub connect_auth_popup: Option<ConnectAuthPopup>,
    pub connect_auth_pw_input: Entity<InputState>,
    /// Pide recrear (vaciar) el campo de contraseña en el próximo render.
    pub connect_auth_reset: bool,
    /// Tokens de reconexión (1 h) de equipos gestionados, solo en memoria.
    pub managed_grants: std::collections::HashMap<Uuid, (String, i64)>,
    /// Conexiones pedidas al servidor y todavía sin respuesta, por equipo ("m:<id>" o
    /// "d:<código>"). Evita abrir dos sesiones al mismo equipo con dos clics o con la
    /// auto-reconexión reintentando mientras la primera sigue en camino.
    pub connects_in_flight: std::collections::HashMap<String, Instant>,
    pub page: Page,
    pub dark: bool,
    pub brand_logo: Arc<RenderImage>,
    pub sidebar_compact: bool,
    /// Se está cambiando el ancho de la columna izquierda de Dispositivos (falta guardarlo).
    pub groups_col_dirty: bool,
    pub show_ai: bool,
    pub show_notifications: bool,
    pub settings_section: &'static str,
    pub ai_subtab: &'static str,
    pub oauth_device_code: Option<(String, String)>,
    pub home_tab_sessions: bool,
    pub show_easy_access: bool,
    pub selected_device_id: Option<Uuid>,
    pub devices_show_recent: bool,
    pub devices_show_all: bool,
    pub expanded_groups: HashSet<Uuid>,
    pub show_add_device_form: bool,
    pub selected_ticket_id: Option<Uuid>,
    pub dev_ctx_menu: Option<DeviceContextMenu>,
    pub grp_ctx_menu: Option<GroupContextMenu>,
    pub editing_device: Option<(Option<Uuid>, Option<Uuid>, String)>,
    pub edit_icon_kind: String,
    pub edit_accent_color: String,
    /// Contraseña fija del equipo en Propiedades (se guarda cifrada en esta PC).
    pub edit_password_in: Entity<InputState>,
    pub edit_pw_clear: bool,
    pub group_modal: Option<GroupModalMode>,
    pub sharing_group_id: Option<Uuid>,
    pub add_computer_modal_group: Option<Option<Uuid>>,
    pub add_contact_modal_group: Option<Option<Uuid>>,
    pub oc_selection: Option<OcSelection>,
    pub oc_show_recent: bool,
    pub oc_show_managed: bool,
    pub groups_initialized: bool,
    pub group_action_msg: String,
    pub oc_filter_in: Entity<InputState>,

    // Inputs
    pub global_search: Entity<InputState>,
    pub quick_id: Entity<InputState>,
    /// Desplegable de últimas conexiones bajo el cuadro del ID.
    pub quick_menu_open: bool,
    pub quick_menu_sel: Option<usize>,
    pub quick_menu_skip_change: bool,
    pub quick_password: Entity<InputState>,
    pub personal_pw_input: Entity<InputState>,
    pub owner_email_input: Entity<InputState>,
    pub server_url: Entity<InputState>,
    pub service_enroll_token_in: Entity<InputState>,
    pub login_email: Entity<InputState>,
    pub login_password: Entity<InputState>,
    pub login_mfa: Entity<InputState>,
    pub cur_pw_in: Entity<InputState>,
    pub new_pw_in: Entity<InputState>,
    pub new_pw_confirm_in: Entity<InputState>,
    pub ai_prompt: Entity<InputState>,
    pub ai_model_in: Entity<InputState>,
    pub ai_base_url_in: Entity<InputState>,
    pub ai_api_key_in: Entity<InputState>,

    // Devices / Assign / Enroll
    pub assign_conn_id: Entity<InputState>,
    pub assign_email: Entity<InputState>,
    pub assign_alias: Entity<InputState>,
    pub assign_group_idx: usize,
    /// Pedido de «Agregar equipo» en curso (el diálogo sigue abierto hasta la respuesta).
    pub assign_busy: bool,
    /// Error del último intento de agregar un equipo o contacto; se ve en el mismo diálogo.
    pub add_error: String,
    pub enroll_cmd_out: String,

    // Agenda / Groups
    pub only_favorites: bool,
    pub agenda_alias_in: Entity<InputState>,
    pub agenda_company_in: Entity<InputState>,
    pub agenda_contact_in: Entity<InputState>,
    pub agenda_notes_in: Entity<InputState>,
    pub new_agenda_device_idx: usize,
    pub new_agenda_group_idx: usize,
    pub group_name_in: Entity<InputState>,
    /// Buscador de la vista árbol de la libreta.
    pub tree_filter_in: Entity<InputState>,
    /// Ancho medido del árbol de la agenda: decide qué columnas entran.
    pub dev_tree_w: std::rc::Rc<std::cell::Cell<f32>>,
    pub group_desc_in: Entity<InputState>,
    pub share_email_in: Entity<InputState>,
    pub share_perm: String,

    // Tickets / Calendar / Users / RMM
    pub resolving_ticket: Option<(Uuid, String)>,
    pub resolve_outcome: String,
    pub resolve_summary_input: Entity<InputState>,
    /// Respuesta o nota interna en la ficha del ticket.
    pub ticket_comment_in: Entity<InputState>,
    pub rmm_device_idx: usize,
    pub rmm_dev_menu_open: bool,
    pub rmm_dev_picker_hover: bool,
    pub rmm_shell: String,
    pub rmm_command_in: Entity<InputState>,
    /// La terminal de este equipo necesita su contraseña (equipo, error a mostrar).
    pub term_pw_prompt: Option<(Uuid, Option<String>)>,
    pub term_pw_in: Entity<InputState>,
    /// Contraseña recién escrita, para el próximo comando a ese equipo.
    pub term_pw_once: Option<(Uuid, String)>,
    /// Comando que quedó esperando la contraseña.
    pub term_retry_cmd: Option<String>,
    pub rmm_hw_snapshot: Option<serde_json::Value>,
    pub rmm_diag_output: String,
    pub rmm_cmd_output: String,
    /// Última respuesta de diagnóstico (para dibujarla en vez de mostrar el JSON).
    pub rmm_diag_value: Option<serde_json::Value>,
    pub rmm_diag_kind: String,
    pub rmm_diag_device: Option<Uuid>,
    pub rmm_list_filter: Entity<InputState>,
    pub rmm_svc_filter: rmm_views::SvcFilter,
    /// Terminal remota en ventana emergente.
    pub term_open: bool,
    pub term_device: Option<Uuid>,
    pub term_log: Vec<rmm_views::TermEntry>,
    pub term_focus_pending: bool,
    pub term_scroll: ScrollHandle,
    pub device_alerts: Vec<DeviceAlertDto>,
    /// Bandeja: alertas del último día de los equipos visibles por grupos.
    pub alert_feed: Vec<reports_ui::FeedAlert>,
    pub alert_ignore_menu: Option<Uuid>,
    /// Informes: equipo elegido en el árbol, su informe y el panel en vivo.
    pub report_device: Option<Uuid>,
    pub report_data: Option<serde_json::Value>,
    pub report_loading: bool,
    pub report_tab: &'static str,
    pub report_collapsed: HashSet<Uuid>,
    pub live: std::collections::VecDeque<reports_ui::LiveSample>,
    pub live_error: String,
    pub live_running: Option<Uuid>,
    pub live_gen: u64,
    pub new_user_email_in: Entity<InputState>,
    pub new_user_name_in: Entity<InputState>,
    pub new_user_pw_in: Entity<InputState>,
    pub new_user_role: String,
    pub mfa_setup: Option<MfaSetupResponse>,
    pub mfa_verify_in: Entity<InputState>,

    // Local Embedded Host
    pub host_stop: Option<watch::Sender<bool>>,
    pub host_rx: Receiver<HostEvent>,
    pub host_tx: Sender<HostEvent>,
    pub local_device_id: Option<Uuid>,
    pub local_device_token: Option<String>,
    pub local_connection_id: String,
    pub local_password: String,
    pub local_access_status: String,
    /// Resultado de «Reparar» (Ajustes) y si falta confirmar «Empezar con un ID nuevo».
    pub repair_msg: String,
    pub repair_confirm_new_id: bool,
    pub show_local_password: bool,
    pub incoming_control: Option<IncomingControl>,
    /// Conexión invertida que pidió esta PC, y la pantalla que abrió la de otro.
    pub side_switch: Option<side_switch::SideSwitch>,
    pub reverse_view: Option<Uuid>,
    pub mac_perms: mac_perms_ui::MacPermsState,
    pub partner_allow_control: bool,

    // Auto-reconnect & Viewer lifecycle
    pub viewer_end_rx: Receiver<ViewerEndedNotice>,
    pub viewer_end_tx: Sender<ViewerEndedNotice>,
    pub active_viewer_count: usize,
    pub reconnect_prompt: Option<(String, ReconnectTarget)>,
    pub auto_reconnect: Option<(ReconnectTarget, Instant, u32)>,

    // Auth & Overlays
    pub login_open: bool,
    pub login_error: String,
    pub mfa_required: bool,
    pub account_menu_open: bool,
    pub change_pw_open: bool,
    pub change_pw_msg: String,
    pub session_restore_in_flight: bool,
    pub last_session_restore_try: Option<Instant>,

    // AI Copilot
    pub ai_provider: String,
    pub ai_autonomy: String,
    pub ai_redact_pii: bool,
    pub ai_device_idx: usize,
    pub ai_include_diag: bool,
    pub ai_settings: Option<AiSettingsDto>,
    pub ai_models: Vec<String>,
    pub ai_models_info: Vec<(String, String, Vec<String>)>,
    pub ai_models_loaded: bool,
    pub ai_selected_model: String,
    pub ai_reasoning_effort: String,
    pub ai_chat_model: String,
    pub ai_chat_effort: String,
    pub ai_chat_model_picker_open: bool,
    /// Popup de configuración IA abierto y desplegable activo dentro de él.
    pub ai_cfg_open: bool,
    pub ai_cfg_drop: Option<&'static str>,
    pub ai_ctx_open: bool,
    pub ai_ctx_family: &'static str,
    pub ai_ctx: crate::ai_context_ui::AiContexts,
    pub ai_ctx_input: Option<Entity<gpui_kit::component::input::TextareaState>>,
    /// Desplegable abierto en el panel de chat IA ("model" | "device").
    pub ai_chat_drop: Option<&'static str>,
    pub ai_usage: Option<crate::ai_config::AiUsageInfo>,
    pub ai_insights: Option<serde_json::Value>,
    pub ai_insights_days: i64,
    pub ai_insights_summary: String,
    pub ai_insights_busy: bool,
    pub health_group: Option<Uuid>,
    pub health_drop: bool,
    pub health_report: String,
    pub health_busy: bool,
    // Scripts y automatizaciones
    pub scripts: Vec<agentdesk_protocol::ScriptDto>,
    pub script_runs: Vec<agentdesk_protocol::ScriptRunDto>,
    pub script_schedules: Vec<agentdesk_protocol::ScriptScheduleDto>,
    pub script_run_open: Option<agentdesk_protocol::ScriptRunDto>,
    pub script_sel: Option<Uuid>,
    pub script_shell: &'static str,
    pub script_target: crate::scripts_ui::ScriptTarget,
    pub script_when: &'static str,
    pub script_drop: Option<&'static str>,
    pub script_status: String,
    pub script_busy: bool,
    pub script_generated: Option<agentdesk_protocol::UpsertScriptRequest>,
    pub script_name_in: Entity<InputState>,
    pub script_body_in: Entity<gpui_kit::component::input::TextareaState>,
    pub script_goal_in: Entity<InputState>,
    pub script_time_in: Entity<InputState>,
    /// Automatización 0.2.0 (tareas firmadas, políticas, asistente).
    pub auto: crate::scripts_ui::AutoState,
    /// SSH a servidores Linux: equipo elegido (id, nombre) y usuario.
    pub ssh_prompt: Option<(Uuid, String)>,
    /// Contraseñas de SSH directo para guardar (clave, usuario, contraseña).
    pub direct_ssh_save_tx: tokio::sync::mpsc::UnboundedSender<(String, String, String)>,
    /// Diálogo de conexión SSH directa: `Some(None)` nueva, `Some(Some(id))` editar.
    pub direct_ssh_edit: Option<Option<Uuid>>,
    /// Carpeta donde va una conexión directa nueva (se abrió con el + de esa carpeta).
    pub direct_new_group: Option<Uuid>,
    pub dssh_name_in: Entity<InputState>,
    pub dssh_host_in: Entity<InputState>,
    pub dssh_port_in: Entity<InputState>,
    pub dssh_user_in: Entity<InputState>,
    pub dssh_pw_in: Entity<InputState>,
    pub dssh_status: String,
    pub dssh_services: Vec<crate::config::LocalServiceEntry>,
    pub dssh_svc_scheme: String,
    pub dssh_svc_name_in: Entity<InputState>,
    pub dssh_svc_host_in: Entity<InputState>,
    pub dssh_svc_port_in: Entity<InputState>,
    pub dssh_svc_path_in: Entity<InputState>,
    /// Servicio local del SSH directo que se está editando (None = agregar).
    pub dssh_svc_editing: Option<Uuid>,
    /// Diálogo de conexión RDP directa: `Some(None)` nueva, `Some(Some(id))` editar.
    pub direct_rdp_edit: Option<Option<Uuid>>,
    /// Proxmox: diálogo, menús y estado de cada nodo/cluster.
    pub pve: crate::proxmox_ui::PveUi,
    pub drdp_name_in: Entity<InputState>,
    pub drdp_host_in: Entity<InputState>,
    pub drdp_port_in: Entity<InputState>,
    pub drdp_user_in: Entity<InputState>,
    pub drdp_pw_in: Entity<InputState>,
    pub drdp_status: String,
    pub drdp_fullscreen: bool,
    pub drdp_clipboard: bool,
    pub drdp_share: bool,
    pub drdp_folder_in: Entity<InputState>,
    /// Lo que las pestañas RDP piden guardar (contraseña recordada, huella del certificado).
    pub direct_rdp_save_tx: tokio::sync::mpsc::UnboundedSender<crate::rdp_view::RdpSave>,
    /// Proxy de servicios agendados por equipo y túneles activos.
    pub active_tunnels: Vec<crate::service_proxy::ActiveServiceTunnel>,
    pub service_popup: Option<crate::service_proxy::ServicePopupState>,
    pub tunnel_ended_tx: tokio::sync::mpsc::UnboundedSender<Uuid>,
    pub edit_services: Vec<agentdesk_protocol::DeviceServiceDto>,
    pub edit_services_loading: bool,
    pub edit_svc_scheme: String,
    pub edit_svc_name_in: Entity<InputState>,
    pub edit_svc_host_in: Entity<InputState>,
    pub edit_svc_port_in: Entity<InputState>,
    pub edit_svc_path_in: Entity<InputState>,
    pub edit_svc_status: String,
    /// Servicio agendado que se está editando en Propiedades (None = agregar uno nuevo).
    pub edit_svc_editing: Option<Uuid>,
    /// Propiedades de un servidor Linux: usuario/contraseña SSH y cómo abrir la terminal.
    pub edit_ssh_user_in: Entity<InputState>,
    pub edit_ssh_pw_in: Entity<InputState>,
    pub edit_ssh_mode: Option<crate::config::SshOpenMode>,
    pub edit_ssh_has_pw: bool,
    pub edit_ssh_pw_clear: bool,
    pub ssh_user_in: Entity<InputState>,
    /// Usuario a poner en el diálogo SSH la próxima vez que se dibuje.
    pub ssh_user_fill: Option<String>,
    pub ssh_pw_in: Entity<InputState>,
    /// Contraseña de la cuenta Linux (opcional) y si se recuerda.
    pub ssh_linux_pw_in: Entity<InputState>,
    pub ssh_remember: bool,
    /// Usuarios SSH guardados en el servidor para el equipo del diálogo.
    pub ssh_creds: Vec<crate::ssh::SshCred>,
    pub ssh_status: String,
    /// Comando curl de instalación del agente Linux (popup).
    pub agent_install_open: bool,
    pub agent_install: Option<agentdesk_protocol::AgentInstallResponse>,
    pub agent_install_status: String,
    pub agent_install_group: Option<Uuid>,
    pub agent_install_group_drop: bool,
    /// Servidores que ya existían al abrir el popup (para detectar el nuevo).
    pub agent_install_known: Vec<Uuid>,
    /// «Archivos» en un servidor Linux: la próxima terminal SSH a ese equipo abre el explorador.
    pub ssh_open_files: Option<(Uuid, std::time::Instant)>,
    pub agent_assign_id_in: Entity<InputState>,
    pub ai_chat_session_id: Option<Uuid>,
    pub ai_chat_sessions: Vec<AiChatSessionSummaryDto>,
    pub ai_chat_messages: Vec<AiChatMessageDto>,
    pub ai_callback_paste_in: Entity<InputState>,
    pub ai_status: String,
    pub ai_reply: String,
    pub ai_proposed_actions: Vec<AiProposedActionDto>,
    pub ai_busy: bool,

    // Loaded server state
    pub server_status: String,
    pub connect_status: String,
    pub report_status: String,
    /// 0.3.3: equipo no administrado cuyos datos piden la contraseña.
    pub report_locked: Option<uuid::Uuid>,
    pub report_unlock_pw: Entity<InputState>,
    /// Modal para pedir contraseña / comando manual al actualizar un equipo no administrado.
    pub force_update_popup: Option<crate::reports_ui::ForceUpdatePopupState>,
    pub force_update_pw_in: Entity<InputState>,
    /// Resultado de "Forzar actualización" en Informes (no es un error).
    pub update_notice: String,
    /// Equipos a los que se pidió actualizar: el aviso queda hasta que vuelven con la versión nueva.
    pub upd_watch: Vec<crate::reports_ui::UpdWatch>,
    /// Última versión del cliente que publica el servidor (llega con cada informe).
    pub latest_client_version: String,
    /// Ya se reabrieron las sesiones que quedaron abiertas al cerrar (una vez por arranque).
    pub sessions_restored: bool,
    /// Reabriendo las pestañas al iniciar: no cuentan como conexiones nuevas en Recientes.
    pub restoring_sessions: bool,
    pub auth: Option<AuthResponse>,
    pub devices: Vec<DeviceDto>,
    pub agenda: Vec<AddressBookEntryDto>,
    pub groups: Vec<DeviceGroupDto>,
    pub tickets: Vec<SupportTicketDto>,
    pub sessions: Vec<SessionDto>,
    pub cal: calendar_ui::CalState,
    pub agenda_x: agenda_ui::AgendaExtra,
    pub sso: sso_ui::SsoState,
    pub docs: Vec<DocPageDto>,
    pub audit: Vec<AuditEventDto>,
    pub users: Vec<UserDto>,

    // Rediseño: paleta de comandos, menú "Nuevo", filtros y pestañas
    pub focus_handle: FocusHandle,
    pub palette_open: bool,
    pub palette_query: Entity<InputState>,
    pub palette_sel: usize,
    pub plus_menu_open: bool,
    /// Diálogo «Agregar» de la libreta (grupo, dispositivo o usuario); lleva el grupo de contexto.
    pub add_hub: Option<Option<Uuid>>,
    /// Diálogo para fijar la contraseña de este equipo (desde la libreta).
    pub local_pw_dialog: bool,
    /// Refresco automático del estado de los equipos.
    pub last_dev_refresh: Instant,
    pub dev_refresh_inflight: bool,
    /// Avisos del servidor (equipo en línea / desconectado) para refrescar al instante.
    pub dev_events: crate::shell::DeviceEvents,
    /// Equipo al que se mandó Wake-on-LAN y todavía no apareció en línea (id, nombre, desde).
    pub wol_watch: Option<(Uuid, String, Instant)>,
    /// Confirmación para borrar un equipo desconectado (id, nombre).
    pub delete_confirm: Option<(Uuid, String)>,
    /// Conexión directa por borrar (pide confirmación).
    pub direct_delete_confirm: Option<(crate::client_type::ClientType, Uuid)>,
    /// Conexión directa marcada en la libreta (clic simple).
    pub selected_direct: Option<Uuid>,
    pub devices_filter: shell::DevFilter,
    pub drawer_tab: &'static str,
    pub monitor_tab: &'static str,
    /// 0 = control, 1 = solo ver, 2 = archivos.
    pub connect_mode: u8,
    /// Panel que abrirá el próximo visor (p. ej. "files" en modo archivos).
    pub pending_viewer_panel: Option<&'static str>,
    /// Actualizador del cliente (manifiesto firmado + consentimiento).
    pub updater: updater::Updater,
}

impl Client {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (cfg, config_path) = DesktopConfig::load();
        crate::local_layout::set_send_my_layout(cfg.send_my_layout);
        crate::updater::set_want_beta(cfg.beta_updates);
        let dark = cfg.is_dark();
        apply_theme(cx, if dark { ThemeMode::Dark } else { ThemeMode::Light });

        let server_val = cfg.server_url.clone();
        let last_email = cfg.last_email.clone();
        let owner_val = cfg.owner_email.clone();

        let script_inputs = crate::scripts_ui::new_inputs(window, cx);
        let auto_state = crate::scripts_ui::new_auto_state(window, cx);
        let mk = |window: &mut Window, cx: &mut Context<Self>, ph: &'static str, val: &str, mask: bool| {
            let v = val.to_string();
            cx.new(|cx| {
                let mut st = InputState::new(window, cx).placeholder(ph);
                if !v.is_empty() {
                    st = st.default_value(v);
                }
                if mask {
                    st = st.masked(true);
                }
                st
            })
        };

        let (host_tx, host_rx) = mpsc::channel();
        let (viewer_end_tx, viewer_end_rx) = mpsc::channel();

        let (dssh_tx, dssh_rx) = tokio::sync::mpsc::unbounded_channel();
        let (drdp_tx, drdp_rx) = tokio::sync::mpsc::unbounded_channel();
        let (tunnel_ended_tx, tunnel_ended_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut client = Self {
            cfg,
            config_path,
            main_hwnd: None,
            main_window: Some(window.window_handle()),
            incoming_panel_tx: None,
            consent_windows: Vec::new(),
            connect_auth_popup: None,
            connect_auth_reset: false,
            managed_grants: Default::default(),
            connects_in_flight: Default::default(),
            connect_auth_pw_input: mk(window, cx, "Contraseña del equipo remoto", "", true),
            page: Page::Home,
            dark,
            brand_logo: load_brand_logo_image(include_bytes!("../../../logos/agentdesk-icono.png")),
            sidebar_compact: false,
            groups_col_dirty: false,
            show_ai: false,
            show_notifications: false,
            settings_section: "account",
            ai_subtab: "oauth",
            oauth_device_code: None,
            home_tab_sessions: false,
            show_easy_access: false,
            selected_device_id: None,
            devices_show_recent: true,
            devices_show_all: true,
            expanded_groups: HashSet::new(),
            show_add_device_form: false,
            selected_ticket_id: None,
            dev_ctx_menu: None,
            grp_ctx_menu: None,
            editing_device: None,
            edit_icon_kind: "desktop".into(),
            edit_accent_color: String::new(),
            edit_password_in: mk(window, cx, "Contraseña fija del equipo (opcional)", "", true),
            edit_pw_clear: false,
            group_modal: None,
            sharing_group_id: None,
            add_computer_modal_group: None,
            add_contact_modal_group: None,
            oc_selection: None,
            oc_show_recent: true,
            oc_show_managed: true,
            groups_initialized: false,
            group_action_msg: String::new(),
            oc_filter_in: mk(window, cx, "Buscar ordenadores, grupos o contactos…", "", false),
            global_search: mk(window, cx, "Buscar ID, equipo, grupo o historial…", "", false),
            quick_id: mk(window, cx, "ID del asociado", "", false),
            // Demo: AGENTDESK_QUICK_MENU_DEMO arranca con el desplegable de recientes abierto.
            quick_menu_open: std::env::var_os("AGENTDESK_QUICK_MENU_DEMO").is_some(),
            quick_menu_sel: None,
            quick_menu_skip_change: false,
            quick_password: mk(window, cx, "Contraseña aleatoria o fija", "", true),
            personal_pw_input: mk(window, cx, "Nueva contraseña personal (mín. 8)", "", true),
            owner_email_input: mk(window, cx, "Email propietario (ej: tecnico@empresa.com)", &owner_val, false),
            server_url: mk(window, cx, "https://agentdesk.dolan.com.ar", &server_val, false),
            service_enroll_token_in: mk(window, cx, "Token enrolamiento para AgentDeskHost", "", false),
            login_email: mk(window, cx, "Correo o usuario de la empresa", &last_email, false),
            login_password: mk(window, cx, "Contraseña", "", true),
            login_mfa: mk(window, cx, "Código MFA 6 dígitos", "", false),
            cur_pw_in: mk(window, cx, "Contraseña actual", "", true),
            new_pw_in: mk(window, cx, "Nueva contraseña (mín. 6)", "", true),
            new_pw_confirm_in: mk(window, cx, "Repetir nueva contraseña", "", true),
            ai_prompt: mk(window, cx, "Preguntá sobre un equipo o un problema…", "", false),
            ai_model_in: mk(window, cx, "gpt-6-luna", "gpt-6-luna", false),
            ai_base_url_in: mk(window, cx, "https://api.openai.com/v1", "https://api.openai.com/v1", false),
            ai_api_key_in: mk(window, cx, "API Key (opcional si usás OAuth/Ollama)", "", true),
            ai_callback_paste_in: mk(window, cx, "Pegá aquí la URL de callback http://localhost:1455/auth/callback?code=… (opcional)", "", false),
            assign_conn_id: mk(window, cx, "ID de conexión (9 dígitos)", "", false),
            assign_email: mk(window, cx, "Email usuario registrado (opcional)", "", false),
            assign_alias: mk(window, cx, "Alias agenda (opcional)", "", false),
            assign_group_idx: 0,
            assign_busy: false,
            add_error: String::new(),
            enroll_cmd_out: String::new(),
            only_favorites: false,
            agenda_alias_in: mk(window, cx, "Alias / PC", "", false),
            agenda_company_in: mk(window, cx, "Empresa", "", false),
            agenda_contact_in: mk(window, cx, "Contacto", "", false),
            agenda_notes_in: mk(window, cx, "Notas (horario, detalles)", "", false),
            new_agenda_device_idx: 0,
            new_agenda_group_idx: 0,
            group_name_in: mk(window, cx, "Nombre del grupo", "", false),
            tree_filter_in: mk(window, cx, "Buscar grupo, equipo o ID", "", false),
            dev_tree_w: std::rc::Rc::new(std::cell::Cell::new(0.)),
            group_desc_in: mk(window, cx, "Descripción", "", false),
            share_email_in: mk(window, cx, "usuario@empresa.com", "", false),
            share_perm: "read_write".into(),
            resolving_ticket: None,
            resolve_outcome: "resolved".into(),
            resolve_summary_input: mk(window, cx, "Resumen de resolución del incidente…", "", false),
            ticket_comment_in: mk(window, cx, "Escribí una respuesta o una nota interna…", "", false),
            rmm_device_idx: 0,
            rmm_dev_menu_open: false,
            rmm_dev_picker_hover: false,
            rmm_shell: "powershell".into(),
            rmm_command_in: mk(window, cx, "Get-Service AgentDesk* | Format-Table -AutoSize", "", false),
            term_pw_prompt: None,
            term_pw_in: mk(window, cx, "Contraseña del equipo", "", true),
            term_pw_once: None,
            term_retry_cmd: None,
            rmm_hw_snapshot: None,
            rmm_diag_output: String::new(),
            rmm_cmd_output: String::new(),
            rmm_diag_value: None,
            rmm_diag_kind: String::new(),
            rmm_diag_device: None,
            rmm_list_filter: mk(window, cx, "Buscar…", "", false),
            rmm_svc_filter: Default::default(),
            term_open: false,
            term_device: None,
            term_log: Vec::new(),
            term_focus_pending: false,
            term_scroll: ScrollHandle::new(),
            device_alerts: Vec::new(),
            alert_feed: Vec::new(),
            alert_ignore_menu: None,
            report_device: None,
            report_data: None,
            report_loading: false,
            report_tab: "alerts",
            report_collapsed: HashSet::new(),
            live: reports_ui::new_live(),
            live_error: String::new(),
            live_running: None,
            live_gen: 0,
            new_user_email_in: mk(window, cx, "nuevo@empresa.com", "", false),
            new_user_name_in: mk(window, cx, "Nombre visible", "", false),
            new_user_pw_in: mk(window, cx, "Contraseña inicial (vacía = invitación por correo)", "", true),
            new_user_role: "technician".into(),
            mfa_setup: None,
            mfa_verify_in: mk(window, cx, "Código TOTP 6 dígitos", "", false),
            host_stop: None,
            host_rx,
            host_tx,
            local_device_id: None,
            local_device_token: None,
            local_connection_id: "Asignando…".into(),
            local_password: generate_access_password(),
            local_access_status: "Registrando este equipo…".into(),
            repair_msg: String::new(),
            repair_confirm_new_id: false,
            show_local_password: true,
            incoming_control: None,
            side_switch: None,
            reverse_view: None,
            mac_perms: mac_perms_ui::MacPermsState::initial(),
            partner_allow_control: true,
            viewer_end_rx,
            viewer_end_tx,
            active_viewer_count: 0,
            reconnect_prompt: None,
            auto_reconnect: None,
            login_open: false,
            login_error: String::new(),
            mfa_required: false,
            account_menu_open: false,
            change_pw_open: false,
            change_pw_msg: String::new(),
            session_restore_in_flight: false,
            last_session_restore_try: Some(Instant::now()),
            ai_provider: "chat_gpt_o_auth".into(),
            ai_autonomy: "human_approved_exec".into(),
            ai_redact_pii: true,
            ai_device_idx: 0,
            ai_include_diag: true,
            ai_settings: None,
            ai_models: Vec::new(),
            ai_models_info: Vec::new(),
            ai_models_loaded: false,
            ai_selected_model: "gpt-6-luna".into(),
            ai_reasoning_effort: "high".into(),
            ai_chat_model: "gpt-6-luna".into(),
            ai_chat_effort: "high".into(),
            ai_chat_model_picker_open: false,
            ai_cfg_open: false,
            ai_cfg_drop: None,
            ai_ctx_open: false,
            ai_ctx_family: "windows",
            ai_ctx: Default::default(),
            ai_ctx_input: None,
            ai_chat_drop: None,
            ai_usage: None,
            ai_insights: None,
            ai_insights_days: 30,
            ai_insights_summary: String::new(),
            ai_insights_busy: false,
            health_group: None,
            health_drop: false,
            health_report: String::new(),
            health_busy: false,
            scripts: Vec::new(),
            script_runs: Vec::new(),
            script_schedules: Vec::new(),
            script_run_open: None,
            script_sel: None,
            script_shell: "powershell",
            script_target: crate::scripts_ui::ScriptTarget::None,
            script_when: "now",
            script_drop: None,
            script_status: String::new(),
            script_busy: false,
            script_generated: None,
            script_name_in: script_inputs.0,
            script_body_in: script_inputs.1,
            script_goal_in: script_inputs.2,
            script_time_in: script_inputs.3,
            auto: auto_state,
            ssh_prompt: None,
            direct_ssh_save_tx: dssh_tx,
            direct_ssh_edit: None,
            direct_new_group: None,
            dssh_name_in: mk(window, cx, "Nombre (ej. VPS producción)", "", false),
            dssh_host_in: mk(window, cx, "Host o IP (ej. 203.0.113.10)", "", false),
            dssh_port_in: mk(window, cx, "22", "22", false),
            dssh_user_in: mk(window, cx, "Usuario (vacío: lo pide la terminal)", "", false),
            dssh_pw_in: mk(window, cx, "Contraseña (opcional, se guarda cifrada)", "", true),
            dssh_status: String::new(),
            dssh_services: Vec::new(),
            dssh_svc_scheme: "http".into(),
            dssh_svc_name_in: mk(window, cx, "Nombre (ej. Frigate)", "", false),
            dssh_svc_host_in: mk(window, cx, "127.0.0.1 o LAN", "127.0.0.1", false),
            dssh_svc_port_in: mk(window, cx, "Puerto", "", false),
            dssh_svc_path_in: mk(window, cx, "/", "/", false),
            dssh_svc_editing: None,
            direct_rdp_edit: None,
            pve: crate::proxmox_ui::PveUi::new(window, cx),
            drdp_name_in: mk(window, cx, "Nombre (ej. Servidor de archivos)", "", false),
            drdp_host_in: mk(window, cx, "Host o IP", "", false),
            drdp_port_in: mk(window, cx, "3389", "3389", false),
            drdp_user_in: mk(window, cx, "Usuario, DOMINIO\\usuario o usuario@dominio", "", false),
            drdp_pw_in: mk(window, cx, "Contraseña (opcional, se guarda cifrada)", "", true),
            drdp_status: String::new(),
            drdp_fullscreen: false,
            drdp_clipboard: true,
            drdp_share: true,
            drdp_folder_in: mk(window, cx, "Carpeta compartida (vacía: Descargas\\AgentDesk)", "", false),
            direct_rdp_save_tx: drdp_tx,
            active_tunnels: Vec::new(),
            service_popup: None,
            tunnel_ended_tx,
            edit_services: Vec::new(),
            edit_services_loading: false,
            edit_svc_scheme: "http".into(),
            edit_svc_name_in: mk(window, cx, "Nombre (ej. Frigate)", "", false),
            edit_svc_host_in: mk(window, cx, "127.0.0.1 o IP LAN", "127.0.0.1", false),
            edit_svc_port_in: mk(window, cx, "Puerto", "", false),
            edit_svc_path_in: mk(window, cx, "/", "/", false),
            edit_svc_status: String::new(),
            edit_svc_editing: None,
            edit_ssh_user_in: mk(window, cx, "Usuario SSH (ej. root)", "", false),
            edit_ssh_pw_in: mk(window, cx, "Contraseña SSH (opcional)", "", true),
            edit_ssh_mode: None,
            edit_ssh_has_pw: false,
            edit_ssh_pw_clear: false,
            ssh_user_in: mk(window, cx, "usuario (ej. root)", "root", false),
            ssh_user_fill: None,
            ssh_pw_in: mk(window, cx, "contraseña del servidor en AgentDesk", "", true),
            ssh_linux_pw_in: mk(window, cx, "contraseña de la cuenta (opcional)", "", true),
            ssh_remember: true,
            ssh_creds: Vec::new(),
            ssh_status: String::new(),
            agent_install_open: false,
            agent_install: None,
            agent_install_status: String::new(),
            agent_install_group: None,
            agent_install_group_drop: false,
            agent_install_known: Vec::new(),
            ssh_open_files: None,
            agent_assign_id_in: mk(window, cx, "ID de un servidor ya instalado (ej. AD-106562)", "", false),
            ai_chat_session_id: None,
            ai_chat_sessions: Vec::new(),
            ai_chat_messages: Vec::new(),
            ai_status: "Sin proveedor conectado — configurá ChatGPT OAuth, OpenAI o Ollama.".into(),
            ai_reply: String::new(),
            ai_proposed_actions: Vec::new(),
            ai_busy: false,
            server_status: "Verificando servidor…".into(),
            connect_status: String::new(),
            report_status: String::new(),
            report_locked: None,
            report_unlock_pw: mk(window, cx, "Contraseña del equipo", "", true),
            force_update_popup: None,
            force_update_pw_in: mk(window, cx, "Contraseña de acceso del equipo", "", true),
            update_notice: String::new(),
            upd_watch: Vec::new(),
            latest_client_version: String::new(),
            sessions_restored: false,
            restoring_sessions: false,
            auth: None,
            devices: Vec::new(),
            agenda: Vec::new(),
            groups: Vec::new(),
            tickets: Vec::new(),
            sessions: Vec::new(),
            cal: Default::default(),
            agenda_x: Default::default(),
            sso: Default::default(),
            docs: Vec::new(),
            audit: Vec::new(),
            users: Vec::new(),
            focus_handle: cx.focus_handle(),
            palette_open: false,
            palette_query: mk(window, cx, "Buscá un equipo, un ID o una acción", "", false),
            palette_sel: 0,
            plus_menu_open: false,
            add_hub: None,
            local_pw_dialog: false,
            last_dev_refresh: Instant::now(),
            dev_refresh_inflight: false,
            dev_events: Default::default(),
            wol_watch: None,
            delete_confirm: None,
            direct_delete_confirm: None,
            selected_direct: None,
            devices_filter: shell::DevFilter::All,
            drawer_tab: "general",
            monitor_tab: "alerts",
            connect_mode: 0,
            pending_viewer_panel: None,
            updater: updater::Updater::default(),
        };

        window.focus(&client.focus_handle, cx);
        cx.subscribe_in(&client.palette_query, window, |this, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::PressEnter { .. } => this.run_palette_selected(window, cx),
            InputEvent::Change => {
                this.palette_sel = 0;
                cx.notify();
            }
            _ => {}
        })
        .detach();

        cx.subscribe(&client.tree_filter_in, |_, _, _: &InputEvent, cx| cx.notify()).detach();
        // Vista previa de la libreta en árbol sin servidor: AGENTDESK_TREE_DEMO=1.
        if std::env::var("AGENTDESK_TREE_DEMO").is_ok_and(|v| v == "1") {
            client.apply_tree_demo();
            client.apply_auto_demo(window, cx);
            // AGENTDESK_DEMO_PAGE=tabs: tres conexiones (sin servidor) en pestañas.
            // AGENTDESK_DEMO_PAGE=tabsdup: dos conexiones abiertas (ws de prueba en :9771) y a
            // los 3 s se vuelve a pedir la primera: debe traer esa pestaña, no abrir otra.
            if std::env::var("AGENTDESK_DEMO_PAGE").is_ok_and(|v| v == "tabsdup") {
                cx.defer_in(window, |this, _, cx| {
                    for d in this.devices.iter().take(2).cloned().collect::<Vec<_>>() {
                        let t = ReconnectTarget::Managed { device_id: d.id, label: d.hostname.clone(), allow_control: true, consent: false, windows_session: None };
                        this.open_viewer_with_panel(Uuid::new_v4(), "ws://127.0.0.1:9771/demo".into(), true, d.hostname.clone(), Some(t), None, cx);
                    }
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(Duration::from_secs(3)).await;
                        let _ = this.update(cx, |this, cx| {
                            if let Some(d) = this.devices.first().cloned() {
                                this.start_managed_session(d.id, None, true, d.hostname, cx);
                            }
                        });
                    })
                    .detach();
                });
            }
            // AGENTDESK_DEMO_PAGE=tabsrace: dos sesiones al mismo equipo que llegan cruzadas
            // (como la auto-reconexión duplicada) y una a otro equipo: deben quedar 2 pestañas.
            if std::env::var("AGENTDESK_DEMO_PAGE").is_ok_and(|v| v == "tabsrace") {
                cx.defer_in(window, |this, _, cx| {
                    let devs: Vec<_> = this.devices.iter().take(2).cloned().collect();
                    for d in [&devs[0], &devs[0], &devs[1]] {
                        let t = ReconnectTarget::Managed { device_id: d.id, label: d.hostname.clone(), allow_control: true, consent: false, windows_session: None };
                        this.open_viewer_with_panel(Uuid::new_v4(), "ws://127.0.0.1:9/demo".into(), true, d.hostname.clone(), Some(t), None, cx);
                    }
                });
            }
            // AGENTDESK_DEMO_PAGE=reports|reports-org|notif: Informes / bandeja con datos de ejemplo
            // y el panel en vivo con muestras reales de esta PC.
            if let Ok(pg) = std::env::var("AGENTDESK_DEMO_PAGE") {
                if pg.starts_with("reports") || pg == "notif" {
                    cx.defer_in(window, move |this, _, cx| this.demo_reports(&pg, cx));
                } else if pg.starts_with("cal") || pg == "notes" || pg == "csvimport" || pg == "sso" {
                    cx.defer_in(window, move |this, window, cx| this.demo_calendar(&pg, window, cx));
                }
            }
            if std::env::var("AGENTDESK_DEMO_PAGE").is_ok_and(|v| v == "tabs") {
                cx.defer_in(window, |this, _, cx| {
                    for name in ["ADM2", "ISLA 1", "Milagros Oficina"] {
                        this.open_viewer_with_panel(Uuid::new_v4(), "ws://127.0.0.1:9/demo".into(), true, name.into(), None, None, cx);
                    }
                });
            }
        }
        // AGENTDESK_QUICK_MENU_DEMO=1 (o =texto, que se escribe en el cuadro): Inicio con el
        // desplegable de recientes abierto.
        if let Ok(q) = std::env::var("AGENTDESK_QUICK_MENU_DEMO") {
            client.page = Page::Home;
            if q != "1" {
                client.quick_menu_skip_change = true;
                client.quick_id.update(cx, |st, cx| st.set_value(q, window, cx));
            }
        }
        client.check_server(cx);
        client.schedule_update_checks(cx);
        client.restart_host(cx);

        for inp in [&client.login_email, &client.login_password, &client.login_mfa] {
            cx.subscribe(inp, |this, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.login(cx);
                }
            })
            .detach();
        }
        client.bind_quick_connect_enter(&client.quick_id, window, cx);
        client.bind_quick_id_menu(&client.quick_id, window, cx);
        client.bind_quick_connect_enter(&client.quick_password, window, cx);
        client.bind_global_search_enter(window, cx);
        client.bind_connect_auth_pw_enter(window, cx);
        for inp in [&client.cur_pw_in, &client.new_pw_in, &client.new_pw_confirm_in] {
            client.bind_change_password_enter(inp, window, cx);
        }
        cx.subscribe_in(&client.personal_pw_input, window, |this, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.set_personal_password(true, Some(window), cx);
            }
        })
        .detach();
        client.bind_ai_prompt_enter(&client.ai_prompt, window, cx);
        cx.subscribe_in(&client.rmm_command_in, window, |this, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.submit_terminal(window, cx);
            }
        })
        .detach();
        cx.subscribe_in(&client.term_pw_in, window, |this, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.unlock_terminal(window, cx);
            }
        })
        .detach();
        cx.subscribe(&client.rmm_list_filter, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();

        // Poll host events, viewer disconnect notices, and auto-reconnect every 250ms
        let weak = cx.entity().downgrade();
        window
            .spawn(cx, async move |cx| loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let keep = cx
                    .update(|_, cx| {
                        let Some(ent) = weak.upgrade() else { return false };
                        ent.update(cx, |this, cx| this.poll_background(cx));
                        true
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            })
            .detach();
        client.drain_direct_ssh_saves(dssh_rx, cx);
        client.drain_direct_rdp_saves(drdp_rx, cx);
        client.drain_tunnel_ends(tunnel_ended_rx, cx);

        client
    }

    pub fn palette(&self) -> Palette {
        if self.dark { DARK } else { LIGHT }
    }

    fn bind_quick_connect_enter(
        &self,
        input: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.subscribe_in(input, window, |this, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.initiate_connect_from_home(Some(window), cx);
            }
        })
        .detach();
    }

    fn bind_global_search_enter(&self, window: &mut Window, cx: &mut Context<Self>) {
        cx.subscribe_in(
            &self.global_search,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.handle_search_enter(window, cx);
                }
            },
        )
        .detach();
    }

    fn bind_connect_auth_pw_enter(&self, window: &mut Window, cx: &mut Context<Self>) {
        cx.subscribe_in(
            &self.connect_auth_pw_input,
            window,
            |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.submit_connect_auth_popup(cx);
                }
            },
        )
        .detach();
    }

    fn bind_ai_prompt_enter(
        &self,
        input: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.subscribe_in(input, window, |this, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.ask_ai(window, cx);
            }
        })
        .detach();
    }

    pub fn set_theme_dark(&mut self, dark: bool, cx: &mut Context<Self>) {
        self.dark = dark;
        self.cfg.set_dark(dark);
        let _ = self.cfg.save(&self.config_path);
        apply_theme(cx, if dark { ThemeMode::Dark } else { ThemeMode::Light });
        cx.notify();
    }

    pub fn is_admin(&self) -> bool {
        self.auth.as_ref().is_some_and(|a| {
            let r = a.user.role.to_ascii_lowercase();
            r.contains("admin")
        })
    }

    fn account_initials(&self) -> String {
        let Some(auth) = &self.auth else { return String::new() };
        let parts: Vec<_> = auth.user.display_name.split_whitespace().collect();
        let init: String = parts
            .first()
            .into_iter()
            .chain(parts.last().filter(|_| parts.len() > 1))
            .filter_map(|p| p.chars().find(|c| c.is_alphanumeric()))
            .collect::<String>()
            .to_uppercase();
        if init.is_empty() { "U".into() } else { init }
    }

    pub fn base_url(&self, cx: &App) -> String {
        normalize_server_url(&self.server_url.read(cx).value())
    }

    pub fn restart_host(&mut self, cx: &App) {
        if let Some(prev) = self.host_stop.take() {
            let _ = prev.send(true);
        }
        if winsvc::ui_should_use_service() {
            self.host_stop = Some(winsvc::start_service_poller(self.host_tx.clone()));
            return;
        }
        let srv = self.base_url(cx);
        let owner = {
            let t = self.cfg.owner_email.trim().to_string();
            if t.is_empty() { None } else { Some(t) }
        };
        if self.local_password.is_empty() {
            self.local_password = generate_access_password();
        }
        self.host_stop = Some(start_embedded_host(
            srv,
            self.local_password.clone(),
            owner,
            self.host_tx.clone(),
        ));
    }

    fn poll_background(&mut self, cx: &mut Context<Self>) {
        let mut dirty = false;
        self.tick_device_status(cx);
        dirty |= self.tick_mac_perms();
        while let Ok(ev) = self.host_rx.try_recv() {
            dirty = true;
            match ev {
                HostEvent::Status(s) => self.local_access_status = s,
                HostEvent::Registered {
                    device_id,
                    connection_id,
                    device_token,
                    password,
                } => {
                    // Otro ID que el de la última vez: este equipo fue borrado del servidor
                    // (a mano o por 3 meses sin conexión) y se registró de nuevo, así que su
                    // contraseña fija ya no existe.
                    if self.cfg.last_local_device_id.is_some_and(|old| old != device_id) {
                        self.cfg.personal_password_set = false;
                        self.local_access_status = "Este equipo se registró de nuevo con otro ID".into();
                    }
                    if self.cfg.last_local_device_id != Some(device_id) {
                        self.cfg.last_local_device_id = Some(device_id);
                        let _ = self.cfg.save(&self.config_path);
                    }
                    self.local_device_id = Some(device_id);
                    self.local_connection_id = connection_id.clone();
                    self.local_device_token = Some(device_token);
                    self.local_password = password;
                    self.local_access_status = format!("En línea (ID: {connection_id})");
                    self.claim_own_device(cx);
                }
                HostEvent::PasswordRotated(pw) => {
                    self.local_password = pw;
                    self.local_access_status = "Contraseña aleatoria renovada".into();
                }
                HostEvent::IncomingStarted {
                    session_id,
                    caller_name,
                    allow_control,
                    stop_tx,
                    chat_tx,
                } => {
                    // The password was single-use and is already dead; a new one appears when
                    // the session ends (never on screen while someone is watching it).
                    self.local_password.clear();
                    self.incoming_control = Some(IncomingControl {
                        session_id,
                        caller_name: caller_name.clone(),
                        allow_control,
                        stop_tx: stop_tx.clone(),
                    });
                    self.local_access_status = format!("Sesión entrante activa con {caller_name}");
                    let (ptx, prx) = mpsc::channel();
                    self.incoming_panel_tx = Some(ptx);
                    FloatingSessionPanel::open(
                        FloatingPanelLaunch {
                            caller_name,
                            allow_control,
                            connection_id: self.local_connection_id.clone(),
                            dark: self.dark,
                            logo: self.brand_logo.clone(),
                            stop_tx: stop_tx.clone(),
                            stop_rx: stop_tx.subscribe(),
                            chat_tx,
                            incoming_rx: prx,
                        },
                        cx,
                    );
                    #[cfg(windows)]
                    if let Some(hwnd) = self.main_hwnd {
                        use windows::Win32::Foundation::HWND;
                        use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
                        unsafe {
                            let _ = ShowWindow(HWND(hwnd as *mut _), SW_HIDE);
                        }
                    }
                }
                HostEvent::IncomingChat { sender, text } => {
                    if let Some(ptx) = &self.incoming_panel_tx {
                        let _ = ptx.send(PanelEvent::Chat { sender, text });
                    }
                }
                HostEvent::RemoteVoice(on) => {
                    if let Some(ptx) = &self.incoming_panel_tx {
                        let _ = ptx.send(PanelEvent::RemoteVoice(on));
                    }
                }
                HostEvent::Recording(on) => {
                    if let Some(ptx) = &self.incoming_panel_tx {
                        let _ = ptx.send(PanelEvent::Recording(on));
                    }
                }
                HostEvent::IncomingToast(msg) => {
                    if let Some(ptx) = &self.incoming_panel_tx {
                        let _ = ptx.send(PanelEvent::Toast(msg));
                    }
                }
                HostEvent::SwitchRequested(offer) => self.open_reverse_view(offer, cx),
                HostEvent::MacPermissionsNeeded => self.show_mac_perms(),
                HostEvent::ConsentRequested(req) => {
                    if !self.consent_windows.iter().any(|(id, _)| *id == req.session_id) {
                        let closed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                        self.consent_windows.push((req.session_id, closed.clone()));
                        self.local_access_status = format!("{} pide conectarse: aceptá o rechazá", req.caller_name);
                        consent_ui::ConsentWindow::open(req, self.dark, closed, cx);
                    }
                }
                HostEvent::ConsentClosed(sid) => {
                    self.consent_windows.retain(|(id, flag)| {
                        if *id == sid {
                            flag.store(true, std::sync::atomic::Ordering::Release);
                        }
                        *id != sid
                    });
                }
                HostEvent::IncomingEnded => {
                    self.incoming_control = None;
                    if let Some(ptx) = self.incoming_panel_tx.take() {
                        let _ = ptx.send(PanelEvent::Close);
                    }
                    // La ventana ya no salta al frente al terminar (Juan, 2026-12-11).
                    self.local_access_status = "Sesión entrante finalizada".into();
                }
            }
        }

        dirty |= self.tick_side_switch(cx);

        while let Ok(notice) = self.viewer_end_rx.try_recv() {
            dirty = true;
            self.active_viewer_count = self.active_viewer_count.saturating_sub(1);
            if let Some(target) = notice.target {
                if notice.reboot_pending {
                    self.auto_reconnect = Some((
                        target,
                        Instant::now() + Duration::from_secs(20),
                        0,
                    ));
                    self.connect_status =
                        "Reinicio remoto detectado: auto-reconexión programada".into();
                } else if self.auto_reconnect.is_none() {
                    // Se cortó sin que nadie colgara: reconectar solo, con el token de
                    // reconexión o la contraseña guardada. Solo se pide contraseña si cambió.
                    self.connect_status = format!("Se cortó la conexión ({}): reconectando…", notice.reason);
                    self.auto_reconnect = Some((target, Instant::now(), 0));
                }
            }
        }

        if let Some((target, last, attempts)) = self.auto_reconnect.clone() {
            // Si esa conexión ya volvió a estar abierta (por ejemplo, el técnico la abrió a mano
            // o la pestaña se reconectó sola), no reintentar ni avisar "ya tenés una conexión".
            let (tdev, tcode) = match &target {
                ReconnectTarget::Managed { device_id, .. } => (Some(*device_id), String::new()),
                ReconnectTarget::Direct { connection_id, .. } => (None, connection_id.clone()),
            };
            // Un servidor Linux no tiene pantalla: su pestaña SSH se reconecta sola, y
            // "reconectar" acá solo volvería a abrir el diálogo de SSH una y otra vez.
            let is_server = tdev.is_some_and(|id| self.devices.iter().any(|d| d.id == id && d.kind == "server"));
            if is_server || self.has_open_connection(tdev, &tcode, cx) {
                self.auto_reconnect = None;
                self.connect_status.clear();
                dirty = true;
            } else if self.connect_pending(Self::connect_key(tdev, &tcode), false) {
                // El pedido anterior sigue en camino: esperar su respuesta, no duplicarlo.
                // (Antes otra pestaña abierta, aunque fuera de otro equipo, cancelaba la
                // reconexión; y si el servidor tardaba más de 4 s se pedía otra sesión.)
            } else if Instant::now() >= last && last.elapsed() >= Duration::from_secs(4) {
                if attempts >= 150 {
                    self.auto_reconnect = None;
                    self.connect_status =
                        "Auto-reconexión cancelada tras 10 minutos sin respuesta".into();
                } else if !self.reconnect_target_ready(&target) {
                    // Equipo todavía apagado o reiniciando: esperar sin crear sesiones.
                    self.auto_reconnect = Some((target.clone(), Instant::now(), attempts + 1));
                } else {
                    self.auto_reconnect = Some((target.clone(), Instant::now(), attempts + 1));
                    self.execute_reconnect_target(target, cx);
                    if self.connect_auth_popup.is_some() {
                        // Hace falta la contraseña nueva: la pide el popup, se deja de reintentar.
                        // El popup está en la ventana principal, que suele quedar detrás de la
                        // sesión: traerla al frente para que se vea.
                        self.auto_reconnect = None;
                        #[cfg(windows)]
                        if let Some(hwnd) = self.main_hwnd {
                            use windows::Win32::Foundation::HWND;
                            use windows::Win32::UI::WindowsAndMessaging::{SetForegroundWindow, ShowWindow, SW_RESTORE};
                            unsafe {
                                let _ = ShowWindow(HWND(hwnd as *mut _), SW_RESTORE);
                                let _ = SetForegroundWindow(HWND(hwnd as *mut _));
                            }
                        }
                    }
                }
                dirty = true;
            }
        }

        if self.auth.is_none()
            && !self.session_restore_in_flight
            && self
                .cfg
                .saved_auth_for_server(&self.base_url(cx))
                .is_some()
            && self
                .last_session_restore_try
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(5))
        {
            self.restore_saved_session(cx);
        }

        if dirty {
            cx.notify();
        }
    }

    /// Para equipos gestionados: reintentar solo cuando el servidor lo ve en línea.
    fn reconnect_target_ready(&self, target: &ReconnectTarget) -> bool {
        match target {
            ReconnectTarget::Managed { device_id, .. } => self
                .devices
                .iter()
                .find(|d| d.id == *device_id)
                .is_none_or(|d| d.status.to_lowercase().contains("online")),
            ReconnectTarget::Direct { .. } => true,
        }
    }

    fn execute_reconnect_target(&mut self, target: ReconnectTarget, cx: &mut Context<Self>) {
        match target {
            ReconnectTarget::Direct {
                connection_id,
                reconnect_token,
                allow_control,
                consent,
                ..
            } => {
                // Token de la última conexión (1 h) o, si venció, el más nuevo del historial;
                // sin ninguno vigente se pide la contraseña.
                let now = now_unix();
                let norm = normalize_conn_code(&connection_id);
                let tok = self
                    .cfg
                    .connection_history
                    .iter()
                    .find(|h| normalize_conn_code(&h.connection_id) == norm && h.is_trust_valid(now))
                    .and_then(|h| h.reconnect_token.clone())
                    .or(reconnect_token);
                match tok {
                    Some(t) => self.connect_direct(connection_id, String::new(), Some(t), allow_control, consent, cx),
                    None => {
                        self.auto_reconnect = None;
                        self.initiate_connect_by_id_opts(connection_id, allow_control, consent, None, cx);
                    }
                }
            }
            ReconnectTarget::Managed {
                device_id,
                label,
                allow_control,
                consent,
                windows_session,
            } => {
                // Reconexión automática de una pestaña que se cortó: puede usar el token de
                // un solo uso que dejó la conexión anterior (se ingresó la contraseña).
                if windows_session.is_some() {
                    self.auto_reconnect = None;
                    self.begin_managed_connection(
                        ManagedConnect { device_id, ticket_id: None, label, panel: None, consent: true, windows_session },
                        allow_control, false, cx,
                    );
                } else {
                    self.start_managed_session_opts(device_id, None, allow_control, label, None, consent, true, cx);
                }
            }
        }
    }

    pub fn save_server_url(&mut self, cx: &mut Context<Self>) {
        self.cfg.server_url = self.base_url(cx);
        let _ = self.cfg.save(&self.config_path);
        self.check_server(cx);
        self.restart_host(cx);
    }

    pub fn check_server(&mut self, cx: &mut Context<Self>) {
        let base = self.base_url(cx);
        if self.auth.is_none() {
            self.server_status = format!("Consultando {base}…");
            cx.notify();
        }
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let r = reqwest::blocking::Client::builder()
                        .timeout(Duration::from_secs(6))
                        .build()
                        .map_err(|e| e.to_string())?
                        .get(format!("{base}/health/ready"))
                        .send()
                        .map_err(|e| e.to_string())?;
                    if r.status().is_success() {
                        Ok(format!("Servidor conectado ({base})"))
                    } else {
                        Err(format!("HTTP {}", r.status()))
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                match res {
                    Ok(msg) => {
                        if let Some(auth) = &this.auth {
                            this.server_status = format!("Conectado como {}", auth.user.display_name);
                        } else if this
                            .cfg
                            .saved_auth_for_server(&this.base_url(cx))
                            .is_some()
                        {
                            this.restore_saved_session(cx);
                        } else {
                            this.server_status = msg;
                        }
                    }
                    Err(e) => {
                        if this.auth.is_none() {
                            this.server_status = format!("Sin conexión: {e}");
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn restore_saved_session(&mut self, cx: &mut Context<Self>) {
        if self.auth.is_some() || self.session_restore_in_flight {
            return;
        }
        let base = self.base_url(cx);
        let Some(saved_tok) = self.cfg.saved_auth_for_server(&base) else {
            return;
        };
        self.session_restore_in_flight = true;
        self.last_session_restore_try = Some(Instant::now());
        self.server_status = "Restaurando sesión…".into();
        cx.notify();

        let tok_req = saved_tok.clone();
        let base_req = base.clone();
        cx.spawn(async move |this, cx| {
            let res: Result<Option<AuthUserInfo>, String> = cx
                .background_executor()
                .spawn(async move {
                    let r = reqwest::blocking::Client::builder()
                        .timeout(Duration::from_secs(8))
                        .build()
                        .map_err(|e| e.to_string())?
                        .get(format!("{base_req}/api/v1/auth/me"))
                        .bearer_auth(&tok_req)
                        .send()
                        .map_err(|e| e.to_string())?;
                    if r.status().is_success() {
                        r.json::<AuthUserInfo>().map(Some).map_err(|e| e.to_string())
                    } else if r.status() == reqwest::StatusCode::UNAUTHORIZED
                        || r.status() == reqwest::StatusCode::FORBIDDEN
                    {
                        Ok(None)
                    } else {
                        Err(format!("HTTP {}", r.status()))
                    }
                })
                .await;

            this.update(cx, |this, cx| {
                this.session_restore_in_flight = false;
                match res {
                    Ok(Some(user)) => {
                        if this.auth.is_none() {
                            this.auth = Some(AuthResponse {
                                token: saved_tok,
                                expires_at: chrono::Utc::now() + chrono::Duration::days(30),
                                user: user.clone(),
                            });
                            this.cfg.last_email = user.email.clone();
                            this.server_status = format!("Conectado como {}", user.display_name);
                            this.login_open = false;
                            this.login_error.clear();
                            this.mfa_required = false;
                            this.account_menu_open = false;
                            this.refresh_all(cx);
                        }
                    }
                    Ok(None) => {
                        this.cfg.clear_saved_auth();
                        let _ = this.cfg.save(&this.config_path);
                        if this.auth.is_none() {
                            this.server_status = format!("Servidor conectado ({base}) · Iniciá sesión");
                        }
                    }
                    Err(_) => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn rotate_local_password(&mut self, cx: &mut Context<Self>) {
        if winsvc::ui_should_use_service() {
            let tx = self.host_tx.clone();
            std::thread::spawn(move || match winsvc::pipe_call(&winsvc::PipeRequest::Rotate) {
                Ok(st) if st.error.is_none() => {
                    let _ = tx.send(HostEvent::PasswordRotated(st.password));
                }
                Ok(st) => {
                    let _ = tx.send(HostEvent::Status(st.error.unwrap_or_default()));
                }
                Err(e) => {
                    let _ = tx.send(HostEvent::Status(format!("El servicio no responde: {e}")));
                }
            });
            return;
        }
        let (Some(did), Some(tok)) = (self.local_device_id, self.local_device_token.clone()) else {
            self.local_access_status = "Esperando registro del equipo…".into();
            cx.notify();
            return;
        };
        let npw = generate_access_password();
        host::rotate_password_async(self.base_url(cx), did, tok, npw, self.host_tx.clone());
    }

    pub fn set_personal_password(
        &mut self,
        set: bool,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let via_service = winsvc::ui_should_use_service();
        let (Some(did), Some(tok)) = (self.local_device_id, self.local_device_token.clone()) else {
            self.connect_status = "El equipo todavía no está registrado".into();
            cx.notify();
            return;
        };
        let pw = self.personal_pw_input.read(cx).value().trim().to_string();
        if set && pw.len() < 4 {
            self.connect_status = "La contraseña fija debe tener al menos 4 caracteres".into();
            cx.notify();
            return;
        }
        if let Some(w) = window {
            self.personal_pw_input = cx.new(|cx| {
                InputState::new(w, cx)
                    .placeholder("Nueva contraseña personal (mín. 4)")
                    .masked(true)
            });
        }
        let base = self.base_url(cx);
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    if via_service {
                        let st = winsvc::pipe_call(&winsvc::PipeRequest::PersonalPassword {
                            password: if set { Some(pw) } else { None },
                        })?;
                        return match st.error {
                            Some(e) => Err(e),
                            None => Ok(()),
                        };
                    }
                    reqwest::blocking::Client::new()
                        .post(format!("{base}/api/v1/clients/personal-password"))
                        .header("x-device-token", tok)
                        .json(&SetPersonalPasswordRequest {
                            device_id: did,
                            personal_password: if set { Some(pw) } else { None },
                        })
                        .send()
                        .map_err(|e| e.to_string())?
                        .error_for_status()
                        .map(|_| ())
                        .map_err(|e| e.to_string())
                })
                .await;
            this.update(cx, |this, cx| {
                match res {
                    Ok(_) => {
                        this.cfg.personal_password_set = set;
                        let _ = this.cfg.save(&this.config_path);
                        this.connect_status = if set {
                            "Contraseña personal fija guardada".into()
                        } else {
                            "Contraseña personal fija eliminada".into()
                        };
                    }
                    Err(e) => this.connect_status = format!("Error contraseña fija: {e}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn request_remote_connection(&mut self, cx: &mut Context<Self>) {
        self.initiate_connect_from_home(None, cx);
    }

    pub fn initiate_connect_from_home(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let cid = self.quick_id.read(cx).value().trim().to_string();
        if cid.is_empty() {
            self.connect_status = "Ingresá el ID del asociado.".into();
            cx.notify();
            return;
        }
        let allow = self.partner_allow_control;
        self.initiate_connect_by_id(cid, allow, window, cx);
    }

    pub fn initiate_connect_by_id(
        &mut self,
        raw_id: String,
        allow_control: bool,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.initiate_connect_by_id_opts(raw_id, allow_control, false, window, cx);
    }

    /// Conectar por ID: siempre con contraseña (la guardada en Propiedades o la que se
    /// escribe en el popup). Los tokens de reconexión quedan solo para la reconexión
    /// automática de una pestaña que se cortó.
    /// Como TeamViewer: sin sesión iniciada con una cuenta (mail) no hay conexiones
    /// salientes. Abre el ingreso y devuelve false. Recibir conexiones sigue igual.
    pub fn ensure_logged_in_for_outgoing(&mut self, cx: &mut Context<Self>) -> bool {
        if self.auth.is_some() {
            return true;
        }
        self.connect_status = "Iniciá sesión con tu cuenta de AgentDesk para conectarte a otros equipos.".into();
        self.login_open = true;
        cx.notify();
        false
    }

    pub fn initiate_connect_by_id_opts(
        &mut self,
        raw_id: String,
        allow_control: bool,
        consent: bool,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let norm = normalize_conn_code(&raw_id);
        if norm.is_empty() {
            self.connect_status = "Ingresá un ID válido.".into();
            cx.notify();
            return;
        }
        if !self.ensure_logged_in_for_outgoing(cx) {
            return;
        }
        let dev_id = self.devices.iter().find(|d| normalize_conn_code(&d.public_code) == norm).map(|d| d.id);
        let managed_windows = self.auth.is_some() && self.devices.iter().any(|d| {
            Some(d.id) == dev_id && d.os_name.to_ascii_lowercase().starts_with("windows")
        });
        if !managed_windows && self.focus_existing_connection(dev_id, &raw_id, &raw_id, cx) {
            return;
        }
        // Un servidor Linux no tiene pantalla: conectarse es abrir SSH.
        if let Some(d) = self
            .devices
            .iter()
            .find(|d| d.kind == "server" && !d.os_name.to_ascii_lowercase().starts_with("windows") && normalize_conn_code(&d.public_code) == norm)
            .cloned()
        {
            // «Archivos» desde Recientes: terminal SSH + explorador por SFTP.
            if self.pending_viewer_panel.take() == Some("files") {
                self.ssh_open_files = Some((d.id, Instant::now()));
            }
            self.ssh_connect(d.id, cx);
            return;
        }

        // Equipo de la libreta con contraseña guardada en Propiedades: se usa esa (antes solo
        // la usaba el botón Conectar de la libreta y por ID o desde Recientes se volvía a pedir).
        if let (Some(did), true) = (dev_id, self.auth.is_some()) {
            if consent || managed_windows || self.cfg.device_password(did).is_some() {
                let label = self
                    .devices
                    .iter()
                    .find(|d| d.id == did)
                    .map(|d| d.hostname.clone())
                    .unwrap_or_else(|| raw_id.clone());
                self.start_managed_session_opts(did, None, allow_control, label, None, consent, false, cx);
                return;
            }
        }

        if let Some(w) = window {
            self.connect_auth_pw_input =
                cx.new(|cx| InputState::new(w, cx).placeholder("Contraseña del asociado").masked(true));
            self.bind_connect_auth_pw_enter(w, cx);
        }

        let base = self.base_url(cx);
        let q_id = raw_id.clone();
        let user_token = self.auth.as_ref().map(|a| a.token.clone()).unwrap_or_default();
        self.connect_status = format!("Verificando disponibilidad de {raw_id}…");
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let r = reqwest::blocking::Client::builder()
                        .timeout(Duration::from_secs(8))
                        .build()
                        .map_err(|e| e.to_string())?
                        .get(format!("{base}/api/v1/clients/lookup"))
                        .bearer_auth(user_token)
                        .query(&[("connection_id", q_id.as_str())])
                        .send()
                        .map_err(|e| e.to_string())?;
                    if r.status().is_success() {
                        r.json::<ClientLookupResponse>().map_err(|e| e.to_string())
                    } else {
                        Err(format!("Error HTTP {} al consultar equipo", r.status()))
                    }
                })
                .await;

            this.update(cx, |this, cx| {
                match res {
                    Ok(info) if !info.exists => {
                        this.connect_status =
                            format!("No se encontró ningún equipo registrado con ID {raw_id}.");
                    }
                    Ok(info) if !info.online => {
                        this.connect_status = format!(
                            "El equipo {} ({}) no está conectado al servidor.",
                            info.hostname, info.connection_id
                        );
                    }
                    Ok(info) => {
                        this.connect_status.clear();
                        this.connect_auth_popup = Some(ConnectAuthPopup {
                            connection_id: info.connection_id,
                            hostname: info.hostname,
                            allow_control,
                            error: None,
                            busy: false,
                            managed: None,
                            consent,
                        });
                    }
                    Err(e) => {
                        if let Some(pop) = &mut this.connect_auth_popup {
                            pop.busy = false;
                            pop.error = Some(e.clone());
                        }
                        this.connect_status = e;
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn submit_connect_auth_popup(&mut self, cx: &mut Context<Self>) {
        let Some(mut pop) = self.connect_auth_popup.clone() else {
            return;
        };
        if pop.busy || (pop.consent && pop.managed.is_some()) {
            return;
        }
        let pw = self.connect_auth_pw_input.read(cx).value().trim().to_string();
        if pw.is_empty() {
            pop.error = Some("Ingresá la contraseña para conectar.".into());
            self.connect_auth_popup = Some(pop);
            cx.notify();
            return;
        }
        pop.busy = true;
        pop.error = None;
        self.connect_auth_popup = Some(pop.clone());
        if let Some(m) = pop.managed {
            self.create_managed_session(m, pop.allow_control, Some(pw), None, cx);
        } else {
            self.connect_direct(pop.connection_id, pw, None, pop.allow_control, pop.consent, cx);
        }
    }

    pub fn handle_search_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.global_search.read(cx).value().trim().to_string();
        if raw.is_empty() {
            return;
        }
        let q = raw.to_lowercase();
        let qn = normalize_conn_code(&raw).to_lowercase();

        // 1) Buscar coincidencia exacta o única en dispositivos gestionados
        let dev_matches: Vec<_> = self
            .devices
            .iter()
            .filter(|d| {
                d.hostname.to_lowercase() == q
                    || normalize_conn_code(&d.public_code).to_lowercase() == qn
                    || d.hostname.to_lowercase().contains(&q)
                    || (!qn.is_empty() && normalize_conn_code(&d.public_code).to_lowercase().contains(&qn))
            })
            .cloned()
            .collect();

        let exact_dev = dev_matches
            .iter()
            .find(|d| {
                d.hostname.to_lowercase() == q
                    || normalize_conn_code(&d.public_code).to_lowercase() == qn
            })
            .cloned()
            .or_else(|| if dev_matches.len() == 1 { Some(dev_matches[0].clone()) } else { None });

        if let Some(d) = exact_dev {
            self.global_search = cx.new(|cx| {
                InputState::new(window, cx).placeholder("Buscar ID, equipo, grupo o historial…")
            });
            self.bind_global_search_enter(window, cx);
            if self.auth.is_some() && d.status == "online" {
                self.start_managed_session(d.id, None, true, d.hostname, cx);
            } else {
                self.initiate_connect_by_id(d.public_code, self.partner_allow_control, Some(window), cx);
            }
            return;
        }

        // 2) Buscar coincidencia en historial reciente
        if let Some(idx) = self.cfg.connection_history.iter().position(|h| {
            h.hostname.to_lowercase() == q
                || normalize_conn_code(&h.connection_id).to_lowercase() == qn
        }) {
            self.global_search = cx.new(|cx| {
                InputState::new(window, cx).placeholder("Buscar ID, equipo, grupo o historial…")
            });
            self.bind_global_search_enter(window, cx);
            self.reconnect_from_history(idx, Some(window), cx);
            return;
        }

        // 3) Si parece un ID (>= 6 caracteres alfanuméricos), consultar online y pedir contraseña en popup
        if qn.len() >= 6 {
            self.global_search = cx.new(|cx| {
                InputState::new(window, cx).placeholder("Buscar ID, equipo, grupo o historial…")
            });
            self.bind_global_search_enter(window, cx);
            self.initiate_connect_by_id(raw, self.partner_allow_control, Some(window), cx);
        }
    }

    pub fn reconnect_from_history(
        &mut self,
        idx: usize,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.reconnect_from_history_opts(idx, false, window, cx);
    }

    pub fn reconnect_from_history_opts(
        &mut self,
        idx: usize,
        consent: bool,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let Some(h) = self.cfg.connection_history.get(idx).cloned() else {
            return;
        };
        let norm = normalize_conn_code(&h.connection_id);
        let dev_id = self.devices.iter().find(|d| normalize_conn_code(&d.public_code) == norm).map(|d| d.id);
        if self.focus_existing_connection(dev_id, &h.connection_id, &h.hostname, cx) {
            return;
        }
        // Elegir un equipo de Recientes es una conexión nueva: pide la contraseña (o usa la
        // guardada), nunca entra solo con el token de la conexión anterior.
        self.initiate_connect_by_id_opts(h.connection_id, true, consent, window, cx);
    }

    pub fn connect_direct(
        &mut self,
        connection_id: String,
        password: String,
        reconnect_token: Option<String>,
        allow_control: bool,
        consent: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.ensure_logged_in_for_outgoing(cx) {
            return;
        }
        let user_token = self.auth.as_ref().map(|a| a.token.clone()).unwrap_or_default();
        let norm = normalize_conn_code(&connection_id);
        if let Some(d) = self
            .devices
            .iter()
            .find(|d| d.kind == "server" && normalize_conn_code(&d.public_code) == norm)
            .cloned()
        {
            self.ssh_connect(d.id, cx);
            return;
        }
        let base = self.base_url(cx);
        let caller = self
            .auth
            .as_ref()
            .map(|a| a.user.display_name.clone())
            .or_else(|| Some(format!("Equipo {}", self.local_connection_id)));
        let flight_key = Self::connect_key(None, &connection_id);
        if self.connect_pending(flight_key.clone(), true) {
            return;
        }
        self.connect_status = if consent {
            format!("Esperando que la persona en {connection_id} acepte la conexión…")
        } else {
            format!("Conectando a {connection_id}…")
        };
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let r = reqwest::blocking::Client::builder()
                        .timeout(connect_http_timeout(consent, 12))
                        .build()
                        .map_err(|e| e.to_string())?
                        .post(format!("{base}/api/v1/sessions/connect-by-id"))
                        // El servidor exige la sesión (conexiones salientes solo con cuenta).
                        .bearer_auth(user_token)
                        .json(&DirectConnectRequest {
                            connection_id,
                            password,
                            reconnect_token,
                            caller_name: caller,
                            allow_control,
                            allow_clipboard: true,
                            require_consent: consent,
                        })
                        .send()
                        .map_err(|e| e.to_string())?;
                    if r.status().is_success() {
                        r.json::<DirectConnectResponse>().map_err(|e| e.to_string())
                    } else {
                        let body = r.text().unwrap_or_default();
                        let msg = serde_json::from_str::<serde_json::Value>(&body)
                            .ok()
                            .and_then(|v| v.get("error")?.as_str().map(str::to_owned))
                            .unwrap_or(body);
                        Err(if msg.starts_with("login_required") {
                            "Iniciá sesión con tu cuenta de AgentDesk para conectarte a otros equipos.".to_string()
                        } else {
                            msg
                        })
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                match res {
                    Ok(dr) => {
                        this.connects_in_flight.remove(&flight_key);
                        this.connect_auth_popup = None;
                        this.cfg.record_history(
                            dr.target_connection_id.clone(),
                            dr.target_hostname.clone(),
                            now_unix(),
                            dr.reconnect_token.clone(),
                            dr.reconnect_expires_at.map(|t| t.timestamp()),
                        );
                        this.remember_recent(
                            crate::config::RecentTarget::Code { code: dr.target_connection_id.clone() },
                            dr.target_hostname.clone(),
                        );
                        let _ = this.cfg.save(&this.config_path);
                        let ws_base = ws_url_base(&this.base_url(cx));
                        let ws_url = format!(
                            "{ws_base}{}?role=viewer&token={}",
                            dr.relay_ws_path, dr.viewer_relay_token
                        );
                        peer_trust::expect(dr.session_id, &dr.device_pubkey);
                        this.open_viewer(
                            dr.session_id,
                            ws_url,
                            allow_control,
                            format!("{} ({})", dr.target_hostname, dr.target_connection_id),
                            Some(ReconnectTarget::Direct {
                                connection_id: dr.target_connection_id,
                                hostname: dr.target_hostname,
                                reconnect_token: dr.reconnect_token,
                                allow_control,
                                consent,
                            }),
                            cx,
                        );
                        this.connect_status.clear();
                    }
                    Err(e) => {
                        this.connects_in_flight.remove(&flight_key);
                        if let Some(pop) = &mut this.connect_auth_popup {
                            pop.busy = false;
                            pop.error = Some(e.clone());
                        }
                        this.connect_status = e;
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn start_managed_session(
        &mut self,
        device_id: Uuid,
        ticket_id: Option<Uuid>,
        allow_control: bool,
        label: String,
        cx: &mut Context<Self>,
    ) {
        self.start_managed_session_with_panel(device_id, ticket_id, allow_control, label, None, cx);
    }

    pub fn start_managed_session_with_panel(
        &mut self,
        device_id: Uuid,
        ticket_id: Option<Uuid>,
        allow_control: bool,
        label: String,
        initial_panel: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        self.start_managed_session_opts(device_id, ticket_id, allow_control, label, initial_panel, false, false, cx);
    }

    /// `consent`: además de la contraseña, la persona frente al equipo tiene que aceptar.
    /// `allow_grant`: solo la reconexión automática de una pestaña cortada puede entrar con el
    /// token de reconexión; cualquier conexión que pide el usuario lleva la contraseña.
    #[allow(clippy::too_many_arguments)]
    pub fn start_managed_session_opts(
        &mut self,
        device_id: Uuid,
        ticket_id: Option<Uuid>,
        allow_control: bool,
        label: String,
        initial_panel: Option<&'static str>,
        consent: bool,
        allow_grant: bool,
        cx: &mut Context<Self>,
    ) {
        // Los servidores Linux no tienen pantalla: "conectar" abre SSH.
        let device = self.devices.iter().find(|d| d.id == device_id);
        let windows = device.is_some_and(|d| d.os_name.to_ascii_lowercase().starts_with("windows"));
        if !windows && device.is_some_and(|d| d.kind == "server") {
            let _ = label;
            // «Archivos» en un servidor Linux: terminal SSH + explorador por SFTP.
            self.ssh_open_files = (initial_panel == Some("files")).then(|| (device_id, std::time::Instant::now()));
            self.ssh_connect(device_id, cx);
            return;
        }
        if self.auth.is_none() {
            self.login_open = true;
            cx.notify();
            return;
        }
        // Recientes (la reconexión automática de una pestaña cortada no cuenta).
        if !allow_grant {
            self.remember_recent_device(device_id, &label);
        }
        // Juan (2026-12-11): a un Windows siempre se entra a la consola; ya no se elige sesión RDP.
        let m = ManagedConnect { device_id, ticket_id, label, panel: initial_panel, consent, windows_session: None };
        self.begin_managed_connection(m, allow_control, allow_grant, cx);
    }

    fn begin_managed_connection(
        &mut self,
        m: ManagedConnect,
        allow_control: bool,
        allow_grant: bool,
        cx: &mut Context<Self>,
    ) {
        let device_id = m.device_id;
        if m.windows_session.is_none() {
            let code = self.devices.iter().find(|d| d.id == device_id).map(|d| d.public_code.clone()).unwrap_or_default();
            if self.focus_existing_connection(Some(device_id), &code, &m.label, cx) {
                return;
            }
        }
        // Ya se pidió y el servidor todavía no contestó (doble clic, o la auto-reconexión
        // reintentando): no abrir una segunda sesión al mismo equipo.
        if self.connect_pending(managed_connection_key(device_id, m.windows_session), false) {
            self.connect_status = format!("Conectando con {}…", m.label);
            cx.notify();
            return;
        }
        if m.consent {
            self.ask_managed_password(m.clone(), allow_control, None, cx);
            if let Some(pop) = self.connect_auth_popup.as_mut() {
                pop.busy = true;
            }
            self.create_managed_session(m, allow_control, None, None, cx);
            return;
        }
        // La contraseña del equipo es obligatoria (guardada o escrita). El token de reconexión
        // (de un solo uso) solo lo usa la reconexión automática de una pestaña que se cortó.
        let now = now_unix();
        self.managed_grants.retain(|_, (_, exp)| *exp > now + 30);
        let grant = if allow_grant { self.managed_grants.remove(&device_id) } else { None };
        if let Some((tok, _)) = grant {
            self.create_managed_session(m, allow_control, None, Some(tok), cx);
        } else if let Some(pw) = self.cfg.device_password(device_id) {
            // Contraseña fija guardada en Propiedades.
            self.create_managed_session(m, allow_control, Some(pw), None, cx);
        } else {
            // 0.4.1: sin contraseña en esta PC se prueba con la guardada en la cuenta (el
            // servidor la usa sin mandarla); si no hay, contesta device_password_required y
            // se pide como siempre.
            self.create_managed_session(m, allow_control, None, None, cx);
        }
    }

    fn ask_managed_password(
        &mut self,
        m: ManagedConnect,
        allow_control: bool,
        error: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let code = self
            .devices
            .iter()
            .find(|d| d.id == m.device_id)
            .map(|d| d.public_code.clone())
            .unwrap_or_default();
        self.connect_auth_reset = true;
        self.connect_auth_popup = Some(ConnectAuthPopup {
            connection_id: code,
            hostname: m.label.clone(),
            allow_control,
            error,
            busy: false,
            consent: m.consent,
            managed: Some(m),
        });
        cx.notify();
    }

    fn create_managed_session(
        &mut self,
        m: ManagedConnect,
        allow_control: bool,
        device_password: Option<String>,
        reconnect_token: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(auth) = &self.auth else {
            self.login_open = true;
            cx.notify();
            return;
        };
        let base = self.base_url(cx);
        let token = auth.token.clone();
        let used_token = reconnect_token.is_some();
        let ManagedConnect { device_id, ticket_id, label, panel: initial_panel, consent, windows_session } = m.clone();
        let pw_for_account = device_password.clone();
        let flight_key = managed_connection_key(device_id, windows_session);
        if self.connect_pending(flight_key.clone(), true) {
            return;
        }
        self.connect_status = if consent {
            format!("Esperando que la persona en {label} acepte la conexión…")
        } else {
            format!("Iniciando sesión en {label}…")
        };
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let mut request = reqwest::blocking::Client::builder()
                        .timeout(connect_http_timeout(consent, 15))
                        .build()
                        .map_err(|e| (0u16, e.to_string()))?
                        .post(format!("{base}/api/v1/sessions"))
                        .bearer_auth(token);
                    if let Some(key) = windows_session {
                        request = request.query(&[("windows_session_id", key.id.to_string()), ("windows_logon_time", key.logon_time.to_string())]);
                    }
                    let r = request
                        .json(&CreateSessionRequest {
                            device_id,
                            ticket_id,
                            allow_control,
                            allow_clipboard: true,
                            allow_files: true,
                            device_password,
                            reconnect_token,
                            require_consent: consent,
                        })
                        .send()
                        .map_err(|e| (0u16, e.to_string()))?;
                    let status = r.status();
                    if status.is_success() {
                        r.json::<CreateSessionResponse>().map_err(|e| (0u16, e.to_string()))
                    } else {
                        let body = r.text().unwrap_or_default();
                        let msg = serde_json::from_str::<serde_json::Value>(&body)
                            .ok()
                            .and_then(|v| v.get("error")?.as_str().map(str::to_owned))
                            .unwrap_or_else(|| format!("HTTP {status}"));
                        Err((status.as_u16(), msg))
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                match res {
                    Ok(sr) => {
                        this.connects_in_flight.remove(&flight_key);
                        this.connect_auth_popup = None;
                        if let (Some(tok), Some(exp)) = (sr.reconnect_token.clone(), sr.reconnect_expires_at) {
                            this.managed_grants.insert(device_id, (tok, exp.timestamp()));
                        }
                        // La contraseña que sirvió queda también en la cuenta: sigue al técnico a
                        // sus otros dispositivos (con la aleatoria, el servidor le fija una al equipo de la agenda).
                        if let Some(pw) = pw_for_account.clone() {
                            this.save_passwords_to_account(vec![(device_id, pw, sr.reconnect_token.clone())], cx);
                        }
                        let ws_base = ws_url_base(&this.base_url(cx));
                        let ws_url = format!(
                            "{ws_base}{}?role=viewer&token={}",
                            sr.relay_ws_path, sr.viewer_relay_token
                        );
                        peer_trust::expect(sr.session.id, &sr.device_pubkey);
                        this.open_viewer_with_panel(
                            sr.session.id,
                            ws_url,
                            allow_control,
                            label.clone(),
                            Some(ReconnectTarget::Managed {
                                device_id,
                                label,
                                allow_control,
                                consent,
                                windows_session,
                            }),
                            initial_panel,
                            cx,
                        );
                        this.connect_status.clear();
                    }
                    Err((401, msg)) if !consent => {
                        this.connects_in_flight.remove(&flight_key);
                        this.connect_status.clear();
                        this.managed_grants.remove(&device_id);
                        let err = if used_token || msg == "device_password_required" {
                            None
                        } else {
                            Some(msg)
                        };
                        if let Some(pop) = this.connect_auth_popup.as_mut().filter(|p| p.managed.is_some()) {
                            pop.busy = false;
                            pop.error = err.or(Some("Contraseña incorrecta.".into()));
                        } else {
                            // Sin popup abierto con contraseña = era la guardada en Propiedades.
                            let err = if err.is_some() && this.cfg.device_password(device_id).is_some() {
                                Some("La contraseña guardada ya no sirve: ingresala de nuevo.".to_string())
                            } else {
                                err
                            };
                            this.ask_managed_password(m, allow_control, err, cx);
                        }
                    }
                    Err((_, e)) => {
                        this.connects_in_flight.remove(&flight_key);
                        if let Some(pop) = this.connect_auth_popup.as_mut().filter(|p| p.managed.is_some()) {
                            pop.busy = false;
                            pop.error = Some(e.clone());
                        }
                        this.connect_status = format!("No se pudo iniciar sesión: {e}");
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn open_viewer(
        &mut self,
        session_id: Uuid,
        ws_url: String,
        allow_control: bool,
        label: String,
        target: Option<ReconnectTarget>,
        cx: &mut Context<Self>,
    ) {
        let panel = self.pending_viewer_panel.take();
        self.open_viewer_with_panel(session_id, ws_url, allow_control, label, target, panel, cx);
    }

    fn open_viewer_with_panel(
        &mut self,
        session_id: Uuid,
        ws_url: String,
        allow_control: bool,
        label: String,
        target: Option<ReconnectTarget>,
        initial_panel: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        self.active_viewer_count += 1;
        let label_title = label.clone();
        let os_name = match &target {
            Some(ReconnectTarget::Managed { device_id, .. }) => {
                self.devices.iter().find(|d| d.id == *device_id).map(|d| d.os_name.clone())
            }
            Some(ReconnectTarget::Direct { connection_id, .. }) => self
                .devices
                .iter()
                .find(|d| d.public_code.eq_ignore_ascii_case(connection_id))
                .map(|d| d.os_name.clone()),
            None => None,
        }
        .unwrap_or_default();
        let resolved_device_id = match &target {
            Some(ReconnectTarget::Managed { device_id, .. }) => Some(*device_id),
            Some(ReconnectTarget::Direct { connection_id, .. }) => self
                .devices
                .iter()
                .find(|d| d.public_code.eq_ignore_ascii_case(connection_id))
                .map(|d| d.id),
            None => None,
        };
        // La pestaña lleva el nombre de la agenda (como la lista de Dispositivos); si el
        // equipo no está agendado, su ID, no el hostname que reporta.
        let label = match resolved_device_id {
            Some(id) => self.screen_tab_name(id, &label),
            None => label,
        };
        let launch = ViewerLaunch {
            session_id,
            ws_url,
            allow_control,
            label,
            os_name,
            device_id: resolved_device_id,
            target,
            server_url: self.base_url(cx),
            auth_token: self.auth.as_ref().map(|a| a.token.clone()),
            dark: self.dark,
            initial_panel: initial_panel.map(str::to_string),
            on_ended: self.viewer_end_tx.clone(),
            client: Some(cx.entity().downgrade()),
            reverse: false,
        };
        let _ = label_title;
        // Equipo de esta conexión: si quedó otra pestaña al mismo (dos pedidos cruzados, o
        // una congelada), se cierra y queda solo esta.
        let (target_dev, target_code) = match &launch.target {
            Some(ReconnectTarget::Managed { device_id, .. }) => (Some(*device_id), String::new()),
            Some(ReconnectTarget::Direct { connection_id, .. }) => (None, connection_id.clone()),
            None => (None, String::new()),
        };
        if launch.target.is_some() {
            self.connects_in_flight.remove(&Self::connect_key(target_dev, &target_code));
        }
        self.open_viewer_tab(launch, target_dev, &target_code, cx);
    }

    /// Pantalla de quien invirtió la conexión: no se reconecta sola ni queda en Recientes.
    pub fn open_reverse_viewer(
        &mut self,
        session_id: Uuid,
        ws_url: String,
        allow_control: bool,
        label: String,
        os_name: String,
        cx: &mut Context<Self>,
    ) {
        self.active_viewer_count += 1;
        let launch = ViewerLaunch {
            session_id,
            ws_url,
            allow_control,
            label,
            os_name,
            device_id: None,
            target: None,
            server_url: self.base_url(cx),
            auth_token: self.auth.as_ref().map(|a| a.token.clone()),
            dark: self.dark,
            initial_panel: None,
            on_ended: self.viewer_end_tx.clone(),
            client: Some(cx.entity().downgrade()),
            reverse: true,
        };
        self.open_viewer_tab(launch, None, "", cx);
    }

    fn open_viewer_tab(&mut self, launch: ViewerLaunch, target_dev: Option<Uuid>, target_code: &str, cx: &mut Context<Self>) {
        // Las conexiones se abren como pestañas de la ventana principal de conexiones.
        let primary = cx
            .windows()
            .into_iter()
            .filter_map(|w| w.downcast::<session_tabs::SessionTabs>())
            .find(|h| h.read(cx).is_ok_and(|t| t.primary));
        if let Some(h) = primary {
            let mut launch_opt = Some(launch);
            let added = h.update(cx, |tabs, window, cx| {
                let l = launch_opt.take().expect("una vez");
                let view = cx.new(|cx| RemoteSession::new(l, window, cx));
                let id = view.entity_id();
                tabs.add(session_tabs::Tab::Remote(view), cx);
                window.activate_window();
                id
            });
            if let Ok(id) = added {
                self.drop_duplicate_tabs(id, target_dev, target_code, cx);
                return;
            }
            if let Some(l) = launch_opt {
                self.open_viewer_window(l, cx);
            }
            return;
        }
        self.open_viewer_window(launch, cx);
    }

    /// Cierra en todas las ventanas las pestañas del mismo equipo que no sean `keep`.
    fn drop_duplicate_tabs(&mut self, keep: EntityId, device_id: Option<Uuid>, conn: &str, cx: &mut Context<Self>) {
        if device_id.is_none() && conn.is_empty() {
            return;
        }
        let devices = self.devices.clone();
        let conn = conn.to_string();
        for h in cx.windows().into_iter().filter_map(|w| w.downcast::<session_tabs::SessionTabs>()) {
            let _ = h.update(cx, |t, _, cx| {
                t.drop_other_remote(keep, cx, &|s| session_targets(&devices, s, device_id, &conn));
            });
        }
    }

    fn open_viewer_window(&mut self, launch: ViewerLaunch, cx: &mut Context<Self>) {
        let label = launch.label.clone();
        session_tabs::open_session_window(true, None, label, cx, move |window, cx| {
            vec![session_tabs::Tab::Remote(cx.new(|cx| RemoteSession::new(launch, window, cx)))]
        });
    }

    /// Abre la terminal SSH de un servidor Linux como pestaña de la ventana de conexiones.
    pub fn open_ssh_tab(&mut self, launch: crate::ssh_term::SshLaunch, cx: &mut Context<Self>) {
        let mut launch = launch;
        if let Some((id, at)) = self.ssh_open_files.take() {
            if id == launch.device_id && at.elapsed() < Duration::from_secs(600) {
                launch.open_files = true;
            }
        }
        // De quién es la sesión que queda abierta en el servidor (ver `ssh_persist`).
        launch.persist.owner = self.auth.as_ref().map(|a| a.user.id.to_string()).unwrap_or_default();
        let primary = cx
            .windows()
            .into_iter()
            .filter_map(|w| w.downcast::<session_tabs::SessionTabs>())
            .find(|h| h.read(cx).is_ok_and(|t| t.primary));
        let mut l = Some(launch);
        if let Some(h) = primary {
            let ok = h.update(cx, |tabs, window, cx| {
                let view = cx.new(|cx| crate::ssh_term::SshTerm::new(l.take().expect("una vez"), window, cx));
                tabs.add(session_tabs::Tab::Ssh(view), cx);
                window.activate_window();
            });
            if ok.is_ok() {
                return;
            }
        }
        if let Some(launch) = l {
            let label = format!("{} (SSH)", launch.hostname);
            session_tabs::open_session_window(true, None, label, cx, move |window, cx| {
                vec![session_tabs::Tab::Ssh(cx.new(|cx| crate::ssh_term::SshTerm::new(launch, window, cx)))]
            });
        }
    }

    /// Abre una sesión RDP directa (cliente integrado) como pestaña.
    pub fn open_rdp_tab(&mut self, launch: crate::rdp_view::RdpLaunch, cx: &mut Context<Self>) {
        let primary = cx
            .windows()
            .into_iter()
            .filter_map(|w| w.downcast::<session_tabs::SessionTabs>())
            .find(|h| h.read(cx).is_ok_and(|t| t.primary));
        let mut l = Some(launch);
        if let Some(h) = primary {
            let ok = h.update(cx, |tabs, window, cx| {
                let view = cx.new(|cx| crate::rdp_view::RdpView::new(l.take().expect("una vez"), window, cx));
                tabs.add(session_tabs::Tab::Rdp(view), cx);
                window.activate_window();
            });
            if ok.is_ok() {
                return;
            }
        }
        if let Some(launch) = l {
            let label = format!("{} (RDP)", launch.title);
            session_tabs::open_session_window(true, None, label, cx, move |window, cx| {
                vec![session_tabs::Tab::Rdp(cx.new(|cx| crate::rdp_view::RdpView::new(launch, window, cx)))]
            });
        }
    }

    /// ¿La sesión está conectada a este equipo? (por id gestionado o por ID de conexión).
    fn session_matches(&self, s: &RemoteSession, device_id: Option<Uuid>, conn: &str) -> bool {
        session_targets(&self.devices, s, device_id, conn)
    }

    /// ¿Hay un pedido de conexión en camino a este equipo? (y lo anota si `mark`).
    fn connect_pending(&mut self, key: String, mark: bool) -> bool {
        // Más que el timeout HTTP más largo (una conexión con confirmación espera hasta 90 s).
        self.connects_in_flight.retain(|_, t| t.elapsed() < Duration::from_secs(95));
        if self.connects_in_flight.contains_key(&key) {
            return true;
        }
        if mark {
            self.connects_in_flight.insert(key, Instant::now());
        }
        false
    }

    /// Clave de "pedido en camino" para un equipo.
    fn connect_key(device_id: Option<Uuid>, conn: &str) -> String {
        match device_id {
            Some(id) => format!("m:{id}"),
            None => format!("d:{}", normalize_conn_code(conn)),
        }
    }

    /// ¿Hay una pestaña conectada a este equipo? (sin efectos).
    fn has_open_connection(&self, device_id: Option<Uuid>, conn: &str, cx: &App) -> bool {
        cx.windows()
            .into_iter()
            .filter_map(|w| w.downcast::<session_tabs::SessionTabs>())
            .any(|h| {
                h.read(cx)
                    .ok()
                    .and_then(|t| t.find_remote(cx, &|s| self.session_matches(s, device_id, conn)))
                    .is_some()
            })
    }

    /// Si ya hay una conexión abierta a ese equipo, la trae al frente, avisa y devuelve true.
    /// Las pestañas de ese equipo que ya se habían cortado se cierran (las reemplaza la nueva).
    pub fn focus_existing_connection(&mut self, device_id: Option<Uuid>, conn: &str, label: &str, cx: &mut Context<Self>) -> bool {
        let hosts: Vec<_> = cx
            .windows()
            .into_iter()
            .filter_map(|w| w.downcast::<session_tabs::SessionTabs>())
            .collect();
        let me = &*self;
        for h in &hosts {
            let found = h
                .read(cx)
                .ok()
                .and_then(|t| t.find_remote(cx, &|s| me.session_matches(s, device_id, conn)));
            if let Some(idx) = found {
                let notice = format!("Ya tenés una conexión abierta con {label}: es esta.");
                let _ = h.update(cx, |t, window, cx| {
                    t.select(idx, cx);
                    t.notify_remote(idx, notice, cx);
                    window.activate_window();
                });
                self.connect_status = format!("Ya tenés una conexión abierta con {label}.");
                self.connect_auth_popup = None;
                cx.notify();
                return true;
            }
        }
        let devices = self.devices.clone();
        let conn = conn.to_string();
        for h in hosts {
            let _ = h.update(cx, |t, _, cx| {
                t.drop_ended_remote(cx, &|s| session_targets(&devices, s, device_id, &conn));
            });
        }
        false
    }

    /// Trae al frente las ventanas de conexiones abiertas.
    pub fn focus_viewers(&mut self, cx: &mut Context<Self>) {
        for h in cx.windows().into_iter().filter_map(|w| w.downcast::<session_tabs::SessionTabs>()) {
            let _ = h.update(cx, |_, window, _| window.activate_window());
        }
    }

    pub fn login(&mut self, cx: &mut Context<Self>) {
        let base = self.base_url(cx);
        let email = self.login_email.read(cx).value().trim().to_string();
        let pw = self.login_password.read(cx).value().to_string();
        let mfa = self.login_mfa.read(cx).value().trim().to_string();
        self.login_error = "Autenticando…".into();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let r = reqwest::blocking::Client::builder()
                        .timeout(Duration::from_secs(12))
                        .build()
                        .map_err(|e| e.to_string())?
                        .post(format!("{base}/api/v1/auth/login"))
                        .json(&LoginRequest {
                            email: email.clone(),
                            password: pw,
                            totp_code: if mfa.is_empty() { None } else { Some(mfa) },
                        })
                        .send()
                        .map_err(|e| e.to_string())?;
                    if r.status().is_success() {
                        // 0.3.0: la organización puede exigir MFA; sin él, la sesión solo
                        // sirve para configurarlo.
                        let v = r.json::<serde_json::Value>().map_err(|e| e.to_string())?;
                        let enroll = v.get("mfa_enrollment_required").and_then(|b| b.as_bool()).unwrap_or(false);
                        serde_json::from_value::<AuthResponse>(v)
                            .map(|a| (a, enroll))
                            .map_err(|e| e.to_string())
                    } else {
                        let body = r.text().unwrap_or_default();
                        let msg = serde_json::from_str::<serde_json::Value>(&body)
                            .ok()
                            .and_then(|v| v.get("error")?.as_str().map(str::to_owned))
                            .unwrap_or(body);
                        Err(msg)
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                match res {
                    Ok((auth, mfa_enroll)) => this.finish_login(auth, mfa_enroll, cx),
                    Err(e) if e == "mfa_code_required" => {
                        this.mfa_required = true;
                        this.login_error = "Ingresá el código TOTP de 6 dígitos.".into();
                    }
                    Err(e) if e.starts_with("email_not_verified") => {
                        this.login_error = "Confirmá tu correo: te mandamos un enlace al crear la cuenta (revisá spam). Si venció, pedile a un administrador que te reenvíe la invitación.".into();
                    }
                    Err(e) => {
                        this.login_error = e;
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Deja la sesión iniciada (login con contraseña o con el proveedor de la empresa).
    pub fn finish_login(&mut self, auth: AuthResponse, mfa_enroll: bool, cx: &mut Context<Self>) {
        self.cfg.last_email = auth.user.email.clone();
        self.cfg
            .set_saved_auth(auth.token.clone(), self.base_url(cx));
        let _ = self.cfg.save(&self.config_path);
        self.server_status = format!("Conectado como {}", auth.user.display_name);
        self.auth = Some(auth);
        self.login_open = false;
        self.login_error.clear();
        self.mfa_required = false;
        self.account_menu_open = false;
        if mfa_enroll {
            self.page = Page::UsersMfa;
            self.server_status =
                "Tu organización exige MFA: generá el secreto TOTP y activalo para seguir.".into();
        } else {
            self.refresh_all(cx);
        }
    }

    fn bind_change_password_enter(
        &self,
        inp: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.subscribe_in(inp, window, |this, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.change_password(window, cx);
            }
        })
        .detach();
    }

    pub fn change_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let cur = self.cur_pw_in.read(cx).value().to_string();
        let next = self.new_pw_in.read(cx).value().to_string();
        let conf = self.new_pw_confirm_in.read(cx).value().to_string();
        if next.trim().chars().count() < 10 {
            self.change_pw_msg = "La nueva contraseña debe tener al menos 10 caracteres".into();
            cx.notify();
            return;
        }
        if next != conf {
            self.change_pw_msg = "Las contraseñas nuevas no coinciden".into();
            cx.notify();
            return;
        }
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        self.change_pw_msg = "Guardando…".into();
        self.cur_pw_in = cx.new(|cx| InputState::new(window, cx).placeholder("Contraseña actual").masked(true));
        self.new_pw_in = cx.new(|cx| InputState::new(window, cx).placeholder("Nueva contraseña (mín. 6)").masked(true));
        self.new_pw_confirm_in = cx.new(|cx| InputState::new(window, cx).placeholder("Repetir nueva contraseña").masked(true));
        self.bind_change_password_enter(&self.cur_pw_in, window, cx);
        self.bind_change_password_enter(&self.new_pw_in, window, cx);
        self.bind_change_password_enter(&self.new_pw_confirm_in, window, cx);
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let r = reqwest::blocking::Client::new()
                        .post(format!("{base}/api/v1/auth/change-password"))
                        .bearer_auth(tok)
                        .json(&ChangePasswordRequest {
                            current_password: cur,
                            new_password: next,
                        })
                        .send()
                        .map_err(|e| e.to_string())?;
                    if r.status().is_success() {
                        Ok(())
                    } else {
                        Err(r.text().unwrap_or_else(|_| "Error".into()))
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                match res {
                    Ok(()) => {
                        this.change_pw_open = false;
                        this.change_pw_msg.clear();
                        this.server_status = "Contraseña actualizada".into();
                    }
                    Err(e) => this.change_pw_msg = e,
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn logout(&mut self, cx: &mut Context<Self>) {
        self.close_all_service_tunnels(cx);
        self.service_popup = None;
        self.force_update_popup = None;
        let base = self.base_url(cx);
        let tok = self.auth.as_ref().map(|a| a.token.clone());
        self.cfg.clear_saved_auth();
        let _ = self.cfg.save(&self.config_path);
        self.auth = None;
        self.devices.clear();
        self.agenda.clear();
        self.groups.clear();
        self.tickets.clear();
        self.sessions.clear();
        self.users.clear();
        self.ai_settings = None;
        self.ai_models.clear();
        self.ai_models_info.clear();
        self.ai_models_loaded = false;
        self.ai_chat_sessions.clear();
        self.ai_chat_messages.clear();
        self.ai_chat_session_id = None;
        self.dev_ctx_menu = None;
        self.grp_ctx_menu = None;
        self.group_modal = None;
        self.sharing_group_id = None;
        self.add_computer_modal_group = None;
        self.add_contact_modal_group = None;
        self.add_hub = None;
        self.oc_selection = None;
        self.groups_initialized = false;
        self.group_action_msg.clear();
        self.account_menu_open = false;
        self.server_status = "Sesión cerrada".into();
        cx.notify();
        if let Some(tok) = tok {
            runtime().spawn(async move {
                let _ = reqwest::Client::new()
                    .post(format!("{base}/api/v1/auth/logout"))
                    .bearer_auth(tok)
                    .send()
                    .await;
            });
        }
    }

    /// Con sesión iniciada, este equipo queda a nombre de la cuenta (si no tiene otro dueño).
    pub fn claim_own_device(&mut self, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let local = self.local_device_id.zip(self.local_device_token.clone());
        owner_claim::maybe_claim(
            self.base_url(cx),
            auth.token.clone(),
            &auth.user.email,
            local,
            winsvc::ui_should_use_service(),
        );
    }

    pub fn refresh_all(&mut self, cx: &mut Context<Self>) {
        self.claim_own_device(cx);
        self.load_devices(cx);
        self.load_agenda_groups(cx);
        self.load_tickets(cx);
        self.load_sessions(cx);
        self.load_calendar_docs(cx);
        self.load_audit(cx);
        self.load_ai_settings(cx);
        if self.is_admin() {
            self.load_users(cx);
        }
    }

    pub fn load_devices(&mut self, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    reqwest::blocking::Client::new()
                        .get(format!("{base}/api/v1/devices"))
                        .bearer_auth(tok)
                        .send()
                        .map_err(|e| e.to_string())?
                        .error_for_status()
                        .map_err(|e| e.to_string())?
                        .json::<Vec<serde_json::Value>>()
                        .map_err(|e| e.to_string())
                        .map(crate::client_type::parse_device_list)
                })
                .await;
            this.update(cx, |this, cx| {
                if let Ok(d) = res {
                    this.apply_device_list(d, cx);
                    this.restore_sessions(cx);
                    this.last_dev_refresh = Instant::now();
                    this.load_device_alerts(cx);
                    this.load_alert_feed(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn create_enrollment(&mut self, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    reqwest::blocking::Client::new()
                        .post(format!("{base}/api/v1/enrollments"))
                        .bearer_auth(tok)
                        .json(&serde_json::json!({
                            "label": "GPUI Enroll",
                            "max_uses": 25,
                            "expires_hours": 168
                        }))
                        .send()
                        .map_err(|e| e.to_string())?
                        .json::<CreateEnrollmentResponse>()
                        .map_err(|e| e.to_string())
                        .map(|er| format!(
                            "agentdesk-host.exe --server {base} --enroll-token {}",
                            er.enrollment_token
                        ))
                })
                .await;
            this.update(cx, |this, cx| {
                if let Ok(cmd) = res {
                    this.enroll_cmd_out = cmd;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn assign_device(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let cid = self.assign_conn_id.read(cx).value().trim().to_string();
        if cid.is_empty() {
            self.add_error = "Escribí el ID del equipo.".into();
            cx.notify();
            return;
        }
        let email = self.assign_email.read(cx).value().trim().to_string();
        self.add_error.clear();
        // Ya agendado: el diálogo muestra el aviso (`render_saved_notice`). Con un email se
        // está cambiando el dueño de un equipo existente, no agendándolo.
        if self.assign_busy || (email.is_empty() && self.saved_as(&cid).is_some()) {
            cx.notify();
            return;
        }
        let alias = self.assign_alias.read(cx).value().trim().to_string();
        let gid = if self.assign_group_idx > 0 {
            self.groups.get(self.assign_group_idx - 1).map(|g| g.id)
        } else {
            None
        };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        self.assign_busy = true;
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let r = reqwest::blocking::Client::new()
                        .post(format!("{base}/api/v1/devices/assign"))
                        .bearer_auth(tok)
                        .json(&serde_json::json!({
                            "connection_id": cid,
                            "owner_email": if email.is_empty() { None } else { Some(email) },
                            "group_id": gid,
                            "alias": if alias.is_empty() { None } else { Some(alias) },
                        }))
                        .send()
                        .map_err(|e| e.to_string())?;
                    if r.status().is_success() {
                        Ok(())
                    } else {
                        let body = r.text().unwrap_or_default();
                        let msg = serde_json::from_str::<serde_json::Value>(&body)
                            .ok()
                            .and_then(|v| v.get("error")?.as_str().map(str::to_owned))
                            .unwrap_or(body);
                        Err(msg)
                    }
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.assign_busy = false;
                match res {
                    Ok(_) => {
                        this.assign_conn_id = cx.new(|cx| InputState::new(window, cx).placeholder("ID de conexión (9 dígitos)"));
                        this.assign_email = cx.new(|cx| InputState::new(window, cx).placeholder("Email usuario registrado (opcional)"));
                        this.assign_alias = cx.new(|cx| InputState::new(window, cx).placeholder("Alias (opcional)"));
                        this.add_computer_modal_group = None;
                        if let Some(g) = gid {
                            this.expanded_groups.insert(g);
                        }
                        this.server_status = "Ordenador agregado al grupo".into();
                        this.group_action_msg = "Ordenador agregado correctamente.".into();
                        this.refresh_all(cx);
                    }
                    Err(e) => {
                        this.server_status = format!("No se agregó el equipo: {e}");
                        this.add_error = e;
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn load_agenda_groups(&mut self, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let c = reqwest::blocking::Client::new();
                    let a = c.get(format!("{base}/api/v1/address-book")).bearer_auth(&tok).send().ok()?.json::<Vec<AddressBookEntryDto>>().ok()?;
                    let g = c.get(format!("{base}/api/v1/groups")).bearer_auth(&tok).send().ok()?.json::<Vec<DeviceGroupDto>>().ok()?;
                    Some((a, g))
                })
                .await;
            this.update(cx, |this, cx| {
                if let Some((a, g)) = res {
                    if !this.groups_initialized && !g.is_empty() {
                        for grp in &g {
                            this.expanded_groups.insert(grp.id);
                        }
                        this.groups_initialized = true;
                    }
                    this.agenda = a;
                    this.groups = g;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn open_create_group_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.grp_ctx_menu = None;
        self.dev_ctx_menu = None;
        self.group_action_msg.clear();
        self.group_name_in = cx.new(|cx| InputState::new(window, cx).placeholder("Nombre del grupo (ej: Cliente ACME)"));
        self.group_desc_in = cx.new(|cx| InputState::new(window, cx).placeholder("Descripción (opcional)"));
        self.group_modal = Some(GroupModalMode::Create);
        cx.notify();
    }

    pub fn open_edit_group_modal(&mut self, gid: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        self.grp_ctx_menu = None;
        self.dev_ctx_menu = None;
        self.group_action_msg.clear();
        let (name, desc) = self
            .groups
            .iter()
            .find(|g| g.id == gid)
            .map(|g| (g.name.clone(), g.description.clone()))
            .unwrap_or_default();
        self.group_name_in = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Nombre del grupo")
                .default_value(name)
        });
        self.group_desc_in = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Descripción (opcional)")
                .default_value(desc)
        });
        self.group_modal = Some(GroupModalMode::Edit(gid));
        cx.notify();
    }

    pub fn open_share_group_modal(&mut self, gid: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        self.grp_ctx_menu = None;
        self.dev_ctx_menu = None;
        self.group_action_msg.clear();
        self.share_email_in = cx.new(|cx| InputState::new(window, cx).placeholder("usuario@empresa.com"));
        self.sharing_group_id = Some(gid);
        if self.users.is_empty() {
            self.load_users(cx);
        }
        cx.notify();
    }

    pub fn open_add_computer_modal(
        &mut self,
        gid: Option<Uuid>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.grp_ctx_menu = None;
        self.dev_ctx_menu = None;
        self.group_action_msg.clear();
        self.add_error.clear();
        self.assign_conn_id = cx.new(|cx| InputState::new(window, cx).placeholder("ID de conexión (ej: 123 456 789)"));
        self.assign_email = cx.new(|cx| InputState::new(window, cx).placeholder("Email usuario registrado (opcional)"));
        self.assign_alias = cx.new(|cx| InputState::new(window, cx).placeholder("Alias en el grupo (opcional)"));
        self.assign_group_idx = gid
            .and_then(|id| self.groups.iter().position(|g| g.id == id).map(|i| i + 1))
            .unwrap_or(0);
        self.add_computer_modal_group = Some(gid);
        cx.notify();
    }

    pub fn open_add_contact_modal(
        &mut self,
        gid: Option<Uuid>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.grp_ctx_menu = None;
        self.dev_ctx_menu = None;
        self.group_action_msg.clear();
        self.add_error.clear();
        self.agenda_alias_in = cx.new(|cx| InputState::new(window, cx).placeholder("Alias / Nombre del contacto o PC"));
        self.agenda_company_in = cx.new(|cx| InputState::new(window, cx).placeholder("Empresa (opcional)"));
        self.agenda_contact_in = cx.new(|cx| InputState::new(window, cx).placeholder("Persona / Email / Teléfono"));
        self.agenda_notes_in = cx.new(|cx| InputState::new(window, cx).placeholder("Notas (opcional)"));
        self.new_agenda_device_idx = 0;
        self.new_agenda_group_idx = gid
            .and_then(|id| self.groups.iter().position(|g| g.id == id).map(|i| i + 1))
            .unwrap_or(0);
        self.add_contact_modal_group = Some(gid);
        cx.notify();
    }

    pub fn create_agenda_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let alias = self.agenda_alias_in.read(cx).value().trim().to_string();
        if alias.is_empty() {
            self.add_error = "Ingresá un alias o nombre para el contacto.".into();
            cx.notify();
            return;
        }
        self.add_error.clear();
        if self.contact_device_saved().is_some() {
            cx.notify();
            return;
        }
        let company = self.agenda_company_in.read(cx).value().trim().to_string();
        let contact = self.agenda_contact_in.read(cx).value().trim().to_string();
        let notes = self.agenda_notes_in.read(cx).value().trim().to_string();
        let device_id = self.new_agenda_device_idx.checked_sub(1).and_then(|i| self.devices.get(i)).map(|d| d.id);
        let group_id = self.new_agenda_group_idx.checked_sub(1).and_then(|i| self.groups.get(i)).map(|g| g.id);

        self.agenda_alias_in = cx.new(|cx| InputState::new(window, cx).placeholder("Alias / PC"));
        self.agenda_company_in = cx.new(|cx| InputState::new(window, cx).placeholder("Empresa"));
        self.agenda_contact_in = cx.new(|cx| InputState::new(window, cx).placeholder("Contacto"));
        self.agenda_notes_in = cx.new(|cx| InputState::new(window, cx).placeholder("Notas (horario, detalles)"));
        self.add_contact_modal_group = None;
        if let Some(g) = group_id {
            self.expanded_groups.insert(g);
        }

        let base = self.base_url(cx);
        let tok = auth.token.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let r = reqwest::blocking::Client::new()
                        .post(format!("{base}/api/v1/address-book"))
                        .bearer_auth(tok)
                        .json(&UpsertAddressBookRequest {
                            device_id,
                            group_id,
                            alias,
                            client_company: company,
                            contact_name: contact,
                            contact_email: String::new(),
                            group_name: "General".into(),
                            is_favorite: false,
                            notes,
                            scheduled_next_at: None,
                            icon_kind: "desktop".into(),
                            accent_color: String::new(),
                        })
                        .send()
                        .map_err(|e| e.to_string())?;
                    if r.status().is_success() {
                        Ok(())
                    } else {
                        let body = r.text().unwrap_or_default();
                        let msg = serde_json::from_str::<serde_json::Value>(&body)
                            .ok()
                            .and_then(|v| v.get("error")?.as_str().map(str::to_owned))
                            .unwrap_or(body);
                        Err(msg)
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                match res {
                    Ok(()) => this.group_action_msg = "Contacto guardado.".into(),
                    Err(e) => this.group_action_msg = format!("Error guardando contacto: {e}"),
                }
                this.load_agenda_groups(cx);
            })
            .ok();
        })
        .detach();
    }

    pub fn delete_agenda_entry(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        cx.spawn(async move |this, cx| {
            let _ = cx
                .background_executor()
                .spawn(async move {
                    let _ = reqwest::blocking::Client::new()
                        .delete(format!("{base}/api/v1/address-book/{id}"))
                        .bearer_auth(tok)
                        .send();
                })
                .await;
            this.update(cx, |this, cx| this.load_agenda_groups(cx)).ok();
        })
        .detach();
    }

    pub fn move_device_to_group(&mut self, device_id: Uuid, group_id: Option<Uuid>, cx: &mut Context<Self>) {
        // Se ve al instante (arrastrar y soltar, menú «Mover a»); la recarga confirma.
        if let Some(d) = self.devices.iter_mut().find(|d| d.id == device_id) {
            if d.group_id == group_id {
                return;
            }
            d.group_id = group_id;
            cx.notify();
        }
        if self.auth.as_ref().is_some_and(|a| a.token == "demo") {
            return;
        }
        let Some(auth) = &self.auth else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        cx.spawn(async move |this, cx| {
            let _ = cx
                .background_executor()
                .spawn(async move {
                    let _ = reqwest::blocking::Client::new()
                        .patch(format!("{base}/api/v1/devices/{device_id}/group"))
                        .bearer_auth(tok)
                        .json(&serde_json::json!({ "group_id": group_id }))
                        .send();
                })
                .await;
            this.update(cx, |this, cx| {
                this.server_status = "Grupo actualizado".into();
                this.load_devices(cx);
                this.load_agenda_groups(cx);
            })
            .ok();
        })
        .detach();
    }

    pub fn remove_history_entry(&mut self, idx: usize, cx: &mut Context<Self>) {
        if idx < self.cfg.connection_history.len() {
            self.cfg.connection_history.remove(idx);
            let _ = self.cfg.save(&self.config_path);
            cx.notify();
        }
    }

    pub fn start_edit_device(
        &mut self,
        device_id: Option<Uuid>,
        agenda_id: Option<Uuid>,
        label: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let existing = agenda_id
            .and_then(|aid| self.agenda.iter().find(|a| a.id == aid).cloned())
            .or_else(|| {
                device_id.and_then(|did| self.agenda.iter().find(|a| a.device_id == Some(did)).cloned())
            });
        let alias = existing.as_ref().map(|a| a.alias.clone()).unwrap_or_else(|| label.clone());
        let company = existing.as_ref().map(|a| a.client_company.clone()).unwrap_or_default();
        let contact = existing.as_ref().map(|a| a.contact_name.clone()).unwrap_or_default();
        let notes = existing.as_ref().map(|a| a.notes.clone()).unwrap_or_default();
        let current_gid = existing
            .as_ref()
            .and_then(|a| a.group_id)
            .or_else(|| {
                device_id.and_then(|did| {
                    self.devices
                        .iter()
                        .find(|d| d.id == did)
                        .and_then(|d| d.group_id)
                })
            });
        let dev_ref = device_id.and_then(|did| self.devices.iter().find(|d| d.id == did));
        let cur_icon = dev_ref
            .map(|d| d.icon_kind.clone())
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                existing
                    .as_ref()
                    .map(|a| a.icon_kind.clone())
                    .filter(|s| !s.trim().is_empty())
            })
            .unwrap_or_else(|| "desktop".into());
        let cur_color = dev_ref
            .map(|d| d.accent_color.clone())
            .filter(|s| !s.trim().is_empty())
            .or_else(|| existing.as_ref().map(|a| a.accent_color.clone()))
            .unwrap_or_default();
        self.edit_icon_kind = cur_icon;
        self.edit_accent_color = cur_color;
        self.new_agenda_group_idx = current_gid
            .and_then(|gid| self.groups.iter().position(|g| g.id == gid).map(|i| i + 1))
            .unwrap_or(0);
        self.agenda_alias_in = cx.new(|cx| InputState::new(window, cx).placeholder("Alias / Nombre").default_value(alias));
        self.agenda_company_in = cx.new(|cx| InputState::new(window, cx).placeholder("Empresa").default_value(company));
        self.agenda_contact_in = cx.new(|cx| InputState::new(window, cx).placeholder("Contacto / Teléfono / Email").default_value(contact));
        self.agenda_notes_in = cx.new(|cx| InputState::new(window, cx).placeholder("Notas / Descripción").default_value(notes));
        let has_pw = device_id.is_some_and(|did| self.cfg.device_passwords.contains_key(&did.to_string()));
        let ph = if has_pw { "●●●●●●●●  guardada · escribí otra para cambiarla" } else { "Contraseña fija del equipo (opcional)" };
        self.edit_password_in = cx.new(|cx| InputState::new(window, cx).placeholder(ph).masked(true));
        self.edit_pw_clear = false;
        // Servidor Linux: usuario/contraseña SSH y cómo se abre la terminal.
        let ssh_user = device_id.and_then(|did| self.cfg.ssh_users.get(&did.to_string()).cloned()).unwrap_or_default();
        self.edit_ssh_user_in = cx.new(|cx| InputState::new(window, cx).placeholder("Usuario SSH (ej. root)").default_value(ssh_user.clone()));
        self.edit_ssh_pw_in = cx.new(|cx| InputState::new(window, cx).placeholder("Contraseña SSH (opcional)").masked(true));
        self.edit_ssh_mode = device_id.and_then(|did| self.cfg.ssh_mode(did));
        self.edit_ssh_has_pw = false;
        self.edit_ssh_pw_clear = false;
        if let (Some(did), Some(tok), true) = (
            device_id,
            self.auth.as_ref().map(|a| a.token.clone()),
            dev_ref.is_some_and(|d| d.kind == "server") && !ssh_user.is_empty(),
        ) {
            let base = self.base_url(cx);
            cx.spawn(async move |this, cx| {
                let list = cx
                    .background_executor()
                    .spawn(async move {
                        reqwest::blocking::Client::builder()
                            .timeout(Duration::from_secs(10))
                            .build()
                            .ok()?
                            .get(format!("{base}/api/v1/devices/{did}/ssh-credentials"))
                            .bearer_auth(tok)
                            .send()
                            .ok()
                            .filter(|r| r.status().is_success())?
                            .json::<Vec<crate::ssh::SshCred>>()
                            .ok()
                    })
                    .await;
                this.update(cx, |this, cx| {
                    if this.editing_device.as_ref().is_some_and(|(d, _, _)| *d == Some(did)) {
                        this.edit_ssh_has_pw =
                            list.unwrap_or_default().iter().any(|c| c.username == ssh_user && c.has_password);
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
        self.edit_svc_scheme = "http".into();
        self.edit_svc_name_in = cx.new(|cx| InputState::new(window, cx).placeholder("Nombre (ej. Frigate)"));
        self.edit_svc_host_in = cx.new(|cx| InputState::new(window, cx).placeholder("127.0.0.1 o IP LAN").default_value("127.0.0.1"));
        self.edit_svc_port_in = cx.new(|cx| InputState::new(window, cx).placeholder("Puerto"));
        self.edit_svc_path_in = cx.new(|cx| InputState::new(window, cx).placeholder("/").default_value("/"));
        self.edit_svc_status.clear();
        self.edit_svc_editing = None;
        self.editing_device = Some((device_id, existing.map(|a| a.id).or(agenda_id), label));
        if let Some(did) = device_id {
            self.load_edit_device_services(did, cx);
        } else {
            self.edit_services.clear();
            self.edit_services_loading = false;
        }
        cx.notify();
    }

    pub fn trigger_wol(&mut self, device_id: Uuid, hostname: String, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else {
            self.connect_status = "Iniciá sesión para enviar Wake-on-LAN.".into();
            cx.notify();
            return;
        };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        self.connect_status = format!("Comprobando si {hostname} ya está encendido…");
        cx.notify();
        type WolOutcome = (Vec<DeviceDto>, Option<agentdesk_protocol::WolResponse>);
        cx.spawn(async move |this, cx| {
            let res: Result<WolOutcome, String> = cx
                .background_executor()
                .spawn(async move {
                    // Estado fresco antes de despertar: si ya está en línea no hace falta.
                    let list = shell::fetch_devices(&base, &tok)?;
                    if list.iter().any(|d| d.id == device_id && d.status.to_lowercase().contains("online")) {
                        return Ok((list, None));
                    }
                    let r = reqwest::blocking::Client::new()
                        .post(format!("{base}/api/v1/devices/{device_id}/wol"))
                        .bearer_auth(tok)
                        .json(&agentdesk_protocol::WolRequest { mac_address: None })
                        .send()
                        .map_err(|e| e.to_string())?;
                    if !r.status().is_success() {
                        let txt = r.text().unwrap_or_default();
                        let msg = serde_json::from_str::<serde_json::Value>(&txt)
                            .ok()
                            .and_then(|v| v.get("error").and_then(|s| s.as_str()).map(str::to_string))
                            .unwrap_or(txt);
                        return Err(msg);
                    }
                    let resp = r.json().map_err(|e| e.to_string())?;
                    Ok((list, Some(resp)))
                })
                .await;
            this.update(cx, |this, cx| {
                match res {
                    Ok((list, None)) => {
                        this.apply_device_list(list, cx);
                        this.connect_status = format!("{hostname} ya está encendido: no hace falta Wake-on-LAN.");
                    }
                    Ok((list, Some(resp))) => {
                        this.apply_device_list(list, cx);
                        this.connect_status = format!("{} · Esperando que {hostname} encienda…", resp.message);
                        this.wol_watch = Some((device_id, hostname.clone(), Instant::now()));
                        this.last_dev_refresh = Instant::now();
                    }
                    Err(e) => {
                        this.connect_status = format!("Wake-on-LAN: {e}");
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn update_device_appearance(
        &mut self,
        device_id: Uuid,
        icon_kind: String,
        accent_color: String,
        cx: &mut Context<Self>,
    ) {
        let Some(auth) = &self.auth else { return };
        if let Some(d) = self.devices.iter_mut().find(|d| d.id == device_id) {
            d.icon_kind = icon_kind.clone();
            d.accent_color = accent_color.clone();
        }
        for a in self.agenda.iter_mut().filter(|a| a.device_id == Some(device_id)) {
            a.icon_kind = icon_kind.clone();
            a.accent_color = accent_color.clone();
        }
        cx.notify();
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let r = reqwest::blocking::Client::new()
                        .patch(format!("{base}/api/v1/devices/{device_id}/appearance"))
                        .bearer_auth(tok)
                        .json(&serde_json::json!({
                            "icon_kind": icon_kind,
                            "accent_color": accent_color,
                        }))
                        .send()
                        .map_err(|e| e.to_string())?;
                    if r.status().is_success() {
                        Ok(())
                    } else {
                        Err(format!("HTTP {}", r.status()))
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                if let Err(e) = res {
                    this.group_action_msg = format!("Error guardando apariencia: {e}");
                    this.load_devices(cx);
                } else {
                    this.group_action_msg = "Apariencia del equipo actualizada.".into();
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Propiedades de un servidor Linux: usuario y contraseña SSH (la contraseña, cifrada en
    /// el servidor) y cómo se abre la terminal.
    fn save_ssh_profile(&mut self, did: Uuid, cx: &mut Context<Self>) {
        use crate::config::SshOpenMode;
        let user = self.edit_ssh_user_in.read(cx).value().trim().to_string();
        let pw = self.edit_ssh_pw_in.read(cx).value().to_string();
        let mut mode = self.edit_ssh_mode;
        if user.is_empty() || !crate::ssh::valid_ssh_user(&user) {
            self.cfg.ssh_users.remove(&did.to_string());
            if mode == Some(SshOpenMode::Direct) {
                // Sin usuario no se puede entrar directo: queda el login de la terminal.
                mode = Some(SshOpenMode::Login);
            }
        } else {
            self.cfg.ssh_users.insert(did.to_string(), user.clone());
        }
        self.cfg.set_ssh_mode(did, mode);
        let Some(tok) = self.auth.as_ref().map(|a| a.token.clone()) else { return };
        if user.is_empty() || !crate::ssh::valid_ssh_user(&user) {
            return;
        }
        let base = self.base_url(cx);
        let forget = self.edit_ssh_pw_clear && pw.is_empty();
        if !pw.is_empty() || forget {
            std::thread::spawn(move || {
                crate::ssh::store_ssh_password(&base, &tok, did, &user, Some(pw.as_str()).filter(|p| !p.is_empty()), forget)
            });
        }
    }

    pub fn save_device_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tok) = self.auth.as_ref().map(|a| a.token.clone()) else { return };
        let Some((device_id, agenda_id, _)) = self.editing_device.take() else { return };
        let alias = self.agenda_alias_in.read(cx).value().trim().to_string();
        if alias.is_empty() {
            cx.notify();
            return;
        }
        let company = self.agenda_company_in.read(cx).value().trim().to_string();
        let contact = self.agenda_contact_in.read(cx).value().trim().to_string();
        let notes = self.agenda_notes_in.read(cx).value().trim().to_string();
        let icon_kind = if self.edit_icon_kind.trim().is_empty() {
            "desktop".to_string()
        } else {
            self.edit_icon_kind.clone()
        };
        let accent_color = self.edit_accent_color.clone();
        if let Some(did) = device_id {
            let new_pw = self.edit_password_in.read(cx).value().trim().to_string();
            if !new_pw.is_empty() {
                self.cfg.set_device_password(did, Some(&new_pw));
            } else if self.edit_pw_clear {
                self.cfg.set_device_password(did, None);
            }
            if self.devices.iter().any(|d| d.id == did && d.kind == "server") {
                self.save_ssh_profile(did, cx);
            }
            let _ = self.cfg.save(&self.config_path);
            // Se ve al instante, sin esperar la recarga del servidor.
            if let Some(d) = self.devices.iter_mut().find(|d| d.id == did) {
                d.icon_kind = icon_kind.clone();
                d.accent_color = accent_color.clone();
            }
        }
        let group_id = self
            .new_agenda_group_idx
            .checked_sub(1)
            .and_then(|i| self.groups.get(i))
            .map(|g| g.id);
        let group_name = group_id
            .and_then(|gid| self.groups.iter().find(|g| g.id == gid).map(|g| g.name.clone()))
            .unwrap_or_else(|| "General".into());
        self.agenda_alias_in = cx.new(|cx| InputState::new(window, cx).placeholder("Alias / PC"));
        self.agenda_company_in = cx.new(|cx| InputState::new(window, cx).placeholder("Empresa"));
        self.agenda_contact_in = cx.new(|cx| InputState::new(window, cx).placeholder("Contacto"));
        self.agenda_notes_in = cx.new(|cx| InputState::new(window, cx).placeholder("Notas (horario, detalles)"));

        let base = self.base_url(cx);
        let _ = &tok;
        let payload = UpsertAddressBookRequest {
            device_id,
            group_id,
            alias,
            client_company: company,
            contact_name: contact,
            contact_email: String::new(),
            group_name,
            is_favorite: true,
            notes,
            scheduled_next_at: None,
            icon_kind: icon_kind.clone(),
            accent_color: accent_color.clone(),
        };
        cx.spawn(async move |this, cx| {
            let _ = cx
                .background_executor()
                .spawn(async move {
                    let c = reqwest::blocking::Client::new();
                    if let Some(did) = device_id {
                        let _ = c
                            .patch(format!("{base}/api/v1/devices/{did}/group"))
                            .bearer_auth(&tok)
                            .json(&serde_json::json!({ "group_id": group_id }))
                            .send();
                        let _ = c
                            .patch(format!("{base}/api/v1/devices/{did}/appearance"))
                            .bearer_auth(&tok)
                            .json(&serde_json::json!({
                                "icon_kind": icon_kind,
                                "accent_color": accent_color,
                            }))
                            .send();
                    }
                    if let Some(aid) = agenda_id {
                        let _ = c.patch(format!("{base}/api/v1/address-book/{aid}")).bearer_auth(&tok).json(&payload).send();
                    } else {
                        let _ = c.post(format!("{base}/api/v1/address-book")).bearer_auth(&tok).json(&payload).send();
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                this.load_agenda_groups(cx);
                this.load_devices(cx);
            })
            .ok();
        })
        .detach();
    }

    pub fn create_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let name = self.group_name_in.read(cx).value().trim().to_string();
        if name.is_empty() {
            self.group_action_msg = "Escribí el nombre del grupo.".into();
            cx.notify();
            return;
        }
        let desc = self.group_desc_in.read(cx).value().trim().to_string();
        self.group_name_in = cx.new(|cx| InputState::new(window, cx).placeholder("Nombre del grupo"));
        self.group_desc_in = cx.new(|cx| InputState::new(window, cx).placeholder("Descripción"));
        self.group_modal = None;
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let r = reqwest::blocking::Client::new()
                        .post(format!("{base}/api/v1/groups"))
                        .bearer_auth(tok)
                        .json(&serde_json::json!({ "name": name, "description": desc }))
                        .send()
                        .map_err(|e| e.to_string())?;
                    if r.status().is_success() {
                        r.json::<DeviceGroupDto>().map_err(|e| e.to_string())
                    } else {
                        let body = r.text().unwrap_or_default();
                        let msg = serde_json::from_str::<serde_json::Value>(&body)
                            .ok()
                            .and_then(|v| v.get("error")?.as_str().map(str::to_owned))
                            .unwrap_or(body);
                        Err(msg)
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                match res {
                    Ok(grp) => {
                        this.expanded_groups.insert(grp.id);
                        this.oc_selection = Some(OcSelection::Group(grp.id));
                        this.group_action_msg = format!("Grupo «{}» creado.", grp.name);
                        this.load_agenda_groups(cx);
                    }
                    Err(e) => {
                        this.group_action_msg = format!("Error creando grupo: {e}");
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn update_group(&mut self, gid: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let name = self.group_name_in.read(cx).value().trim().to_string();
        if name.is_empty() {
            self.group_action_msg = "El nombre del grupo no puede estar vacío.".into();
            cx.notify();
            return;
        }
        let desc = self.group_desc_in.read(cx).value().trim().to_string();
        self.group_name_in = cx.new(|cx| InputState::new(window, cx).placeholder("Nombre del grupo"));
        self.group_desc_in = cx.new(|cx| InputState::new(window, cx).placeholder("Descripción"));
        self.group_modal = None;
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let r = reqwest::blocking::Client::new()
                        .patch(format!("{base}/api/v1/groups/{gid}"))
                        .bearer_auth(tok)
                        .json(&serde_json::json!({ "name": name, "description": desc }))
                        .send()
                        .map_err(|e| e.to_string())?;
                    if r.status().is_success() {
                        r.json::<DeviceGroupDto>().map_err(|e| e.to_string())
                    } else {
                        let body = r.text().unwrap_or_default();
                        let msg = serde_json::from_str::<serde_json::Value>(&body)
                            .ok()
                            .and_then(|v| v.get("error")?.as_str().map(str::to_owned))
                            .unwrap_or(body);
                        Err(msg)
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                match res {
                    Ok(grp) => {
                        this.group_action_msg = format!("Grupo actualizado: «{}».", grp.name);
                        this.load_agenda_groups(cx);
                        this.load_devices(cx);
                    }
                    Err(e) => {
                        this.group_action_msg = format!("Error actualizando grupo: {e}");
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn delete_group(&mut self, gid: Uuid, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        if self.oc_selection == Some(OcSelection::Group(gid)) {
            self.oc_selection = None;
        }
        cx.spawn(async move |this, cx| {
            let _ = cx
                .background_executor()
                .spawn(async move {
                    let _ = reqwest::blocking::Client::new()
                        .delete(format!("{base}/api/v1/groups/{gid}"))
                        .bearer_auth(tok)
                        .send();
                })
                .await;
            this.update(cx, |this, cx| {
                this.group_action_msg = "Grupo eliminado.".into();
                this.load_agenda_groups(cx);
                this.load_devices(cx);
            })
            .ok();
        })
        .detach();
    }

    pub fn share_group(&mut self, gid: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let email = self.share_email_in.read(cx).value().trim().to_string();
        if email.is_empty() {
            self.group_action_msg = "Escribí el correo del usuario a compartir.".into();
            cx.notify();
            return;
        }
        let perm = self.share_perm.clone();
        self.share_email_in = cx.new(|cx| InputState::new(window, cx).placeholder("usuario@empresa.com"));
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        let email_ok = email.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let r = reqwest::blocking::Client::new()
                        .post(format!("{base}/api/v1/groups/{gid}/shares"))
                        .bearer_auth(tok)
                        .json(&serde_json::json!({ "user_email": email, "permission": perm }))
                        .send()
                        .map_err(|e| e.to_string())?;
                    if r.status().is_success() {
                        Ok(())
                    } else {
                        let body = r.text().unwrap_or_default();
                        let msg = serde_json::from_str::<serde_json::Value>(&body)
                            .ok()
                            .and_then(|v| v.get("error")?.as_str().map(str::to_owned))
                            .unwrap_or(body);
                        Err(msg)
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                match res {
                    Ok(()) => {
                        this.group_action_msg = format!("Grupo compartido con {email_ok}.");
                        this.load_agenda_groups(cx);
                    }
                    Err(e) => {
                        this.group_action_msg = format!("Error compartiendo grupo: {e}");
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn unshare_group(&mut self, gid: Uuid, uid: Uuid, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        cx.spawn(async move |this, cx| {
            let _ = cx
                .background_executor()
                .spawn(async move {
                    let _ = reqwest::blocking::Client::new()
                        .delete(format!("{base}/api/v1/groups/{gid}/shares/{uid}"))
                        .bearer_auth(tok)
                        .send();
                })
                .await;
            this.update(cx, |this, cx| this.load_agenda_groups(cx)).ok();
        })
        .detach();
    }

    pub fn load_tickets(&mut self, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    reqwest::blocking::Client::new()
                        .get(format!("{base}/api/v1/tickets"))
                        .bearer_auth(tok)
                        .send()
                        .ok()?
                        .json::<Vec<serde_json::Value>>()
                        .ok()
                })
                .await;
            this.update(cx, |this, cx| {
                if let Some(values) = res {
                    // Desde 0.3.0 cada ticket trae además SLA, prioridad y tiempo.
                    tickets_ui::store_meta(&values);
                    this.tickets = values
                        .into_iter()
                        .filter_map(|v| serde_json::from_value::<SupportTicketDto>(v).ok())
                        .collect();
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn claim_ticket(&mut self, tid: Uuid, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        cx.spawn(async move |this, cx| {
            let _ = cx
                .background_executor()
                .spawn(async move {
                    let _ = reqwest::blocking::Client::new()
                        .post(format!("{base}/api/v1/tickets/{tid}/claim"))
                        .bearer_auth(tok)
                        .send();
                })
                .await;
            this.update(cx, |this, cx| this.load_tickets(cx)).ok();
        })
        .detach();
    }

    pub fn resolve_ticket(&mut self, tid: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let summary = self.resolve_summary_input.read(cx).value().trim().to_string();
        let outcome = self.resolve_outcome.clone();
        self.resolving_ticket = None;
        self.resolve_summary_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Resumen de resolución del incidente…"));
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        cx.spawn(async move |this, cx| {
            let _ = cx
                .background_executor()
                .spawn(async move {
                    let _ = reqwest::blocking::Client::new()
                        .post(format!("{base}/api/v1/tickets/{tid}/resolve"))
                        .bearer_auth(tok)
                        .json(&ResolveTicketRequest {
                            outcome,
                            resolution_summary: if summary.is_empty() {
                                "Resuelto desde cliente desktop".into()
                            } else {
                                summary
                            },
                        })
                        .send();
                })
                .await;
            this.update(cx, |this, cx| this.load_tickets(cx)).ok();
        })
        .detach();
    }

    pub fn load_sessions(&mut self, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    reqwest::blocking::Client::new()
                        .get(format!("{base}/api/v1/sessions"))
                        .bearer_auth(tok)
                        .send()
                        .ok()?
                        .json::<Vec<SessionDto>>()
                        .ok()
                })
                .await;
            this.update(cx, |this, cx| {
                if let Some(s) = res {
                    this.sessions = s;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn terminate_server_session(&mut self, sid: Uuid, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        cx.spawn(async move |this, cx| {
            let _ = cx
                .background_executor()
                .spawn(async move {
                    let _ = reqwest::blocking::Client::new()
                        .post(format!("{base}/api/v1/sessions/{sid}/terminate"))
                        .bearer_auth(tok)
                        .send();
                })
                .await;
            this.update(cx, |this, cx| this.load_sessions(cx)).ok();
        })
        .detach();
    }

    pub fn run_rmm_diagnostic(&mut self, did: Uuid, kind: &str, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        let k = kind.to_string();
        let saved_pw = self.cfg.device_password(did);
        self.rmm_diag_output = format!("Consultando {kind}…");
        self.rmm_diag_kind = kind.to_string();
        self.rmm_diag_device = Some(did);
        self.rmm_diag_value = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let send = |access: Option<String>| -> Result<(u16, serde_json::Value), String> {
                        let mut rq = reqwest::blocking::Client::builder()
                            .timeout(Duration::from_secs(20))
                            .build()
                            .map_err(|e| e.to_string())?
                            .post(format!("{base}/api/v1/devices/{did}/diagnostics"))
                            .bearer_auth(&tok)
                            .json(&RunDiagnosticRequest { kind: k.clone() });
                        if let Some(a) = access {
                            rq = rq.header("X-Device-Access", a);
                        }
                        let r = rq.send().map_err(|e| e.to_string())?;
                        let st = r.status().as_u16();
                        Ok((st, r.json::<serde_json::Value>().unwrap_or(serde_json::Value::Null)))
                    };
                    // 0.3.3: equipos no administrados piden su contraseña (permiso de 30 min).
                    let (mut st, mut v) = send(crate::term_auth::token(did))?;
                    let locked = |st: u16, v: &serde_json::Value| {
                        st == 403 && v.get("error").and_then(|e| e.as_str()).is_some_and(|e| e.starts_with("device_locked"))
                    };
                    if locked(st, &v) {
                        crate::term_auth::forget(did);
                        if let Some(pw) = saved_pw.as_deref() {
                            if let Ok(t) = crate::reports_ui::unlock_device(&base, &tok, did, pw) {
                                (st, v) = send(Some(t))?;
                            }
                        }
                    }
                    if locked(st, &v) {
                        return Err("equipo no administrado: abrí su informe y escribí la contraseña del equipo".to_string());
                    }
                    if !(200..300).contains(&st) {
                        return Err(v.get("error").and_then(|e| e.as_str()).unwrap_or("error del servidor").to_string());
                    }
                    Ok(v)
                })
                .await;
            this.update(cx, |this, cx| {
                match res {
                    Ok(v) => {
                        if let Some(hw) = extract_resources(&v) {
                            this.rmm_hw_snapshot = Some(hw);
                        }
                        this.rmm_diag_output = serde_json::to_string_pretty(&v).unwrap_or_default();
                        this.rmm_diag_value = Some(v);
                    }
                    Err(e) => {
                        this.rmm_diag_output = format!("Error: {e}");
                        this.rmm_diag_value = Some(serde_json::json!({ "ok": false, "error": e }));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn load_device_alerts(&mut self, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let Some(dev) = self.devices.get(self.rmm_device_idx) else { return };
        let did = dev.id;
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    reqwest::blocking::Client::new()
                        .get(format!("{base}/api/v1/devices/{did}/alerts"))
                        .bearer_auth(tok)
                        .send()
                        .ok()?
                        .json::<Vec<DeviceAlertDto>>()
                        .ok()
                })
                .await;
            this.update(cx, |this, cx| {
                if let Some(a) = res {
                    this.device_alerts = a;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn acknowledge_alert(&mut self, al_id: Uuid, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        cx.spawn(async move |this, cx| {
            let _ = cx
                .background_executor()
                .spawn(async move {
                    let _ = reqwest::blocking::Client::new()
                        .post(format!("{base}/api/v1/alerts/{al_id}/acknowledge"))
                        .bearer_auth(tok)
                        .send();
                })
                .await;
            this.update(cx, |this, cx| this.load_device_alerts(cx)).ok();
        })
        .detach();
    }

    pub fn run_rmm_command(&mut self, did: Uuid, cx: &mut Context<Self>) {
        let cmd = self.rmm_command_in.read(cx).value().trim().to_string();
        self.run_rmm_command_text(did, cmd, cx);
    }

    /// Contraseña escrita en el aviso de la terminal: abre la terminal y corre el comando que
    /// había quedado esperando.
    pub fn unlock_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((did, _)) = self.term_pw_prompt.clone() else { return };
        let pw = self.term_pw_in.read(cx).value().trim().to_string();
        if pw.is_empty() {
            self.term_pw_prompt = Some((did, Some("Ingresá la contraseña del equipo.".into())));
            cx.notify();
            return;
        }
        self.term_pw_in.update(cx, |st, cx| st.set_value("", window, cx));
        self.term_pw_once = Some((did, pw));
        self.term_pw_prompt = None;
        if let Some(cmd) = self.term_retry_cmd.take() {
            self.run_rmm_command_text(did, cmd, cx);
        }
        cx.notify();
    }

    /// Corre un comando en el equipo. Siempre con la contraseña del equipo (escrita, guardada
    /// en Propiedades o el token de la terminal ya abierta); si no hay, la pide.
    pub fn run_rmm_command_text(&mut self, did: Uuid, cmd: String, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let cmd = cmd.trim().to_string();
        if cmd.is_empty() {
            return;
        }
        let typed = self.term_pw_once.take().filter(|(d, _)| *d == did).map(|(_, p)| p);
        let used_typed = typed.is_some();
        let Some(cred) = term_auth::pick(did, typed, self.cfg.device_password(did)) else {
            self.term_retry_cmd = Some(cmd);
            self.term_pw_prompt = Some((did, None));
            cx.notify();
            return;
        };
        let (device_password, terminal_token) = cred.split();
        let retry_cmd = cmd.clone();
        let target_linux = self
            .devices
            .iter()
            .find(|d| d.id == did)
            .is_some_and(|d| uses_bash_shell(&d.os_name, &d.kind));
        let shell = if target_linux {
            "bash".to_string()
        } else if self.rmm_shell == "bash" {
            "powershell".to_string()
        } else {
            self.rmm_shell.clone()
        };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        self.rmm_cmd_output = format!("Ejecutando {cmd}…");
        self.term_log.push(rmm_views::TermEntry {
            shell: shell.clone(),
            cmd: cmd.clone(),
            out: String::new(),
            exit: None,
            ms: 0,
        });
        let log_idx = self.term_log.len() - 1;
        self.term_scroll.scroll_to_bottom();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    reqwest::blocking::Client::builder()
                        .timeout(Duration::from_secs(25))
                        .build()
                        .map_err(|e| (0u16, e.to_string()))?
                        .post(format!("{base}/api/v1/devices/{did}/command"))
                        .bearer_auth(tok)
                        .json(&RunCommandRequest {
                            shell,
                            command: cmd,
                            timeout_secs: 20,
                            device_password,
                            terminal_token,
                        })
                        .send()
                        .map_err(|e| (0u16, e.to_string()))
                        .and_then(|r| {
                            let st = r.status().as_u16();
                            if r.status().is_success() {
                                r.json::<RmmCommandDto>().map_err(|e| (0, e.to_string()))
                            } else {
                                let body = r.text().unwrap_or_default();
                                let msg = serde_json::from_str::<serde_json::Value>(&body)
                                    .ok()
                                    .and_then(|v| v.get("error")?.as_str().map(str::to_owned))
                                    .unwrap_or(body);
                                Err((st, msg))
                            }
                        })
                })
                .await;
            this.update(cx, |this, cx| {
                match res {
                    Err((st, ref msg)) if term_auth::needs_password(st, msg) => {
                        term_auth::forget(did);
                        this.term_retry_cmd = Some(retry_cmd.clone());
                        let err = if used_typed || msg != "device_password_required" {
                            Some(if msg == "device_password_required" { "Contraseña incorrecta.".to_string() } else { msg.clone() })
                        } else {
                            None
                        };
                        this.term_pw_prompt = Some((did, err));
                        if let Some(t) = this.term_log.get_mut(log_idx) {
                            t.out = "Hace falta la contraseña del equipo para usar la terminal.".into();
                            t.exit = Some(-1);
                        }
                    }
                    Err((_, e)) => {
                        if let Some(t) = this.term_log.get_mut(log_idx) {
                            t.out = format!("Error: {e}");
                            t.exit = Some(-1);
                        }
                        this.rmm_cmd_output = format!("Error: {e}");
                    }
                    Ok(c) => {
                        term_auth::remember(did, c.terminal_token.clone());
                        this.term_pw_prompt = None;
                        if let Some(e) = this.term_log.get_mut(log_idx) {
                            let mut out = c.stdout.trim_end().to_string();
                            if !c.stderr.trim().is_empty() {
                                if !out.is_empty() {
                                    out.push('\n');
                                }
                                out.push_str(c.stderr.trim_end());
                            }
                            e.out = out;
                            e.exit = Some(c.exit_code);
                            e.ms = c.duration_ms;
                        }
                        this.term_scroll.scroll_to_bottom();
                        this.rmm_cmd_output = format!(
                            "$ {} ({} ms, exit={})\n{}{}",
                            c.command,
                            c.duration_ms,
                            c.exit_code,
                            c.stdout,
                            if c.stderr.is_empty() {
                                String::new()
                            } else {
                                format!("\n[stderr]\n{}", c.stderr)
                            }
                        );
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Documentación técnica (el calendario tiene su propia página desde 0.3.0).
    pub fn load_calendar_docs(&mut self, cx: &mut Context<Self>) {
        let base = self.base_url(cx);
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    reqwest::blocking::Client::new().get(format!("{base}/api/v1/docs")).send().ok()?.json::<Vec<DocPageDto>>().ok()
                })
                .await;
            this.update(cx, |this, cx| {
                if let Some(docs) = res {
                    this.docs = docs;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn export_sessions_csv(&mut self, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        self.report_status = "Exportando CSV…".into();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let txt = reqwest::blocking::Client::new()
                        .get(format!("{base}/api/v1/reports/sessions.csv"))
                        .bearer_auth(tok)
                        .send()
                        .map_err(|e| e.to_string())?
                        .text()
                        .map_err(|e| e.to_string())?;
                    let dir = std::env::var("USERPROFILE")
                        .map(std::path::PathBuf::from)
                        .unwrap_or_else(|_| std::env::temp_dir())
                        .join("Downloads")
                        .join("AgentDesk");
                    let _ = std::fs::create_dir_all(&dir);
                    let path = dir.join("agentdesk-sessions.csv");
                    std::fs::write(&path, txt).map_err(|e| e.to_string())?;
                    Ok::<_, String>(path.display().to_string())
                })
                .await;
            this.update(cx, |this, cx| {
                this.report_status = match res {
                    Ok(p) => format!("CSV guardado en {p}"),
                    Err(e) => format!("Error CSV: {e}"),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn load_audit(&mut self, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    reqwest::blocking::Client::new()
                        .get(format!("{base}/api/v1/audit"))
                        .bearer_auth(tok)
                        .send()
                        .ok()?
                        .json::<Vec<AuditEventDto>>()
                        .ok()
                })
                .await;
            this.update(cx, |this, cx| {
                if let Some(a) = res {
                    this.audit = a;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn load_users(&mut self, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    reqwest::blocking::Client::new()
                        .get(format!("{base}/api/v1/users"))
                        .bearer_auth(tok)
                        .send()
                        .ok()?
                        .json::<Vec<UserDto>>()
                        .ok()
                })
                .await;
            this.update(cx, |this, cx| {
                if let Some(u) = res {
                    this.users = u;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn create_user(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let email = self.new_user_email_in.read(cx).value().trim().to_string();
        let display_name = self.new_user_name_in.read(cx).value().trim().to_string();
        let password = self.new_user_pw_in.read(cx).value().to_string();
        // 0.3.3: sin contraseña se le manda una invitación por correo para que la elija;
        // con contraseña, mínimo 10 caracteres y confirma su correo antes de entrar.
        if email.is_empty() || (!password.trim().is_empty() && password.trim().chars().count() < 10) {
            return;
        }
        let role = self.new_user_role.clone();
        self.new_user_email_in = cx.new(|cx| InputState::new(window, cx).placeholder("nuevo@empresa.com"));
        self.new_user_name_in = cx.new(|cx| InputState::new(window, cx).placeholder("Nombre visible"));
        self.new_user_pw_in = cx.new(|cx| InputState::new(window, cx).placeholder("Contraseña inicial (vacía = invitación por correo)").masked(true));
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        cx.spawn(async move |this, cx| {
            let _ = cx
                .background_executor()
                .spawn(async move {
                    let _ = reqwest::blocking::Client::new()
                        .post(format!("{base}/api/v1/users"))
                        .bearer_auth(tok)
                        .json(&CreateUserRequest {
                            email,
                            display_name,
                            password,
                            role,
                        })
                        .send();
                })
                .await;
            this.update(cx, |this, cx| this.load_users(cx)).ok();
        })
        .detach();
    }

    pub fn setup_mfa(&mut self, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    reqwest::blocking::Client::new()
                        .post(format!("{base}/api/v1/auth/mfa/setup"))
                        .bearer_auth(tok)
                        .send()
                        .ok()?
                        .json::<MfaSetupResponse>()
                        .ok()
                })
                .await;
            this.update(cx, |this, cx| {
                this.mfa_setup = res;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn verify_mfa(&mut self, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let code = self.mfa_verify_in.read(cx).value().trim().to_string();
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        cx.spawn(async move |this, cx| {
            let ok = cx
                .background_executor()
                .spawn(async move {
                    reqwest::blocking::Client::new()
                        .post(format!("{base}/api/v1/auth/mfa/verify"))
                        .bearer_auth(tok)
                        .json(&MfaVerifyRequest { code })
                        .send()
                        .map(|r| r.status().is_success())
                        .unwrap_or(false)
                })
                .await;
            this.update(cx, |this, cx| {
                this.server_status = if ok {
                    "MFA TOTP activado".into()
                } else {
                    "Código MFA inválido".into()
                };
                if ok {
                    // Si la sesión estaba esperando el MFA, recién ahora carga todo.
                    this.refresh_all(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn is_ai_connected(&self) -> bool {
        let Some(_) = &self.auth else {
            return false;
        };
        let Some(s) = &self.ai_settings else {
            return false;
        };
        match s.provider.as_str() {
            "chat_gpt_o_auth" => s.oauth_connected,
            "openai_api" => s.has_api_key,
            "ollama_local" => true,
            _ => false,
        }
    }

    pub fn load_ai_settings(&mut self, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    reqwest::blocking::Client::new()
                        .get(format!("{base}/api/v1/ai/settings"))
                        .bearer_auth(tok)
                        .send()
                        .ok()?
                        .json::<AiSettingsDto>()
                        .ok()
                })
                .await;
            this.update(cx, |this, cx| {
                if let Some(s) = res {
                    this.ai_provider = s.provider.clone();
                    this.ai_autonomy = s.autonomy_level.clone();
                    this.ai_redact_pii = s.redact_pii;
                    if !s.model.trim().is_empty() {
                        this.ai_selected_model = s.model.clone();
                        this.ai_chat_model = s.model.clone();
                    }
                    if !s.reasoning_effort.trim().is_empty() {
                        this.ai_reasoning_effort = s.reasoning_effort.clone();
                        this.ai_chat_effort = s.reasoning_effort.clone();
                    }
                    let should_list = match s.provider.as_str() {
                        "chat_gpt_o_auth" => s.oauth_connected,
                        "openai_api" => s.has_api_key,
                        "ollama_local" => true,
                        _ => false,
                    };
                    this.ai_status = if should_list {
                        format!("Conectado ({}) · {} ({})", s.provider, s.model, s.reasoning_effort)
                    } else {
                        "No estás conectado a ningún proveedor de IA.".into()
                    };
                    this.ai_settings = Some(s);
                    if should_list {
                        this.load_ai_models(cx);
                        this.load_ai_chat_sessions(cx);
                    } else {
                        this.ai_models.clear();
                        this.ai_models_info.clear();
                        this.ai_models_loaded = false;
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn load_ai_models(&mut self, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    reqwest::blocking::Client::builder()
                        .timeout(Duration::from_secs(15))
                        .build()
                        .ok()?
                        .get(format!("{base}/api/v1/ai/models"))
                        .bearer_auth(tok)
                        .send()
                        .ok()?
                        .json::<serde_json::Value>()
                        .ok()
                })
                .await;
            this.update(cx, |this, cx| {
                if let Some(v) = res {
                    let mut ids = Vec::new();
                    let mut infos = Vec::new();
                    if let Some(arr) = v.get("models").and_then(|m| m.as_array()) {
                        for item in arr {
                            let Some(id) = item.get("id").and_then(|x| x.as_str()) else {
                                continue;
                            };
                            let label = item
                                .get("label")
                                .and_then(|x| x.as_str())
                                .unwrap_or(id)
                                .to_string();
                            let efforts = item
                                .get("reasoning_efforts")
                                .and_then(|x| x.as_array())
                                .map(|ea| {
                                    ea.iter()
                                        .filter_map(|e| e.as_str().map(str::to_string))
                                        .collect::<Vec<_>>()
                                })
                                .unwrap_or_else(|| {
                                    vec!["low".into(), "medium".into(), "high".into(), "xhigh".into()]
                                });
                            ids.push(id.to_string());
                            infos.push((id.to_string(), label, efforts));
                        }
                    }
                    this.ai_models = ids;
                    this.ai_models_info = infos;
                    this.ai_models_loaded = true;
                    if let Some(sel) = v.get("selected_model").and_then(|x| x.as_str()) {
                        this.ai_selected_model = sel.to_string();
                        this.ai_chat_model = sel.to_string();
                        if let Some(st) = &mut this.ai_settings {
                            st.model = sel.to_string();
                        }
                    }
                    if let Some(eff) = v.get("reasoning_effort").and_then(|x| x.as_str()) {
                        this.ai_reasoning_effort = eff.to_string();
                        this.ai_chat_effort = eff.to_string();
                        if let Some(st) = &mut this.ai_settings {
                            st.reasoning_effort = eff.to_string();
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn select_ai_model(
        &mut self,
        model: String,
        effort: Option<String>,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        if !model.trim().is_empty() {
            self.ai_selected_model = model.clone();
            self.ai_chat_model = model.clone();
            if let Some(w) = window {
                self.ai_model_in = cx.new(|cx| {
                    InputState::new(w, cx)
                        .placeholder("gpt-6-luna")
                        .default_value(model.clone())
                });
            }
            if let Some(st) = &mut self.ai_settings {
                st.model = model;
            }
        }
        if let Some(eff) = effort {
            self.ai_reasoning_effort = eff.clone();
            self.ai_chat_effort = eff.clone();
            if let Some(st) = &mut self.ai_settings {
                st.reasoning_effort = eff;
            }
        }
        self.save_ai_settings(cx);
    }

    pub fn save_ai_settings(&mut self, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        let key_val = self.ai_api_key_in.read(cx).value().trim().to_string();
        let typed_model = self.ai_model_in.read(cx).value().trim().to_string();
        let chosen_model = if self.ai_provider == "chat_gpt_o_auth" || !self.ai_selected_model.trim().is_empty() {
            if self.ai_selected_model.trim().is_empty() {
                typed_model
            } else {
                self.ai_selected_model.clone()
            }
        } else {
            typed_model
        };
        let payload = UpdateAiSettingsRequest {
            provider: self.ai_provider.clone(),
            model: chosen_model,
            base_url: self.ai_base_url_in.read(cx).value().trim().to_string(),
            api_key: if key_val.is_empty() { None } else { Some(key_val) },
            oauth_client_id: None,
            oauth_auth_url: None,
            oauth_token_url: None,
            oauth_manual_token: None,
            autonomy_level: self.ai_autonomy.clone(),
            redact_pii: self.ai_redact_pii,
            reasoning_effort: self.ai_reasoning_effort.clone(),
        };
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    reqwest::blocking::Client::new()
                        .put(format!("{base}/api/v1/ai/settings"))
                        .bearer_auth(tok)
                        .json(&payload)
                        .send()
                        .ok()?
                        .json::<AiSettingsDto>()
                        .ok()
                })
                .await;
            this.update(cx, |this, cx| {
                if let Some(s) = res {
                    this.ai_selected_model = s.model.clone();
                    this.ai_reasoning_effort = s.reasoning_effort.clone();
                    this.ai_chat_model = s.model.clone();
                    this.ai_chat_effort = s.reasoning_effort.clone();
                    this.ai_status = format!("Configuración guardada · {} ({})", s.model, s.reasoning_effort);
                    this.ai_settings = Some(s);
                    this.load_ai_models(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn load_ai_chat_sessions(&mut self, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        let did_opt = self
            .ai_device_idx
            .checked_sub(1)
            .and_then(|i| self.devices.get(i))
            .map(|d| d.id);
        cx.spawn(async move |this, cx| {
            let url = match did_opt {
                Some(did) => format!("{base}/api/v1/ai/sessions?device_id={did}"),
                None => format!("{base}/api/v1/ai/sessions"),
            };
            let res = cx
                .background_executor()
                .spawn(async move {
                    reqwest::blocking::Client::new()
                        .get(url)
                        .bearer_auth(tok)
                        .send()
                        .ok()?
                        .json::<Vec<AiChatSessionSummaryDto>>()
                        .ok()
                })
                .await;
            this.update(cx, |this, cx| {
                if let Some(list) = res {
                    this.ai_chat_sessions = list;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn open_ai_chat_session(&mut self, sid: Uuid, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        self.ai_chat_session_id = Some(sid);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    reqwest::blocking::Client::new()
                        .get(format!("{base}/api/v1/ai/sessions/{sid}/messages"))
                        .bearer_auth(tok)
                        .send()
                        .ok()?
                        .json::<Vec<AiChatMessageDto>>()
                        .ok()
                })
                .await;
            this.update(cx, |this, cx| {
                if let Some(msgs) = res {
                    if let Some(last) = msgs.last() {
                        this.ai_reply = last.reply.clone();
                        this.ai_proposed_actions = last.proposed_actions.clone();
                        if !last.model_used.is_empty() {
                            this.ai_chat_model = last.model_used.clone();
                        }
                        if !last.reasoning_effort.is_empty() {
                            this.ai_chat_effort = last.reasoning_effort.clone();
                        }
                    }
                    this.ai_chat_messages = msgs;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn start_new_ai_session(&mut self, cx: &mut Context<Self>) {
        self.ai_chat_session_id = None;
        self.ai_chat_messages.clear();
        self.ai_reply.clear();
        self.ai_proposed_actions.clear();
        cx.notify();
    }

    pub fn disconnect_chatgpt(&mut self, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        cx.spawn(async move |this, cx| {
            let _ = cx
                .background_executor()
                .spawn(async move {
                    let _ = reqwest::blocking::Client::new()
                        .post(format!("{base}/api/v1/ai/oauth/disconnect"))
                        .bearer_auth(tok)
                        .send();
                })
                .await;
            this.update(cx, |this, cx| {
                this.ai_models.clear();
                this.ai_models_info.clear();
                this.ai_models_loaded = false;
                if let Some(st) = &mut this.ai_settings {
                    st.oauth_connected = false;
                }
                this.ai_status = "No estás conectado a ningún proveedor de IA.".into();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn complete_oauth_manual(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let cb = self.ai_callback_paste_in.read(cx).value().trim().to_string();
        if cb.is_empty() {
            return;
        }
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        self.ai_callback_paste_in = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Pegá aquí la URL de callback http://localhost:1455/auth/callback?code=… (opcional)")
        });
        self.ai_status = "Completando intercambio OAuth…".into();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let r = reqwest::blocking::Client::builder()
                        .timeout(Duration::from_secs(15))
                        .build()
                        .map_err(|e| e.to_string())?
                        .post(format!("{base}/api/v1/ai/oauth/complete"))
                        .bearer_auth(tok)
                        .json(&serde_json::json!({ "callback_url": cb }))
                        .send()
                        .map_err(|e| e.to_string())?;
                    if r.status().is_success() {
                        Ok(())
                    } else {
                        Err(r.text().unwrap_or_else(|_| "Error OAuth".into()))
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                match res {
                    Ok(()) => {
                        this.ai_status = "ChatGPT OAuth conectado. Cargando modelos…".into();
                        this.load_ai_settings(cx);
                    }
                    Err(e) => {
                        this.ai_status = format!("Error completando OAuth: {e}");
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn connect_chatgpt(&mut self, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        self.oauth_device_code = None;
        self.ai_status = "Iniciando Device Code OAuth (OpenCode · sin conflicto de puertos)…".into();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let started = cx
                .background_executor()
                .spawn(async move {
                    let resp = reqwest::blocking::Client::builder()
                        .timeout(Duration::from_secs(15))
                        .build()
                        .ok()?
                        .post(format!("{base}/api/v1/ai/oauth/device/start"))
                        .bearer_auth(tok.clone())
                        .send()
                        .ok()?;
                    if !resp.status().is_success() {
                        return None;
                    }
                    let v = resp.json::<serde_json::Value>().ok()?;
                    let code = v.get("user_code").and_then(|x| x.as_str())?.to_string();
                    let url = v.get("verify_url").and_then(|x| x.as_str())?.to_string();
                    Some((code, url, tok, base))
                })
                .await;

            let opened = this
                .update(cx, |this, cx| {
                    if let Some((code, url, _, _)) = &started {
                        cx.write_to_clipboard(ClipboardItem::new_string(code.clone()));
                        cx.open_url(url);
                        this.oauth_device_code = Some((code.clone(), url.clone()));
                        this.ai_status = format!(
                            "Código {code} copiado al portapapeles. Pegalo en auth.openai.com/codex/device…"
                        );
                        cx.notify();
                        true
                    } else {
                        this.ai_status = "No se pudo iniciar ChatGPT Device OAuth.".into();
                        cx.notify();
                        false
                    }
                })
                .unwrap_or(false);
            if !opened {
                return;
            }
            let Some((_, _, tok, base)) = started else { return };
            let connected = cx
                .background_executor()
                .spawn(async move {
                    let c = reqwest::blocking::Client::new();
                    for _ in 0..180 {
                        std::thread::sleep(Duration::from_secs(2));
                        if let Ok(resp) = c
                            .get(format!("{base}/api/v1/ai/settings"))
                            .bearer_auth(&tok)
                            .send()
                        {
                            if let Ok(s) = resp.json::<AiSettingsDto>() {
                                if s.oauth_connected {
                                    return true;
                                }
                            }
                        }
                    }
                    false
                })
                .await;

            this.update(cx, |this, cx| {
                this.oauth_device_code = None;
                if connected {
                    this.ai_status = "ChatGPT OAuth conectado. Listando modelos…".into();
                    this.load_ai_settings(cx);
                } else {
                    this.ai_status = "Tiempo agotado esperando confirmación en auth.openai.com/codex/device.".into();
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn ask_ai(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else {
            self.ai_status = "Iniciá sesión y conectá un proveedor de IA.".into();
            cx.notify();
            return;
        };
        if !self.is_ai_connected() {
            self.ai_status = "No estás conectado a ningún proveedor de IA.".into();
            cx.notify();
            return;
        }
        let prompt = self.ai_prompt.read(cx).value().trim().to_string();
        if prompt.is_empty() || self.ai_busy {
            return;
        }
        self.ai_prompt = cx.new(|cx| InputState::new(window, cx).placeholder("Preguntá sobre un equipo o un problema…"));
        self.bind_ai_prompt_enter(&self.ai_prompt, window, cx);
        let _ = auth;
        self.send_ai_chat(prompt, None, cx);
    }

    /// Abre el chat de IA (copiloto) en su propia ventana, con el historial al costado.
    pub fn open_ai_window(&mut self, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let dev = self.ai_device_idx.checked_sub(1).and_then(|i| self.devices.get(i)).cloned();
        let (target, label, linux, did) = match &dev {
            Some(d) => (
                crate::ai_copilot::CopilotTarget::Device(d.id),
                format!("{} ({})", d.hostname, d.public_code),
                crate::os_icons::os_family(&d.os_name) != crate::os_icons::OsFamily::Windows || d.kind == "server",
                Some(d.id),
            ),
            None => (crate::ai_copilot::CopilotTarget::General, "Consultas generales".to_string(), false, None),
        };
        crate::ai_copilot::open_copilot_window(
            self.base_url(cx),
            Some(auth.token.clone()),
            target,
            label,
            linux,
            self.dark,
            self.ai_chat_session_id,
            did,
            cx,
        );
    }

    /// Pide a la IA que lea los logs del equipo (errores, servicios caídos,
    /// eventos críticos) y explique los problemas con su solución.
    pub fn analyze_logs_with_ai(&mut self, device_id: Uuid, cx: &mut Context<Self>) {
        if self.auth.is_none() {
            self.login_open = true;
            cx.notify();
            return;
        }
        self.show_ai = true;
        if !self.is_ai_connected() {
            self.ai_status = "Conectá un proveedor de IA para analizar los logs.".into();
            self.open_ai_config(cx);
            return;
        }
        if let Some(i) = self.devices.iter().position(|d| d.id == device_id) {
            if self.ai_device_idx != i + 1 {
                self.ai_device_idx = i + 1;
                self.start_new_ai_session(cx);
                self.load_ai_chat_sessions(cx);
            }
        }
        if self.ai_busy {
            return;
        }
        self.send_ai_chat(LOGS_ANALYSIS_PROMPT.to_string(), Some("logs"), cx);
    }

    fn send_ai_chat(&mut self, prompt: String, diagnostic_kind: Option<&'static str>, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let device_id = self
            .ai_device_idx
            .checked_sub(1)
            .and_then(|i| self.devices.get(i))
            .map(|d| d.id);
        let include_diagnostics = (self.ai_include_diag || diagnostic_kind.is_some()) && device_id.is_some();
        let active_model = if self.ai_chat_model.trim().is_empty() {
            self.ai_selected_model.clone()
        } else {
            self.ai_chat_model.clone()
        };
        let active_effort = if self.ai_chat_effort.trim().is_empty() {
            self.ai_reasoning_effort.clone()
        } else {
            self.ai_chat_effort.clone()
        };
        let chat_session_id = self.ai_chat_session_id;
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        self.ai_busy = true;
        if diagnostic_kind == Some("logs") {
            self.ai_status = "Leyendo los logs del equipo y analizando con IA…".into();
        }
        self.ai_reply.clear();
        cx.notify();
        let prompt_sent = prompt.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let r = reqwest::blocking::Client::builder()
                        .timeout(Duration::from_secs(150))
                        .build()
                        .map_err(|e| e.to_string())?
                        .post(format!("{base}/api/v1/ai/chat"))
                        .bearer_auth(tok)
                        .json(&AiChatRequest {
                            device_id,
                            ticket_id: None,
                            prompt,
                            include_diagnostics,
                            include_screenshot: false,
                            chat_session_id,
                            model: if active_model.is_empty() { None } else { Some(active_model) },
                            reasoning_effort: if active_effort.is_empty() { None } else { Some(active_effort) },
                            // Con equipo: diagnóstico de salud (medidores) salvo que se pida otro.
                            diagnostic_kind: diagnostic_kind.or(if include_diagnostics { Some("health") } else { None }).map(str::to_string),
                        })
                        .send()
                        .map_err(|e| e.to_string())?;
                    if !r.status().is_success() {
                        let txt = r.text().unwrap_or_default();
                        return Err(if txt.is_empty() { "Error HTTP".into() } else { txt });
                    }
                    r.json::<AiChatResponse>().map_err(|e| e.to_string())
                })
                .await;
            this.update(cx, |this, cx| {
                this.ai_busy = false;
                match res {
                    Ok(a) => {
                        let sid = a.chat_session_id.unwrap_or_else(Uuid::new_v4);
                        this.ai_chat_session_id = Some(sid);
                        this.ai_reply = a.reply.clone();
                        this.ai_proposed_actions = a.proposed_actions.clone();
                        this.ai_chat_messages.push(AiChatMessageDto {
                            id: Uuid::new_v4(),
                            chat_session_id: sid,
                            device_id,
                            prompt: prompt_sent,
                            reply: a.reply,
                            model_used: a.model_used.clone(),
                            reasoning_effort: a.reasoning_effort.clone(),
                            proposed_actions: a.proposed_actions,
                            created_at: chrono::Utc::now(),
                        });
                        this.ai_status = format!("{} · {} ({})", a.provider_used, a.model_used, a.reasoning_effort);
                        this.load_ai_chat_sessions(cx);
                        this.load_ai_usage(cx);
                    }
                    Err(e) => this.ai_status = format!("Error IA: {e}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn execute_ai_action(
        &mut self,
        device_id: Uuid,
        shell: String,
        command: String,
        rationale: String,
        cx: &mut Context<Self>,
    ) {
        let Some(auth) = &self.auth else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        let Some(cred) = term_auth::pick(device_id, None, self.cfg.device_password(device_id)) else {
            self.ai_reply.push_str("\n\n[No ejecutado] Abrí la Terminal remota de este equipo (clic derecho) con su contraseña y volvé a aprobar la acción.");
            cx.notify();
            return;
        };
        let (device_password, terminal_token) = cred.split();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    reqwest::blocking::Client::new()
                        .post(format!("{base}/api/v1/ai/execute-action"))
                        .bearer_auth(tok)
                        .json(&AiExecuteActionRequest {
                            device_id,
                            shell,
                            command,
                            rationale,
                            device_password,
                            terminal_token,
                        })
                        .send()
                        .ok()?
                        .json::<RmmCommandDto>()
                        .ok()
                })
                .await;
            this.update(cx, |this, cx| {
                if let Some(c) = res {
                    term_auth::remember(device_id, c.terminal_token.clone());
                    this.ai_reply.push_str(&format!("\n\n[Ejecutado exit={}]\n{}", c.exit_code, c.stdout));
                } else {
                    term_auth::forget(device_id);
                    this.ai_reply.push_str("\n\n[No ejecutado] Abrí la Terminal remota de este equipo (clic derecho) con su contraseña y volvé a aprobar la acción.");
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn render_page(&mut self, cx: &mut Context<Self>) -> Div {
        match self.page {
            Page::Home => self.render_home_v2(cx),
            Page::Devices | Page::Agenda => self.render_devices_v2(cx),
            Page::Support => self.render_support(cx),
            Page::Sessions => self.render_sessions(cx),
            Page::Monitoring => self.render_monitoring(cx),
            Page::Automation => self.render_automation(cx),
            Page::Calendar => self.render_calendar_page(cx),
            Page::Reports => self.render_reports(cx),
            Page::Ai => self.render_ai_page(cx),
            Page::UsersMfa => {
                self.settings_section = "users";
                self.page = Page::Settings;
                self.render_settings(cx)
            }
            Page::Settings => self.render_settings(cx),
        }
    }

    fn render_ai_panel(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette();
        let connected = self.is_ai_connected();
        crate::ui::side_float(p)
            .id("ai-panel")
            .p_4()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(div().font_semibold().child("AgentDesk AI"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .when(connected, |d| {
                                d.child(
                                    crate::ui::icon_btn_sm("ai-detach", IconName::ExternalLink, "Abrir el chat en una ventana (con historial)", false, p)
                                        .on_click(cx.listener(|this, _, _, cx| this.open_ai_window(cx))),
                                )
                                .child(
                                    subtle_button("+ Nueva sesión", "ai-new-sess", p)
                                        .id("ai-new-sess")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.start_new_ai_session(cx);
                                        })),
                                )
                            })
                            .child(
                                div()
                                    .id("close-ai-panel")
                                    .p_1()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .text_color(rgb(p.muted))
                                    .hover(|s| s.bg(rgb(p.raised)))
                                    .child(Icon::new(IconName::X).size(px(16.)))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_ai = false;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .when(!connected, |d| {
                d.child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap_3()
                        .p_5()
                        .rounded_xl()
                        .border_1()
                        .border_color(rgb(p.border))
                        .bg(rgb(p.canvas))
                        .child(Icon::new(IconName::BotOff).size(px(36.)).text_color(rgb(p.muted)))
                        .child(div().text_sm().font_semibold().child("No estás conectado a un proveedor de IA"))
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(p.muted))
                                .child("Conectate con ChatGPT OAuth, OpenAI API u Ollama para consultar con IA, elegir modelos (Sol / Luna) y guardar historial por equipo."),
                        )
                        .child(
                            action_button("Conectar con un proveedor", "ai-go-connect", p)
                                .id("ai-go-connect")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if this.auth.is_none() {
                                        this.login_open = true;
                                    } else {
                                        this.open_ai_config(cx);
                                    }
                                    cx.notify();
                                })),
                        ),
                )
            })
            .when(connected, |d| {
                let sessions = self.ai_chat_sessions.clone();
                let msgs = self.ai_chat_messages.clone();
                let active_sid = self.ai_chat_session_id;
                let controls = self.render_ai_chat_controls(p, cx);

                d.child(controls)
                .when(!sessions.is_empty(), |d2| {
                    d2.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1()
                            .children(sessions.into_iter().take(4).map(|s| {
                                let sid = s.chat_session_id;
                                let is_cur = active_sid == Some(sid);
                                let lbl = if s.title.is_empty() {
                                    "Sesión".to_string()
                                } else {
                                    s.title.chars().take(20).collect()
                                };
                                subtle_button(lbl, format!("csess-{sid}"), p)
                                    .id(SharedString::from(format!("csess-{sid}")))
                                    .when(is_cur, |b| b.bg(rgb(p.active)).border_color(rgb(p.accent)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_ai_chat_session(sid, cx);
                                    }))
                            })),
                    )
                })
                .child(
                    div()
                        .id("ai-chat-msgs-scroll")
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .gap_2()
                        .p_3()
                        .rounded_lg()
                        .border_1()
                        .border_color(rgb(p.border))
                        .bg(rgb(p.canvas))
                        .overflow_y_scrollbar()
                        .text_sm()
                        .when(msgs.is_empty() && !self.ai_busy, |d2| {
                            d2.child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(p.muted))
                                    .child("Iniciá una consulta para diagnosticar o resolver problemas en el equipo."),
                            )
                        })
                        .children(msgs.into_iter().map(|m| {
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .pb_2()
                                .border_b_1()
                                .border_color(rgb(p.border))
                                .child(
                                    div()
                                        .p_2()
                                        .rounded_md()
                                        .bg(rgb(p.active))
                                        .text_xs()
                                        .child(format!("Tú: {}", m.prompt)),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(p.muted))
                                        .child(format!("{} ({})", m.model_used, m.reasoning_effort)),
                                )
                                .child(crate::md::render(
                                    &match m.reply.find("```agentdesk-actions") {
                                        Some(i) => m.reply[..i].trim_end().to_string(),
                                        None => m.reply.clone(),
                                    },
                                    p,
                                ))
                        }))
                        .when(self.ai_busy, |d2| {
                            d2.child(div().text_xs().text_color(rgb(p.accent)).child("Consultando con IA…"))
                        }),
                )
                .child(div().text_xs().text_color(rgb(p.muted)).child(self.ai_status.clone()))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(Input::new(&self.ai_prompt).flex_1().min_w_0())
                        .child(
                            crate::ui::icon_btn_sm("ai-dictate", IconName::Mic, "Dictar la pregunta (dictado de Windows)", false, p)
                                .on_click(cx.listener(|this, _, window, cx| this.start_ai_dictation(window, cx))),
                        ),
                )
                .child(
                    action_button(
                        if self.ai_busy { "Consultando con IA…" } else { "Consultar con IA" },
                        "ask-ai",
                        p,
                    )
                    .id("ask-ai")
                    .on_click(cx.listener(|this, _, window, cx| this.ask_ai(window, cx))),
                )
            })
    }

    fn render_search_dropdown(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let raw = self.global_search.read(cx).value().trim().to_string();
        if raw.is_empty() {
            return None;
        }
        let q = raw.to_lowercase();
        let qn = q.replace(' ', "");
        let digits: String = q.chars().filter(|c| c.is_ascii_digit()).collect();

        let mut list = div()
            .absolute()
            .top_12()
            .left(px(260.))
            .w(px(460.))
            .flex()
            .flex_col()
            .gap_1()
            .p_3()
            .rounded_lg()
            .border_1()
            .border_color(rgb(p.border))
            .bg(rgb(p.panel))
            .shadow_lg()
            .text_color(rgb(p.text));

        let mut count = 0usize;
        if digits.len() >= 6 {
            let d_fill = digits.clone();
            list = list.child(
                div()
                    .id("srch-fill-id")
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(p.raised)))
                    .text_xs()
                    .child(format!("Conectar al ID {d_fill}"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.global_search = cx.new(|cx| {
                            InputState::new(window, cx).placeholder("Buscar ID, equipo, grupo o historial…")
                        });
                        this.bind_global_search_enter(window, cx);
                        this.initiate_connect_by_id(d_fill.clone(), this.partner_allow_control, Some(window), cx);
                    })),
            );
            count += 1;
        }

        for (idx, h) in self.cfg.connection_history.clone().into_iter().enumerate() {
            if count >= 8 { break; }
            if h.hostname.to_lowercase().contains(&q) || normalize_conn_code(&h.connection_id).to_lowercase().contains(&qn) {
                list = list.child(
                    div()
                        .id(SharedString::from(format!("srch-hist-{idx}")))
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(p.raised)))
                        .text_xs()
                        .child(format!("Historial: {} ({})", h.hostname, h.connection_id))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.global_search = cx.new(|cx| {
                                InputState::new(window, cx).placeholder("Buscar ID, equipo, grupo o historial…")
                            });
                            this.bind_global_search_enter(window, cx);
                            this.reconnect_from_history(idx, Some(window), cx);
                        })),
                );
                count += 1;
            }
        }

        for d in self.devices.clone() {
            if count >= 8 { break; }
            if d.hostname.to_lowercase().contains(&q) || normalize_conn_code(&d.public_code).to_lowercase().contains(&qn) {
                let did = d.id;
                let host = d.hostname.clone();
                list = list.child(
                    div()
                        .id(SharedString::from(format!("srch-dev-{did}")))
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(p.raised)))
                        .text_xs()
                        .child(format!("Equipo: {} ({}) [{}]", d.hostname, d.public_code, d.status))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.global_search = cx.new(|cx| {
                                InputState::new(window, cx).placeholder("Buscar ID, equipo, grupo o historial…")
                            });
                            this.bind_global_search_enter(window, cx);
                            this.start_managed_session(did, None, true, host.clone(), cx);
                        })),
                );
                count += 1;
            }
        }

        for g in self.groups.clone() {
            if count >= 8 { break; }
            if g.name.to_lowercase().contains(&q) {
                let gid = g.id;
                list = list.child(
                    div()
                        .id(SharedString::from(format!("srch-grp-{gid}")))
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(p.raised)))
                        .text_xs()
                        .child(format!("Grupo: {} ({} equipos)", g.name, g.device_count))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.global_search = cx.new(|cx| {
                                InputState::new(window, cx).placeholder("Buscar ID, equipo, grupo o historial…")
                            });
                            this.bind_global_search_enter(window, cx);
                            this.page = Page::Agenda;
                            cx.notify();
                        })),
                );
                count += 1;
            }
        }

        if count == 0 {
            list = list.child(div().text_xs().text_color(rgb(p.muted)).child("Sin coincidencias"));
        }
        Some(list)
    }

    fn render_connect_auth_popup(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let pop = self.connect_auth_popup.clone()?;
        let consent_only = pop.consent && pop.managed.is_some();
        Some(
            div()
                .id("connect-auth-backdrop")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x00000088))
                .child(
                    div()
                        .id("connect-auth-dialog")
                        .on_click(cx.listener(|_, _, _, _| {}))
                        .w(px(410.))
                        .flex()
                        .flex_col()
                        .gap_4()
                        .p_5()
                        .rounded_xl()
                        .border_1()
                        .border_color(rgb(p.border))
                        .bg(rgb(p.panel))
                        .shadow_2xl()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_3()
                                .child(
                                    img(ImageSource::Render(self.brand_logo.clone()))
                                        .size(px(34.))
                                        .rounded_md(),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .child(
                                            div()
                                                .text_base()
                                                .font_bold()
                                                .child(if consent_only {
                                                    "Autorización de control remoto"
                                                } else {
                                                    "Autenticación de AgentDesk"
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(p.muted))
                                                .child(format!(
                                                    "{} ({})",
                                                    pop.hostname, pop.connection_id
                                                )),
                                        ),
                                ),
                        )
                        .when(!consent_only && !(pop.consent && pop.busy), |d| {
                            d.child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(p.text))
                                    .child(if pop.managed.is_some() {
                                        "Ingresá la contraseña del equipo (la personal o la que muestra su pantalla):"
                                    } else {
                                        "Introducí la contraseña que aparece en el equipo de tu asociado:"
                                    }),
                            )
                            .child(Input::new(&self.connect_auth_pw_input).mask_toggle())
                        })
                        .when(pop.busy && pop.consent, |d| {
                            d.child(
                                div().flex().items_center().gap_3()
                                    .child(gpui_kit::component::spinner::Spinner::new())
                                    .child(div().text_sm().child("Esperando autorización en el equipo remoto…")),
                            )
                        })
                        .when_some(pop.error.clone(), |b, err| {
                            b.child(div().text_xs().text_color(rgb(p.danger)).child(err))
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap_2()
                                .when(!consent_only || !pop.busy, |d| d.child(
                                    subtle_button(if consent_only { "Cerrar" } else { "Cancelar" }, "conn-auth-cancel", p)
                                        .id("conn-auth-cancel")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.connect_auth_popup = None;
                                            cx.notify();
                                        })),
                                ))
                                .when(!consent_only, |d| d.child(
                                    action_button(
                                        if pop.busy && pop.consent {
                                            "Esperando…"
                                        } else if pop.busy {
                                            "Conectando…"
                                        } else {
                                            "Iniciar sesión"
                                        },
                                        "conn-auth-submit",
                                        p,
                                    )
                                    .id("conn-auth-submit")
                                    .on_click(cx.listener({
                                        let busy = pop.busy;
                                        move |this, _, _, cx| {
                                            if !busy {
                                                this.submit_connect_auth_popup(cx);
                                            }
                                        }
                                    })),
                                )),
                        ),
                ),
        )
    }

    fn render_login_dialog(&mut self, p: Palette, cx: &mut Context<Self>) -> Div {
        self.load_sso_providers(cx);
        let sso = self.render_sso_buttons(p, cx);
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000088))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .w(px(400.))
                    .p_5()
                    .rounded_lg()
                    .border_1()
                    .border_color(rgb(p.border))
                    .bg(rgb(p.panel))
                    .child(div().font_semibold().child("Iniciar sesión"))
                    .child(Input::new(&self.login_email))
                    .child(Input::new(&self.login_password).mask_toggle())
                    .when(self.mfa_required, |this| this.child(Input::new(&self.login_mfa)))
                    .when(!self.login_error.is_empty(), |this| {
                        this.child(div().text_xs().text_color(rgb(p.warning)).child(self.login_error.clone()))
                    })
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                subtle_button("Cancelar", "cancel-login", p)
                                    .id("cancel-login")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.login_open = false;
                                        this.sso.waiting = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                action_button("Entrar", "submit-login", p)
                                    .id("submit-login")
                                    .on_click(cx.listener(|this, _, _, cx| this.login(cx))),
                            ),
                    )
                    .children(sso),
            )
    }

    fn render_change_pw_dialog(&mut self, p: Palette, cx: &mut Context<Self>) -> Div {
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000088))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .w(px(400.))
                    .p_5()
                    .rounded_lg()
                    .border_1()
                    .border_color(rgb(p.border))
                    .bg(rgb(p.panel))
                    .child(div().font_semibold().child("Cambiar contraseña"))
                    .child(Input::new(&self.cur_pw_in).mask_toggle())
                    .child(Input::new(&self.new_pw_in).mask_toggle())
                    .child(Input::new(&self.new_pw_confirm_in).mask_toggle())
                    .when(!self.change_pw_msg.is_empty(), |this| {
                        this.child(div().text_xs().text_color(rgb(p.warning)).child(self.change_pw_msg.clone()))
                    })
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                subtle_button("Cancelar", "cancel-cpw", p)
                                    .id("cancel-cpw")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.change_pw_open = false;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                action_button("Guardar", "submit-cpw", p)
                                    .id("submit-cpw")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.change_password(window, cx);
                                    })),
                            ),
                    ),
            )
    }

    fn render_reconnect_dialog(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let (reason, target) = self.reconnect_prompt.clone()?;
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x00000088))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .w(px(440.))
                        .p_5()
                        .rounded_lg()
                        .border_1()
                        .border_color(rgb(p.border))
                        .bg(rgb(p.panel))
                        .child(div().font_semibold().child("Conexión interrumpida"))
                        .child(
                            div()
                                .text_sm()
                                .text_color(rgb(p.muted))
                                .child(format!(
                                    "Se detectó desconexión de {} ({reason}). ¿Querés activar auto-reconexión cuando el equipo vuelva a iniciar?",
                                    target.display_name()
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap_2()
                                .child(
                                    subtle_button("No", "reconn-no", p)
                                        .id("reconn-no")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.reconnect_prompt = None;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    action_button("Sí, auto-reconectar", "reconn-yes", p)
                                        .id("reconn-yes")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.auto_reconnect = Some((
                                                target.clone(),
                                                Instant::now() + Duration::from_secs(10),
                                                0,
                                            ));
                                            this.reconnect_prompt = None;
                                            this.connect_status = "Auto-reconexión activada…".into();
                                            cx.notify();
                                        })),
                                ),
                        ),
                ),
        )
    }
}

impl Render for Client {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.connect_auth_reset) {
            self.connect_auth_pw_input =
                cx.new(|cx| InputState::new(window, cx).placeholder("Contraseña del equipo").masked(true));
            self.bind_connect_auth_pw_enter(window, cx);
            self.connect_auth_pw_input.update(cx, |st, cx| st.focus(window, cx));
        }
        if let Some(user) = self.ssh_user_fill.take() {
            self.ssh_user_in.update(cx, |st, cx| st.set_value(user, window, cx));
        }
        let p = self.palette();
        let show_ai = self.show_ai;
        let show_notif = self.show_notifications;
        let full_bleed = matches!(self.page.rail_page(), Page::Devices | Page::Reports) || self.page == Page::Calendar;
        let search_pop = self.render_search_dropdown(p, cx);
        let acct_pop = self.render_account_menu_overlay(p, cx);
        let reconn_pop = self.render_reconnect_dialog(p, cx);
        let viewport = window.viewport_size();
        let ctx_pop = match self.dev_ctx_menu.clone() {
            Some(m) if m.direct.is_some() => self.render_direct_context_menu(m, p, viewport, cx),
            _ => self.render_device_context_menu(p, viewport, cx).map(IntoElement::into_any_element),
        };
        let grp_ctx_pop = self.render_group_context_menu(p, viewport, cx);
        let add_hub_pop = self.render_add_hub(p, cx);
        let local_pw_pop = self.render_local_pw_dialog(p, cx);
        let delete_pop = self.render_delete_confirm(p, cx);
        let direct_delete_pop = self.render_direct_delete_confirm(p, cx);
        let edit_pop = self.render_edit_device_dialog(p, cx);
        let group_modal_pop = self.render_group_modal(p, cx);
        let share_group_pop = self.render_share_group_modal(p, cx);
        let add_comp_pop = self.render_add_computer_modal(p, cx);
        let add_contact_pop = self.render_add_contact_modal(p, cx);
        let connect_auth_pop = self.render_connect_auth_popup(p, cx);
        let term_pop = self.render_terminal_popup(window, cx);
        let plus_pop = self.render_plus_menu(p, cx);
        let palette_pop = self.render_command_palette(p, cx);
        let incoming_pop = self.render_incoming_banner(p, cx);
        let mac_perms_pop = self.render_mac_perms_modal(p, cx);
        let update_pop = self.render_update_popup(cx);
        let ai_cfg_pop = self.render_ai_config_popup(p, cx);
        let ssh_pop = self.render_ssh_popup(p, cx);
        let agent_pop = self.render_agent_install_popup(p, cx);
        let dssh_pop = self.render_direct_ssh_dialog(p, cx);
        let drdp_pop = self.render_direct_rdp_dialog(p, cx);
        let pve_pops = self.render_pve_overlays(p, window.viewport_size(), cx);
        let svc_pop = self.render_service_popup(p, cx);
        let force_upd_pop = self.render_force_update_popup(p, cx);
        let cal_editor_pop = self.render_cal_editor(p, cx);
        let csv_import_pop = self.render_agenda_import_dialog(p, cx);
        let reminders_pop = self.render_cal_reminders(p, cx);
        let rail = self.render_rail(cx);
        let topbar = self.render_topbar(cx);
        let page = self.render_page(cx);

        div()
            .id("client-root")
            .track_focus(&self.focus_handle)
            .key_context("AgentDeskClient")
            .on_action(cx.listener(Self::on_toggle_palette))
            .on_action(cx.listener(Self::on_close_overlays))
            .flex()
            .size_full()
            .relative()
            .bg(rgb(p.win))
            .text_color(rgb(p.text))
            .child(rail)
            .child(
                // Superficie principal redondeada junto al riel
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .mt(px(6.))
                    .rounded_tl(px(14.))
                    .border_t_1()
                    .border_l_1()
                    .border_color(rgb(p.border))
                    .bg(rgb(p.canvas))
                    .overflow_hidden()
                    .child(topbar)
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_h_0()
                            .relative()
                            .child(if full_bleed {
                                div().flex_1().min_w_0().h_full().child(page).into_any_element()
                            } else {
                                div()
                                    .id("page-scroll")
                                    .flex_1()
                                    .min_w_0()
                                    .pt_1()
                                    .px(px(28.))
                                    .pb(px(28.))
                                    .overflow_y_scrollbar()
                                    .child(page)
                                    .into_any_element()
                            })
                            // Notificaciones e IA flotan sobre la página (no la achican).
                            .when(show_notif, |this| {
                                this.child(
                                    div()
                                        .id("notif-backdrop")
                                        .absolute()
                                        .inset_0()
                                        .occlude()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                this.show_notifications = false;
                                                cx.notify();
                                            }),
                                        ),
                                )
                            })
                            .when(show_ai, |this| this.child(self.render_ai_panel(cx)))
                            .when(show_notif, |this| this.child(self.render_notifications_panel(cx))),
                    ),
            )
            .when_some(incoming_pop, |this, pop| this.child(pop.occlude()))
            .when_some(mac_perms_pop, |this, pop| this.child(pop.occlude()))
            .when_some(search_pop, |this, pop| this.child(pop.occlude()))
            .when_some(plus_pop, |this, pop| this.child(pop.occlude()))
            .when_some(acct_pop, |this, pop| this.child(div().absolute().inset_0().occlude().child(pop)))
            .when_some(ctx_pop, |this, pop| this.child(div().absolute().inset_0().occlude().child(pop)))
            .when_some(grp_ctx_pop, |this, pop| this.child(div().absolute().inset_0().occlude().child(pop)))
            .when_some(edit_pop, |this, pop| this.child(pop.occlude()))
            .when_some(group_modal_pop, |this, pop| this.child(pop.occlude()))
            .when_some(share_group_pop, |this, pop| this.child(pop.occlude()))
            .when_some(add_comp_pop, |this, pop| this.child(pop.occlude()))
            .when_some(add_contact_pop, |this, pop| this.child(pop.occlude()))
            .when_some(add_hub_pop, |this, pop| this.child(pop.occlude()))
            .when_some(local_pw_pop, |this, pop| this.child(pop.occlude()))
            .when_some(delete_pop, |this, pop| this.child(pop.occlude()))
            .when_some(direct_delete_pop, |this, pop| this.child(pop.occlude()))
            .when(self.login_open, |this| this.child(self.render_login_dialog(p, cx).occlude()))
            .when(self.change_pw_open, |this| this.child(self.render_change_pw_dialog(p, cx).occlude()))
            .when_some(term_pop, |this, pop| this.child(pop.occlude()))
            .when_some(connect_auth_pop, |this, pop| this.child(pop.occlude()))
            .when_some(reconn_pop, |this, pop| this.child(pop.occlude()))
            .when_some(palette_pop, |this, pop| this.child(pop.occlude()))
            .when_some(ai_cfg_pop, |this, pop| this.child(pop.occlude()))
            .when_some(ssh_pop, |this, pop| this.child(pop.occlude()))
            .when_some(agent_pop, |this, pop| this.child(pop.occlude()))
            .when_some(dssh_pop, |this, pop| this.child(pop.occlude()))
            .when_some(drdp_pop, |this, pop| this.child(pop.occlude()))
            .children(pve_pops)
            .when_some(svc_pop, |this, pop| this.child(pop.occlude()))
            .when_some(force_upd_pop, |this, pop| this.child(pop.occlude()))
            .when_some(cal_editor_pop, |this, pop| this.child(pop.occlude()))
            .when_some(csv_import_pop, |this, pop| this.child(pop.occlude()))
            .when_some(reminders_pop, |this, pop| this.child(pop.occlude()))
            // Versión instalada, discreta abajo a la derecha.
            .child(
                div()
                    .absolute()
                    .bottom(px(4.))
                    .right(px(10.))
                    .text_size(px(10.))
                    .font_family(crate::ui::MONO)
                    .text_color(rgb(p.faint))
                    .child(format!("v{}", updater::CURRENT_VERSION)),
            )
            .when_some(update_pop, |this, pop| this.child(pop))
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.cleanup_tunnels_on_drop();
    }
}

impl Client {
    fn render_account_menu_overlay(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if !self.account_menu_open {
            return None;
        }
        Some(
            div()
                .absolute()
                .inset_0()
                .child(
                    div()
                        .id("account-menu-backdrop")
                        .absolute()
                        .inset_0()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.account_menu_open = false;
                                cx.notify();
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|this, _, _, cx| {
                                this.account_menu_open = false;
                                cx.notify();
                            }),
                        ),
                )
                .child(
                    div()
                        .id("account-menu-card")
                        .absolute()
                        .bottom(px(12.))
                        .left(px(66.))
                        .w(px(260.))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .p_3()
                        .rounded_lg()
                        .border_1()
                        .border_color(rgb(p.border))
                        .bg(rgb(p.panel))
                        .shadow_lg()
                        .text_color(rgb(p.text))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .when_some(self.auth.as_ref(), |d, a| {
                            d.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .pb_2()
                                    .child(div().font_semibold().child(a.user.display_name.clone()))
                                    .child(div().text_xs().text_color(rgb(p.muted)).child(a.user.email.clone()))
                                    .child(div().text_xs().text_color(rgb(p.muted)).child(format!("{} · {}", a.user.organization_name, a.user.role))),
                            )
                        })
                        .when(self.auth.is_none(), |d| {
                            d.child(div().text_xs().text_color(rgb(p.muted)).child("Sin sesión iniciada"))
                                .child(
                                    action_button("Iniciar sesión", "dd-login", p)
                                        .id("dd-login")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.account_menu_open = false;
                                            this.login_open = true;
                                            this.login_error.clear();
                                            cx.notify();
                                        })),
                                )
                        })
                        .child(
                            div()
                                .id("dd-theme")
                                .px_2()
                                .py(px(6.))
                                .rounded_md()
                                .border_t_1()
                                .border_color(rgb(p.border))
                                .text_sm()
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(p.raised)))
                                .child(if self.dark {
                                    "Cambiar a tema claro"
                                } else {
                                    "Cambiar a tema oscuro"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.dark = !this.dark;
                                    this.cfg.set_dark(this.dark);
                                    let _ = this.cfg.save(&this.config_path);
                                    apply_theme(
                                        cx,
                                        if this.dark { ThemeMode::Dark } else { ThemeMode::Light },
                                    );
                                    this.account_menu_open = false;
                                    cx.notify();
                                })),
                        )
                        .when(self.auth.is_some(), |d| {
                            d.child(
                                div()
                                    .id("dd-changepw")
                                    .px_2()
                                    .py(px(6.))
                                    .rounded_md()
                                    .text_sm()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(rgb(p.raised)))
                                    .child("Cambiar contraseña")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.account_menu_open = false;
                                        this.change_pw_open = true;
                                        this.change_pw_msg.clear();
                                        cx.notify();
                                    })),
                            )
                        })
                        .child(
                            div()
                                .id("dd-settings")
                                .px_2()
                                .py(px(6.))
                                .rounded_md()
                                .text_sm()
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(p.raised)))
                                .child("Configuración")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.account_menu_open = false;
                                    this.page = Page::Settings;
                                    cx.notify();
                                })),
                        )
                        .when(self.auth.is_some(), |d| {
                            d.child(
                                div()
                                    .id("dd-logout")
                                    .px_2()
                                    .py(px(6.))
                                    .rounded_md()
                                    .border_t_1()
                                    .border_color(rgb(p.border))
                                    .text_sm()
                                    .text_color(rgb(p.danger))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(rgb(p.raised)))
                                    .child("Cerrar sesión")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.logout(cx)
                                    })),
                            )
                        }),
                ),
        )
    }

    fn render_device_context_menu(
        &mut self,
        p: Palette,
        viewport: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let menu = self.dev_ctx_menu.clone()?;
        const MENU_W: f32 = 236.;
        const SUB_W: f32 = 280.;
        const ROW: f32 = 32.;
        const HEAD: f32 = 46.;
        let x: f32 = menu.pos.x.into();
        let y: f32 = menu.pos.y.into();
        let vw: f32 = viewport.width.into();
        let vh: f32 = viewport.height.into();
        let did_opt = menu.device_id;
        let aid_opt = menu.agenda_id;
        let hidx_opt = menu.history_idx;
        let host = menu.hostname.clone();
        let conn_code = menu.connection_id.clone();
        let dev = did_opt.and_then(|did| self.devices.iter().find(|d| d.id == did).cloned());
        let online = dev.as_ref().is_some_and(|d| d.status.to_lowercase().contains("online"));
        let cur_group = dev.as_ref().and_then(|d| d.group_id);
        let is_local = dev.as_ref().is_some_and(|d| self.is_local_device(d));
        let is_linux_server =
            dev.as_ref().is_some_and(|d| d.kind == "server" && !d.os_name.to_ascii_lowercase().starts_with("windows"));
        let ctype = dev.as_ref().map(crate::client_type::ClientType::of_device);
        let n_items = 6
            + 2 * usize::from(dev.is_some())
            + 2 * usize::from(did_opt.is_some() && online)
            + usize::from(dev.is_some() && !online)
            + usize::from(is_local)
            + usize::from(is_linux_server)
            + usize::from(!conn_code.trim().is_empty());
        let menu_h = HEAD + n_items as f32 * ROW + 28.;
        let left_px = x.min(vw - MENU_W - SUB_W - 12.).max(8.);
        let top_px = y.min(vh - menu_h - 8.).max(8.);

        let item = |id: &'static str, icon: IconName, label: &'static str, danger: bool, sub: bool| {
            let fg = if danger { p.danger } else { p.text };
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(10.))
                .h(px(ROW - 2.))
                .px(px(10.))
                .rounded(px(7.))
                .cursor_pointer()
                .text_sm()
                .text_color(rgb(fg))
                .hover(|s| s.bg(rgb(p.raised)))
                .child(Icon::new(icon).size(px(16.)).text_color(rgb(if danger { p.danger } else { p.muted })))
                .child(div().flex_1().child(label))
                .when(sub, |d| d.child(Icon::new(IconName::ChevronRight).size(px(14.)).text_color(rgb(p.faint))))
        };
        // Al pasar por una entrada normal se cierra el submenú abierto.
        let close_sub = |this: &mut Self, hovered: &bool, cx: &mut Context<Self>| {
            if *hovered {
                if let Some(m) = &mut this.dev_ctx_menu {
                    if m.submenu.is_some() {
                        m.submenu = None;
                        cx.notify();
                    }
                }
            }
        };
        let sub_box = |p: Palette| {
            div()
                .w(px(SUB_W))
                .flex()
                .flex_col()
                .gap(px(2.))
                .p(px(6.))
                .rounded(px(10.))
                .border_1()
                .border_color(rgb(p.border))
                .bg(rgb(p.panel))
                .shadow_lg()
        };

        let mut sub_div: Option<Div> = None;
        if menu.submenu == Some("connect") {
            let (h1, h2, h3, h4) = (host.clone(), host.clone(), host.clone(), host.clone());
            let c_pw = conn_code.clone();
            let c_conf = conn_code.clone();
            sub_div = Some(
                sub_box(p)
                    .mt(px(HEAD))
                    .child(item("ctx-conn-pw", IconName::KeyRound, "Contraseña de AgentDesk", false, false).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.dev_ctx_menu = None;
                            let code = if c_pw.trim().is_empty() { h2.clone() } else { c_pw.clone() };
                            let code_fill = code.clone();
                            this.quick_id = cx.new(|cx| {
                                InputState::new(window, cx)
                                    .placeholder("ID de equipo (ej: 123 456 789)")
                                    .default_value(code_fill)
                            });
                            this.bind_quick_connect_enter(&this.quick_id, window, cx);
                            this.bind_quick_id_menu(&this.quick_id, window, cx);
                            this.initiate_connect_by_id(code, true, Some(window), cx);
                            cx.notify();
                        },
                    )))
                    .child(item("ctx-conn-confirm", IconName::Hand, "Solicitar confirmación", false, false).on_click(
                        cx.listener(move |this, _, window, cx| {
                            this.dev_ctx_menu = None;
                            if let Some(did) = did_opt.filter(|id| this.devices.iter().any(|d| d.id == *id)) {
                                this.start_managed_session_opts(did, None, true, h1.clone(), None, true, false, cx);
                            } else if let Some(idx) = hidx_opt {
                                this.reconnect_from_history_opts(idx, true, Some(window), cx);
                            } else if !c_conf.trim().is_empty() {
                                this.initiate_connect_by_id_opts(c_conf.clone(), true, true, Some(window), cx);
                            } else {
                                this.connect_status = "El contacto no tiene un ID de conexión.".into();
                            }
                            cx.notify();
                        }),
                    ))
                    .when_some(did_opt, |d, did| {
                        d.child(item("ctx-files", IconName::FolderUp, "Transferir archivos", false, false).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.dev_ctx_menu = None;
                                this.start_managed_session_with_panel(did, None, true, h4.clone(), Some("files"), cx);
                                cx.notify();
                            }),
                        ))
                        .child(div().my(px(3.)).h(px(1.)).bg(rgb(p.border)))
                        .child(item("ctx-conn-view", IconName::Eye, "Solo ver", false, false).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.dev_ctx_menu = None;
                                this.start_managed_session_with_panel(did, None, false, h3.clone(), None, cx);
                                cx.notify();
                            },
                        )))
                        .child(item("ctx-term", IconName::SquareTerminal, "Terminal remota", false, false).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.dev_ctx_menu = None;
                                this.open_terminal_popup(did, cx);
                            }),
                        ))
                        .child(item("ctx-rmm", IconName::Activity, "Terminal y diagnóstico", false, false).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.dev_ctx_menu = None;
                                if let Some(idx) = this.devices.iter().position(|d| d.id == did) {
                                    this.rmm_device_idx = idx;
                                }
                                this.monitor_tab = "terminal";
                                this.page = Page::Monitoring;
                                cx.notify();
                            }),
                        ))
                    }),
            );
        } else if menu.submenu == Some("move") {
            let mine_color = crate::shell::MY_DEVICES_COLOR;
            let mut move_box = sub_box(p).mt(px(HEAD + 3. * ROW)).child(
                div()
                    .id("ctx-mv-none")
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(ROW - 2.))
                    .px(px(10.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .text_sm()
                    .font_medium()
                    .hover(|s| s.bg(rgb(p.raised)))
                    .child(Icon::new(IconName::House).size(px(16.)).text_color(rgb(mine_color)))
                    .child(div().flex_1().child(crate::shell::MY_DEVICES))
                    .when(cur_group.is_none(), |d| d.child(Icon::new(IconName::Check).size(px(14.)).text_color(rgb(p.accent))))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.dev_ctx_menu = None;
                        if let Some(did) = did_opt {
                            this.move_device_to_group(did, None, cx);
                        }
                        cx.notify();
                    })),
            );
            let mut groups: Vec<_> = self.groups.iter().filter(|g| g.my_permission != "read_only").cloned().collect();
            self.sort_groups(&mut groups);
            for g in groups {
                let gid = g.id;
                let color = self.group_color(gid, p);
                move_box = move_box.child(
                    div()
                        .id(SharedString::from(format!("ctx-mv-{gid}")))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .h(px(ROW - 2.))
                        .px(px(10.))
                        .rounded(px(7.))
                        .cursor_pointer()
                        .text_sm()
                        .hover(|s| s.bg(rgb(p.raised)))
                        .child(Icon::new(IconName::Folder).size(px(16.)).text_color(rgb(color)))
                        .child(div().flex_1().min_w_0().truncate().child(g.name.clone()))
                        .when(cur_group == Some(gid), |d| {
                            d.child(Icon::new(IconName::Check).size(px(14.)).text_color(rgb(p.accent)))
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.dev_ctx_menu = None;
                            this.expanded_groups.insert(gid);
                            if let Some(did) = did_opt {
                                this.move_device_to_group(did, Some(gid), cx);
                            }
                            cx.notify();
                        })),
                );
            }
            sub_div = Some(move_box);
        } else if menu.submenu == Some("look") {
            if let Some(d) = dev.clone() {
                let did = d.id;
                let head = |t: &'static str| div().px(px(6.)).pt(px(4.)).text_xs().font_semibold().text_color(rgb(p.faint)).child(t);
                let mut colors = div().flex().flex_wrap().gap(px(6.)).px(px(6.)).py(px(4.));
                for hex in crate::ui::DEVICE_COLORS {
                    let active = d.accent_color.eq_ignore_ascii_case(hex);
                    let (ic, hs) = (d.icon_kind.clone(), hex.to_string());
                    let swatch = crate::ui::hex_color(hex);
                    colors = colors.child(
                        div()
                            .id(SharedString::from(format!("ctx-col-{}", if hex.is_empty() { "auto" } else { hex })))
                            .size(px(22.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .border_2()
                            .border_color(rgb(if active { p.text } else { p.border }))
                            .cursor_pointer()
                            .when_some(swatch, |x, c| x.bg(rgb(c)))
                            .when(swatch.is_none(), |x| {
                                x.child(Icon::new(IconName::Sparkles).size(px(12.)).text_color(rgb(p.muted)))
                            })
                            .tooltip(crate::ui::tip(if hex.is_empty() { "Automático" } else { hex }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.dev_ctx_menu = None;
                                this.update_device_appearance(did, ic.clone(), hs.clone(), cx);
                            })),
                    );
                }
                let mut icons = div().flex().flex_wrap().gap(px(4.)).px(px(6.)).py(px(4.));
                for (k, icon, lbl) in [
                    ("desktop", IconName::Monitor, "PC"),
                    ("laptop", IconName::Laptop, "Portátil"),
                    ("server", IconName::Server, "Servidor"),
                    ("database", IconName::Database, "Base de datos"),
                    ("network", IconName::Network, "Red"),
                    ("cloud", IconName::Cloud, "Nube"),
                    ("camera", IconName::Camera, "Cámara"),
                ] {
                    let active = d.icon_kind == k;
                    let col_now = d.accent_color.clone();
                    icons = icons.child(
                        crate::ui::icon_btn_sm(SharedString::from(format!("ctx-ic-{k}")), icon, lbl, active, p).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.dev_ctx_menu = None;
                                this.update_device_appearance(did, k.to_string(), col_now.clone(), cx);
                            },
                        )),
                    );
                }
                sub_div = Some(sub_box(p).mt(px(HEAD + 4. * ROW)).child(head("COLOR")).child(colors).child(head("ICONO")).child(icons));
            }
        }

        fn open_sub(this: &mut Client, which: &'static str, cx: &mut Context<Client>) {
            if let Some(m) = &mut this.dev_ctx_menu {
                if m.submenu != Some(which) {
                    m.submenu = Some(which);
                    cx.notify();
                }
            }
        }
        let h_edit = host.clone();
        let h_det = host.clone();
        let h_msg = host.clone();
        let h_wol = host.clone();
        let head_id = if conn_code.trim().is_empty() { String::new() } else { crate::ui::group_id(&conn_code) };

        Some(
            div()
                .absolute()
                .inset_0()
                .child(
                    div()
                        .id("dev-ctx-backdrop")
                        .absolute()
                        .inset_0()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.dev_ctx_menu = None;
                                cx.notify();
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|this, _, _, cx| {
                                this.dev_ctx_menu = None;
                                cx.notify();
                            }),
                        ),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(left_px))
                        .top(px(top_px))
                        .flex()
                        .items_start()
                        .gap(px(4.))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .child(
                            div()
                                .w(px(MENU_W))
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .p(px(6.))
                                .rounded(px(10.))
                                .border_1()
                                .border_color(rgb(p.border))
                                .bg(rgb(p.panel))
                                .shadow_lg()
                                .child(
                                    div()
                                        .h(px(HEAD - 6.))
                                        .flex()
                                        .items_center()
                                        .gap(px(10.))
                                        .px(px(10.))
                                        .mb(px(4.))
                                        .border_b_1()
                                        .border_color(rgb(p.border))
                                        .child(crate::ui::dot(if online { p.success } else { p.faint }))
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .min_w_0()
                                                .child(div().text_sm().font_semibold().truncate().child(host.clone()))
                                                .when(!head_id.is_empty(), |d| {
                                                    d.child(
                                                        div()
                                                            .font_family(crate::ui::MONO)
                                                            .text_xs()
                                                            .text_color(rgb(p.faint))
                                                            .child(head_id.clone()),
                                                    )
                                                }),
                                        )
                                        .when_some(ctype, |d, t| {
                                            d.child(div().flex_1()).child(crate::client_type::type_chip("ctx-type", t, false, p))
                                        }),
                                )
                                .child(
                                    item("ctx-connect", IconName::Cable, "Conectar", false, true)
                                        .when(menu.submenu == Some("connect"), |d| d.bg(rgb(p.raised)))
                                        .on_hover(cx.listener(|this, h: &bool, _, cx| {
                                            if *h {
                                                open_sub(this, "connect", cx);
                                            }
                                        }))
                                        .on_click(cx.listener(|this, _, _, cx| open_sub(this, "connect", cx))),
                                )
                                .child(
                                    item("ctx-details", IconName::Info, "Mostrar detalles", false, false)
                                        .on_hover(cx.listener(move |this, h: &bool, _, cx| close_sub(this, h, cx)))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.dev_ctx_menu = None;
                                            if let Some(did) = did_opt {
                                                this.selected_device_id = Some(did);
                                                this.drawer_tab = "general";
                                                this.page = Page::Devices;
                                            } else {
                                                this.start_edit_device(did_opt, aid_opt, h_det.clone(), window, cx);
                                            }
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    item("ctx-props", IconName::Pencil, "Editar", false, false)
                                        .on_hover(cx.listener(move |this, h: &bool, _, cx| close_sub(this, h, cx)))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.dev_ctx_menu = None;
                                            this.start_edit_device(did_opt, aid_opt, h_edit.clone(), window, cx);
                                        })),
                                )
                                .when(did_opt.is_some(), |d| {
                                    d.child(
                                        item("ctx-move", IconName::FolderInput, "Mover a", false, true)
                                            .when(menu.submenu == Some("move"), |d| d.bg(rgb(p.raised)))
                                            .on_hover(cx.listener(|this, h: &bool, _, cx| {
                                                if *h {
                                                    open_sub(this, "move", cx);
                                                }
                                            }))
                                            .on_click(cx.listener(|this, _, _, cx| open_sub(this, "move", cx))),
                                    )
                                })
                                .when(dev.is_some(), |d| {
                                    d.child(
                                        item("ctx-look", IconName::Palette, "Color e icono", false, true)
                                            .when(menu.submenu == Some("look"), |d| d.bg(rgb(p.raised)))
                                            .on_hover(cx.listener(|this, h: &bool, _, cx| {
                                                if *h {
                                                    open_sub(this, "look", cx);
                                                }
                                            }))
                                            .on_click(cx.listener(|this, _, _, cx| open_sub(this, "look", cx))),
                                    )
                                })
                                .child(
                                    item("ctx-msg", IconName::MessageSquare, "Enviar mensaje", false, false)
                                        .on_hover(cx.listener(move |this, h: &bool, _, cx| close_sub(this, h, cx)))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.dev_ctx_menu = None;
                                            if let Some(did) = did_opt {
                                                this.start_managed_session_with_panel(did, None, true, h_msg.clone(), Some("chat"), cx);
                                            } else {
                                                this.page = Page::Support;
                                            }
                                            cx.notify();
                                        })),
                                )
                                .when_some(did_opt.filter(|_| dev.is_some() && !online), |d, did| {
                                    d.child(
                                        item("ctx-wol", IconName::Power, "Encender (Wake-on-LAN)", false, false)
                                            .on_hover(cx.listener(move |this, h: &bool, _, cx| close_sub(this, h, cx)))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.dev_ctx_menu = None;
                                                this.trigger_wol(did, h_wol.clone(), cx);
                                            })),
                                    )
                                })
                                .when(did_opt.is_some_and(|_| online) || is_local, |d| d.child(div().my(px(3.)).h(px(1.)).bg(rgb(p.border))))
                                .when_some(did_opt.filter(|_| is_linux_server), |d, did| {
                                    d.child(
                                        item("ctx-ssh-user", IconName::User, "SSH con otro usuario…", false, false)
                                            .on_hover(cx.listener(move |this, h: &bool, _, cx| close_sub(this, h, cx)))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.dev_ctx_menu = None;
                                                this.open_ssh_prompt(did, window, cx);
                                            })),
                                    )
                                })
                                .when_some(did_opt.filter(|_| online), |d, did| {
                                    d.child(
                                        item("ctx-terminal", IconName::SquareTerminal, "Terminal remota", false, false)
                                            .on_hover(cx.listener(move |this, h: &bool, _, cx| close_sub(this, h, cx)))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.dev_ctx_menu = None;
                                                this.open_terminal_popup(did, cx);
                                            })),
                                    )
                                    .child(
                                        item("ctx-services", IconName::Globe, "Servicios web / proxy", false, false)
                                            .on_hover(cx.listener(move |this, h: &bool, _, cx| close_sub(this, h, cx)))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.dev_ctx_menu = None;
                                                this.open_service_popup_for_device(did, window, cx);
                                            })),
                                    )
                                })
                                .when(is_local, |d| {
                                    d.child(
                                        item("ctx-local-pw", IconName::KeyRound, "Fijar contraseña", false, false)
                                            .on_hover(cx.listener(move |this, h: &bool, _, cx| close_sub(this, h, cx)))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.dev_ctx_menu = None;
                                                this.local_pw_dialog = true;
                                                cx.notify();
                                            })),
                                    )
                                })
                                .when(!conn_code.trim().is_empty(), |d| {
                                    let raw: String = conn_code.chars().filter(|c| !c.is_whitespace()).collect();
                                    d.child(
                                        item("ctx-copy-id", IconName::Copy, "Copiar ID", false, false)
                                            .on_hover(cx.listener(move |this, h: &bool, _, cx| close_sub(this, h, cx)))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.dev_ctx_menu = None;
                                                cx.write_to_clipboard(ClipboardItem::new_string(raw.clone()));
                                                this.server_status = "ID copiado al portapapeles".into();
                                                cx.notify();
                                            })),
                                    )
                                })
                                .child(div().my(px(3.)).h(px(1.)).bg(rgb(p.border)))
                                .child(
                                    item("ctx-delete", IconName::Trash, "Eliminar", true, false)
                                        .on_hover(cx.listener(move |this, h: &bool, _, cx| close_sub(this, h, cx)))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.dev_ctx_menu = None;
                                            if let Some(did) = did_opt.filter(|did| this.devices.iter().any(|d| d.id == *did)) {
                                                this.ask_delete_device(did, cx);
                                            } else if let Some(aid) = aid_opt {
                                                this.delete_agenda_entry(aid, cx);
                                            } else if let Some(idx) = hidx_opt {
                                                this.remove_history_entry(idx, cx);
                                            } else if let Some(did) = did_opt {
                                                if let Some(ag) = this.agenda.iter().find(|a| a.device_id == Some(did)).map(|a| a.id) {
                                                    this.delete_agenda_entry(ag, cx);
                                                } else {
                                                    this.move_device_to_group(did, None, cx);
                                                }
                                            }
                                            cx.notify();
                                        })),
                                ),
                        )
                        .when_some(sub_div, |this, sub| this.child(sub)),
                ),
        )
    }

    fn render_group_context_menu(
        &mut self,
        p: Palette,
        viewport: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let menu = self.grp_ctx_menu.clone()?;
        let x: f32 = menu.pos.x.into();
        let y: f32 = menu.pos.y.into();
        let vw: f32 = viewport.width.into();
        let vh: f32 = viewport.height.into();
        let left_px = x.min(vw - 240.).max(8.);
        let top_px = y.min(vh - 360.).max(8.);
        let gid = menu.group_id;
        let can_write = menu.my_permission != "read_only";
        let is_owner = menu.my_permission == "full_control";

        let item = |id: &'static str, icon: IconName, label: &'static str, danger: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py(px(6.))
                .rounded_md()
                .cursor_pointer()
                .text_xs()
                .text_color(rgb(if danger { p.danger } else { p.text }))
                .hover(|s| s.bg(rgb(p.raised)))
                .child(Icon::new(icon).size(px(15.)).text_color(rgb(if danger { p.danger } else { p.muted })))
                .child(label)
        };

        Some(
            div()
                .absolute()
                .inset_0()
                .child(
                    div()
                        .id("grp-ctx-backdrop")
                        .absolute()
                        .inset_0()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.grp_ctx_menu = None;
                                cx.notify();
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|this, _, _, cx| {
                                this.grp_ctx_menu = None;
                                cx.notify();
                            }),
                        ),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(left_px))
                        .top(px(top_px))
                        .w(px(230.))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .p_2()
                        .rounded_lg()
                        .border_1()
                        .border_color(rgb(p.border))
                        .bg(rgb(p.panel))
                        .shadow_lg()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .child(
                            div()
                                .px_3()
                                .py(px(4.))
                                .text_xs()
                                .font_semibold()
                                .text_color(rgb(p.muted))
                                .child(format!(
                                    "{} · {}",
                                    menu.group_name,
                                    match menu.my_permission.as_str() {
                                        "full_control" => "Propietario",
                                        "read_write" => "Lectura y escritura",
                                        _ => "Solo lectura",
                                    }
                                )),
                        )
                        .child({
                            // Color de la carpeta (preferencia local de este equipo).
                            let cur = self.group_color(gid, p);
                            let mut sw = div().flex().flex_wrap().gap(px(6.)).px_3().py(px(6.));
                            for (i, c) in crate::shell::FOLDER_COLORS.iter().copied().enumerate() {
                                sw = sw.child(
                                    div()
                                        .id(SharedString::from(format!("gctx-color-{i}")))
                                        .size(px(18.))
                                        .rounded_full()
                                        .cursor_pointer()
                                        .bg(rgb(c))
                                        .border_2()
                                        .border_color(rgb(if c == cur { p.text } else { p.panel }))
                                        .hover(|s| s.border_color(rgb(p.muted)))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.set_group_color(gid, c);
                                            this.grp_ctx_menu = None;
                                            cx.notify();
                                        })),
                                );
                            }
                            sw
                        })
                        .when(can_write, |this| {
                            this.child(item("gctx-add-comp", IconName::Monitor, "Agregar ordenador", false).on_click(
                                cx.listener(move |this, _, window, cx| {
                                    this.open_add_computer_modal(Some(gid), window, cx);
                                }),
                            ))
                            .child(item("gctx-add-contact", IconName::UserPlus, "Añadir contacto", false).on_click(
                                cx.listener(move |this, _, window, cx| {
                                    this.open_add_contact_modal(Some(gid), window, cx);
                                }),
                            ))
                        })
                        .when(is_owner, |this| {
                            this.child(item("gctx-share", IconName::Users, "Compartir grupo", false).on_click(
                                cx.listener(move |this, _, window, cx| {
                                    this.open_share_group_modal(gid, window, cx);
                                }),
                            ))
                        })
                        .when(can_write, |this| {
                            this.child(div().my_1().h(px(1.)).bg(rgb(p.border)))
                                .child(item("gctx-rename", IconName::Pencil, "Renombrar", false).on_click(
                                    cx.listener(move |this, _, window, cx| {
                                        this.open_edit_group_modal(gid, window, cx);
                                    }),
                                ))
                                .child(item("gctx-props", IconName::Settings, "Propiedades", false).on_click(
                                    cx.listener(move |this, _, window, cx| {
                                        this.open_edit_group_modal(gid, window, cx);
                                    }),
                                ))
                        })
                        .when(self.is_admin(), |this| {
                            let beta = self.group_in_beta(gid);
                            this.child(
                                item(
                                    "gctx-beta",
                                    IconName::FlaskConical,
                                    if beta { "Volver al canal estable" } else { "Recibir versiones beta" },
                                    false,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.grp_ctx_menu = None;
                                    this.set_update_channel("groups", gid, !beta, cx);
                                })),
                            )
                        })
                        .when(!can_write, |this| {
                            this.child(item("gctx-inspect", IconName::Eye, "Ver detalles", false).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.grp_ctx_menu = None;
                                    this.oc_selection = Some(OcSelection::Group(gid));
                                    cx.notify();
                                }),
                            ))
                        })
                        .when(is_owner, |this| {
                            this.child(div().my_1().h(px(1.)).bg(rgb(p.border)))
                                .child(item("gctx-delete", IconName::Trash, "Eliminar grupo", true).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.grp_ctx_menu = None;
                                        this.delete_group(gid, cx);
                                    }),
                                ))
                        }),
                ),
        )
    }

    fn render_edit_device_dialog(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        use crate::ui::{hex_color, icon_btn, icon_btn_sm, tip, DEVICE_COLORS, MONO};
        let (did_opt, _, label) = self.editing_device.clone()?;
        let dev = did_opt.and_then(|did| self.devices.iter().find(|d| d.id == did).cloned());
        let cur_icon = self.edit_icon_kind.clone();
        let cur_color = self.edit_accent_color.clone();
        let cur_group = self.new_agenda_group_idx;
        let has_pw = did_opt.is_some_and(|did| self.cfg.device_passwords.contains_key(&did.to_string())) && !self.edit_pw_clear;
        let tint = hex_color(&cur_color).unwrap_or(p.accent);
        let os_name = dev.as_ref().map(|d| d.os_name.clone()).unwrap_or_default();
        let kind = dev.as_ref().map(|d| d.kind.clone()).unwrap_or_default();
        let online = dev.as_ref().is_some_and(|d| d.status.to_lowercase().contains("online"));
        let is_server = kind == "server";

        let section = |icon: IconName, title: &'static str| {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_xs()
                .font_semibold()
                .text_color(rgb(p.muted))
                .child(Icon::new(icon).size(px(14.)))
                .child(title)
        };

        let header = div()
            .flex()
            .items_center()
            .gap(px(14.))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(48.))
                    .rounded(px(13.))
                    .bg(rgba((tint << 8) | 0x2E))
                    .text_color(rgb(tint))
                    .child(crate::os_icons::device_os_icon(&cur_icon, &os_name, &kind).size(px(24.))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(div().text_base().font_semibold().truncate().child(label.clone()))
                    .when_some(dev.clone(), |d, dev| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .text_xs()
                                .text_color(rgb(p.muted))
                                .child(div().size(px(7.)).rounded_full().bg(rgb(if online { p.success } else { p.faint })))
                                .child(div().font_family(MONO).child(dev.public_code.clone()))
                                .child("·")
                                .child(div().truncate().child(format!("{} ({})", dev.os_name, dev.os_arch))),
                        )
                    }),
            )
            .child(icon_btn_sm("ed-close", IconName::X, "Cerrar", false, p).on_click(cx.listener(|this, _, _, cx| {
                this.editing_device = None;
                cx.notify();
            })));

        let data = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(section(IconName::IdCard, "DATOS"))
            .child(Input::new(&self.agenda_alias_in).prefix(Icon::new(IconName::Tag).size(px(15.))))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(div().flex_1().child(Input::new(&self.agenda_company_in).prefix(Icon::new(IconName::Building2).size(px(15.)))))
                    .child(div().flex_1().child(Input::new(&self.agenda_contact_in).prefix(Icon::new(IconName::Phone).size(px(15.))))),
            )
            .child(Input::new(&self.agenda_notes_in).prefix(Icon::new(IconName::StickyNote).size(px(15.))));

        let password = did_opt.map(|_| {
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(section(IconName::KeyRound, if is_server { "CONTRASEÑA DE SESIÓN" } else { "CONTRASEÑA FIJA" }))
                        .when(has_pw, |d| {
                            d.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.))
                                    .text_xs()
                                    .text_color(rgb(p.success))
                                    .child(Icon::new(IconName::ShieldCheck).size(px(13.)))
                                    .child("Guardada"),
                            )
                        }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(div().flex_1().child(Input::new(&self.edit_password_in).mask_toggle().prefix(Icon::new(IconName::Lock).size(px(15.)))))
                        .when(has_pw, |d| {
                            d.child(icon_btn("ed-pw-del", IconName::Trash, "Olvidar la contraseña guardada", false, p).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.edit_pw_clear = true;
                                    cx.notify();
                                }),
                            ))
                        }),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(p.faint))
                        .child(if is_server {
                            "La contraseña de acceso del servidor (la del agente). La terminal la usa sin preguntar. Se guarda cifrada solo en esta PC."
                        } else {
                            "Si el cliente tiene una contraseña fija, guardala acá: Conectar la usa sin preguntar. Se guarda cifrada solo en esta PC."
                        }),
                )
        });

        let ssh_section = (is_server && did_opt.is_some()).then(|| {
            use crate::config::SshOpenMode;
            let mode = self.edit_ssh_mode;
            let has = self.edit_ssh_has_pw && !self.edit_ssh_pw_clear;
            let chip = |id: &'static str, icon: IconName, text: &'static str, on: bool| {
                div()
                    .id(id)
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(6.))
                    .h(px(32.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .text_xs()
                    .border_1()
                    .border_color(rgb(if on { p.accent } else { p.border }))
                    .bg(rgb(if on { p.active } else { p.raised }))
                    .text_color(rgb(if on { p.text } else { p.muted }))
                    .hover(|s| s.text_color(rgb(p.text)))
                    .child(Icon::new(icon).size(px(14.)))
                    .child(text)
            };
            let hint = match mode {
                None => "Con contraseña guardada entra directo; si no hay, aparece el diálogo de SSH para elegir el usuario.",
                Some(SshOpenMode::Direct) => "Entra directo con este usuario y su contraseña guardada (si no hay, la terminal la pide).",
                Some(SshOpenMode::Login) => "La terminal se abre y pide usuario y contraseña, como un login de consola.",
            };
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(section(IconName::SquareTerminal, "TERMINAL SSH"))
                        .when(has, |d| {
                            d.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.))
                                    .text_xs()
                                    .text_color(rgb(p.success))
                                    .child(Icon::new(IconName::ShieldCheck).size(px(13.)))
                                    .child("Contraseña SSH guardada"),
                            )
                        }),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .child(chip("ed-ssh-ask", IconName::KeyRound, "Automático", mode.is_none()).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.edit_ssh_mode = None;
                                cx.notify();
                            },
                        )))
                        .child(chip("ed-ssh-direct", IconName::LogIn, "Entrar directo", mode == Some(SshOpenMode::Direct)).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.edit_ssh_mode = Some(SshOpenMode::Direct);
                                cx.notify();
                            }),
                        ))
                        .child(chip("ed-ssh-login", IconName::SquareTerminal, "Login en la terminal", mode == Some(SshOpenMode::Login)).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.edit_ssh_mode = Some(SshOpenMode::Login);
                                cx.notify();
                            }),
                        )),
                )
                .when(mode != Some(SshOpenMode::Login), |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(div().w(px(170.)).flex_none().child(Input::new(&self.edit_ssh_user_in).prefix(Icon::new(IconName::User).size(px(15.)))))
                            .child(div().flex_1().child(Input::new(&self.edit_ssh_pw_in).mask_toggle().prefix(Icon::new(IconName::Lock).size(px(15.)))))
                            .when(has, |d| {
                                d.child(icon_btn("ed-ssh-pw-del", IconName::Trash, "Olvidar la contraseña SSH guardada", false, p).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.edit_ssh_pw_clear = true;
                                        cx.notify();
                                    }),
                                ))
                            }),
                    )
                })
                .child(div().text_xs().text_color(rgb(p.faint)).child(hint))
        });

        let icons = [
            ("desktop", IconName::Monitor, "PC"),
            ("laptop", IconName::Laptop, "Portátil"),
            ("server", IconName::Server, "Servidor"),
            ("database", IconName::Database, "Base de datos"),
            ("network", IconName::Network, "Red / Router"),
            ("cloud", IconName::Globe, "Nube"),
            ("camera", IconName::Camera, "Cámara"),
        ];
        let mut icon_row = div().flex().flex_wrap().gap(px(6.));
        for (k, icon, name) in icons {
            let on = cur_icon == k;
            icon_row = icon_row.child(
                div()
                    .id(SharedString::from(format!("ed-ic-{k}")))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(40.))
                    .rounded(px(10.))
                    .cursor_pointer()
                    .border_1()
                    .border_color(rgb(if on { tint } else { p.border }))
                    .bg(if on { rgba((tint << 8) | 0x26) } else { rgb(p.raised).into() })
                    .text_color(rgb(if on { tint } else { p.muted }))
                    .hover(|s| s.text_color(rgb(p.text)))
                    .tooltip(tip(name))
                    .child(Icon::new(icon).size(px(19.)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.edit_icon_kind = k.to_string();
                        cx.notify();
                    })),
            );
        }
        let mut color_row = div().flex().flex_wrap().items_center().gap(px(10.));
        for hex in DEVICE_COLORS {
            let on = cur_color.eq_ignore_ascii_case(hex);
            let col = hex_color(hex);
            color_row = color_row.child(
                div()
                    .id(SharedString::from(format!("ed-col-{}", if hex.is_empty() { "auto" } else { hex })))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(30.))
                    .rounded_full()
                    .cursor_pointer()
                    .border_2()
                    .border_color(rgb(if on { p.text } else { p.panel }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(22.))
                            .rounded_full()
                            .when_some(col, |d, c| d.bg(rgb(c)))
                            .when(col.is_none(), |d| d.border_1().border_color(rgb(p.line2)).text_color(rgb(p.muted)))
                            .text_color(rgb(0xFFFFFF))
                            .when(on && col.is_some(), |d| d.child(Icon::new(IconName::Check).size(px(13.))))
                            .when(col.is_none(), |d| d.text_color(rgb(p.muted)).child(Icon::new(IconName::Ban).size(px(13.)))),
                    )
                    .tooltip(tip(if hex.is_empty() { "Sin color (automático)" } else { hex }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.edit_accent_color = hex.to_string();
                        cx.notify();
                    })),
            );
        }
        let services_section = did_opt.map(|did| self.render_edit_services_section(did, p, cx));
        let appearance = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(section(IconName::Palette, "APARIENCIA"))
            .child(icon_row)
            .child(color_row);

        let mut group_row = div().flex().flex_wrap().gap(px(6.));
        let names: Vec<(usize, String)> = std::iter::once((0usize, "Sin grupo".to_string()))
            .chain(self.groups.iter().enumerate().map(|(i, g)| (i + 1, g.name.clone())))
            .collect();
        for (idx, name) in names {
            let on = cur_group == idx;
            group_row = group_row.child(
                div()
                    .id(SharedString::from(format!("ed-grp-{idx}")))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(10.))
                    .py(px(5.))
                    .rounded_full()
                    .cursor_pointer()
                    .text_xs()
                    .border_1()
                    .border_color(rgb(if on { p.accent } else { p.border }))
                    .bg(rgb(if on { p.active } else { p.raised }))
                    .text_color(rgb(if on { p.text } else { p.muted }))
                    .child(Icon::new(if idx == 0 { IconName::FolderX } else { IconName::Folder }).size(px(13.)))
                    .child(name)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.new_agenda_group_idx = idx;
                        cx.notify();
                    })),
            );
        }
        let folder = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(section(IconName::FolderOpen, "CARPETA"))
            .child(group_row);

        let sep = || div().h(px(1.)).w_full().bg(rgb(p.border));
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x0000009A))
                .child(
                    div()
                        .id("edit-device-dialog")
                        .flex()
                        .flex_col()
                        .w(px(540.))
                        .max_h(relative(0.92))
                        .rounded(px(16.))
                        .border_1()
                        .border_color(rgb(p.line2))
                        .bg(rgb(p.panel))
                        .shadow_2xl()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(div().px(px(22.)).pt(px(20.)).pb(px(16.)).child(header))
                        .child(sep())
                        .child(
                            div()
                                .id("edit-device-body")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .flex()
                                .flex_col()
                                .gap(px(18.))
                                .px(px(22.))
                                .py(px(18.))
                                .child(data)
                                .when_some(password, |d, pw| d.child(pw))
                                .when_some(ssh_section, |d, x| d.child(x))
                                .when_some(services_section, |d, x| d.child(x))
                                .child(appearance)
                                .child(folder),
                        )
                        .child(sep())
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap_2()
                                .px(px(22.))
                                .py(px(14.))
                                .child(
                                    subtle_button("Cancelar", "cancel-edit-dev", p)
                                        .id("cancel-edit-dev")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.editing_device = None;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    action_button("Guardar", "save-edit-dev", p)
                                        .id("save-edit-dev")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.save_device_edit(window, cx);
                                        })),
                                ),
                        ),
                ),
        )
    }

    fn render_group_modal(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let mode = self.group_modal.clone()?;
        let (title, cta) = match &mode {
            GroupModalMode::Create => ("Nuevo grupo de ordenadores", "Crear grupo"),
            GroupModalMode::Edit(_) => ("Propiedades del grupo", "Guardar cambios"),
        };
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x00000088))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .w(px(420.))
                        .p_5()
                        .rounded_lg()
                        .border_1()
                        .border_color(rgb(p.border))
                        .bg(rgb(p.panel))
                        .child(div().text_base().font_semibold().child(title))
                        .child(div().text_xs().text_color(rgb(p.muted)).child("Organizá equipos por cliente, sucursal o equipo de soporte."))
                        .child(Input::new(&self.group_name_in))
                        .child(Input::new(&self.group_desc_in))
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap_2()
                                .child(
                                    subtle_button("Cancelar", "grp-modal-cancel", p)
                                        .id("grp-modal-cancel")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.group_modal = None;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    action_button(cta, "grp-modal-save", p)
                                        .id("grp-modal-save")
                                        .on_click(cx.listener(move |this, _, window, cx| match &mode {
                                            GroupModalMode::Create => this.create_group(window, cx),
                                            GroupModalMode::Edit(gid) => this.update_group(*gid, window, cx),
                                        })),
                                ),
                        ),
                ),
        )
    }

    fn render_share_group_modal(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let gid = self.sharing_group_id?;
        let grp = self.groups.iter().find(|g| g.id == gid).cloned()?;
        let share_perm = self.share_perm.clone();
        let my_email = self
            .auth
            .as_ref()
            .map(|a| a.user.email.to_ascii_lowercase())
            .unwrap_or_default();
        let user_chips: Vec<_> = self
            .users
            .iter()
            .filter(|u| u.email.to_ascii_lowercase() != my_email)
            .take(6)
            .cloned()
            .collect();

        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x00000088))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .w(px(500.))
                        .p_5()
                        .rounded_lg()
                        .border_1()
                        .border_color(rgb(p.border))
                        .bg(rgb(p.panel))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(div().text_base().font_semibold().child(format!("Compartir grupo: {}", grp.name)))
                                .child(
                                    subtle_button("Cerrar", "share-modal-close", p)
                                        .id("share-modal-close")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.sharing_group_id = None;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .when(!user_chips.is_empty(), |this| {
                            this.child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_1()
                                    .children(user_chips.into_iter().map(|u| {
                                        let em = u.email.clone();
                                        subtle_button(format!("{} ({})", u.display_name, u.email), SharedString::from(format!("pick-u-{}", u.id)), p)
                                            .id(SharedString::from(format!("pick-u-{}", u.id)))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.share_email_in = cx.new(|cx| {
                                                    InputState::new(window, cx)
                                                        .placeholder("usuario@empresa.com")
                                                        .default_value(em.clone())
                                                });
                                                cx.notify();
                                            }))
                                    })),
                            )
                        })
                        .child(Input::new(&self.share_email_in))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .flex()
                                        .gap_1()
                                        .children([
                                            ("read_only", "Solo lectura"),
                                            ("read_write", "Lectura y escritura"),
                                            ("full_control", "Control total"),
                                        ].into_iter().map(|(perm, label)| {
                                            let ps = perm.to_string();
                                            subtle_button(label, SharedString::from(format!("shperm-{perm}")), p)
                                                .id(SharedString::from(format!("shperm-{perm}")))
                                                .when(share_perm == perm, |b| b.bg(rgb(p.active)).border_color(rgb(p.accent)))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.share_perm = ps.clone();
                                                    cx.notify();
                                                }))
                                        })),
                                )
                                .child(
                                    action_button("Compartir", "share-modal-submit", p)
                                        .id("share-modal-submit")
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.share_group(gid, window, cx);
                                        })),
                                ),
                        )
                        .when(!self.group_action_msg.is_empty(), |this| {
                            this.child(div().text_xs().text_color(rgb(p.accent)).child(self.group_action_msg.clone()))
                        })
                        .child(div().my_1().h(px(1.)).bg(rgb(p.border)))
                        .child(div().text_xs().font_semibold().text_color(rgb(p.muted)).child("USUARIOS CON ACCESO"))
                        .child(
                            if grp.shares.is_empty() {
                                div().text_xs().text_color(rgb(p.muted)).child("Todavía no está compartido con otros usuarios.")
                            } else {
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .children(grp.shares.into_iter().map(|sh| {
                                        let uid = sh.user_id;
                                        let perm_label = match sh.permission.as_str() {
                                            "read_only" => "Solo lectura",
                                            "read_write" => "Lectura y escritura",
                                            _ => "Control total",
                                        };
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .px_3()
                                            .py_2()
                                            .rounded_md()
                                            .bg(rgb(p.raised))
                                            .text_xs()
                                            .child(format!("{} · {}", sh.user_email, perm_label))
                                            .child(
                                                subtle_button("Quitar", SharedString::from(format!("unsh-m-{uid}")), p)
                                                    .id(SharedString::from(format!("unsh-m-{uid}")))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.unshare_group(gid, uid, cx);
                                                    })),
                                            )
                                    }))
                            },
                        ),
                ),
        )
    }

    fn render_add_computer_modal(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let _ = self.add_computer_modal_group?;
        let target_gid = self
            .assign_group_idx
            .checked_sub(1)
            .and_then(|i| self.groups.get(i))
            .map(|g| g.id);
        let grp_label = target_gid
            .and_then(|id| self.groups.iter().find(|g| g.id == id).map(|g| g.name.clone()))
            .unwrap_or_else(|| "Mis dispositivos gestionados (Sin grupo)".into());
        let saved = self.saved_as(&self.assign_conn_id.read(cx).value());
        let notice = saved.map(|s| self.render_saved_notice(s, target_gid, p, cx));
        let candidates: Vec<_> = self
            .devices
            .iter()
            .filter(|d| d.group_id != target_gid)
            .take(8)
            .cloned()
            .collect();

        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x00000088))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .w(px(480.))
                        .p_5()
                        .rounded_lg()
                        .border_1()
                        .border_color(rgb(p.border))
                        .bg(rgb(p.panel))
                        .child(div().text_base().font_semibold().child("Agregar ordenador"))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(div().text_xs().text_color(rgb(p.muted)).child("Grupo destino:"))
                                .child(
                                    subtle_button(grp_label, "addc-pick-grp", p)
                                        .id("addc-pick-grp")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            let n = this.groups.len() + 1;
                                            this.assign_group_idx = (this.assign_group_idx + 1) % n;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(Input::new(&self.assign_conn_id))
                        .child(Input::new(&self.assign_alias))
                        .children(notice)
                        .children(self.render_add_error(p))
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap_2()
                                .child(
                                    subtle_button("Cancelar", "addc-cancel", p)
                                        .id("addc-cancel")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.add_computer_modal_group = None;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    action_button(if self.assign_busy { "Agregando…" } else { "Agregar por ID" }, "addc-submit", p)
                                        .id("addc-submit")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.assign_device(window, cx);
                                        })),
                                ),
                        )
                        .when(!candidates.is_empty(), |this| {
                            this.child(div().my_1().h(px(1.)).bg(rgb(p.border)))
                                .child(div().text_xs().font_semibold().text_color(rgb(p.muted)).child("O MOVÉ UN EQUIPO EXISTENTE AL GRUPO"))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .max_h(px(190.))
                                        .overflow_y_scrollbar()
                                        .children(candidates.into_iter().map(|d| {
                                            let did = d.id;
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .px_3()
                                                .py(px(6.))
                                                .rounded_md()
                                                .bg(rgb(p.raised))
                                                .text_xs()
                                                .child(format!("{} · {} ({})", d.hostname, d.public_code, d.status))
                                                .child(
                                                    action_button("Agregar", SharedString::from(format!("mv-cand-{did}")), p)
                                                        .id(SharedString::from(format!("mv-cand-{did}")))
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            this.add_computer_modal_group = None;
                                                            if let Some(g) = target_gid {
                                                                this.expanded_groups.insert(g);
                                                            }
                                                            this.move_device_to_group(did, target_gid, cx);
                                                        })),
                                                )
                                        })),
                                )
                        }),
                ),
        )
    }

    fn render_add_contact_modal(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let _ = self.add_contact_modal_group?;
        let grp_label = self
            .new_agenda_group_idx
            .checked_sub(1)
            .and_then(|i| self.groups.get(i))
            .map(|g| g.name.clone())
            .unwrap_or_else(|| "Sin grupo (General)".into());
        let dev_label = self
            .new_agenda_device_idx
            .checked_sub(1)
            .and_then(|i| self.devices.get(i))
            .map(|d| format!("{} ({})", d.hostname, d.public_code))
            .unwrap_or_else(|| "Sin equipo vinculado".into());
        let target_gid = self.new_agenda_group_idx.checked_sub(1).and_then(|i| self.groups.get(i)).map(|g| g.id);
        let notice = self.contact_device_saved().map(|s| self.render_saved_notice(s, target_gid, p, cx));

        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x00000088))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .w(px(460.))
                        .p_5()
                        .rounded_lg()
                        .border_1()
                        .border_color(rgb(p.border))
                        .bg(rgb(p.panel))
                        .child(div().text_base().font_semibold().child("Añadir contacto o equipo agendado"))
                        .child(Input::new(&self.agenda_alias_in))
                        .child(Input::new(&self.agenda_company_in))
                        .child(Input::new(&self.agenda_contact_in))
                        .child(Input::new(&self.agenda_notes_in))
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .child(
                                    subtle_button(format!("Grupo: {grp_label}"), "addct-pick-grp", p)
                                        .id("addct-pick-grp")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            let n = this.groups.len() + 1;
                                            this.new_agenda_group_idx = (this.new_agenda_group_idx + 1) % n;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    subtle_button(format!("Equipo: {dev_label}"), "addct-pick-dev", p)
                                        .id("addct-pick-dev")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            let n = this.devices.len() + 1;
                                            this.new_agenda_device_idx = (this.new_agenda_device_idx + 1) % n;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .children(notice)
                        .children(self.render_add_error(p))
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap_2()
                                .child(
                                    subtle_button("Cancelar", "addct-cancel", p)
                                        .id("addct-cancel")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.add_contact_modal_group = None;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    action_button("Guardar contacto", "addct-submit", p)
                                        .id("addct-submit")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.create_agenda_entry(window, cx);
                                        })),
                                ),
                        ),
                ),
        )
    }
}

fn managed_connection_key(device: Uuid, target: Option<agentdesk_protocol::WindowsSessionKey>) -> String {
    let key = Client::connect_key(Some(device), "");
    match target {
        Some(target) => format!("{key}:rdp:{}:{}", target.id, target.logon_time),
        None => key,
    }
}

fn ws_url_base(base: &str) -> String {
    if let Some(rest) = base.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = base.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        base.to_string()
    }
}

/// Encabezado de página: el título ya está en la barra superior, así que aquí
/// solo queda la descripción breve (o nada).
/// Pedido fijo del botón "Analizar logs con IA".
pub const LOGS_ANALYSIS_PROMPT: &str = "Analizá los logs de este equipo (errores y advertencias recientes, servicios automáticos detenidos, eventos críticos, cierres inesperados de aplicaciones y uso de disco). Listá los problemas reales ordenados por gravedad; para cada uno: qué pasa, causa probable y cómo resolverlo paso a paso. Ignorá el ruido conocido que no afecta al usuario. Si todo está bien, decilo en una línea.";

pub fn page_heading(_title: &'static str, subtitle: &'static str, p: Palette) -> Div {
    div()
        .flex()
        .items_center()
        .when(!subtitle.is_empty(), |this| {
            this.child(div().text_sm().text_color(rgb(p.muted)).child(subtitle))
        })
}

pub fn workspace_panel(title: &str, p: Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .p_4()
        .rounded(px(14.))
        .border_1()
        .border_color(rgb(p.border))
        .bg(rgb(p.panel))
        .child(div().text_sm().font_semibold().child(title.to_string()))
}

pub fn action_button(
    label: impl Into<SharedString>,
    _id: impl Into<SharedString>,
    p: Palette,
) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(34.))
        .px_3()
        .rounded(px(9.))
        .cursor_pointer()
        .bg(rgb(p.accent))
        .text_color(rgb(0xFFFFFF))
        .text_sm()
        .font_medium()
        .hover(|s| s.opacity(0.92))
        .child(label.into())
}

pub fn subtle_button(
    label: impl Into<SharedString>,
    _id: impl Into<SharedString>,
    p: Palette,
) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(32.))
        .px_3()
        .rounded(px(8.))
        .cursor_pointer()
        .border_1()
        .border_color(rgb(p.border))
        .bg(rgb(p.canvas))
        .text_color(rgb(p.text))
        .text_xs()
        .font_medium()
        .hover(|s| s.bg(rgb(p.raised)))
        .child(label.into())
}
pub fn users_table(users: &[UserDto], p: Palette) -> Div {
    let mut panel = workspace_panel("Usuarios de la organización", p);
    if users.is_empty() {
        return panel.child(
            div()
                .py_4()
                .text_sm()
                .text_color(rgb(p.muted))
                .child("No hay usuarios disponibles."),
        );
    }
    for u in users {
        panel = panel.child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .py_2()
                .border_b_1()
                .border_color(rgb(p.border))
                .child(Icon::new(IconName::CircleUser).small().text_color(rgb(p.muted)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .child(u.display_name.clone())
                        .child(div().text_xs().text_color(rgb(p.muted)).child(u.email.clone())),
                )
                .child(div().text_xs().text_color(rgb(p.muted)).child(u.role.clone()))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(if u.mfa_enabled { p.success } else { p.muted }))
                        .child(if u.mfa_enabled { "MFA activo" } else { "MFA inactivo" }),
                ),
        );
    }
    panel
}

/// Una sola instancia del cliente por equipo (no por sesión de Windows): en un servidor de
/// Escritorio remoto, cada usuario que iniciaba sesión abría su propio cliente.
#[cfg(windows)]
#[derive(Default)]
struct InstanceGuard(#[allow(dead_code)] Vec<windows::Win32::Foundation::HANDLE>);

#[cfg(windows)]
enum InstanceCheck {
    Owned(InstanceGuard),
    /// Ya está abierto en esta misma sesión (se le pasa el foco, salvo en un arranque oculto).
    ThisSession,
    /// Ya está abierto en la sesión de otro usuario de este equipo.
    OtherSession,
}

#[cfg(windows)]
fn acquire_single_instance(start_hidden: bool) -> Result<InstanceCheck, String> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Threading::CreateMutexW;

    let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
    let local_name = wide("Local\\AgentDesk.Desktop.Instance");
    let local = unsafe { CreateMutexW(None, true, PCWSTR(local_name.as_ptr())) }
        .map_err(|error| format!("No se pudo bloquear la instancia del cliente: {error}"))?;
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe {
            let _ = CloseHandle(local);
        }
        if !start_hidden {
            focus_existing_window("AgentDesk");
        }
        return Ok(InstanceCheck::ThisSession);
    }
    // El mutex `Global\` lo ven todas las sesiones. Creado por otro usuario, abrirlo puede dar
    // "acceso denegado": también quiere decir que ya hay un cliente abierto en el equipo.
    let global_name = wide("Global\\AgentDesk.Desktop.Instance");
    match unsafe { CreateMutexW(None, false, PCWSTR(global_name.as_ptr())) } {
        Ok(global) if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS => unsafe {
            let _ = CloseHandle(global);
        },
        Ok(global) => return Ok(InstanceCheck::Owned(InstanceGuard(vec![local, global]))),
        Err(e) if e.code() == ERROR_ACCESS_DENIED.to_hresult() => {}
        // Sin mutex global (raro): se sigue con el bloqueo por sesión de siempre.
        Err(e) => {
            startup_log(&format!("global instance mutex: {e}"));
            return Ok(InstanceCheck::Owned(InstanceGuard(vec![local])));
        }
    }
    unsafe {
        let _ = CloseHandle(local);
    }
    Ok(InstanceCheck::OtherSession)
}

/// `true` si este proceso corre en la sesión de consola (la del monitor físico), o si no se
/// puede saber. Las sesiones de Escritorio remoto dan `false`.
#[cfg(windows)]
fn running_in_console_session() -> bool {
    use windows::Win32::System::RemoteDesktop::{ProcessIdToSessionId, WTSGetActiveConsoleSessionId};
    let mut session = 0u32;
    if unsafe { ProcessIdToSessionId(std::process::id(), &mut session) }.is_err() {
        return true;
    }
    let console = unsafe { WTSGetActiveConsoleSessionId() };
    console == u32::MAX || console == session
}

#[cfg(windows)]
fn show_already_open_elsewhere() {
    use windows::core::PCWSTR;
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND};
    let text: Vec<u16> = "AgentDesk ya está abierto en la sesión de otro usuario de este equipo.\n\n\
Solo puede haber un AgentDesk abierto por equipo."
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let caption: Vec<u16> = "AgentDesk".encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        MessageBoxW(None, PCWSTR(text.as_ptr()), PCWSTR(caption.as_ptr()), MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND);
    }
}

fn extract_saved_bounds(window: &Window) -> Option<SavedWindowBounds> {
    let wb = window.window_bounds();
    let (bounds, maximized) = match wb {
        WindowBounds::Windowed(b) => (b, false),
        WindowBounds::Maximized(b) | WindowBounds::Fullscreen(b) => (b, true),
    };
    let x: f32 = bounds.origin.x.into();
    let y: f32 = bounds.origin.y.into();
    let width: f32 = bounds.size.width.into();
    let height: f32 = bounds.size.height.into();
    if width < 240.0 || height < 180.0 || x <= -10000.0 || y <= -10000.0 {
        return None;
    }
    Some(SavedWindowBounds {
        x,
        y,
        width,
        height,
        maximized,
    })
}

fn restore_window_bounds(
    saved: Option<SavedWindowBounds>,
    def_origin: (f32, f32),
    def_size: (f32, f32),
    min_size: (f32, f32),
) -> WindowBounds {
    if let Some(sb) = saved {
        if sb.width >= min_size.0
            && sb.height >= min_size.1
            && sb.x > -3000.0
            && sb.y > -3000.0
            && sb.x < 8000.0
            && sb.y < 5000.0
        {
            let b = Bounds {
                origin: point(px(sb.x), px(sb.y)),
                size: size(px(sb.width), px(sb.height)),
            };
            return if sb.maximized {
                WindowBounds::Maximized(b)
            } else {
                WindowBounds::Windowed(b)
            };
        }
    }
    WindowBounds::Windowed(Bounds {
        origin: point(px(def_origin.0), px(def_origin.1)),
        size: size(px(def_size.0), px(def_size.1)),
    })
}

fn main() {
    // Instalador / servicio / ayudante de sesión: antes de todo lo demás (sin ventana ni mutex).
    #[cfg(windows)]
    {
        let args: Vec<String> = std::env::args().collect();
        if args.iter().any(|a| a == "--service") {
            winsvc::service::dispatch();
            return;
        }
        if args.iter().any(|a| a == "--session-helper") {
            winsvc::session_ui::run();
            return;
        }
        if args.iter().any(|a| a == "--drag-probe") {
            winsvc::drag_probe::run_cli();
            return;
        }
        if args.iter().any(|a| a == "--clip-probe") {
            winsvc::drag_probe::run_clip_cli();
            return;
        }
        if args.iter().any(|a| a == "--install") {
            std::process::exit(winsvc::install::cli_install(&args));
        }
        if args.iter().any(|a| a == "--uninstall") {
            std::process::exit(winsvc::install::cli_uninstall(&args));
        }
        if args.iter().any(|a| a == "--repair") {
            std::process::exit(winsvc::install::cli_repair(&args));
        }
        if winsvc::setup_wizard::wanted() {
            winsvc::setup_wizard::run();
            return;
        }
    }
    #[cfg(unix)]
    {
        let args: Vec<String> = std::env::args().collect();
        if args.iter().any(|a| a == "--service") {
            winsvc::unix_ipc::run_service();
            return;
        }
        #[cfg(target_os = "linux")]
        {
            if args.iter().any(|a| a == "--install") {
                std::process::exit(winsvc::install::cli_install(&args));
            }
            if args.iter().any(|a| a == "--uninstall") {
                std::process::exit(winsvc::install::cli_uninstall(&args));
            }
        }
        #[cfg(target_os = "macos")]
        {
            if args.iter().any(|a| a == "--install-agent") {
                std::process::exit(winsvc::unix_ipc::cli_install_agent(&args));
            }
            if args.iter().any(|a| a == "--uninstall-agent") {
                std::process::exit(winsvc::unix_ipc::cli_uninstall_agent());
            }
        }
    }
    startup_log("process started");
    updater::after_update_startup();
    let previous_panic_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        startup_log(&format!("panic: {info}"));
        previous_panic_hook(info);
    }));

    if std::env::args().any(|a| a == "--fs-demo") {
        file_browser::run_demo(|cx| apply_theme(cx, ThemeMode::Dark));
        return;
    }
    // `--rdp-demo host:puerto usuario`: el cliente RDP integrado (contraseña en AGENTDESK_RDP_DEMO_PW;
    // sin ella, la pestaña la pide).
    if let Some(i) = std::env::args().position(|a| a == "--rdp-demo") {
        let args: Vec<String> = std::env::args().collect();
        let addr = args.get(i + 1).cloned().unwrap_or_else(|| "127.0.0.1:3389".into());
        let user = args.get(i + 2).cloned().unwrap_or_default();
        let (host, port) = match addr.rsplit_once(':') {
            Some((h, p)) if !h.contains(':') => (h.to_string(), p.parse().unwrap_or(3389)),
            _ => (addr.clone(), 3389),
        };
        application().with_assets(crate::os_icons::AppAssets).run(move |cx| {
            gpui_kit::init(cx);
            let (save_tx, _save_rx) = tokio::sync::mpsc::unbounded_channel();
            std::mem::forget(_save_rx);
            let launch = crate::rdp_view::RdpLaunch {
                entry_id: Uuid::nil(),
                title: "RDP demo".into(),
                host,
                port,
                user,
                password: std::env::var("AGENTDESK_RDP_DEMO_PW").ok(),
                known_fingerprint: None,
                fullscreen: false,
                clipboard: true,
                shared_folder: Some(crate::rdp_channels::shared_folder_path(None)),
                dark: true,
                save_tx,
                vnc: None,
            };
            session_tabs::open_session_window(true, None, "RDP demo".into(), cx, move |window, cx| {
                vec![session_tabs::Tab::Rdp(cx.new(|cx| crate::rdp_view::RdpView::new(launch, window, cx)))]
            });
        });
        return;
    }
    // `--ssh-demo host:puerto usuario`: la terminal SSH integrada por TCP directo (sin servidor AgentDesk).
    if let Some(i) = std::env::args().position(|a| a == "--ssh-demo") {
        let args: Vec<String> = std::env::args().collect();
        let addr = args.get(i + 1).cloned().unwrap_or_else(|| "127.0.0.1:22".into());
        // «-» deja el usuario vacío: la terminal lo pide (login estilo consola).
        let user = args.get(i + 2).cloned().map(|u| if u == "-" { String::new() } else { u }).unwrap_or_else(|| "root".into());
        application().with_assets(crate::os_icons::AppAssets).run(move |cx| {
            gpui_kit::init(cx);
            let launch = crate::ssh_term::SshLaunch {
                device_id: Uuid::nil(),
                hostname: addr.clone(),
                tab_label: String::new(),
                public_code: "DEMO".into(),
                user,
                device_password: None,
                save_device_password: false,
                server_url: format!("tcp://{addr}"),
                auth_token: String::new(),
                dark: true,
                known_fingerprint: None,
                on_fingerprint: Arc::new(|_, _| {}),
                password: std::env::var("AGENTDESK_SSH_DEMO_PW").ok(),
                remember: false,
                on_password_ok: None,
                direct_addr: None,
                persist_key: None,
                persist: ssh_persist::Persist {
                    owner: std::env::var("AGENTDESK_SSH_DEMO_OWNER").unwrap_or_default(),
                    adopt: false,
                },
                client: None,
                initial_services: Vec::new(),
                open_files: false,
                command: None,
                sftp_command: None,
                pve_guest: None,
            };
            session_tabs::open_session_window(true, None, "SSH demo".into(), cx, move |window, cx| {
                vec![session_tabs::Tab::Ssh(cx.new(|cx| crate::ssh_term::SshTerm::new(launch, window, cx)))]
            });
        });
        return;
    }
    if std::env::args().any(|a| a == "--copilot-demo") {
        ai_copilot::run_copilot_demo(std::env::args().any(|a| a == "--linux"));
        return;
    }
    if std::env::args().any(|a| a == "--panel-demo") {
        run_panel_demo(std::env::args().any(|a| a == "--light"));
        return;
    }

    // `--minimized` = inicio con Windows (o reapertura después de actualizar): sin ventana.
    let start_hidden_arg = std::env::args().any(|a| a == "--minimized");
    let demo_instance = ["AGENTDESK_UPDATE_DEMO", "AGENTDESK_TREE_DEMO"]
        .iter()
        .any(|k| std::env::var(k).is_ok_and(|v| v == "1"));

    // Juan (2026-12-11): en un servidor de Escritorio remoto el cliente solo arranca solo en la
    // consola. Las conexiones entrantes las atiende el servicio, no esta ventana.
    #[cfg(windows)]
    if start_hidden_arg && !demo_instance && !running_in_console_session() {
        startup_log("hidden start in a Remote Desktop session: not starting");
        return;
    }

    #[cfg(windows)]
    let _instance_guard = match acquire_single_instance(start_hidden_arg) {
        Ok(InstanceCheck::Owned(guard)) => guard,
        // La vista previa del popup de actualización convive con el cliente abierto.
        Ok(_) if demo_instance => InstanceGuard::default(),
        Ok(InstanceCheck::ThisSession) => {
            startup_log("another AgentDesk instance owns mutex");
            return;
        }
        Ok(InstanceCheck::OtherSession) => {
            startup_log("AgentDesk already open in another Windows session");
            if !start_hidden_arg {
                show_already_open_elsewhere();
            }
            return;
        }
        Err(e) => {
            startup_log(&e);
            return;
        }
    };

    #[cfg(unix)]
    let _unix_instance_guard = if ["AGENTDESK_UPDATE_DEMO", "AGENTDESK_TREE_DEMO"]
        .iter()
        .any(|k| std::env::var(k).is_ok_and(|v| v == "1"))
    {
        None
    } else {
        match unix_instance::acquire() {
            Ok(Some(guard)) => Some(guard),
            Ok(None) => {
                startup_log("another AgentDesk instance owns unix socket");
                return;
            }
            Err(e) => {
                startup_log(&e);
                None
            }
        }
    };

    std::thread::spawn(tray_cleanup::clean_stale_tray_entries);
    let (init_cfg, _) = DesktopConfig::load();
    let init_bounds = restore_window_bounds(
        init_cfg.window_bounds,
        (110., 70.),
        (1040., 660.),
        (640., 460.),
    );

    application()
        .with_assets(crate::os_icons::AppAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            cx.text_system()
                .add_fonts(vec![Cow::Borrowed(
                    include_bytes!("../../desktop/assets/fonts/Inter.ttf").as_slice(),
                ), Cow::Borrowed(crate::ui::MONO_FONT_BYTES)])
                .expect("no se pudo cargar la fuente Inter");
            apply_theme(cx, if init_cfg.is_dark() { ThemeMode::Dark } else { ThemeMode::Light });
            cx.bind_keys([
                KeyBinding::new("ctrl-k", shell::TogglePalette, None),
                KeyBinding::new("cmd-k", shell::TogglePalette, None),
                KeyBinding::new("escape", shell::CloseOverlays, Some("AgentDeskClient")),
            ]);
            // Inicio con el sistema (`--minimized`): la ventana nace oculta y queda en la bandeja.
            let start_hidden = std::env::args().any(|a| a == "--minimized");

            // Linux: bandeja StatusNotifierItem (ksni). Sin bandeja, cerrar la ventana sale.
            #[cfg(target_os = "linux")]
            let (linux_tray_rx, linux_tray_ready, linux_allow_quit) = {
                use std::sync::{atomic::AtomicBool, Arc};
                let (tx, rx) = std::sync::mpsc::channel::<linux_tray::TrayCommand>();
                let ready = Arc::new(AtomicBool::new(false));
                let allow_quit = Arc::new(AtomicBool::new(false));
                linux_tray::spawn_linux_tray(build_client_tray_rgba(), tx, ready.clone(), allow_quit.clone());
                (rx, ready, allow_quit)
            };

            #[cfg(target_os = "macos")]
            let mac_tray_state = {
                use std::sync::{atomic::AtomicBool, Arc};
                use tray_icon::menu::{Menu, MenuItem, PredefinedMenuItem};
                use tray_icon::TrayIconBuilder;

                let allow_quit = Arc::new(AtomicBool::new(false));
                let menu = Menu::new();
                let item_open = MenuItem::new("Abrir AgentDesk", true, None);
                let item_quit = MenuItem::new("Salir completamente", true, None);
                let _ = menu.append(&item_open);
                let _ = menu.append(&PredefinedMenuItem::separator());
                let _ = menu.append(&item_quit);
                let id_open = item_open.id().clone();
                let id_quit = item_quit.id().clone();

                let tray_ok = if let Ok(icon) = tray_icon::Icon::from_rgba(build_client_tray_rgba(), 32, 32) {
                    match TrayIconBuilder::new()
                        .with_menu(Box::new(menu))
                        .with_menu_on_left_click(true)
                        .with_tooltip("AgentDesk — Cliente remoto")
                        .with_icon(icon)
                        .build()
                    {
                        Ok(tray) => {
                            // Mantener el NSStatusItem vivo durante toda la vida de la app.
                            std::mem::forget(tray);
                            startup_log("tray (macOS): registered");
                            true
                        }
                        Err(e) => {
                            startup_log(&format!("tray (macOS): build failed: {e}"));
                            false
                        }
                    }
                } else {
                    false
                };
                (tray_ok, allow_quit, id_open, id_quit)
            };

            #[cfg(target_os = "macos")]
            let (mac_tray_ready, mac_allow_quit, mac_id_open, mac_id_quit) = mac_tray_state;

            let main_handle = open_window(
                WindowOptions {
                    icon: crate::ui::window_icon(),
                    app_id: crate::ui::window_app_id(),
                    window_bounds: Some(init_bounds),
                    titlebar: Some(TitlebarOptions {
                        title: Some("AgentDesk".into()),
                        ..Default::default()
                    }),
                    show: !start_hidden,
                    ..Default::default()
                },
                cx,
                |window, cx| {
                    let root = cx.new(|cx| Client::new(window, cx));
                    let weak_root = root.downgrade();
                    #[cfg(windows)]
                    {
                        use std::sync::{
                            atomic::{AtomicBool, Ordering},
                            Arc,
                        };
                        use windows::Win32::Foundation::HWND;
                        use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};

                        let allow_quit = Arc::new(AtomicBool::new(false));
                        let tray_ready = Arc::new(AtomicBool::new(false));
                        if let Some(hwnd) = apply_win32_window_branding(window, "AgentDesk") {
                            let _ = root.update(cx, |this, _| {
                                this.main_hwnd = Some(hwnd);
                                MAIN_HWND.store(hwnd, std::sync::atomic::Ordering::Relaxed);
                            });
                            spawn_client_tray(hwnd, tray_ready.clone(), allow_quit.clone());
                            // Arranque oculto sin bandeja: la ventana no salta sola al frente
                            // (Juan, 2026-12-11). Sigue accesible: abrir AgentDesk desde el
                            // escritorio o el menú Inicio la muestra (`focus_existing_window`).
                            window.on_window_should_close(cx, move |window, cx| {
                                if let Some(sb) = extract_saved_bounds(window) {
                                    let _ = weak_root.update(cx, |this, _| {
                                        this.cfg.window_bounds = Some(sb);
                                        let _ = this.cfg.save(&this.config_path);
                                    });
                                }
                                if allow_quit.load(Ordering::Relaxed)
                                    || !tray_ready.load(Ordering::Relaxed)
                                {
                                    return true;
                                }
                                unsafe {
                                    let _ = ShowWindow(HWND(hwnd as *mut _), SW_HIDE);
                                }
                                false
                            });
                        }
                    }
                    #[cfg(target_os = "macos")]
                    {
                        let allow_quit = mac_allow_quit.clone();
                        window.on_window_should_close(cx, move |window, cx| {
                            if let Some(sb) = extract_saved_bounds(window) {
                                let _ = weak_root.update(cx, |this, _| {
                                    this.cfg.window_bounds = Some(sb);
                                    let _ = this.cfg.save(&this.config_path);
                                });
                            }
                            if allow_quit.load(std::sync::atomic::Ordering::Relaxed) || !mac_tray_ready {
                                return true;
                            }
                            cx.hide();
                            false
                        });
                    }
                    #[cfg(target_os = "linux")]
                    {
                        let allow_quit = linux_allow_quit.clone();
                        let tray_ready = linux_tray_ready.clone();
                        window.on_window_should_close(cx, move |window, cx| {
                            if let Some(sb) = extract_saved_bounds(window) {
                                let _ = weak_root.update(cx, |this, _| {
                                    this.cfg.window_bounds = Some(sb);
                                    let _ = this.cfg.save(&this.config_path);
                                });
                            }
                            if allow_quit.load(std::sync::atomic::Ordering::Relaxed)
                                || !tray_ready.load(std::sync::atomic::Ordering::Relaxed)
                            {
                                return true;
                            }
                            window.minimize_window();
                            false
                        });
                    }
                    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
                    window.on_window_should_close(cx, move |window, cx| {
                        if let Some(sb) = extract_saved_bounds(window) {
                            let _ = weak_root.update(cx, |this, _| {
                                this.cfg.window_bounds = Some(sb);
                                let _ = this.cfg.save(&this.config_path);
                            });
                        }
                        true
                    });
                    root
                },
            )
            .expect("no se pudo abrir AgentDesk");

            #[cfg(target_os = "macos")]
            {
                let allow_quit = mac_allow_quit.clone();
                // Menú del Dock con las sesiones abiertas (se rearma cuando cambian).
                session_switcher::dock::install(cx);
                let mut dock_gen = u64::MAX;
                cx.spawn(async move |cx| loop {
                    cx.background_executor().timer(Duration::from_millis(100)).await;
                    let gen = session_switcher::generation();
                    if gen != dock_gen {
                        dock_gen = gen;
                        let _ = cx.update(|cx| session_switcher::dock::refresh(cx));
                    }
                    let mut focus = unix_instance::FOCUS_REQUESTED
                        .swap(false, std::sync::atomic::Ordering::AcqRel);
                    let mut quit = false;
                    while let Ok(ev) = tray_icon::menu::MenuEvent::receiver().try_recv() {
                        if ev.id == mac_id_quit {
                            quit = true;
                        } else if ev.id == mac_id_open {
                            focus = true;
                        }
                    }
                    while let Ok(_ev) = tray_icon::TrayIconEvent::receiver().try_recv() {}
                    if quit {
                        allow_quit.store(true, std::sync::atomic::Ordering::Relaxed);
                        cx.update(|cx| cx.quit());
                        break;
                    }
                    if focus {
                        let _ = cx.update(|cx| {
                            cx.activate(true);
                            let _ = main_handle.0.update(cx, |_, window, _| window.activate_window());
                        });
                    }
                })
                .detach();
            }

            #[cfg(target_os = "linux")]
            {
                if start_hidden {
                    // Si la bandeja no aparece, mostrar la ventana igual: nunca dejar el
                    // cliente abierto e inaccesible.
                    let ready = linux_tray_ready.clone();
                    cx.spawn(async move |cx| {
                        cx.background_executor().timer(Duration::from_secs(10)).await;
                        if !ready.load(std::sync::atomic::Ordering::Relaxed) {
                            let _ = cx.update(|cx| {
                                let _ = main_handle.0.update(cx, |_, window, _| window.activate_window());
                            });
                        }
                    })
                    .detach();
                }
                let allow_quit = linux_allow_quit.clone();
                cx.spawn(async move |cx| loop {
                    cx.background_executor().timer(Duration::from_millis(150)).await;
                    let mut focus = unix_instance::FOCUS_REQUESTED
                        .swap(false, std::sync::atomic::Ordering::AcqRel);
                    let mut quit = false;
                    while let Ok(cmd) = linux_tray_rx.try_recv() {
                        match cmd {
                            linux_tray::TrayCommand::Show => focus = true,
                            linux_tray::TrayCommand::Quit => quit = true,
                        }
                    }
                    if quit {
                        allow_quit.store(true, std::sync::atomic::Ordering::Relaxed);
                        let _ = cx.update(|cx| cx.quit());
                        break;
                    }
                    if focus {
                        let _ = cx.update(|cx| {
                            cx.activate(true);
                            let _ = main_handle.0.update(cx, |_, window, _| window.activate_window());
                        });
                    }
                })
                .detach();
            }

            #[cfg(windows)]
            let _ = main_handle;
        });
}

/// `agentdesk-desktop-gpui --panel-demo [--light]`: abre el panel de sesión del equipo
/// controlado sin sesión real. La pizarra local y el micrófono funcionan de verdad (el audio
/// del micrófono se cuenta y se descarta).
fn run_panel_demo(light: bool) {
    use agentdesk_capture::{spawn_voice_capture_worker, WhiteboardOverlay};
    use session_panel::PanelCommand;
    application().with_assets(crate::os_icons::AppAssets).run(move |cx| {
        gpui_kit::init(cx);
        let _ = cx.text_system().add_fonts(vec![Cow::Borrowed(
            include_bytes!("../../desktop/assets/fonts/Inter.ttf").as_slice(),
        ), Cow::Borrowed(crate::ui::MONO_FONT_BYTES)]);
        apply_theme(cx, if light { ThemeMode::Light } else { ThemeMode::Dark });
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::unbounded_channel::<PanelCommand>();
        let (ptx, prx) = mpsc::channel::<PanelEvent>();
        let mic = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (vtx, mut vrx) = tokio::sync::mpsc::channel(32);
        spawn_voice_capture_worker(stop_rx.clone(), mic.clone(), vtx);
        let ptx2 = ptx.clone();
        host::runtime().spawn(async move {
            let wb = WhiteboardOverlay::new();
            tokio::time::sleep(Duration::from_millis(1500)).await;
            let _ = ptx2.send(PanelEvent::Chat { sender: "Juan (técnico)".into(), text: "Hola, ya estoy viendo tu pantalla.".into() });
            let _ = ptx2.send(PanelEvent::RemoteVoice(true));
            let mut voice_pkts = 0u64;
            // Puntero del técnico simulado: da vueltas en el centro de la pantalla.
            let ptr = agentdesk_capture::RemotePointer::new();
            let mut show_ptr = std::env::var_os("AGENTDESK_PANEL_DEMO_POINTER").is_some();
            let mut ptr_t = 0f32;
            let mut ptr_tick = tokio::time::interval(Duration::from_millis(30));
            loop {
                tokio::select! {
                    Some(cmd) = cmd_rx.recv() => match cmd {
                        PanelCommand::Chat(t) => { let _ = ptx2.send(PanelEvent::Chat { sender: "Eco".into(), text: t }); }
                        PanelCommand::Mic(on) => mic.store(on, std::sync::atomic::Ordering::Relaxed),
                        PanelCommand::Draw(on) => wb.set_local_draw(on),
                        PanelCommand::ClearBoard => wb.clear(),
                        PanelCommand::PauseControl(p) => { let _ = ptx2.send(PanelEvent::Toast(if p { "Control en pausa".into() } else { "Control devuelto".into() })); }
                        PanelCommand::ShowPointer(on) => { show_ptr = on; if !on { ptr.hide(); } }
                        PanelCommand::StopRecording => { let _ = ptx2.send(PanelEvent::Recording(false)); }
                    },
                    _ = ptr_tick.tick() => {
                        if show_ptr {
                            ptr_t += 0.04;
                            ptr.move_to(0.5 + ptr_t.cos() * 0.18, 0.45 + ptr_t.sin() * 0.18);
                        }
                    }
                    Some(_) = vrx.recv() => {
                        voice_pkts += 1;
                        if voice_pkts % 25 == 1 {
                            let _ = ptx2.send(PanelEvent::Toast(format!("Micrófono: {voice_pkts} paquetes de voz capturados")));
                        }
                    }
                    else => break,
                }
            }
        });
        FloatingSessionPanel::open(
            FloatingPanelLaunch {
                caller_name: "Juan Dolan".into(),
                allow_control: true,
                connection_id: "123 456 789".into(),
                dark: !light,
                logo: load_brand_logo_image(include_bytes!("../../../logos/agentdesk-icono.png")),
                stop_tx,
                stop_rx,
                chat_tx: cmd_tx,
                incoming_rx: prx,
            },
            cx,
        );
        drop(ptx);
    });
}

impl Client {
    /// Datos de ejemplo para ver la libreta en árbol sin servidor (AGENTDESK_TREE_DEMO=1).
    fn apply_tree_demo(&mut self) {
        let me = Uuid::new_v4();
        let other = Uuid::new_v4();
        let org = Uuid::new_v4();
        let now = chrono::Utc::now();
        self.auth = serde_json::from_value(serde_json::json!({
            "token": "demo", "expires_at": now,
            "user": {"id": me, "organization_id": org, "organization_name": "Demo", "email": "juan@demo", "display_name": "Juan", "role": "technician"}
        }))
        .ok();
        let mut groups = vec![];
        for (i, (name, owner, shared)) in [("AXION", me, true), ("ALBA", me, false), ("SODECAR", other, false), ("My computers", me, false)].into_iter().enumerate() {
            let gid = Uuid::from_u128(i as u128 + 1);
            groups.push(serde_json::json!({
                "id": gid, "organization_id": org, "name": name, "description": "", "owner_user_id": owner,
                "owner_email": if owner == me { "juan@demo" } else { "otro@demo" },
                "my_permission": if owner == me { "full_control" } else { "read_write" }, "device_count": 3,
                "shares": if shared { serde_json::json!([{"id": Uuid::new_v4(), "group_id": gid, "user_id": other, "user_email": "otro@demo", "user_display_name": "Otro", "permission": "read_write", "created_at": now}]) } else { serde_json::json!([]) },
                "created_at": now
            }));
        }
        self.groups = serde_json::from_value(serde_json::Value::Array(groups)).unwrap_or_default();
        let names = ["ADM1", "ADM2", "ISLA 1", "ISLA2", "NOCHERO", "SERVER01", "SHOP", "Milagros Oficina", "PC-SUELTA"];
        let devs: Vec<_> = names
            .iter()
            .enumerate()
            .map(|(i, n)| {
                serde_json::json!({
                    "id": Uuid::new_v4(), "organization_id": org, "public_code": format!("{}", 510_000_000 + i * 7_919_331),
                    "ed25519_pubkey": "", "hostname": n,
                    "os_name": match *n { "SERVER01" => "Ubuntu 24.04 LTS", "NOCHERO" => "macOS 15.1", "SHOP" => "Debian GNU/Linux 12", _ => "Windows 11 Pro" },
                    "os_arch": "x64", "agent_version": "0.1.14",
                    "kind": if n.starts_with("SERVER") { "server" } else { "desktop" }, "screen_width": 1920, "screen_height": 1080, "private_mem_mb": 0.0,
                    "status": if i % 3 == 0 { "offline" } else { "online" }, "last_heartbeat_at": now,
                    "group_id": if i < 8 { Some(Uuid::from_u128((i % 4) as u128 + 1)) } else { None },
                    "icon_kind": if n.starts_with("SERVER") { "server" } else { "desktop" },
                    "idle_secs": if *n == "ADM2" { Some(1500u64) } else { None },
                    "client_kind": if *n == "Milagros Oficina" { "quicksupport" } else { "desktop" }
                })
            })
            .map(|v| {
                crate::client_type::quicksupport_kind(v)
            })
            .collect();
        self.devices = serde_json::from_value(serde_json::Value::Array(devs)).unwrap_or_default();
        self.cfg.devices_tree = true;
        self.cfg.group_colors.insert(Uuid::from_u128(2).to_string(), "#F97316".into());
        // Este equipo: sin guardar en la cuenta (fila con «Guardar»). Si el servicio del host
        // ya registró este equipo, su evento pisa estos valores con los reales.
        // AGENTDESK_LOCAL_DEMO=<ID> hace que PC-SUELTA sea este equipo, ya guardado.
        self.local_device_id = Some(Uuid::new_v4());
        self.local_connection_id = "931418404".into();
        if let Ok(code) = std::env::var("AGENTDESK_LOCAL_DEMO") {
            if let Some(d) = self.devices.iter_mut().find(|d| d.hostname == "PC-SUELTA") {
                d.public_code = code.clone();
                self.local_connection_id = code;
            }
        }
        self.page = Page::Devices;
        // AGENTDESK_DEMO_PAGE=home muestra el inicio con recientes de ejemplo;
        // AGENTDESK_AI_DEMO=1 abre el popup de configuración IA con modelos falsos.
        if std::env::var("AGENTDESK_DEMO_PAGE").is_ok_and(|v| v == "home") {
            self.page = Page::Home;
            let now = crate::config::now_unix();
            self.cfg.connection_history = self
                .devices
                .iter()
                .take(4)
                .enumerate()
                .map(|(i, d)| crate::config::ConnectionHistoryEntry {
                    connection_id: d.public_code.clone(),
                    hostname: d.hostname.clone(),
                    last_connected_unix: now - 3600 * (i as i64 + 1),
                    reconnect_token: None,
                    reconnect_expires_unix: None,
                })
                .collect();
        }
        // Recientes de ejemplo de todos los tipos, distintas del historial por ID: Inicio y
        // Dispositivos (AGENTDESK_DEMO_PAGE=recents) tienen que mostrar esta misma lista.
        if std::env::var("AGENTDESK_DEMO_PAGE").is_ok_and(|v| v == "home" || v == "recents") {
            use crate::config::{RecentConn, RecentTarget};
            let now = crate::config::now_unix();
            let dev = |n: &str| self.devices.iter().find(|d| d.hostname == n).map(|d| d.id).unwrap_or_default();
            self.cfg.recent = [
                (RecentTarget::Device { device_id: dev("ADM2") }, "ADM2"),
                (RecentTarget::Ssh { id: Uuid::from_u128(901) }, "VPS producción"),
                (RecentTarget::Device { device_id: dev("SERVER01") }, "SERVER01"),
                (RecentTarget::Rdp { id: Uuid::from_u128(911) }, "Servidor de archivos"),
                (RecentTarget::Code { code: "731204558".into() }, "NOTEBOOK-CLIENTE"),
            ]
            .into_iter()
            .enumerate()
            .map(|(i, (target, label))| RecentConn { target, label: label.into(), at: now - 1500 * (i as i64 + 1) })
            .collect();
        }
        // Conexiones SSH directas de ejemplo (la demo usa su propio LOCALAPPDATA).
        if std::env::var("AGENTDESK_DEMO_PAGE").is_ok_and(|v| ["home", "recents", "dssh", "dsshtree", "drdp", "addhub", "drawer", "ai", "notifpop", "sshprops", "folders", "ctxdev", "ctxlook", "ctxdirect", "listfolders"].contains(&v.as_str())) {
            self.cfg.direct_ssh = vec![
                crate::config::DirectSsh { id: Uuid::from_u128(901), name: "VPS producción".into(), host: "203.0.113.10".into(), port: 22, user: "root".into(), services: Vec::new(), group: None },
                crate::config::DirectSsh { id: Uuid::from_u128(902), name: "Router borde".into(), host: "10.1.1.1".into(), port: 2222, user: String::new(), services: Vec::new(), group: None },
            ];
            self.cfg.direct_rdp = vec![
                crate::config::DirectRdp { id: Uuid::from_u128(911), name: "Servidor de archivos".into(), host: "10.1.1.20".into(), port: 3389, user: "EMPRESA\\juan".into(), fullscreen: true, cert_fingerprint: None, clipboard: true, share_folder: true, shared_folder: None, group: None },
                crate::config::DirectRdp { id: Uuid::from_u128(912), name: "Terminal server".into(), host: "ts.example.com".into(), port: 3390, user: String::new(), fullscreen: false, cert_fingerprint: None, clipboard: true, share_folder: false, shared_folder: None, group: None },
            ];
        }
        match std::env::var("AGENTDESK_DEMO_PAGE").unwrap_or_default().as_str() {
            // «Agregar equipo» con un ID que ya está en la libreta (ISLA2, en «My computers»).
            "adddup" => {
                self.add_computer_modal_group = Some(Some(Uuid::from_u128(1)));
                self.assign_group_idx = 1;
            }
            // Agregar compacto.
            "addhub" => self.add_hub = Some(Some(Uuid::from_u128(1))),
            // Dispositivos en lista con el detalle flotando encima.
            "drawer" => {
                self.cfg.devices_tree = false;
                self.selected_device_id = self.devices.get(1).map(|d| d.id);
            }
            // Agenda en árbol con el detalle abierto: el ID no queda tapado.
            "treedrawer" => self.selected_device_id = self.devices.get(1).map(|d| d.id),
            "ai" => self.show_ai = true,
            "notifpop" => {
                self.cfg.devices_tree = false;
                self.show_notifications = true;
            }
            // Carpetas con SSH / RDP directo adentro y menús del botón derecho.
            pg @ ("folders" | "ctxdev" | "ctxlook" | "ctxdirect" | "listfolders") => {
                self.cfg.direct_ssh[0].group = Some(Uuid::from_u128(1));
                self.cfg.direct_rdp[0].group = Some(Uuid::from_u128(1));
                self.cfg.direct_rdp[1].group = Some(crate::device_menu::MY_DEVICES_GROUP);
                let pos = point(px(520.), px(190.));
                let dev = self.devices.iter().find(|d| d.hostname == "ISLA 1").cloned();
                match pg {
                    "listfolders" => {
                        self.cfg.devices_tree = false;
                        self.devices_filter = crate::shell::DevFilter::Group(Uuid::from_u128(1));
                    }
                    "ctxdev" | "ctxlook" => {
                        if let Some(d) = dev {
                            self.dev_ctx_menu = Some(DeviceContextMenu {
                                pos,
                                device_id: Some(d.id),
                                agenda_id: None,
                                history_idx: None,
                                hostname: d.hostname.clone(),
                                connection_id: d.public_code.clone(),
                                submenu: Some(if pg == "ctxdev" { "connect" } else { "look" }),
                                direct: None,
                            });
                        }
                    }
                    "ctxdirect" => {
                        self.dev_ctx_menu = Some(DeviceContextMenu {
                            pos,
                            device_id: None,
                            agenda_id: None,
                            history_idx: None,
                            hostname: "Servidor de archivos".into(),
                            connection_id: String::new(),
                            submenu: Some("connect"),
                            direct: Some((crate::client_type::ClientType::Rdp, Uuid::from_u128(911))),
                        });
                    }
                    _ => {}
                }
            }
            // Ajustes → General («Reparar este equipo» si está el servicio instalado).
            pg @ ("settings" | "settings-newid") => {
                self.page = Page::Settings;
                self.settings_section = "general";
                self.repair_confirm_new_id = pg == "settings-newid";
            }
            "dssh" => self.direct_ssh_edit = Some(None),
            "drdp" => self.direct_rdp_edit = Some(None),
            "dsshtree" => self.cfg.tree_collapsed = self.groups.iter().map(|g| g.id.to_string()).collect(),
            "sshprops" => {
                if let Some(d) = self.devices.iter().find(|d| d.kind == "server").cloned() {
                    self.edit_icon_kind = "server".into();
                    self.edit_ssh_mode = Some(crate::config::SshOpenMode::Direct);
                    self.edit_ssh_has_pw = true;
                    self.cfg.ssh_users.insert(d.id.to_string(), "root".into());
                    self.editing_device = Some((Some(d.id), None, d.hostname.clone()));

                }
            }
            _ => {}
        }
        // AGENTDESK_DEMO_PAGE=sshprompt: diálogo SSH con dos usuarios guardados.
        if std::env::var("AGENTDESK_DEMO_PAGE").is_ok_and(|v| v == "sshprompt") {
            if let Some(d) = self.devices.iter().find(|d| d.kind == "server").cloned() {
                self.ssh_prompt = Some((d.id, d.hostname));
                self.ssh_creds = vec![
                    crate::ssh::SshCred { username: "root".into(), has_password: true },
                    crate::ssh::SshCred { username: "deploy".into(), has_password: false },
                ];
            }
        }
        // AGENTDESK_DEMO_PAGE=insights: Información de sesión con datos de ejemplo.
        if std::env::var("AGENTDESK_DEMO_PAGE").is_ok_and(|v| v == "insights") {
            self.page = Page::Settings;
            self.settings_section = "ai";
            self.ai_subtab = "insights";
            self.ai_insights = Some(serde_json::json!({
                "days": 30, "sessions": 47, "session_minutes": 612, "devices_attended": 18, "ai_queries": 33,
                "script_runs": 9, "script_ok": 41, "script_failed": 3,
                "problem_types": [{"category": "Impresoras", "count": 12}, {"category": "Rendimiento", "count": 9}, {"category": "Correo", "count": 6}, {"category": "Actualizaciones", "count": 4}, {"category": "Red e internet", "count": 3}],
                "top_devices": [{"hostname": "ADM1", "os_name": "Windows 11 Pro", "sessions": 9, "minutes": 140.0}, {"hostname": "SERVER01", "os_name": "Ubuntu 24.04 LTS", "sessions": 5, "minutes": 61.0}, {"hostname": "NOCHERO", "os_name": "macOS 15", "sessions": 4, "minutes": 33.0}],
                "recent_ai": [{"prompt": "La impresora de ADM1 queda en cola y no imprime", "category": "Impresoras", "hostname": "ADM1"}, {"prompt": "Analizá los logs de este equipo", "category": "Errores del sistema", "hostname": "SERVER01"}]
            }));
            self.ai_usage = serde_json::from_value(serde_json::json!({
                "provider": "chat_gpt_o_auth", "requests_5h": 4, "requests_7d": 33,
                "usage": {"primary": {"used_percent": 23.0, "window_minutes": 300, "resets_in_seconds": 7200}, "secondary": {"used_percent": 8.0, "window_minutes": 10080, "resets_in_seconds": 400000}}
            })).ok();
            self.ai_insights_summary = "Las impresoras explican 1 de cada 4 pedidos: conviene programar un script semanal que reinicie la cola de impresión en el grupo AXION.".into();
            self.health_group = self.groups.first().map(|g| g.id);
        }
        // AGENTDESK_DEMO_PAGE=rmm-metrics|rmm-inventory|rmm-services|term|auth: panel del
        // equipo con datos reales de esta PC, la terminal emergente o el pedido de contraseña.
        if let Ok(pg) = std::env::var("AGENTDESK_DEMO_PAGE").map(|v| v).and_then(|v| {
            if ["dssh", "dsshtree", "addhub", "drawer", "ai", "notifpop", "sshprops"].contains(&v.as_str()) { Err(std::env::VarError::NotPresent) } else { Ok(v) }
        }) {
            if let Some(d) = self.devices.get(1).cloned() {
                self.selected_device_id = Some(d.id);
                self.rmm_device_idx = 1;
                if let Some(tab) = pg.strip_prefix("rmm-") {
                    let (tab, kind, data) = match tab {
                        "metrics" => ("metrics", "metrics", agentdesk_rmm::collect_metrics()),
                        "inventory" => ("inventory", "software", agentdesk_rmm::collect_software()),
                        _ => ("services", "services_full", agentdesk_rmm::collect_services_full()),
                    };
                    self.drawer_tab = tab;
                    self.rmm_diag_kind = kind.into();
                    self.rmm_diag_device = Some(d.id);
                    self.rmm_diag_value = Some(serde_json::json!({ "ok": true, "data": data }));
                } else if pg == "term" {
                    self.drawer_tab = "terminal";
                    self.term_open = true;
                    self.term_device = Some(d.id);
                    self.term_log = vec![
                        rmm_views::TermEntry { shell: "powershell".into(), cmd: "Get-Service Spooler".into(), out: "Status   Name               DisplayName
------   ----               -----------
Running  Spooler            Cola de impresión".into(), exit: Some(0), ms: 412 },
                        rmm_views::TermEntry { shell: "powershell".into(), cmd: "ipconfig /flushdns".into(), out: String::new(), exit: None, ms: 0 },
                    ];
                } else if pg == "props" {
                    if let Some(dd) = self.devices.iter_mut().find(|x| x.id == d.id) {
                        dd.accent_color = "#10B981".into();
                    }
                    self.edit_accent_color = "#10B981".into();
                    self.edit_icon_kind = "desktop".into();
                    self.new_agenda_group_idx = 2;
                    self.editing_device = Some((Some(d.id), None, d.hostname.clone()));
                } else if pg == "auth" {
                    self.connect_auth_popup = Some(ConnectAuthPopup {
                        connection_id: d.public_code.clone(),
                        hostname: d.hostname.clone(),
                        allow_control: true,
                        error: None,
                        busy: false,
                        managed: Some(ManagedConnect { device_id: d.id, ticket_id: None, label: d.hostname.clone(), panel: None, consent: false, windows_session: None }),
                        consent: false,
                    });
                }
            }
        }
        // AGENTDESK_DEMO_PAGE=monitor|monitor-open: Monitoreo (con el selector de equipos abierto).
        if std::env::var("AGENTDESK_DEMO_PAGE").is_ok_and(|v| v.starts_with("monitor")) {
            self.page = Page::Monitoring;
            self.monitor_tab = "metrics";
            self.rmm_dev_menu_open = std::env::var("AGENTDESK_DEMO_PAGE").is_ok_and(|v| v == "monitor-open");
        }
        // AGENTDESK_DEMO_PAGE=scripts: Automatización con scripts y ejecuciones de ejemplo.
        if std::env::var("AGENTDESK_DEMO_PAGE").is_ok_and(|v| v == "scripts") {
            self.page = Page::Automation;
            let now = chrono::Utc::now();
            self.scripts = serde_json::from_value(serde_json::json!([
                {"id": Uuid::from_u128(11), "name": "Actualizar Chrome", "description": "", "shell": "powershell", "body": "winget upgrade --id Google.Chrome --silent --accept-source-agreements", "timeout_secs": 900, "updated_at": now},
                {"id": Uuid::from_u128(12), "name": "Limpiar temporales", "description": "", "shell": "powershell", "body": "Remove-Item $env:TEMP\\* -Recurse -Force -ErrorAction SilentlyContinue", "timeout_secs": 600, "updated_at": now},
                {"id": Uuid::from_u128(13), "name": "Actualizar paquetes (apt)", "description": "", "shell": "bash", "body": "apt-get update && apt-get -y upgrade", "timeout_secs": 1800, "updated_at": now}
            ])).unwrap_or_default();
            let d0 = self.devices.first().map(|d| d.id).unwrap_or_default();
            self.script_runs = serde_json::from_value(serde_json::json!([
                {"id": Uuid::from_u128(21), "script_id": Uuid::from_u128(11), "script_name": "Actualizar Chrome", "shell": "powershell", "target_label": "grupo AXION", "created_at": now, "finished_at": null, "total": 3, "ok": 1, "failed": 0, "pending": 2},
                {"id": Uuid::from_u128(22), "script_id": Uuid::from_u128(13), "script_name": "Actualizar paquetes (apt)", "shell": "bash", "target_label": "SERVER01", "created_at": now, "finished_at": now, "total": 1, "ok": 1, "failed": 0, "pending": 0}
            ])).unwrap_or_default();
            self.script_run_open = serde_json::from_value(serde_json::json!(
                {"id": Uuid::from_u128(21), "script_id": Uuid::from_u128(11), "script_name": "Actualizar Chrome", "shell": "powershell", "target_label": "grupo AXION", "created_at": now, "finished_at": null, "total": 3, "ok": 1, "failed": 1, "pending": 1,
                 "results": [
                    {"device_id": d0, "hostname": "ADM1", "status": "failed", "exit_code": 1, "stdout": "", "stderr": "No se encontró un paquete que coincida.", "duration_ms": 900},
                    {"device_id": d0, "hostname": "ADM2", "status": "ok", "exit_code": 0, "stdout": "Instalado correctamente: Google Chrome 131.0", "stderr": "", "duration_ms": 41000},
                    {"device_id": d0, "hostname": "ISLA 1", "status": "running", "exit_code": null, "stdout": "", "stderr": "", "duration_ms": null}
                 ]}
            )).ok();
            self.script_schedules = serde_json::from_value(serde_json::json!([
                {"id": Uuid::from_u128(31), "script_id": Uuid::from_u128(12), "script_name": "Limpiar temporales", "target_label": "grupo ALBA", "next_run_at": now, "every_minutes": 1440, "enabled": true}
            ])).unwrap_or_default();
            self.script_sel = Some(Uuid::from_u128(11));
            if let Some(g) = self.groups.first() {
                self.script_target = crate::scripts_ui::ScriptTarget::Group(g.id);
            }
        }
        let ai_demo = std::env::var("AGENTDESK_AI_DEMO").unwrap_or_default();
        if ai_demo == "1" || ai_demo == "chat" {
            self.ai_provider = "chat_gpt_o_auth".into();
            self.ai_selected_model = "gpt-6-luna".into();
            self.ai_reasoning_effort = "high".into();
            self.ai_models_info = ["gpt-6-luna", "gpt-6-sol", "gpt-6-mini", "gpt-5.5-codex", "o5-pro"]
                .iter()
                .map(|m| (m.to_string(), m.to_string(), vec!["low".into(), "medium".into(), "high".into(), "xhigh".into()]))
                .collect();
            if ai_demo == "chat" {
                // Panel de chat conectado (AGENTDESK_AI_DEMO=chat).
                self.ai_settings = serde_json::from_value(serde_json::json!({
                    "provider": "chat_gpt_o_auth", "model": "gpt-6-luna", "base_url": "", "has_api_key": false,
                    "oauth_client_id": "", "oauth_auth_url": "", "oauth_token_url": "", "oauth_connected": true,
                    "autonomy_level": "suggest", "redact_pii": true, "reasoning_effort": "high"
                }))
                .ok();
                self.show_ai = true;
                self.ai_device_idx = 6;
                self.ai_chat_drop = match std::env::var("AGENTDESK_AI_DROP").as_deref() {
                    Ok("device") => Some("device"),
                    Ok("none") => None,
                    _ => Some("model"),
                };
            } else {
                self.ai_cfg_open = true;
                self.ai_cfg_drop = match std::env::var("AGENTDESK_AI_DROP").as_deref() {
                    Ok("effort") => Some("effort"),
                    Ok("none") => None,
                    _ => Some("model"),
                };
            }
        }
    }
}

/// Con confirmación, el servidor contesta recién cuando la persona del otro lado acepta
/// (hasta ~70 s): el pedido HTTP tiene que esperar más que eso.
fn connect_http_timeout(consent: bool, normal_secs: u64) -> Duration {
    Duration::from_secs(if consent { 90 } else { normal_secs })
}

/// ¿La sesión `s` está conectada a este equipo? (por id gestionado o por ID de conexión;
/// un equipo gestionado y su código de conexión son el mismo equipo).
fn session_targets(devices: &[DeviceDto], s: &RemoteSession, device_id: Option<Uuid>, conn: &str) -> bool {
    let conn = normalize_conn_code(conn);
    let code_of = |did: Uuid| devices.iter().find(|d| d.id == did).map(|d| normalize_conn_code(&d.public_code));
    match s.target_ref() {
        Some(ReconnectTarget::Managed { device_id: d, windows_session: None, .. }) => {
            Some(*d) == device_id || (!conn.is_empty() && code_of(*d).as_deref() == Some(conn.as_str()))
        }
        Some(ReconnectTarget::Direct { connection_id, .. }) => {
            let c = normalize_conn_code(connection_id);
            (!conn.is_empty() && c == conn) || device_id.and_then(code_of).is_some_and(|dc| dc == c)
        }
        Some(ReconnectTarget::Managed { .. }) | None => false,
    }
}
