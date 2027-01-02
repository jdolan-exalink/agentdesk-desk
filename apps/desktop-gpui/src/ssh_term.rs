//! Terminal SSH integrada: una pestaña de la ventana de conexiones con un
//! emulador xterm (alacritty_terminal) dibujado por GPUI y un cliente SSH
//! (russh) que viaja por el túnel del relay de AgentDesk hacia el agente del
//! servidor Linux. Copiar al seleccionar, pegar con clic derecho o
//! Ctrl+Shift+V, rueda para el historial y el copiloto IA flotante.

use crate::theme::{Palette, DARK, LIGHT};
use crate::ui::*;
use agentdesk_protocol::SshTunnelResponse;
use alacritty_terminal::event::{Event as TermEvent, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point as TPoint, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config as TermConfig, TermMode};
use alacritty_terminal::vte::ansi::{Color as TColor, NamedColor, Processor, Rgb};
use alacritty_terminal::Term;
use futures_util::{SinkExt, StreamExt};
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

const FONT_SIZE: f32 = 14.;
const LINE_H: f32 = 19.;

/// Datos para abrir la pestaña.
#[derive(Clone)]
pub struct SshLaunch {
    pub device_id: Uuid,
    pub hostname: String,
    /// Nombre de la pestaña (sin « (SSH)»): alias de la agenda, o hostname + IP si no está
    /// agendado. Vacío = `hostname`.
    pub tab_label: String,
    pub public_code: String,
    pub user: String,
    pub device_password: Option<String>,
    /// La contraseña de acceso se escribió ahora: se guarda (cifrada) cuando el túnel la acepta.
    pub save_device_password: bool,
    pub server_url: String,
    pub auth_token: String,
    pub dark: bool,
    /// Huella SSH guardada de este servidor (TOFU).
    pub known_fingerprint: Option<String>,
    /// Se guarda la huella la primera vez que se conecta.
    pub on_fingerprint: Arc<dyn Fn(String, String) + Send + Sync>,
    /// Contraseña de la cuenta Linux ya conocida (guardada o escrita en el diálogo).
    pub password: Option<String>,
    /// La contraseña escrita viene marcada para recordarla.
    pub remember: bool,
    /// Se llama con (usuario, contraseña) cuando una contraseña para recordar entra bien.
    pub on_password_ok: Option<Arc<dyn Fn(String, String) + Send + Sync>>,
    /// Conexión SSH directa a `host:puerto` (sin agente ni relay de AgentDesk).
    pub direct_addr: Option<String>,
    /// Sesión persistente (tmux en el servidor): con la misma clave se vuelve al mismo lugar
    /// después de un corte o de reiniciar el cliente. `None` = una nueva.
    pub persist_key: Option<String>,
    /// De quién es la sesión persistente y si se vuelve a las que quedaron abiertas.
    pub persist: crate::ssh_persist::Persist,
    /// Cliente principal (para leer proxys configurados y abrir/reutilizar túneles compartidos).
    pub client: Option<WeakEntity<crate::Client>>,
    /// Servicios iniciales cargados antes de abrir la pestaña (para SSH directo sin leer `Client` en `new`).
    pub initial_services: Vec<crate::service_proxy::ServiceItem>,
    /// Abrir el explorador de archivos (SFTP) apenas entre la sesión.
    pub open_files: bool,
    /// Comando que corre cada consola en vez del shell (p. ej. `pct enter 101` para la
    /// terminal de un contenedor de Proxmox). Sin tmux ni sesión persistente.
    pub command: Option<String>,
    /// Comando que habla SFTP por su entrada/salida (p. ej. `sftp-server` dentro de un
    /// contenedor o en otro nodo). Sin él, el explorador usa el subsistema SFTP del servidor.
    pub sftp_command: Option<String>,
    /// VM o contenedor de Proxmox de esta terminal (`entrada`, `vmid`): sus servicios web se
    /// guardan en esta PC y se abren por el nodo hacia la IP del invitado.
    pub pve_guest: Option<(Uuid, u32)>,
}

/// Clave nueva para la sesión persistente de una pestaña.
pub fn new_persist_key() -> String {
    Uuid::new_v4().simple().to_string()[..12].to_string()
}

/// Nombre de la sesión de tmux en el servidor.
fn tmux_session(key: &str) -> String {
    let k: String = key.chars().filter(|c| c.is_ascii_alphanumeric()).take(32).collect();
    format!("agentdesk-{k}")
}

/// Comando que abre la terminal: se engancha (o crea) una sesión de tmux en un socket propio
/// (`-L agentdesk`, sin tocar el tmux del usuario) para que un corte no mate lo que estaba
/// corriendo. tmux queda «invisible»: sin barra, sin tecla prefijo, sin pantalla alternativa
/// (el historial queda en la terminal de AgentDesk y la rueda funciona). Sin tmux, el shell
/// de siempre con un aviso. Corre en `sh` para no depender del shell del usuario (fish, csh).
///
/// La sesión queda marcada con `owner` (usuario de AgentDesk) si todavía no tenía dueño.
fn persistent_shell_cmd(key: &str, owner: &str) -> String {
    let n = tmux_session(key);
    let o = crate::ssh_persist::safe_owner(owner);
    let var = crate::ssh_persist::OWNER_VAR;
    format!(
        "exec sh -c 'N={n}; O={o}; set -f; \
if command -v tmux >/dev/null 2>&1; then \
T=\"tmux -u -L agentdesk -f /dev/null\"; \
$T has-session -t $N 2>/dev/null || $T new-session -d -s $N 2>/dev/null; \
if $T has-session -t $N 2>/dev/null; then \
for o in \"status off\" \"prefix None\" \"prefix2 None\" \"history-limit 20000\" \"mouse off\" \"set-clipboard off\" \"destroy-unattached off\" \
\"allow-passthrough on\" \"focus-events on\" \"set-titles on\" \"set-titles-string #T\" \"bell-action any\" \"visual-bell off\"; do $T set -g $o >/dev/null 2>&1; done; \
$T set -s escape-time 0 >/dev/null 2>&1; \
$T show -g terminal-overrides 2>/dev/null | grep -q smcup@ || $T set -ga terminal-overrides \",xterm*:smcup@:rmcup@\" >/dev/null 2>&1; \
if [ -n \"$O\" ]; then $T show-environment -t $N {var} >/dev/null 2>&1 || $T set-environment -t $N {var} $O >/dev/null 2>&1; fi; \
exec $T attach -d -t $N; \
fi; fi; \
echo \"[AgentDesk] Este servidor no tiene tmux: si se corta la conexion, lo que estaba corriendo se pierde. Instala tmux para sesiones persistentes.\"; \
exec \"${{SHELL:-/bin/sh}}\" -l'"
    )
}

/// Termina la sesión de tmux (al cerrar la pestaña a propósito).
fn kill_cmd(key: &str) -> String {
    format!("tmux -L agentdesk kill-session -t {} 2>/dev/null; true", tmux_session(key))
}

enum Cmd {
    /// Bytes para la consola (subpestaña) `id`.
    Data(u32, Vec<u8>),
    /// Nuevo tamaño (todas las subpestañas comparten el área).
    Resize(u16, u16),
    /// Cortar y terminar las sesiones persistentes con estas claves; las demás quedan abiertas
    /// en el servidor.
    Close(Vec<String>),
    /// Qué está corriendo en las sesiones persistentes con estas claves.
    Probe(Vec<String>, tokio::sync::oneshot::Sender<Option<crate::ssh_persist::Running>>),
    /// Abrir un canal con el subsistema SFTP en esta conexión (para el explorador de archivos).
    OpenSftp(tokio::sync::oneshot::Sender<Result<crate::sftp_files::SftpStream, String>>),
    /// Otra consola en la misma conexión (subpestaña) con su propia sesión de tmux.
    OpenPane(u32, String),
    /// Cerrar la subpestaña `id`; `true` además termina su sesión de tmux.
    ClosePane(u32, bool),
    /// Subir un archivo al servidor (`nombre`, contenido); responde la ruta completa.
    Upload(String, Vec<u8>, tokio::sync::oneshot::Sender<Result<String, String>>),
}

enum Ev {
    Status(String),
    Connected,
    /// Había sesiones de este usuario abiertas en el servidor: la pestaña vuelve a ellas.
    Adopted(Vec<(u32, String)>),
    Data(u32, Vec<u8>),
    /// La consola `id` terminó sola (se escribió `exit`) o no se pudo abrir.
    PaneEnded(u32, Option<String>),
    Closed(String),
    /// Se cortó el transporte (p. ej. el agente se reinició): reconectar sola.
    Lost(String),
    AuthFailed(String),
    /// Error que no se arregla reintentando (huella cambiada).
    Fatal(String),
    /// El servidor tiene contraseña de acceso de AgentDesk y falta o no es la correcta: la
    /// terminal la pide ahí mismo.
    NeedDevicePassword(String),
}

/// Respuestas de la terminal hacia el servidor. El canal se cambia en cada reconexión sin
/// recrear la terminal (así no se pierde el historial).
type CmdTx = Arc<Mutex<mpsc::UnboundedSender<Cmd>>>;

/// Lo que la terminal avisa mientras procesa la salida (campana, título nuevo).
#[derive(Default)]
struct PaneSig {
    bell: bool,
    title: Option<String>,
}

#[derive(Clone)]
struct Listener {
    tx: CmdTx,
    pane: u32,
    sig: Arc<Mutex<PaneSig>>,
}
impl Listener {
    #[cfg(test)]
    fn new(tx: mpsc::UnboundedSender<Cmd>) -> Self {
        Self { tx: Arc::new(Mutex::new(tx)), pane: 0, sig: Default::default() }
    }
}
impl EventListener for Listener {
    fn send_event(&self, ev: TermEvent) {
        match ev {
            TermEvent::PtyWrite(s) => {
                let _ = self.tx.lock().unwrap().send(Cmd::Data(self.pane, s.into_bytes()));
            }
            TermEvent::Bell => self.sig.lock().unwrap().bell = true,
            TermEvent::Title(t) => self.sig.lock().unwrap().title = Some(t),
            TermEvent::ResetTitle => self.sig.lock().unwrap().title = Some(String::new()),
            _ => {}
        }
    }
}

/// Una consola (subpestaña) de la conexión: su terminal y su sesión de tmux en el servidor.
struct Pane {
    id: u32,
    /// Clave de su sesión persistente (tmux) en el servidor.
    key: String,
    term: Term<Listener>,
    parser: Processor,
    sig: Arc<Mutex<PaneSig>>,
    osc: crate::ssh_signals::OscSniffer,
    /// Título que puso el programa (se muestra en la subpestaña).
    title: String,
    /// Agente de IA que se arrancó en esta consola (habilita el aviso por silencio).
    agent: Option<&'static str>,
    /// Desde cuándo escribe sin parar (pausas de menos de 3 s no cuentan) y la última salida.
    busy_since: Option<std::time::Instant>,
    last_out: Option<std::time::Instant>,
    /// Último aviso (para no repetir).
    last_alert: Option<std::time::Instant>,
    /// Hay un aviso sin ver (punto en la subpestaña y en la pestaña) y su texto.
    attention: bool,
    alert_msg: String,
    /// Último estado de foco informado al programa (CSI I / CSI O), si lo pidió.
    focus_sent: Option<bool>,
}

impl Pane {
    fn new(id: u32, key: String, tx: CmdTx, cols: usize, rows: usize) -> Self {
        let sig: Arc<Mutex<PaneSig>> = Default::default();
        let listener = Listener { tx, pane: id, sig: sig.clone() };
        Self {
            id,
            key,
            term: Term::new(TermConfig::default(), &Size { cols, rows }, listener),
            parser: Processor::new(),
            sig,
            osc: Default::default(),
            title: String::new(),
            agent: None,
            busy_since: None,
            last_out: None,
            last_alert: None,
            attention: false,
            alert_msg: String::new(),
            focus_sent: None,
        }
    }

    /// Texto de la línea del cursor (el prompt y lo que se está escribiendo).
    fn cursor_line(&self) -> String {
        let line = self.term.grid().cursor.point.line;
        let cols = self.term.columns();
        let row = &self.term.grid()[line];
        (0..cols).map(|c| row[Column(c)].c).collect::<String>().trim_end().to_string()
    }
}

struct Size {
    cols: usize,
    rows: usize,
}
impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

#[derive(PartialEq, Clone, Copy)]
enum LoginStep {
    User,
    Password,
    /// Contraseña de acceso de AgentDesk del servidor (no la de Linux).
    DevicePassword,
}

#[derive(PartialEq)]
enum Phase {
    Login,
    Connecting,
    Live,
    Ended(String),
}

/// Qué se está cerrando: la pestaña entera o una consola (subpestaña).
#[derive(Clone, Copy, PartialEq)]
enum CloseWhat {
    Tab,
    Pane(u32),
}

/// Cierre en curso: primero se mira si hay algo corriendo y, si hay, se pregunta.
#[derive(Clone)]
enum CloseAsk {
    Checking(CloseWhat),
    /// `busy`: consolas con algo corriendo (id y programas). `None` = el servidor no contestó.
    Ask(CloseWhat, Option<Vec<(u32, String)>>),
}

pub struct SshTerm {
    launch: SshLaunch,
    phase: Phase,
    status: String,
    /// Consolas de esta conexión (subpestañas); siempre hay al menos una.
    panes: Vec<Pane>,
    /// Subpestaña que se ve.
    active: usize,
    next_pane: u32,
    /// Canal que usan las terminales para responder (se apunta al de cada conexión).
    cmd_tx: CmdTx,
    /// La pestaña se ve (es la activa de su ventana y la ventana está al frente).
    shown: bool,
    /// Aviso corto en la cabecera (subida de imágenes, errores) y hasta cuándo.
    toast: Option<(String, bool, std::time::Instant)>,
    /// Subidas en curso.
    uploading: usize,
    /// Hubo un aviso: la ventana de pestañas pide atención (parpadea en la barra de tareas).
    want_attention: bool,
    /// Se pidió cerrar y falta saber (o decidir) qué hacer con lo que está corriendo.
    close_ask: Option<CloseAsk>,
    /// El canal real hacia la sesión SSH (se crea al conectar).
    live_tx: Option<mpsc::UnboundedSender<Cmd>>,
    cols: usize,
    rows: usize,
    cell_w: f32,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    focus: FocusHandle,
    selecting: bool,
    want_focus: bool,
    /// Para reconectar sola sin volver a pedirla (solo en memoria).
    last_password: Option<String>,
    retries: u32,
    /// Estuvo conectada y se cortó: se sigue mostrando la pantalla y se reintenta sola.
    reconnecting: Option<String>,
    /// Ya entró alguna vez (los cortes después de eso se reintentan sin límite).
    was_live: bool,
    closed: bool,
    /// Recordar la contraseña escrita en la pestaña.
    remember: bool,
    /// Contraseña para guardar cuando la sesión entre.
    pending_save: Option<String>,
    copilot: Option<Entity<crate::ai_copilot::Copilot>>,
    /// Login estilo terminal (`login as:` / `password:`) cuando falta usuario o contraseña.
    login_step: LoginStep,
    login_buf: String,
    /// El usuario se escribió en la terminal (Esc vuelve a pedirlo).
    user_editable: bool,
    services_open: bool,
    services_loading: bool,
    services: Vec<crate::service_proxy::ServiceItem>,
    services_status: String,
    services_needs_pw: bool,
    services_busy: bool,
    /// Popup abierto desde la barra: "clip", "info" o "svcadd".
    ssh_pop: Option<&'static str>,
    add_svc: Option<crate::session_info::AddServiceForm>,
    /// Bytes que llegaron de las consolas y que se mandaron (para Info).
    rx_bytes: u64,
    tx_bytes: Cell<u64>,
    /// Desde cuándo está conectada (no se reinicia con las reconexiones).
    live_since: Option<Instant>,
    /// Barra de acciones flotante: fijada, última vez que se usó (se esconde sola a los 3 s)
    /// y si ya hay un redibujo programado para esconderla.
    bar_pinned: bool,
    bar_seen: Instant,
    bar_hide_armed: bool,
    /// Ventana del explorador de archivos (SFTP) de este servidor.
    files_win: Option<WindowHandle<crate::file_browser::FileBrowser>>,
}

impl SshTerm {
    pub fn new(launch: SshLaunch, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (tx, _) = mpsc::unbounded_channel();
        let cmd_tx: CmdTx = Arc::new(Mutex::new(tx));
        let focus = cx.focus_handle();
        let mut launch = launch;
        // `persist_key` puede traer varias claves separadas por coma: la primera es la consola
        // principal y las demás, las subpestañas que estaban abiertas.
        let mut keys: Vec<String> = launch
            .persist_key
            .as_deref()
            .unwrap_or("")
            .split(',')
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty())
            .collect();
        if keys.is_empty() {
            // Pestaña nueva: si este usuario dejó algo abierto en el servidor, vuelve a eso.
            launch.persist.adopt = launch.command.is_none() && !launch.persist.owner.is_empty();
            keys.push(new_persist_key());
        }
        launch.persist_key = keys.first().cloned();
        let panes: Vec<Pane> =
            keys.into_iter().enumerate().map(|(i, k)| Pane::new(i as u32, k, cmd_tx.clone(), 100, 30)).collect();
        let next_pane = panes.len() as u32;
        let initial_services = launch.initial_services.clone();
        // Un reloj por pestaña: avisos por silencio y foco informado a los programas.
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            if this.update(cx, |this, cx| this.tick(cx)).is_err() {
                break;
            }
        })
        .detach();
        let mut s = Self {
            launch,
            phase: Phase::Login,
            status: String::new(),
            panes,
            active: 0,
            next_pane,
            cmd_tx,
            shown: true,
            toast: None,
            uploading: 0,
            want_attention: false,
            close_ask: None,
            live_tx: None,
            cols: 100,
            rows: 30,
            cell_w: 8.4,
            bounds: Rc::new(Cell::new(Bounds::default())),
            focus,
            selecting: false,
            want_focus: false,
            last_password: None,
            retries: 0,
            reconnecting: None,
            was_live: false,
            closed: false,
            remember: false,
            pending_save: None,
            copilot: None,
            login_step: LoginStep::Password,
            login_buf: String::new(),
            user_editable: false,
            services_open: false,
            services_loading: false,
            services: initial_services,
            services_status: String::new(),
            services_needs_pw: false,
            services_busy: false,
            ssh_pop: None,
            add_svc: None,
            rx_bytes: 0,
            tx_bytes: Cell::new(0),
            live_since: None,
            bar_pinned: false,
            bar_seen: Instant::now(),
            bar_hide_armed: false,
            files_win: None,
        };
        s.want_focus = true;
        if s.launch.user.trim().is_empty() {
            // Sin usuario: la terminal lo pide como un `login:` (y después la contraseña).
            s.launch.user.clear();
            s.user_editable = true;
            s.login_step = LoginStep::User;
            s.launch.password = None;
        }
        s.remember = s.launch.remember;
        if let Some(pw) = s.launch.password.take() {
            // Contraseña guardada o escrita en el diálogo: conectar directo.
            if s.launch.remember {
                s.pending_save = Some(pw.clone());
            }
            s.start(Some(pw), cx);
        } else if !s.user_editable && default_key_path().is_some() {
            // Si hay una llave SSH en el equipo, probar directo sin pedir contraseña.
            s.start(None, cx);
        }
        if s.launch.client.is_some() && (s.launch.direct_addr.is_none() || s.launch.pve_guest.is_some()) {
            s.load_services(cx);
        }
        s
    }

    fn service_target_key(&self) -> String {
        if let Some((e, v)) = self.launch.pve_guest {
            return crate::proxmox_services::tunnel_key(e, v);
        }
        if self.launch.direct_addr.is_some() {
            format!("ssh:{}", self.launch.device_id)
        } else {
            format!("dev:{}", self.launch.device_id)
        }
    }

    fn service_popup_target(&self) -> crate::service_proxy::ServicePopupTarget {
        if self.launch.direct_addr.is_some() {
            crate::service_proxy::ServicePopupTarget::DirectSsh {
                id: self.launch.device_id,
                name: self.launch.hostname.clone(),
            }
        } else {
            crate::service_proxy::ServicePopupTarget::Device {
                device_id: self.launch.device_id,
                hostname: self.launch.hostname.clone(),
                online: true,
            }
        }
    }

    fn load_services(&mut self, cx: &mut Context<Self>) {
        // VM/contenedor de Proxmox: sus servicios están guardados en esta PC.
        if let Some((e, v)) = self.launch.pve_guest {
            let Some(client) = self.launch.client.clone() else { return };
            self.services_loading = true;
            // Diferido: esto se llama mientras la ventana principal se está actualizando.
            cx.spawn(async move |this, cx| {
                let list = cx.update(|cx| client.upgrade().map(|c| c.read(cx).pve_guest_services(e, v)).unwrap_or_default());
                let _ = this.update(cx, |this, cx| {
                    this.services = list;
                    this.services_loading = false;
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        if self.launch.direct_addr.is_some() {
            let Some(client) = self.launch.client.clone() else { return };
            let id = self.launch.device_id;
            self.services_loading = true;
            cx.spawn(async move |this, cx| {
                let list = cx.update(|cx| {
                    client
                        .upgrade()
                        .and_then(|c| {
                            c.read(cx)
                                .cfg
                                .direct_ssh
                                .iter()
                                .find(|e| e.id == id)
                                .map(|e| e.services.iter().map(crate::service_proxy::ServiceItem::from).collect::<Vec<_>>())
                        })
                        .unwrap_or_default()
                });
                let _ = this.update(cx, |this, cx| {
                    this.services = list;
                    this.services_loading = false;
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        if self.launch.auth_token.is_empty() || !self.launch.server_url.starts_with("http") {
            return;
        }
        self.services_loading = true;
        let base = self.launch.server_url.clone();
        let tok = self.launch.auth_token.clone();
        let did = self.launch.device_id;
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { crate::service_proxy::fetch_device_services_blocking(&base, &tok, did) })
                .await;
            this.update(cx, |this, cx| {
                this.services_loading = false;
                match res {
                    Ok(list) => {
                        this.services = list;
                    }
                    Err(e) => {
                        this.services_status = format!("No se pudieron cargar los servicios: {e}");
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn launch_proxy_service(&mut self, svc: crate::service_proxy::ServiceItem, cx: &mut Context<Self>) {
        let Some(client_weak) = self.launch.client.clone() else { return };
        self.services_busy = true;
        self.services_needs_pw = false;
        self.services_status = format!("Abriendo {}…", svc.name);
        let item = crate::service_proxy::PendingLaunch {
            service_id: svc.id,
            name: svc.name.clone(),
            scheme: svc.scheme.clone(),
            remote_host: svc.remote_host.clone(),
            remote_port: svc.remote_port,
            path: svc.path.clone(),
        };
        let weak = cx.entity().downgrade();
        let on_done: Box<dyn FnOnce(Result<String, (bool, String)>, &mut App)> = Box::new(move |res, cx| {
            let _ = weak.update(cx, |this, cx| {
                this.services_busy = false;
                match res {
                    Ok(msg) => {
                        this.services_needs_pw = false;
                        this.services_status = msg;
                    }
                    Err((need_pw, msg)) => {
                        this.services_needs_pw = need_pw;
                        this.services_status = msg;
                    }
                }
                cx.notify();
            });
        });
        let pve_guest = self.launch.pve_guest;
        let is_direct = self.launch.direct_addr.is_some();
        let did = self.launch.device_id;
        let host = self.launch.hostname.clone();
        let user = Some(self.launch.user.clone()).filter(|s| !s.trim().is_empty());
        let pw = self.last_password.clone();
        let dev_pw = self.launch.device_password.clone();
        cx.spawn(async move |_, cx| {
            let _ = cx.update(|cx| {
                let Some(client) = client_weak.upgrade() else { return };
                client.update(cx, |c, cx| {
                    if let Some((e, v)) = pve_guest {
                        c.quick_launch_pve_service(e, v, host, item, on_done, cx);
                    } else if is_direct {
                        c.quick_launch_direct_ssh_service(did, host, item, user, pw, on_done, cx);
                    } else {
                        c.quick_launch_device_service(did, host, item, dev_pw, on_done, cx);
                    }
                });
            });
        })
        .detach();
        cx.notify();
    }

    /// Subpestañas: una por consola abierta en este equipo, con el punto de aviso.
    fn render_panes_strip(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let mut strip = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .h(px(Self::STRIP_H))
            .px(px(8.))
            .bg(rgb(0x0B0E14))
            .border_b_1()
            .border_color(rgb(0x1E2430));
        for (i, pane) in self.panes.iter().enumerate() {
            let on = i == self.active;
            let label = if pane.title.is_empty() { format!("Consola {}", i + 1) } else { format!("{} · {}", i + 1, pane.title) };
            let tip_text = if pane.attention {
                pane.alert_msg.clone()
            } else {
                pane.agent.map(|a| format!("{a} · Ctrl+RePág / Ctrl+AvPág para cambiar")).unwrap_or_else(|| "Ctrl+RePág / Ctrl+AvPág para cambiar".into())
            };
            strip = strip.child(
                div()
                    .id(SharedString::from(format!("ssh-pane-{}", pane.id)))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h(px(24.))
                    .max_w(px(220.))
                    .pl(px(9.))
                    .pr(px(3.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .text_xs()
                    .bg(rgb(if on { 0x1A2130 } else { 0x0F131B }))
                    .border_1()
                    .border_color(rgb(if on { p.accent } else { 0x1E2430 }))
                    .text_color(rgb(if on { 0xE9ECF2 } else { 0x8C95A8 }))
                    .hover(|s| s.text_color(rgb(0xE9ECF2)))
                    .tooltip(tip(tip_text))
                    .on_click(cx.listener(move |this, _, _, cx| this.select_pane(i, cx)))
                    .child(Icon::new(if pane.agent.is_some() { IconName::Bot } else { IconName::SquareTerminal }).size(px(12.)))
                    .child(div().min_w_0().truncate().child(label))
                    .when(pane.attention, |d| d.child(div().flex_none().size(px(8.)).rounded_full().bg(rgb(p.warning))))
                    .child(
                        div()
                            .id(SharedString::from(format!("ssh-pane-x-{}", pane.id)))
                            .flex_none()
                            .p(px(2.))
                            .rounded(px(4.))
                            .hover(|s| s.bg(rgb(0x2A3142)))
                            .tooltip(tip("Cerrar esta consola (Ctrl+Shift+W)"))
                            .child(Icon::new(IconName::X).size(px(11.)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.close_pane(i, cx);
                            })),
                    ),
            );
        }
        strip.child(
            icon_btn_sm("ssh-new-pane-strip", IconName::Plus, "Otra consola en este equipo (Ctrl+Shift+T)", false, p)
                .on_click(cx.listener(|this, _, _, cx| this.add_pane(cx))),
        )
    }

    fn render_services_dropdown(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        if !self.services_open {
            return None;
        }
        let client_weak = self.launch.client.as_ref()?.clone();
        let active_list = crate::service_proxy::active_tunnels_for_key(&self.service_target_key());
        let target = self.service_popup_target();

        let mut rows = div().id("ssh-proxies-list").max_h(px(260.)).overflow_y_scroll().flex().flex_col().gap(px(5.));
        if self.services_loading && self.services.is_empty() {
            rows = rows.child(div().text_xs().text_color(rgb(p.muted)).py(px(6.)).child("Cargando servicios…"));
        } else if self.services.is_empty() {
            rows = rows.child(
                div()
                    .text_xs()
                    .text_color(rgb(p.muted))
                    .py(px(6.))
                    .child("Este equipo todavía no tiene servicios."),
            );
        } else {
            for (idx, svc) in self.services.clone().into_iter().enumerate() {
                let active = active_list
                    .iter()
                    .find(|(_, rh, rp, _)| *rh == svc.remote_host && *rp == svc.remote_port)
                    .cloned();
                let addr = if svc.scheme == "tcp" {
                    format!("tcp://{}:{}", svc.remote_host, svc.remote_port)
                } else {
                    format!("{}://{}:{}{}", svc.scheme, svc.remote_host, svc.remote_port, svc.path)
                };
                let sub = if let Some((_, _, _, ref url)) = active {
                    format!("Activo · {url}")
                } else {
                    addr
                };
                let is_on = active.is_some();
                let svc_click = svc.clone();
                let client_stop = client_weak.clone();
                rows = rows.child(
                    div()
                        .id(SharedString::from(format!("ssh-px-{idx}")))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(9.))
                        .py(px(6.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(if is_on { p.success } else { p.border }))
                        .bg(rgb(p.canvas))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(p.raised)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.launch_proxy_service(svc_click.clone(), cx);
                        }))
                        .child(if is_on {
                            div().flex_none().size(px(8.)).rounded_full().bg(rgb(p.success)).into_any_element()
                        } else {
                            Icon::new(IconName::Globe).size(px(14.)).text_color(rgb(p.accent)).into_any_element()
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().text_xs().font_semibold().truncate().text_color(rgb(p.text)).child(svc.name))
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .font_family(MONO)
                                        .truncate()
                                        .text_color(rgb(if is_on { p.success } else { p.muted }))
                                        .child(sub),
                                ),
                        )
                        .when_some(active, |d, (tid, _, _, _)| {
                            d.child(
                                icon_btn_sm(
                                    SharedString::from(format!("ssh-px-stop-{idx}")),
                                    IconName::X,
                                    "Cortar túnel",
                                    false,
                                    p,
                                )
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.stop_propagation();
                                    let stop_w = client_stop.clone();
                                    cx.spawn(async move |_, cx| {
                                        let _ = cx.update(|cx| {
                                            if let Some(c) = stop_w.upgrade() {
                                                c.update(cx, |c, cx| c.close_service_tunnel(tid, cx));
                                            }
                                        });
                                    })
                                    .detach();
                                    cx.notify();
                                })),
                            )
                        }),
                );
            }
        }

        let is_pve = self.launch.pve_guest.is_some();
        let target_pw = target.clone();
        let client_pw = client_weak.clone();
        let client_cfg = client_weak;
        let card = floating(p)
            .id("ssh-proxies-pop")
            .w(px(330.))
            .p(px(10.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .text_color(rgb(p.text))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(Icon::new(IconName::Globe).size(px(14.)).text_color(rgb(p.accent)))
                    .child(div().flex_1().text_xs().font_semibold().child("Servicios de este equipo"))
                    .child(
                        icon_btn_sm("ssh-proxies-ref", IconName::RefreshCw, "Actualizar lista", false, p).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.services_status.clear();
                                this.load_services(cx);
                            },
                        )),
                    )
                    .child(
                        icon_btn_sm("ssh-proxies-x", IconName::X, "Cerrar", false, p).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.services_open = false;
                                cx.notify();
                            },
                        )),
                    ),
            )
            .child(rows)
            .when(!self.services_status.is_empty(), |d| {
                d.child(div().text_xs().text_color(rgb(p.warning)).child(self.services_status.clone()))
            })
            .when(self.services_needs_pw, |d| {
                d.child(
                    ghost_btn("ssh-proxies-pw", Some(IconName::KeyRound), "Ingresar contraseña en AgentDesk", p).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.services_open = false;
                            let cw = client_pw.clone();
                            let tg = target_pw.clone();
                            cx.spawn(async move |_, cx| {
                                let _ = cx.update(|cx| {
                                    crate::service_proxy::focus_main_and_open_service_popup(&cw, tg, true, cx);
                                });
                            })
                            .detach();
                            cx.notify();
                        }),
                    ),
                )
            })
            .child(div().h(px(1.)).bg(rgb(p.border)))
            .child(
                ghost_btn("ssh-proxies-add", Some(IconName::Plus), "Agregar servicio", p).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.open_add_service(window, cx);
                        cx.notify();
                    },
                )),
            )
            // «Probar puerto» va por el equipo o el SSH guardado: no aplica a una VM de Proxmox.
            .when(!is_pve, |d| d.child(
                ghost_btn("ssh-proxies-cfg", Some(IconName::Settings2), "Probar puerto / configurar…", p).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.services_open = false;
                        let cw = client_cfg.clone();
                        let tg = target.clone();
                        cx.spawn(async move |_, cx| {
                            let _ = cx.update(|cx| {
                                crate::service_proxy::focus_main_and_open_service_popup(&cw, tg, false, cx);
                            });
                        })
                        .detach();
                        cx.notify();
                    }),
                ),
            ));

        Some(div().absolute().top(px(self.pop_top())).left_0().right_0().flex().justify_center().child(card))
    }

    /// Popups de la barra: portapapeles, Info y «Nuevo servicio».
    /// Altura de la tira de pestañas de consolas (la barra flotante va justo debajo).
    const STRIP_H: f32 = 30.;

    /// Dónde se abren los popups de la barra: debajo de ella.
    fn pop_top(&self) -> f32 {
        if self.phase == Phase::Live { Self::STRIP_H + 48. } else { 48. }
    }

    /// Muestra la barra flotante; se vuelve a esconder sola a los 3 s sin usarla.
    fn show_bar(&mut self, cx: &mut Context<Self>) {
        self.bar_seen = Instant::now();
        cx.notify();
    }

    fn render_bar_pop(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        use crate::session_info::{fmt_bytes, fmt_elapsed, spaced_code, InfoRow, InfoStat};
        let p = DARK;
        let pop = self.ssh_pop?;
        let card: AnyElement = match pop {
            "clip" => floating(p)
                .id("ssh-clip-pop")
                .occlude()
                .w(px(300.))
                .p(px(6.))
                .flex()
                .flex_col()
                .text_color(rgb(p.text))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(menu_item("ssh-copy", IconName::Copy, "Copiar selección", Some("selec.".into()), false, p).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.ssh_pop = None;
                        this.copy_selection(cx);
                        cx.notify();
                    }),
                ))
                .child(
                    menu_item("ssh-paste", IconName::ClipboardPaste, "Pegar texto o imagen", Some("Ctrl+Shift+V".into()), false, p)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.ssh_pop = None;
                            this.paste(cx);
                            window.focus(&this.focus, cx);
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .px(px(10.))
                        .py(px(6.))
                        .text_xs()
                        .text_color(rgb(p.faint))
                        .child("Seleccionar con el mouse ya copia. Arrastrá archivos o capturas a la consola para subirlos."),
                )
                .into_any_element(),
            "svcadd" => {
                let form = self.add_svc.as_ref()?;
                floating(p)
                    .id("ssh-svc-add")
                    .occlude()
                    .w(px(400.))
                    .p(px(14.))
                    .text_color(rgb(p.text))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(crate::session_info::add_service_card(
                        form,
                        p,
                        Box::new(cx.listener(|this, _, _, cx| this.save_added_service(cx))),
                        Box::new(cx.listener(|this, _, _, cx| {
                            this.ssh_pop = None;
                            cx.notify();
                        })),
                    ))
                    .into_any_element()
            }
            _ => {
                let direct = self.launch.direct_addr.is_some();
                let tx = self.tx_bytes.get();
                let rx = self.rx_bytes;
                let dev = if direct {
                    None
                } else {
                    crate::session_info::device_details(&self.launch.client, Some(self.launch.device_id), cx)
                };
                let addr = if direct {
                    self.launch.direct_addr.clone().unwrap_or_default()
                } else {
                    String::new()
                };
                let lan = dev.as_ref().map(|d| d.lan_ips.join(", ")).unwrap_or_default();
                let id = if direct { String::new() } else { spaced_code(&self.launch.public_code) };
                let consoles = format!("{} abierta{}", self.panes.len(), if self.panes.len() == 1 { "" } else { "s" });
                let rows = vec![
                    InfoRow::copy(IconName::Hash, "ID", id),
                    InfoRow::copy(IconName::Network, "IP LAN", lan),
                    InfoRow::copy(IconName::Server, "Dirección", addr),
                    InfoRow::copy(IconName::User, "Usuario", self.launch.user.clone()),
                    InfoRow::new(IconName::ArrowUpDown, "Tráfico", format!("↓ {} · ↑ {}", fmt_bytes(rx), fmt_bytes(tx))),
                    InfoRow::new(
                        IconName::ShieldCheck,
                        "Ruta",
                        if direct { "SSH directo".to_string() } else { "SSH por AgentDesk · cifrado E2EE".to_string() },
                    ),
                    InfoRow::fingerprint(IconName::KeyRound, "Huella", self.launch.known_fingerprint.clone()),
                    InfoRow::new(IconName::SquareTerminal, "Consolas", consoles),
                    InfoRow::new(
                        IconName::Cpu,
                        "Equipo",
                        dev.as_ref()
                            .map(|d| if d.agent_version.is_empty() { d.os.clone() } else { format!("{} · agente {}", d.os, d.agent_version) })
                            .unwrap_or_default(),
                    ),
                ];
                let stats = vec![
                    InfoStat {
                        value: self.live_since.map(|t| fmt_elapsed(t.elapsed())).unwrap_or_else(|| "—".into()),
                        label: "Conectado",
                        color: None,
                    },
                    InfoStat { value: fmt_bytes(rx + tx), label: "Consumido", color: None },
                    InfoStat {
                        value: match &self.phase {
                            Phase::Live => "En línea".into(),
                            Phase::Ended(_) => "Cortada".into(),
                            _ => "Conectando".into(),
                        },
                        label: "Estado",
                        color: Some(if self.phase == Phase::Live { p.success } else { p.warning }),
                    },
                ];
                let title: SharedString = if self.launch.user.is_empty() {
                    self.launch.hostname.clone().into()
                } else {
                    format!("{}@{}", self.launch.user, self.launch.hostname).into()
                };
                crate::session_info::info_card(
                    title,
                    None,
                    stats,
                    rows,
                    p,
                    Box::new(cx.listener(|this, _, _, cx| {
                        this.ssh_pop = None;
                        cx.notify();
                    })),
                )
                .into_any_element()
            }
        };
        Some(div().absolute().top(px(self.pop_top())).left_0().right_0().flex().justify_center().child(card))
    }

    fn open_add_service(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.add_svc.is_none() {
            self.add_svc = Some(crate::session_info::AddServiceForm::new(window, cx));
        }
        if let Some(f) = self.add_svc.as_mut() {
            f.status.clear();
            f.busy = false;
        }
        self.services_open = false;
        self.ssh_pop = Some("svcadd");
    }

    fn save_added_service(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.add_svc.as_mut() else { return };
        if form.busy {
            return;
        }
        form.busy = true;
        form.status.clear();
        // VM/contenedor de Proxmox: se guarda en esta PC, en la VM (no en el nodo).
        if let Some((e, v)) = self.launch.pve_guest {
            let (name, scheme, host, port, path) = form.values(cx);
            let res = crate::service_proxy::normalize_service_inputs(&name, &scheme, &host, &port, &path).and_then(
                |(name, scheme, remote_host, remote_port, path)| {
                    let entry = crate::config::LocalServiceEntry { id: Uuid::new_v4(), name, scheme, remote_host, remote_port, path };
                    let item = crate::service_proxy::ServiceItem::from(&entry);
                    let client = self.launch.client.as_ref().and_then(|w| w.upgrade()).ok_or_else(|| "No se encontró la ventana principal de AgentDesk.".to_string())?;
                    client.update(cx, |c, cx| c.save_pve_service(e, v, entry, cx))?;
                    Ok(item)
                },
            );
            match res {
                Ok(svc) => {
                    self.add_svc = None;
                    self.ssh_pop = None;
                    self.services.push(svc.clone());
                    self.launch_proxy_service(svc, cx);
                }
                Err(err) => {
                    if let Some(f) = self.add_svc.as_mut() {
                        f.busy = false;
                        f.status = err;
                    }
                }
            }
            cx.notify();
            return;
        }
        let target = self.service_popup_target();
        let task = crate::session_info::save_new_service(
            &target,
            self.launch.client.clone(),
            self.launch.server_url.clone(),
            self.launch.auth_token.clone(),
            self.add_svc.as_ref().unwrap(),
            cx,
        );
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok(svc) => {
                        this.add_svc = None;
                        this.ssh_pop = None;
                        this.services.push(svc.clone());
                        this.launch_proxy_service(svc, cx);
                    }
                    Err(e) => {
                        if let Some(f) = this.add_svc.as_mut() {
                            f.busy = false;
                            f.status = e;
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn label(&self) -> String {
        let name = if self.launch.tab_label.trim().is_empty() { &self.launch.hostname } else { &self.launch.tab_label };
        if self.launch.command.is_some() {
            // Terminal de un contenedor de Proxmox (`pct enter`) o consola serie de una VM.
            return format!("{name} (terminal)");
        }
        format!("{name} (SSH)")
    }
    pub fn is_live(&self) -> bool {
        self.phase == Phase::Live
    }
    pub fn is_closed(&self) -> bool {
        self.closed
    }
    pub fn palette(&self) -> Palette {
        if self.launch.dark { DARK } else { LIGHT }
    }
    /// Lo que se ve en la terminal, para la miniatura de la barra de tareas (Windows): un
    /// número que cambia cuando cambia el contenido, el color de fondo y cada fila como
    /// tramos (texto, letra, fondo, negrita). `None` si todavía no hay terminal.
    pub fn thumb_rows(&self) -> Option<(u64, u32, Vec<Vec<(String, u32, u32, bool)>>)> {
        use std::hash::{Hash, Hasher};
        if self.phase != Phase::Live {
            return None;
        }
        let content = self.panes[self.active].term.renderable_content();
        let off = content.display_offset as i32;
        let mut rows: Vec<Vec<(String, u32, u32, bool)>> = vec![Vec::new(); self.rows];
        for cell in content.display_iter {
            let row = cell.point.line.0 + off;
            if row < 0 || row as usize >= self.rows || cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            let mut fg = color(cell.fg, true);
            let mut bg = color(cell.bg, false);
            if cell.flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            let ch = if cell.flags.contains(Flags::HIDDEN) || cell.c == '\0' { ' ' } else { cell.c };
            let bold = cell.flags.contains(Flags::BOLD);
            let runs = &mut rows[row as usize];
            match runs.last_mut() {
                Some(r) if r.1 == fg && r.2 == bg && r.3 == bold => r.0.push(ch),
                _ => runs.push((ch.to_string(), fg, bg, bold)),
            }
        }
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        rows.hash(&mut hasher);
        Some((hasher.finish(), BG, rows))
    }
    /// Cierra la pestaña y termina en el servidor las sesiones persistentes `kill`; las demás
    /// quedan abiertas para volver.
    fn finish_with(&mut self, kill: Vec<String>) {
        if let Some(tx) = &self.live_tx {
            let _ = tx.send(Cmd::Close(kill));
        }
        self.close_ask = None;
        self.closed = true;
    }
    /// Cierra la pestaña y termina todas sus sesiones, sin preguntar.
    pub fn finish(&mut self) {
        if self.closed {
            return;
        }
        self.finish_with(self.panes.iter().map(|p| p.key.clone()).collect());
    }

    /// ¿Conectada y con sesiones que pueden quedar abiertas en el servidor?
    fn can_probe(&self) -> bool {
        self.phase == Phase::Live && self.reconnecting.is_none() && self.live_tx.is_some() && self.launch.command.is_none()
    }

    /// Cerrar la pestaña: si no hay nada corriendo se cierra sola (y termina la sesión del
    /// servidor); si hay algo, pregunta si dejarlo abierto. Devuelve `true` si ya se cerró.
    pub fn request_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.closed {
            return true;
        }
        if self.can_probe() {
            self.check_close(CloseWhat::Tab, cx);
            return false;
        }
        if self.launch.command.is_some() {
            self.finish();
        } else {
            // Sin conexión no se puede saber qué quedó corriendo: no se toca, y la próxima vez
            // se vuelve a esa sesión.
            self.finish_with(Vec::new());
        }
        true
    }

    /// Se pidió cerrar y todavía se está revisando o preguntando.
    pub fn is_closing(&self) -> bool {
        self.close_ask.is_some() && self.can_probe()
    }

    /// Está mostrando la pregunta de cierre.
    pub fn is_asking(&self) -> bool {
        self.is_closing() && matches!(self.close_ask, Some(CloseAsk::Ask(..)))
    }

    pub fn cancel_close(&mut self, cx: &mut Context<Self>) {
        self.close_ask = None;
        self.want_focus = true;
        cx.notify();
    }

    /// Pregunta al servidor qué hay corriendo en lo que se quiere cerrar.
    fn check_close(&mut self, what: CloseWhat, cx: &mut Context<Self>) {
        if self.close_ask.is_some() {
            return;
        }
        let Some(tx) = self.live_tx.clone() else { return };
        let keys = self.panes.iter().filter(|p| what == CloseWhat::Tab || what == CloseWhat::Pane(p.id)).map(|p| p.key.clone()).collect();
        self.close_ask = Some(CloseAsk::Checking(what));
        self.show_toast("Revisando si hay algo corriendo…", false, cx);
        let (rtx, rrx) = tokio::sync::oneshot::channel();
        let _ = tx.send(Cmd::Probe(keys, rtx));
        let wait = crate::host::runtime().spawn(async move { tokio::time::timeout(Duration::from_secs(4), rrx).await });
        cx.spawn(async move |this, cx| {
            // Sin respuesta (demora, corte o respuesta incompleta) = no se sabe: se pregunta.
            let running = wait.await.ok().and_then(|r| r.ok()).and_then(|r| r.ok()).flatten();
            let _ = this.update(cx, |this, cx| {
                if matches!(this.close_ask, Some(CloseAsk::Checking(w)) if w == what) {
                    this.on_probe(what, running, cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn on_probe(&mut self, what: CloseWhat, running: Option<crate::ssh_persist::Running>, cx: &mut Context<Self>) {
        self.toast = None;
        if !self.can_probe() {
            // Se cortó mientras se revisaba: la sesión del servidor no se toca.
            match what {
                CloseWhat::Tab => self.finish_with(Vec::new()),
                CloseWhat::Pane(_) => self.close_ask = None,
            }
            cx.notify();
            return;
        }
        let busy = running.map(|r| {
            self.panes
                .iter()
                .filter(|p| what == CloseWhat::Tab || what == CloseWhat::Pane(p.id))
                .filter_map(|p| r.get(&tmux_session(&p.key)).filter(|v| !v.is_empty()).map(|v| (p.id, v.join(", "))))
                .collect::<Vec<_>>()
        });
        if busy.as_ref().is_some_and(|b| b.is_empty()) {
            self.resolve_close(what, &[], cx);
            return;
        }
        self.close_ask = Some(CloseAsk::Ask(what, busy));
        self.want_focus = true;
        cx.notify();
    }

    /// Respuesta a la pregunta: dejar abierto lo que está corriendo, o terminar todo.
    fn answer_close(&mut self, keep: bool, cx: &mut Context<Self>) {
        let Some(CloseAsk::Ask(what, busy)) = self.close_ask.take() else { return };
        let keep: Vec<u32> = match (keep, busy) {
            (false, _) => Vec::new(),
            // Las consolas sin nada corriendo se cierran igual.
            (true, Some(b)) => b.into_iter().map(|(id, _)| id).collect(),
            (true, None) => self.panes.iter().map(|p| p.id).collect(),
        };
        self.resolve_close(what, &keep, cx);
    }

    /// Cierra; las consolas `keep` siguen abiertas en el servidor y las demás terminan.
    fn resolve_close(&mut self, what: CloseWhat, keep: &[u32], cx: &mut Context<Self>) {
        self.close_ask = None;
        match what {
            CloseWhat::Tab => {
                let kill = self.panes.iter().filter(|p| !keep.contains(&p.id)).map(|p| p.key.clone()).collect();
                self.finish_with(kill);
            }
            CloseWhat::Pane(id) => self.drop_pane(id, !keep.contains(&id), cx),
        }
        cx.notify();
    }

    /// La pregunta al cerrar con algo corriendo.
    fn render_close_ask(&self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        if !self.is_asking() {
            return None;
        }
        let Some(CloseAsk::Ask(what, busy)) = &self.close_ask else { return None };
        let user = &self.launch.user;
        let host = &self.launch.hostname;
        let mut list = div().flex().flex_col().gap(px(4.));
        for (id, progs) in busy.iter().flatten() {
            let n = self.panes.iter().position(|x| x.id == *id).unwrap_or(0) + 1;
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .child(Icon::new(IconName::SquareTerminal).size(px(13.)).text_color(rgb(p.accent)))
                    .when(self.panes.len() > 1, |d| d.child(div().flex_none().text_color(rgb(p.muted)).child(format!("Consola {n}"))))
                    .child(div().min_w_0().truncate().font_family(MONO).child(progs.clone())),
            );
        }
        let title = if busy.is_some() { "Hay algo corriendo. ¿Dejás la sesión abierta?" } else { "¿Dejás la sesión abierta?" };
        let mut text = String::new();
        if busy.is_none() {
            text.push_str("El servidor no contestó si hay algo corriendo. ");
        }
        text.push_str(&format!("Si la dejás abierta, sigue en {host} y la próxima vez que te conectes como {user} volvés al mismo lugar."));
        if *what == CloseWhat::Tab && busy.as_ref().is_some_and(|b| b.len() < self.panes.len()) {
            text.push_str(" Las consolas sin nada corriendo se cierran.");
        }
        Some(
            div().absolute().inset_0().occlude().flex().items_center().justify_center().bg(rgba(0x090B0ECC)).child(
                floating(p)
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .w(px(480.))
                    .p(px(20.))
                    .text_color(rgb(p.text))
                    .child(div().text_sm().font_semibold().child(title))
                    .child(list)
                    .child(div().text_xs().text_color(rgb(p.muted)).child(text))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                ghost_btn("ssh-close-cancel", None, "Cancelar", p)
                                    .on_click(cx.listener(|this, _, _, cx| this.cancel_close(cx))),
                            )
                            .child(
                                ghost_btn("ssh-close-kill", Some(IconName::X), "Terminar y cerrar", p)
                                    .on_click(cx.listener(|this, _, _, cx| this.answer_close(false, cx))),
                            )
                            .child(
                                primary_btn("ssh-close-keep", Some(IconName::Unlink), "Dejar abierta", p)
                                    .on_click(cx.listener(|this, _, _, cx| this.answer_close(true, cx))),
                            ),
                    ),
            ),
        )
    }

    /// Lo necesario para volver a abrir esta pestaña al reiniciar el cliente.
    pub fn saved(&self) -> Option<crate::session_restore::SavedTab> {
        if self.closed
            || matches!(self.phase, Phase::Ended(_))
            || self.launch.server_url.starts_with("tcp://")
            || self.launch.command.is_some()
        {
            return None;
        }
        // Las claves de todas las subpestañas, separadas por coma (la primera es la principal).
        let key = self.panes.iter().map(|p| p.key.as_str()).collect::<Vec<_>>().join(",");
        let owner = self.launch.persist.owner.clone();
        Some(if self.launch.direct_addr.is_some() {
            crate::session_restore::SavedTab::DirectSsh { entry_id: self.launch.device_id, user: self.launch.user.clone(), persist_key: key, owner }
        } else {
            crate::session_restore::SavedTab::Ssh { device_id: self.launch.device_id, user: self.launch.user.clone(), persist_key: key, owner }
        })
    }

    /// Espera antes del reintento `n` (1, 2, 4, 8, 15 y después cada 30 s).
    /// Guarda (cifrada, solo en esta PC) la contraseña de acceso que se escribió y entró bien:
    /// la próxima vez se usa sola.
    fn save_device_password(&self, cx: &mut Context<Self>) {
        let (Some(pw), Some(client)) = (self.launch.device_password.clone(), self.launch.client.clone()) else { return };
        let did = self.launch.device_id;
        cx.defer(move |cx| {
            if let Some(c) = client.upgrade() {
                c.update(cx, |c, _| {
                    c.cfg.set_device_password(did, Some(&pw));
                    let _ = c.cfg.save(&c.config_path);
                });
            }
        });
    }

    fn backoff(n: u32) -> Duration {
        Duration::from_secs([1, 2, 4, 8, 15, 30][(n.saturating_sub(1) as usize).min(5)])
    }

    /// Programa un reintento (los cortes después de haber entrado se reintentan sin límite).
    fn schedule_retry(&mut self, e: String, cx: &mut Context<Self>) {
        if self.closed {
            return;
        }
        self.retries += 1;
        let wait = Self::backoff(self.retries);
        if self.was_live && self.phase == Phase::Live {
            self.reconnecting = Some(format!(
                "Se cortó la conexión ({e}). Reconectando en {} s… (intento {})",
                wait.as_secs(),
                self.retries
            ));
        } else {
            self.phase = Phase::Connecting;
            self.status = format!("Se cortó la conexión ({e}). Reconectando…");
        }
        let pw = self.last_password.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| {
                if !this.closed && this.live_tx.is_none() {
                    this.start(pw, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn start(&mut self, password: Option<String>, cx: &mut Context<Self>) {
        if password.is_some() {
            self.last_password = password.clone();
        }
        // Cada intento usa un canal de comandos nuevo; la terminal (y su historial) sigue.
        let (tx, rx) = mpsc::unbounded_channel();
        *self.cmd_tx.lock().unwrap() = tx.clone();
        self.live_tx = Some(tx);
        if self.was_live && self.phase == Phase::Live {
            // Se sigue viendo la pantalla de antes con el aviso de reconexión.
            self.reconnecting = Some(format!("Reconectando… (intento {})", self.retries.max(1)));
        } else {
            self.phase = Phase::Connecting;
            self.status = "Abriendo el túnel…".into();
        }
        cx.notify();
        let (ev_tx, mut ev_rx) = mpsc::unbounded_channel::<Ev>();
        let l = self.launch.clone();
        let (cols, rows) = (self.cols as u32, self.rows as u32);
        let panes: Vec<(u32, String)> = self.panes.iter().map(|p| (p.id, p.key.clone())).collect();
        crate::host::runtime().spawn(async move {
            let res = run_ssh(l, password, panes, cols, rows, rx, ev_tx.clone()).await;
            let _ = ev_tx.send(match res {
                Ok(()) => Ev::Closed("La sesión SSH terminó.".into()),
                Err(SshErr::Auth(e)) => Ev::AuthFailed(e),
                Err(SshErr::Lost(e)) => Ev::Lost(e),
                Err(SshErr::Fatal(e)) => Ev::Fatal(e),
                Err(SshErr::NeedDevicePassword(e)) => Ev::NeedDevicePassword(e),
                Err(SshErr::Other(e)) => Ev::Closed(e),
            });
        });
        let mine = self.live_tx.clone();
        cx.spawn(async move |this, cx| {
            while let Some(ev) = ev_rx.recv().await {
                let alive = this
                    .update(cx, |this, cx| {
                        // Eventos de un intento viejo (ya reemplazado) no cuentan.
                        let current = match (&this.live_tx, &mine) {
                            (Some(a), Some(b)) => a.same_channel(b),
                            _ => false,
                        };
                        if !current {
                            return;
                        }
                        match ev {
                            Ev::Status(s) => {
                                if this.reconnecting.is_some() {
                                    this.reconnecting = Some(s);
                                } else {
                                    this.status = s;
                                }
                            }
                            Ev::Connected => {
                                if let (Some(pw), Some(cb)) = (this.pending_save.take(), this.launch.on_password_ok.clone()) {
                                    cb(this.launch.user.clone(), pw);
                                }
                                if std::mem::take(&mut this.launch.save_device_password) {
                                    this.save_device_password(cx);
                                }
                                this.retries = 0;
                                this.reconnecting = None;
                                this.was_live = true;
                                this.launch.persist.adopt = false;
                                this.phase = Phase::Live;
                                this.live_since.get_or_insert_with(Instant::now);
                                this.bar_seen = Instant::now();
                                this.want_focus = true;
                                this.status.clear();
                                if std::mem::take(&mut this.launch.open_files) {
                                    this.open_files(cx);
                                }
                            }
                            Ev::Adopted(list) => {
                                this.adopt(list);
                                let n = this.panes.len();
                                let msg = if n == 1 {
                                    "Volviste a la sesión que habías dejado abierta".to_string()
                                } else {
                                    format!("Volviste a las {n} consolas que habías dejado abiertas")
                                };
                                this.show_toast(&msg, false, cx);
                            }
                            Ev::Data(id, d) => {
                                this.rx_bytes += d.len() as u64;
                                this.on_output(id, &d, cx)
                            }
                            Ev::PaneEnded(id, why) => this.on_pane_ended(id, why),
                            Ev::NeedDevicePassword(e) => {
                                this.reconnecting = None;
                                this.launch.device_password = None;
                                this.launch.save_device_password = false;
                                this.login_step = LoginStep::DevicePassword;
                                this.login_buf.clear();
                                this.want_focus = true;
                                this.phase = Phase::Login;
                                this.live_tx = None;
                                this.status = e;
                            }
                            Ev::AuthFailed(e) => {
                                this.reconnecting = None;
                                this.pending_save = None;
                                this.login_step = LoginStep::Password;
                                this.login_buf.clear();
                                this.want_focus = true;
                                this.phase = Phase::Login;
                                this.live_tx = None;
                                this.status = e;
                            }
                            Ev::Lost(e) => {
                                this.live_tx = None;
                                if !this.closed && (this.was_live || this.retries < 6) {
                                    this.schedule_retry(e, cx);
                                } else {
                                    this.reconnecting = None;
                                    this.phase = Phase::Ended(format!("Se cortó la conexión: {e}"));
                                }
                            }
                            Ev::Closed(e) if this.reconnecting.is_some() && !this.closed => {
                                // Reconectando: no llegar al túnel (agente reiniciándose, sin red)
                                // es otro corte más; se sigue intentando.
                                this.live_tx = None;
                                this.schedule_retry(e, cx);
                            }
                            Ev::Closed(e) | Ev::Fatal(e) => {
                                this.live_tx = None;
                                this.reconnecting = None;
                                if this.phase != Phase::Login {
                                    this.phase = Phase::Ended(e);
                                }
                            }
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        })
        .detach();
    }

    /// Abre (o trae al frente) el explorador de dos paneles contra este servidor: usa la
    /// misma conexión SSH (canal SFTP), así no pide de nuevo usuario ni contraseña.
    fn open_files(&mut self, cx: &mut Context<Self>) {
        use crate::file_browser::{FileBrowser, FsCmd, TransferBook};
        if let Some(h) = self.files_win.as_ref() {
            if h.update(cx, |_, window, _| window.activate_window()).is_ok() {
                return;
            }
        }
        let sender = self.cmd_tx.clone();
        let opener: crate::sftp_files::Opener = Arc::new(move || {
            let (tx, rx) = tokio::sync::oneshot::channel();
            let _ = sender.lock().unwrap().send(Cmd::OpenSftp(tx));
            Box::pin(async move { rx.await.unwrap_or_else(|_| Err("La sesión SSH no está conectada (esperá a que se reconecte)".into())) })
        });
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel::<FsCmd>();
        let (ev_tx, ev_rx) = std::sync::mpsc::channel();
        crate::host::runtime().spawn(crate::sftp_files::run(opener, cmd_rx, ev_tx));
        let label = if self.launch.user.is_empty() {
            self.launch.hostname.clone()
        } else {
            format!("{}@{}", self.launch.user, self.launch.hostname)
        };
        let dark = self.launch.dark;
        let title = format!("Archivos · {label} — AgentDesk");
        let opened = cx.open_window(
            WindowOptions {
                icon: crate::ui::window_icon(),
                app_id: crate::ui::window_app_id(),
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: point(px(160.), px(110.)),
                    size: size(px(1180.), px(720.)),
                })),
                titlebar: Some(TitlebarOptions { title: Some(title.into()), ..Default::default() }),
                ..Default::default()
            },
            move |window, cx| cx.new(|cx| FileBrowser::new(dark, label, cmd_tx, None, TransferBook::default(), window, cx)),
        );
        let Ok(handle) = opened else { return };
        self.files_win = Some(handle);
        // Eventos del motor SFTP → ventana (como el visor con el motor de la sesión).
        cx.spawn(async move |_, cx| loop {
            cx.background_executor().timer(Duration::from_millis(30)).await;
            let mut evs = Vec::new();
            while let Ok(ev) = ev_rx.try_recv() {
                evs.push(ev);
            }
            let alive = handle
                .update(cx, |b, _, cx| {
                    for ev in &evs {
                        b.on_fs_event(ev, cx);
                    }
                    if b.book.running() > 0 {
                        cx.notify();
                    }
                })
                .is_ok();
            if !alive {
                break;
            }
        })
        .detach();
    }

    /// Bytes para la consola que se ve.
    fn send(&self, bytes: Vec<u8>) {
        self.send_to(self.panes[self.active].id, bytes);
    }

    fn send_to(&self, pane: u32, bytes: Vec<u8>) {
        if let Some(tx) = &self.live_tx {
            self.tx_bytes.set(self.tx_bytes.get() + bytes.len() as u64);
            let _ = tx.send(Cmd::Data(pane, bytes));
        }
    }

    /// Pega texto en la consola `pane` (con «bracketed paste» si el programa lo pidió: así un
    /// agente de IA recibe una ruta de imagen como adjunto y no como teclas sueltas).
    fn paste_text(&mut self, pane: u32, text: &str) {
        let Some(p) = self.panes.iter_mut().find(|p| p.id == pane) else { return };
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        let bytes = if p.term.mode().contains(TermMode::BRACKETED_PASTE) {
            format!("\x1b[200~{text}\x1b[201~").into_bytes()
        } else {
            text.into_bytes()
        };
        p.term.scroll_display(Scroll::Bottom);
        self.send_to(pane, bytes);
    }

    /// Ctrl+Shift+V, Shift+Insert, clic derecho o el botón Pegar: texto como siempre; si en el
    /// portapapeles hay una imagen (captura) o archivos copiados, se suben al servidor y se
    /// pega la ruta.
    fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else { return };
        if let Some(text) = item.text().filter(|t| !t.is_empty()) {
            let id = self.panes[self.active].id;
            self.paste_text(id, &text);
            return;
        }
        for e in item.entries() {
            match e {
                ClipboardEntry::Image(img) => {
                    self.upload_image(img.format, img.bytes.clone(), cx);
                    return;
                }
                ClipboardEntry::ExternalPaths(p) => {
                    self.upload_paths(p.paths().to_vec(), cx);
                    return;
                }
                _ => {}
            }
        }
    }

    /// Sube una imagen del portapapeles como `~/.agentdesk/pegadas/captura-….ext`.
    fn upload_image(&mut self, format: gpui_kit::ImageFormat, bytes: Vec<u8>, cx: &mut Context<Self>) {
        use gpui_kit::ImageFormat as F;
        let (ext, bytes) = match format {
            F::Png => ("png", bytes),
            F::Jpeg => ("jpg", bytes),
            F::Webp => ("webp", bytes),
            F::Gif => ("gif", bytes),
            F::Svg => ("svg", bytes),
            // BMP, TIFF y demás: los agentes no los leen todos, se pasan a PNG.
            _ => match to_png(&bytes) {
                Some(png) => ("png", png),
                None => {
                    self.show_toast("No se pudo leer la imagen del portapapeles", true, cx);
                    return;
                }
            },
        };
        let name = format!("captura-{}-{}.{ext}", chrono::Local::now().format("%Y%m%d-%H%M%S"), &Uuid::new_v4().simple().to_string()[..4]);
        let pane = self.panes[self.active].id;
        self.upload(name, bytes, pane, cx);
    }

    /// Sube archivos locales (arrastrados a la consola o copiados) y pega sus rutas.
    fn upload_paths(&mut self, paths: Vec<std::path::PathBuf>, cx: &mut Context<Self>) {
        const MAX: u64 = 100 * 1024 * 1024;
        let pane = self.panes[self.active].id;
        for path in paths.into_iter().take(10) {
            let Ok(meta) = std::fs::metadata(&path) else { continue };
            let fname = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if !meta.is_file() {
                self.show_toast(&format!("{fname}: solo se pueden subir archivos (no carpetas)"), true, cx);
                continue;
            }
            if meta.len() > MAX {
                self.show_toast(&format!("{fname}: es muy grande (más de 100 MB); usá Archivos"), true, cx);
                continue;
            }
            let name = format!("{}-{}", chrono::Local::now().format("%Y%m%d-%H%M%S"), safe_file_name(&fname));
            cx.spawn(async move |this, cx| {
                let read = cx.background_executor().spawn(async move { std::fs::read(&path) }).await;
                let _ = this.update(cx, |this, cx| match read {
                    Ok(bytes) => this.upload(name, bytes, pane, cx),
                    Err(e) => this.show_toast(&format!("{fname}: {e}"), true, cx),
                });
            })
            .detach();
        }
    }

    /// Sube `bytes` a `~/.agentdesk/pegadas/<name>` por la conexión SSH y pega la ruta en la
    /// consola `pane` al terminar.
    fn upload(&mut self, name: String, bytes: Vec<u8>, pane: u32, cx: &mut Context<Self>) {
        let Some(tx) = self.live_tx.clone().filter(|_| self.phase == Phase::Live && self.reconnecting.is_none()) else {
            self.show_toast("La consola no está conectada", true, cx);
            return;
        };
        let kb = bytes.len().div_ceil(1024);
        let (rtx, rrx) = tokio::sync::oneshot::channel();
        if tx.send(Cmd::Upload(name.clone(), bytes, rtx)).is_err() {
            self.show_toast("La consola no está conectada", true, cx);
            return;
        }
        self.uploading += 1;
        self.show_toast(&format!("Subiendo {name} ({kb} KB)…"), false, cx);
        cx.spawn(async move |this, cx| {
            let res = rrx.await.unwrap_or_else(|_| Err("se cortó la conexión".into()));
            let _ = this.update(cx, |this, cx| {
                this.uploading = this.uploading.saturating_sub(1);
                match res {
                    Ok(path) => {
                        this.paste_text(pane, &format!("{} ", shell_quote(&path)));
                        this.show_toast(&format!("Pegado: {path}"), false, cx);
                    }
                    Err(e) => this.show_toast(&format!("No se pudo subir {name}: {e}"), true, cx),
                }
            });
        })
        .detach();
    }

    fn show_toast(&mut self, text: &str, error: bool, cx: &mut Context<Self>) {
        let secs = if error { 8 } else { 5 };
        self.toast = Some((text.to_string(), error, std::time::Instant::now() + Duration::from_secs(secs)));
        cx.notify();
    }

    /// Salida de la consola `id`: se dibuja y se miran los avisos (campana, OSC 9/777/99).
    fn on_output(&mut self, id: u32, d: &[u8], cx: &mut Context<Self>) {
        let Some(idx) = self.panes.iter().position(|p| p.id == id) else { return };
        let now = std::time::Instant::now();
        let mut alerts = {
            let p = &mut self.panes[idx];
            let msgs = p.osc.feed(d);
            p.parser.advance(&mut p.term, d);
            if p.last_out.is_none_or(|t| now.duration_since(t) > Duration::from_secs(3)) {
                p.busy_since = Some(now);
            }
            p.last_out = Some(now);
            let sig = std::mem::take(&mut *p.sig.lock().unwrap());
            if let Some(t) = sig.title {
                p.title = t.trim().chars().take(60).collect();
            }
            let mut v = msgs;
            if sig.bell && v.is_empty() {
                v.push(String::new());
            }
            v
        };
        if let Some(m) = alerts.pop() {
            self.alert(idx, m, cx);
        }
    }

    /// La consola `id` terminó sola (o no se pudo abrir): se saca su subpestaña. Si era la
    /// última, termina la conexión entera (lo avisa la tarea de la sesión).
    fn on_pane_ended(&mut self, id: u32, why: Option<String>) {
        if self.panes.len() <= 1 {
            return;
        }
        if let Some(idx) = self.panes.iter().position(|p| p.id == id) {
            self.panes.remove(idx);
            if idx < self.active || self.active >= self.panes.len() {
                self.active = self.active.saturating_sub(1).min(self.panes.len() - 1);
            }
        }
        if let Some(w) = why {
            self.toast = Some((w, true, std::time::Instant::now() + Duration::from_secs(8)));
        }
    }

    /// Aviso de la consola `idx` (un agente terminó o espera): si no se está viendo, suena,
    /// marca la subpestaña y la pestaña y pide atención a la ventana.
    fn alert(&mut self, idx: usize, msg: String, cx: &mut Context<Self>) {
        let visible = self.shown && idx == self.active;
        let p = &mut self.panes[idx];
        p.busy_since = None;
        if visible || p.last_alert.is_some_and(|t| t.elapsed() < Duration::from_secs(4)) {
            return;
        }
        p.last_alert = Some(std::time::Instant::now());
        p.attention = true;
        p.alert_msg = if msg.is_empty() { "La consola pidió atención".into() } else { msg };
        if crate::ssh_signals::sound_enabled() {
            crate::ssh_signals::play_sound();
        }
        self.want_attention = true;
        cx.notify();
    }

    /// Cada segundo: avisos por silencio (un agente dejó de escribir después de trabajar un
    /// rato), foco informado a los programas y avisos de la cabecera vencidos.
    fn tick(&mut self, cx: &mut Context<Self>) {
        if self.toast.as_ref().is_some_and(|t| std::time::Instant::now() >= t.2) {
            self.toast = None;
            cx.notify();
        }
        if self.phase != Phase::Live || self.reconnecting.is_some() {
            return;
        }
        for idx in 0..self.panes.len() {
            let p = &self.panes[idx];
            let (Some(agent), Some(b), Some(l)) = (p.agent, p.busy_since, p.last_out) else { continue };
            if l.duration_since(b) >= Duration::from_secs(12) && l.elapsed() >= Duration::from_secs(5) {
                self.alert(idx, format!("{agent} terminó o espera tu respuesta"), cx);
            }
        }
        self.sync_focus();
    }

    /// Informa a cada programa si su consola se ve o no (CSI I / CSI O), si lo pidió: Codex,
    /// por ejemplo, solo avisa cuando la terminal no tiene el foco.
    fn sync_focus(&mut self) {
        if self.phase != Phase::Live || self.live_tx.is_none() {
            return;
        }
        let mut out = Vec::new();
        for (i, p) in self.panes.iter_mut().enumerate() {
            if !p.term.mode().contains(TermMode::FOCUS_IN_OUT) {
                p.focus_sent = None;
                continue;
            }
            let want = self.shown && i == self.active;
            if p.focus_sent != Some(want) {
                p.focus_sent = Some(want);
                out.push((p.id, if want { b"\x1b[I".to_vec() } else { b"\x1b[O".to_vec() }));
            }
        }
        for (id, b) in out {
            self.send_to(id, b);
        }
    }

    /// La ventana de pestañas avisa si esta pestaña se ve (activa y con la ventana al frente).
    pub fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.shown == shown {
            return;
        }
        self.shown = shown;
        if shown {
            self.panes[self.active].attention = false;
        }
        self.sync_focus();
        cx.notify();
    }

    /// Consolas con avisos sin ver (para el número en la pestaña).
    pub fn attention_count(&self) -> usize {
        self.panes.iter().filter(|p| p.attention).count()
    }

    /// ¿Hubo un aviso nuevo para llamar la atención de la ventana? (una vez por aviso).
    pub fn take_attention_request(&mut self) -> bool {
        std::mem::take(&mut self.want_attention)
    }

    /// Nueva consola en el mismo equipo (subpestaña): otro canal en la misma conexión, sin
    /// volver a pedir la contraseña, con su propia sesión de tmux.
    fn add_pane(&mut self, cx: &mut Context<Self>) {
        if self.phase != Phase::Live || self.panes.len() >= 8 {
            return;
        }
        let id = self.next_pane;
        self.next_pane += 1;
        let key = new_persist_key();
        self.panes.push(Pane::new(id, key.clone(), self.cmd_tx.clone(), self.cols, self.rows));
        if let Some(tx) = &self.live_tx {
            let _ = tx.send(Cmd::OpenPane(id, key));
        }
        self.select_pane(self.panes.len() - 1, cx);
    }

    /// La pestaña pasa a mostrar las sesiones que este usuario había dejado abiertas.
    fn adopt(&mut self, list: Vec<(u32, String)>) {
        self.panes = list.into_iter().map(|(id, k)| Pane::new(id, k, self.cmd_tx.clone(), self.cols, self.rows)).collect();
        self.next_pane = self.panes.iter().map(|p| p.id + 1).max().unwrap_or(0);
        self.active = 0;
        self.launch.persist_key = self.panes.first().map(|p| p.key.clone());
    }

    /// Cierra la subpestaña `idx`; si tiene algo corriendo, antes pregunta si dejarla abierta
    /// en el servidor. La última no: se cierra la pestaña.
    fn close_pane(&mut self, idx: usize, cx: &mut Context<Self>) {
        if self.panes.len() <= 1 || idx >= self.panes.len() {
            return;
        }
        let id = self.panes[idx].id;
        if self.can_probe() {
            self.check_close(CloseWhat::Pane(id), cx);
        } else {
            self.drop_pane(id, true, cx);
        }
    }

    /// Saca la subpestaña `id`; `kill` termina también su sesión de tmux.
    fn drop_pane(&mut self, id: u32, kill: bool, cx: &mut Context<Self>) {
        let Some(idx) = self.panes.iter().position(|p| p.id == id).filter(|_| self.panes.len() > 1) else { return };
        self.panes.remove(idx);
        if let Some(tx) = &self.live_tx {
            let _ = tx.send(Cmd::ClosePane(id, kill));
        }
        if idx < self.active || self.active >= self.panes.len() {
            self.active = self.active.saturating_sub(1).min(self.panes.len() - 1);
        }
        let a = self.active;
        self.select_pane(a, cx);
    }

    fn select_pane(&mut self, idx: usize, cx: &mut Context<Self>) {
        if idx >= self.panes.len() {
            return;
        }
        self.active = idx;
        if self.shown {
            self.panes[idx].attention = false;
        }
        self.want_focus = true;
        self.sync_focus();
        cx.notify();
    }

    fn copy_selection(&mut self, cx: &mut Context<Self>) -> bool {
        if let Some(s) = self.panes[self.active].term.selection_to_string().filter(|s| !s.is_empty()) {
            cx.write_to_clipboard(ClipboardItem::new_string(s));
            return true;
        }
        false
    }

    fn cell_at(&self, pos: Point<Pixels>) -> (TPoint, Side) {
        let b = self.bounds.get();
        let x = (f32::from(pos.x) - f32::from(b.origin.x) - 8.).max(0.);
        let y = (f32::from(pos.y) - f32::from(b.origin.y) - 6.).max(0.);
        let col = ((x / self.cell_w) as usize).min(self.cols.saturating_sub(1));
        let row = ((y / LINE_H) as usize).min(self.rows.saturating_sub(1));
        let side = if (x / self.cell_w).fract() < 0.5 { Side::Left } else { Side::Right };
        let off = self.panes[self.active].term.grid().display_offset() as i32;
        (TPoint::new(Line(row as i32 - off), Column(col)), side)
    }

    /// Teclas del login estilo terminal.
    fn on_login_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let m = &k.modifiers;
        match k.key.as_str() {
            "enter" => {
                let buf = std::mem::take(&mut self.login_buf);
                match self.login_step {
                    LoginStep::User => {
                        let u = buf.trim().to_string();
                        if u.is_empty() {
                            return;
                        }
                        if !crate::ssh::valid_ssh_user(&u) {
                            self.status = "Usuario inválido (solo letras, números, punto, guion y guion bajo).".into();
                        } else {
                            self.launch.user = u;
                            self.status.clear();
                            self.login_step = LoginStep::Password;
                        }
                    }
                    LoginStep::Password => {
                        if buf.is_empty() {
                            self.login_buf = buf;
                            return;
                        }
                        self.pending_save = if self.remember { Some(buf.clone()) } else { None };
                        self.status.clear();
                        self.start(Some(buf), cx);
                    }
                    LoginStep::DevicePassword => {
                        let pw = buf.trim().to_string();
                        if pw.is_empty() {
                            return;
                        }
                        self.launch.device_password = Some(pw);
                        self.launch.save_device_password = true;
                        // Después sigue el login de Linux como estaba (usuario y contraseña).
                        self.login_step = if self.user_editable && self.launch.user.is_empty() {
                            LoginStep::User
                        } else {
                            LoginStep::Password
                        };
                        self.status.clear();
                        let pw = self.last_password.clone();
                        if pw.is_some() || (!self.launch.user.is_empty() && default_key_path().is_some()) {
                            self.start(pw, cx);
                        }
                    }
                }
            }
            "backspace" => {
                self.login_buf.pop();
            }
            "escape" => {
                self.login_buf.clear();
                if self.login_step == LoginStep::DevicePassword {
                    return;
                }
                if self.user_editable && self.login_step == LoginStep::Password {
                    self.login_step = LoginStep::User;
                    self.launch.user.clear();
                }
            }
            _ if (m.control && k.key == "v") || (m.shift && k.key == "insert") => {
                if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    self.login_buf.push_str(t.lines().next().unwrap_or(""));
                }
            }
            _ if m.control && k.key == "c" => self.login_buf.clear(),
            _ if m.control || m.platform => return,
            _ => {
                if let Some(ch) = k.key_char.as_ref().filter(|s| !s.is_empty()) {
                    self.login_buf.push_str(ch);
                } else if k.key == "space" {
                    self.login_buf.push(' ');
                } else {
                    return;
                }
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn on_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        if self.phase == Phase::Login {
            self.on_login_key(ev, cx);
            return;
        }
        if self.phase != Phase::Live || self.reconnecting.is_some() {
            return;
        }
        let k = &ev.keystroke;
        let m = &k.modifiers;
        if self.is_asking() {
            // La pregunta de cierre está a la vista: nada de esto va al servidor.
            match k.key.as_str() {
                "enter" => self.answer_close(true, cx),
                "escape" => self.cancel_close(cx),
                _ => {}
            }
            cx.stop_propagation();
            return;
        }
        if m.control && m.shift {
            match k.key.as_str() {
                "c" => {
                    self.copy_selection(cx);
                    return;
                }
                "v" => {
                    self.paste(cx);
                    return;
                }
                // Subpestañas: nueva consola en el mismo equipo y cerrar la actual.
                "t" => {
                    self.add_pane(cx);
                    cx.stop_propagation();
                    return;
                }
                "w" if self.panes.len() > 1 => {
                    let a = self.active;
                    self.close_pane(a, cx);
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }
        // Ctrl+RePág / Ctrl+AvPág: subpestaña anterior / siguiente.
        if m.control && !m.shift && (k.key == "pageup" || k.key == "pagedown") && self.panes.len() > 1 {
            let n = self.panes.len();
            let i = if k.key == "pageup" { (self.active + n - 1) % n } else { (self.active + 1) % n };
            self.select_pane(i, cx);
            cx.stop_propagation();
            return;
        }
        if m.shift && k.key == "insert" {
            self.paste(cx);
            return;
        }
        if m.shift && (k.key == "pageup" || k.key == "pagedown") {
            self.panes[self.active].term.scroll_display(if k.key == "pageup" { Scroll::PageUp } else { Scroll::PageDown });
            cx.notify();
            return;
        }
        let app = self.panes[self.active].term.mode().contains(TermMode::APP_CURSOR);
        let arrow = |c: char| if app { format!("\x1bO{c}") } else { format!("\x1b[{c}") };
        let seq: Option<String> = match k.key.as_str() {
            "enter" => Some("\r".into()),
            "backspace" => Some(if m.control { "\x08".into() } else { "\x7f".into() }),
            "tab" => Some(if m.shift { "\x1b[Z".into() } else { "\t".into() }),
            "escape" => Some("\x1b".into()),
            "up" => Some(arrow('A')),
            "down" => Some(arrow('B')),
            "right" => Some(arrow('C')),
            "left" => Some(arrow('D')),
            "home" => Some(if app { "\x1bOH".into() } else { "\x1b[H".into() }),
            "end" => Some(if app { "\x1bOF".into() } else { "\x1b[F".into() }),
            "pageup" => Some("\x1b[5~".into()),
            "pagedown" => Some("\x1b[6~".into()),
            "delete" => Some("\x1b[3~".into()),
            "insert" => Some("\x1b[2~".into()),
            "f1" => Some("\x1bOP".into()),
            "f2" => Some("\x1bOQ".into()),
            "f3" => Some("\x1bOR".into()),
            "f4" => Some("\x1bOS".into()),
            "f5" => Some("\x1b[15~".into()),
            "f6" => Some("\x1b[17~".into()),
            "f7" => Some("\x1b[18~".into()),
            "f8" => Some("\x1b[19~".into()),
            "f9" => Some("\x1b[20~".into()),
            "f10" => Some("\x1b[21~".into()),
            "f11" => Some("\x1b[23~".into()),
            "f12" => Some("\x1b[24~".into()),
            _ => None,
        };
        // AltGr (Ctrl+Alt en Windows: inglés internacional, español, etc.) que da un carácter,
        // p. ej. AltGr+N = ñ: es texto, no Ctrl+N ni Alt+N.
        let altgr_char = (ev.prefer_character_input || (m.control && m.alt))
            && !m.platform
            && k.key_char.as_ref().is_some_and(|c| altgr_produces_text(&k.key, c));
        let bytes: Option<Vec<u8>> = if let Some(s) = seq {
            Some(s.into_bytes())
        } else if altgr_char {
            k.key_char.as_ref().map(|c| c.as_bytes().to_vec())
        } else if m.control && k.key.len() == 1 {
            let c = k.key.as_bytes()[0].to_ascii_lowercase();
            match c {
                b'a'..=b'z' => Some(vec![c - b'a' + 1]),
                b'[' => Some(vec![0x1b]),
                b'\\' => Some(vec![0x1c]),
                b']' => Some(vec![0x1d]),
                b' ' | b'2' | b'@' => Some(vec![0]),
                _ => None,
            }
        } else if let Some(ch) = k.key_char.as_ref().filter(|s| !s.is_empty()) {
            let mut v = Vec::new();
            if m.alt {
                v.push(0x1b);
            }
            v.extend_from_slice(ch.as_bytes());
            Some(v)
        } else if k.key == "space" {
            Some(vec![b' '])
        } else {
            None
        };
        if k.key == "enter" {
            // ¿Se arrancó un agente de IA? (habilita el aviso cuando deja de trabajar).
            let p = &mut self.panes[self.active];
            if let Some(a) = crate::ssh_signals::agent_in_line(&p.cursor_line()) {
                p.agent = Some(a);
            }
        }
        if let Some(b) = bytes {
            self.panes[self.active].term.selection = None;
            self.panes[self.active].term.scroll_display(Scroll::Bottom);
            self.send(b);
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn toggle_copilot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(c) = &self.copilot {
            c.update(cx, |c, cx| c.toggle(cx));
            return;
        }
        let l = &self.launch;
        let (server, token, label, dark, did) = (
            l.server_url.clone(),
            Some(l.auth_token.clone()),
            format!("{} ({})", l.hostname, l.public_code),
            l.dark,
            l.device_id,
        );
        self.copilot = Some(cx.new(|cx| {
            crate::ai_copilot::Copilot::new(server, token, crate::ai_copilot::CopilotTarget::Device(did), label, true, dark, window, cx)
        }));
        cx.notify();
    }

    /// Ajusta columnas y filas al tamaño de la pestaña.
    fn fit(&mut self) {
        let b = self.bounds.get();
        let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
        if w < 50. || h < 40. {
            return;
        }
        let cols = (((w - 16.) / self.cell_w) as usize).clamp(20, 400);
        let rows = (((h - 12.) / LINE_H) as usize).clamp(5, 200);
        if cols != self.cols || rows != self.rows {
            self.cols = cols;
            self.rows = rows;
            for p in &mut self.panes {
                p.term.resize(Size { cols, rows });
            }
            if let Some(tx) = &self.live_tx {
                let _ = tx.send(Cmd::Resize(cols as u16, rows as u16));
            }
        }
    }
}

/// Imagen en otro formato (BMP, TIFF…) pasada a PNG.
fn to_png(bytes: &[u8]) -> Option<Vec<u8>> {
    let img = image::load_from_memory(bytes).ok()?;
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

/// Nombre de archivo sin espacios ni caracteres raros (para el servidor y para pegarlo).
fn safe_file_name(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
        .collect();
    let s = s.trim_start_matches('.').to_string();
    let s: String = s.chars().rev().take(80).collect::<Vec<_>>().into_iter().rev().collect();
    if s.is_empty() { "archivo".into() } else { s }
}

/// Ruta lista para pegar en un shell (entre comillas simples si hace falta).
fn shell_quote(path: &str) -> String {
    if !path.is_empty() && path.chars().all(|c| c.is_ascii_alphanumeric() || "/._-+~:@,=".contains(c)) {
        path.to_string()
    } else {
        format!("'{}'", path.replace('\'', "'\\''"))
    }
}

/// Script que guarda lo que llega por la entrada en `~/.agentdesk/pegadas/<name>` (solo para
/// el usuario), borra lo que tenga más de 7 días y devuelve la ruta completa.
fn upload_cmd(name: &str) -> String {
    // En `sh` para no depender del shell del usuario (fish, csh); `name` ya viene limpio.
    format!(
        "exec sh -c 'umask 077; d=\"$HOME/.agentdesk/pegadas\"; mkdir -p \"$d\" && cat > \"$d/{name}\" && \
(find \"$d\" -type f -mtime +7 -delete 2>/dev/null; true) && printf \"%s\" \"$d/{name}\"'"
    )
}

fn default_key_path() -> Option<std::path::PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    ["id_ed25519", "id_ecdsa", "id_rsa"]
        .iter()
        .map(|n| std::path::Path::new(&home).join(".ssh").join(n))
        .find(|p| p.exists())
}

trait ReadWrite: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send> ReadWrite for T {}

enum SshErr {
    Auth(String),
    Lost(String),
    Fatal(String),
    NeedDevicePassword(String),
    Other(String),
}
impl<E: std::fmt::Display> From<E> for SshErr {
    fn from(e: E) -> Self {
        SshErr::Other(e.to_string())
    }
}

pub struct DirectSshHandler {
    known: Option<String>,
    seen: Arc<Mutex<Option<String>>>,
}

impl russh::client::Handler for DirectSshHandler {
    type Error = russh::Error;
    async fn check_server_key(&mut self, key: &russh::keys::PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        let fp = key.public_key().fingerprint(russh::keys::HashAlg::Sha256).to_string();
        *self.seen.lock().unwrap() = Some(fp.clone());
        Ok(self.known.as_ref().is_none_or(|k| *k == fp))
    }
}

/// Abre y autentica una sesión `russh` directa contra `addr` (`host:puerto`),
/// reutilizada por el proxy de servicios en conexiones `DirectSsh`.
pub async fn connect_direct_ssh_handle(
    addr: &str,
    user: &str,
    password: Option<&str>,
    known_fingerprint: Option<String>,
    on_fingerprint: impl FnOnce(String),
) -> Result<russh::client::Handle<DirectSshHandler>, String> {
    let tcp = tokio::time::timeout(Duration::from_secs(15), tokio::net::TcpStream::connect(addr))
        .await
        .map_err(|_| format!("{addr} no responde (¿host y puerto correctos?)"))?
        .map_err(|e| format!("No se pudo conectar a {addr}: {e}"))?;
    let _ = tcp.set_nodelay(true);
    ssh_handshake(tcp, user, password, known_fingerprint, on_fingerprint).await
}

/// Negocia y autentica una sesión `russh` sobre cualquier flujo de bytes (TCP directo o el
/// túnel del agente). Sin contraseña prueba la clave `~/.ssh/id_*` de esta PC.
pub async fn ssh_handshake<S>(
    stream: S,
    user: &str,
    password: Option<&str>,
    known_fingerprint: Option<String>,
    on_fingerprint: impl FnOnce(String),
) -> Result<russh::client::Handle<DirectSshHandler>, String>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let seen = Arc::new(Mutex::new(None));
    let config = Arc::new(russh::client::Config {
        keepalive_interval: Some(Duration::from_secs(30)),
        ..Default::default()
    });
    let mut session = russh::client::connect_stream(
        config,
        stream,
        DirectSshHandler {
            known: known_fingerprint.clone(),
            seen: seen.clone(),
        },
    )
    .await
    .map_err(|e| {
        if known_fingerprint.is_some() && seen.lock().unwrap().as_ref() != known_fingerprint.as_ref() {
            format!(
                "¡La huella del servidor cambió! Esperada {}, recibida {}.",
                known_fingerprint.clone().unwrap_or_default(),
                seen.lock().unwrap().clone().unwrap_or_default()
            )
        } else {
            format!("SSH: {e}")
        }
    })?;
    if known_fingerprint.is_none() {
        if let Some(fp) = seen.lock().unwrap().clone() {
            on_fingerprint(fp);
        }
    }
    let ok = match password {
        Some(pw) if !pw.is_empty() => session
            .authenticate_password(user.to_string(), pw.to_string())
            .await
            .map_err(|e| format!("SSH auth: {e}"))?
            .success(),
        _ => {
            let mut ok = false;
            if let Some(p) = default_key_path() {
                if let Ok(k) = russh::keys::load_secret_key(&p, None) {
                    let hash = session.best_supported_rsa_hash().await.ok().flatten().flatten();
                    ok = session
                        .authenticate_publickey(
                            user.to_string(),
                            russh::keys::PrivateKeyWithHashAlg::new(Arc::new(k), hash),
                        )
                        .await
                        .map_err(|e| format!("SSH auth: {e}"))?
                        .success();
                }
            }
            ok
        }
    };
    if !ok {
        return Err("auth_failed".into());
    }
    Ok(session)
}

type Handler = DirectSshHandler;

fn ws_base(server: &str) -> String {
    if let Some(rest) = server.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = server.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        server.to_string()
    }
}

async fn run_ssh(
    l: SshLaunch,
    password: Option<String>,
    panes: Vec<(u32, String)>,
    cols: u32,
    rows: u32,
    mut cmds: mpsc::UnboundedReceiver<Cmd>,
    ev: mpsc::UnboundedSender<Ev>,
) -> Result<(), SshErr> {
    // 1) Transporte: túnel por el relay de AgentDesk (o TCP directo en la demo).
    type Io = Box<dyn ReadWrite>;
    let direct = l.direct_addr.clone().or_else(|| l.server_url.strip_prefix("tcp://").map(str::to_string));
    let (ours, session_id, pump): (Io, Option<Uuid>, Option<tokio::task::JoinHandle<()>>) = if let Some(addr) = direct {
        let _ = ev.send(Ev::Status(format!("Conectando a {addr}…")));
        let tcp = tokio::time::timeout(Duration::from_secs(15), tokio::net::TcpStream::connect(addr.as_str()))
            .await
            .map_err(|_| SshErr::Other(format!("{addr} no responde (¿host y puerto correctos?)")))?
            .map_err(|e| SshErr::Other(format!("No se pudo conectar a {addr}: {e}")))?;
        let _ = tcp.set_nodelay(true);
        (Box::new(tcp), None, None)
    } else {
        let (ours, session_id, pump) =
            open_agent_tunnel(&l.server_url, &l.auth_token, l.device_id, l.device_password.clone()).await.map_err(|e| match e {
                TunnelErr::NeedDevicePassword(m) => SshErr::NeedDevicePassword(m),
                TunnelErr::Other(m) => SshErr::Other(m),
            })?;
        (Box::new(ours), Some(session_id), Some(pump))
    };
    let _ = ev.send(Ev::Status("Conectando por SSH…".into()));

    // 2) SSH.
    let seen = Arc::new(Mutex::new(None));
    let config = Arc::new(russh::client::Config {
        // Un corte silencioso (Wi-Fi caído, notebook que se suspendió) se detecta en ~30 s.
        keepalive_interval: Some(Duration::from_secs(10)),
        keepalive_max: 3,
        ..Default::default()
    });
    let mut session = russh::client::connect_stream(
        config,
        ours,
        Handler { known: l.known_fingerprint.clone(), seen: seen.clone() },
    )
    .await
    .map_err(|e| {
        if l.known_fingerprint.is_some() && seen.lock().unwrap().as_ref() != l.known_fingerprint.as_ref() {
            SshErr::Fatal(format!(
                "¡La huella del servidor cambió! Esperada {}, recibida {}. Si reinstalaste el servidor, borrá la huella guardada.",
                l.known_fingerprint.clone().unwrap_or_default(),
                seen.lock().unwrap().clone().unwrap_or_default()
            ))
        } else {
            SshErr::Other(format!("SSH: {e}"))
        }
    })?;
    if l.known_fingerprint.is_none() {
        if let Some(fp) = seen.lock().unwrap().clone() {
            (l.on_fingerprint)(l.public_code.clone(), fp);
        }
    }
    let ok = match &password {
        Some(pw) => session.authenticate_password(l.user.clone(), pw.clone()).await?.success(),
        None => {
            let mut ok = false;
            if let Some(p) = default_key_path() {
                if let Ok(k) = russh::keys::load_secret_key(&p, None) {
                    let hash = session.best_supported_rsa_hash().await.ok().flatten().flatten();
                    ok = session
                        .authenticate_publickey(l.user.clone(), russh::keys::PrivateKeyWithHashAlg::new(Arc::new(k), hash))
                        .await?
                        .success();
                }
            }
            ok
        }
    };
    if !ok {
        if let Some(p) = &pump {
            p.abort();
        }
        if let Some(sid) = session_id {
            let _ = end_session(&l, sid).await;
        }
        return Err(SshErr::Auth(if password.is_some() {
            "Usuario o contraseña incorrectos.".into()
        } else {
            format!("Ingresá la contraseña de {}.", l.user)
        }));
    }
    // Mientras esté conectada la consola, el servidor no se suspende (escritorios Linux con
    // suspensión por inactividad: GNOME no cuenta las sesiones SSH como actividad).
    // El canal se guarda acá (no en una tarea aparte): comparte el emisor de la conexión y la
    // mantendría viva después de cerrar la pestaña.
    let _remote_awake = if l.command.is_none() { keep_remote_awake(&session).await } else { None };
    // Y esta PC tampoco se suspende mientras la consola esté conectada (la pantalla sí se apaga).
    let _local_awake = agentdesk_capture::KeepAwake::system_only("Conectado a un equipo con AgentDesk");
    // 3) Una consola (canal con pty y tmux) por subpestaña, todas en esta conexión.
    let mut panes = panes;
    if l.persist.adopt {
        let found = kept_sessions(&session, &l.persist.owner).await;
        if !found.is_empty() {
            panes = found.into_iter().take(8).enumerate().map(|(i, k)| (i as u32, k)).collect();
            let _ = ev.send(Ev::Adopted(panes.clone()));
        }
    }
    let (done_tx, mut done_rx) = mpsc::unbounded_channel::<(u32, bool)>();
    let mut open: std::collections::HashMap<u32, (String, mpsc::UnboundedSender<PaneCmd>)> = Default::default();
    for (id, key) in panes {
        let ch = open_pane_channel(&session, &key, &l.persist.owner, l.command.as_deref(), cols, rows).await?;
        open.insert(id, (key, spawn_pane(id, ch, ev.clone(), done_tx.clone())));
    }
    let _ = ev.send(Ev::Connected);
    let (mut cur_cols, mut cur_rows) = (cols, rows);
    let mut exited = false;
    loop {
        tokio::select! {
            d = done_rx.recv() => {
                let Some((id, ok)) = d else { break };
                // Cerrada desde acá (ya no está en la lista): nada que hacer.
                if open.remove(&id).is_none() {
                    continue;
                }
                if !ok {
                    // El canal se cortó sin terminar: se cayó la conexión.
                    break;
                }
                if open.is_empty() {
                    exited = true;
                    break;
                }
                let _ = ev.send(Ev::PaneEnded(id, None));
            }
            c = cmds.recv() => match c {
                Some(Cmd::Data(id, b)) => {
                    if let Some((_, t)) = open.get(&id) {
                        let _ = t.send(PaneCmd::Data(b));
                    }
                }
                Some(Cmd::Resize(c, r)) => {
                    (cur_cols, cur_rows) = (c as u32, r as u32);
                    for (_, t) in open.values() {
                        let _ = t.send(PaneCmd::Resize(cur_cols, cur_rows));
                    }
                }
                Some(Cmd::OpenSftp(reply)) => {
                    let r = async {
                        let sc = session.channel_open_session().await.map_err(|e| format!("SFTP: {e}"))?;
                        match l.sftp_command.as_deref() {
                            Some(c) => sc.exec(true, c.to_string()).await.map_err(|e| format!("SFTP: {e}"))?,
                            None => sc.request_subsystem(true, "sftp").await.map_err(|e| format!("SFTP: {e}"))?,
                        }
                        Ok::<crate::sftp_files::SftpStream, String>(Box::new(sc.into_stream()))
                    }
                    .await;
                    let _ = reply.send(r);
                }
                Some(Cmd::OpenPane(id, key)) => match open_pane_channel(&session, &key, &l.persist.owner, l.command.as_deref(), cur_cols, cur_rows).await {
                    Ok(ch) => {
                        open.insert(id, (key, spawn_pane(id, ch, ev.clone(), done_tx.clone())));
                    }
                    Err(e) => {
                        let _ = ev.send(Ev::PaneEnded(id, Some(format!("No se pudo abrir otra consola: {e}"))));
                    }
                },
                Some(Cmd::Probe(keys, reply)) => match session.channel_open_session().await {
                    Ok(pc) => {
                        let names: Vec<String> = keys.iter().map(|k| tmux_session(k)).collect();
                        tokio::spawn(async move {
                            let out = exec_output(pc, crate::ssh_persist::probe_cmd(&names)).await;
                            let _ = reply.send(out.and_then(|o| crate::ssh_persist::parse_probe(&o)));
                        });
                    }
                    Err(_) => {
                        let _ = reply.send(None);
                    }
                },
                Some(Cmd::ClosePane(id, kill)) => {
                    if let Some((key, t)) = open.remove(&id) {
                        let _ = t.send(PaneCmd::Close);
                        if kill && l.command.is_none() {
                            kill_pane_session(&session, &key).await;
                        }
                    }
                }
                Some(Cmd::Upload(name, bytes, reply)) => match session.channel_open_session().await {
                    Ok(uc) => {
                        tokio::spawn(async move {
                            let _ = reply.send(upload_on(uc, &name, bytes).await);
                        });
                    }
                    Err(e) => {
                        let _ = reply.send(Err(e.to_string()));
                    }
                },
                Some(Cmd::Close(kill)) => {
                    for (key, t) in open.values() {
                        let _ = t.send(PaneCmd::Close);
                        if kill.contains(key) && l.command.is_none() {
                            kill_pane_session(&session, key).await;
                        }
                    }
                    open.clear();
                    exited = true;
                    break
                }
                None => { exited = true; break }
            }
        }
    }
    for (_, t) in open.values() {
        let _ = t.send(PaneCmd::Close);
    }
    if let Some(p) = &pump {
        p.abort();
    }
    if let Some(sid) = session_id {
        let _ = end_session(&l, sid).await;
    }
    if !exited {
        return Err(SshErr::Lost("el servidor dejó de responder".into()));
    }
    Ok(())
}

/// Órdenes para la tarea de una consola.
enum PaneCmd {
    Data(Vec<u8>),
    Resize(u32, u32),
    Close,
}

/// Comando remoto que bloquea la suspensión y el reposo por inactividad (logind) mientras su
/// entrada siga abierta: `cat` termina con EOF cuando se cierra el canal o se cae la conexión, y
/// con él el bloqueo. Sin systemd-inhibit (otro sistema, equipo de red) no hace nada.
pub(crate) const KEEP_AWAKE_CMD: &str = "command -v systemd-inhibit >/dev/null 2>&1 && exec systemd-inhibit --what=sleep:idle --who=AgentDesk --why='Sesión SSH de AgentDesk' --mode=block cat >/dev/null 2>&1";

/// Abre un canal aparte con [`KEEP_AWAKE_CMD`]; quien lo recibe lo guarda mientras dure la
/// conexión. No manda salida (todo va a /dev/null). Si falla, la consola sigue igual.
async fn keep_remote_awake(session: &russh::client::Handle<Handler>) -> Option<russh::Channel<russh::client::Msg>> {
    let ch = tokio::time::timeout(Duration::from_secs(5), session.channel_open_session()).await.ok()?.ok()?;
    ch.exec(false, KEEP_AWAKE_CMD).await.ok()?;
    Some(ch)
}

/// Abre el canal de una consola: pty y la sesión persistente de tmux `key` (sin clave, el
/// shell de siempre).
async fn open_pane_channel(
    session: &russh::client::Handle<Handler>,
    key: &str,
    owner: &str,
    command: Option<&str>,
    cols: u32,
    rows: u32,
) -> Result<russh::Channel<russh::client::Msg>, russh::Error> {
    let ch = session.channel_open_session().await?;
    ch.request_pty(false, "xterm-256color", cols, rows, 0, 0, &[]).await?;
    if let Some(cmd) = command {
        ch.exec(false, cmd.to_string()).await?;
    } else if key.is_empty() {
        ch.request_shell(false).await?;
    } else {
        ch.exec(false, persistent_shell_cmd(key, owner)).await?;
    }
    Ok(ch)
}

/// Tarea de una consola: lleva su salida a la pestaña y le pasa lo que se escribe. Al terminar
/// avisa `(id, true)` si la consola terminó sola o `(id, false)` si se cortó el canal; si se
/// cerró desde acá no avisa.
fn spawn_pane(
    id: u32,
    mut ch: russh::Channel<russh::client::Msg>,
    ev: mpsc::UnboundedSender<Ev>,
    done: mpsc::UnboundedSender<(u32, bool)>,
) -> mpsc::UnboundedSender<PaneCmd> {
    let (tx, mut rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let ok;
        loop {
            tokio::select! {
                msg = ch.wait() => match msg {
                    Some(russh::ChannelMsg::Data { data }) => { let _ = ev.send(Ev::Data(id, data.to_vec())); }
                    Some(russh::ChannelMsg::ExtendedData { data, .. }) => { let _ = ev.send(Ev::Data(id, data.to_vec())); }
                    Some(russh::ChannelMsg::ExitStatus { .. }) | Some(russh::ChannelMsg::Eof) | Some(russh::ChannelMsg::Close) => { ok = true; break }
                    None => { ok = false; break }
                    _ => {}
                },
                c = rx.recv() => match c {
                    Some(PaneCmd::Data(b)) => {
                        if ch.data(&b[..]).await.is_err() {
                            ok = false;
                            break;
                        }
                    }
                    Some(PaneCmd::Resize(c, r)) => { let _ = ch.window_change(c, r, 0, 0).await; }
                    Some(PaneCmd::Close) | None => {
                        let _ = ch.close().await;
                        return;
                    }
                }
            }
        }
        let _ = done.send((id, ok));
    });
    tx
}

/// Corre un comando corto en otro canal y devuelve su salida; `None` si falló o tardó.
async fn exec_output(mut ch: russh::Channel<russh::client::Msg>, cmd: String) -> Option<String> {
    ch.exec(true, cmd).await.ok()?;
    let mut out = Vec::new();
    tokio::time::timeout(Duration::from_secs(4), async {
        while let Some(m) = ch.wait().await {
            match m {
                russh::ChannelMsg::Data { data } => out.extend_from_slice(&data),
                russh::ChannelMsg::Close => break,
                _ => {}
            }
        }
    })
    .await
    .ok()?;
    Some(String::from_utf8_lossy(&out).into_owned())
}

/// Sesiones que `owner` dejó abiertas en esta cuenta del servidor y que no se están viendo en
/// ninguna pestaña (de esta PC o de otra).
async fn kept_sessions(session: &russh::client::Handle<Handler>, owner: &str) -> Vec<String> {
    let Ok(ch) = session.channel_open_session().await else { return Vec::new() };
    let out = exec_output(ch, crate::ssh_persist::list_cmd(owner)).await.unwrap_or_default();
    // Una pestaña de acá que se está reconectando tampoco está «viendo» su sesión: es de ella.
    let mine = crate::session_restore::open_persist_keys();
    crate::ssh_persist::parse_list(&out).into_iter().filter(|k| !mine.contains(k)).collect()
}

/// Termina la sesión de tmux de una consola (cerrar a propósito).
async fn kill_pane_session(session: &russh::client::Handle<Handler>, key: &str) {
    if key.is_empty() {
        return;
    }
    if let Ok(mut kc) = session.channel_open_session().await {
        let _ = kc.exec(true, kill_cmd(key)).await;
        let _ = tokio::time::timeout(Duration::from_secs(3), async {
            while let Some(m) = kc.wait().await {
                if matches!(m, russh::ChannelMsg::ExitStatus { .. } | russh::ChannelMsg::Close) {
                    break;
                }
            }
        })
        .await;
    }
}

/// Sube `bytes` por un canal `exec` (no hace falta sftp-server) y devuelve la ruta completa.
async fn upload_on(mut ch: russh::Channel<russh::client::Msg>, name: &str, bytes: Vec<u8>) -> Result<String, String> {
    ch.exec(true, upload_cmd(name)).await.map_err(|e| e.to_string())?;
    ch.data(&bytes[..]).await.map_err(|e| e.to_string())?;
    ch.eof().await.map_err(|e| e.to_string())?;
    let (mut out, mut err, mut code) = (Vec::new(), Vec::new(), None);
    let waited = tokio::time::timeout(Duration::from_secs(60), async {
        while let Some(m) = ch.wait().await {
            match m {
                russh::ChannelMsg::Data { data } => out.extend_from_slice(&data),
                russh::ChannelMsg::ExtendedData { data, .. } => err.extend_from_slice(&data),
                russh::ChannelMsg::ExitStatus { exit_status } => code = Some(exit_status),
                russh::ChannelMsg::Close => break,
                _ => {}
            }
        }
    })
    .await;
    let _ = ch.close().await;
    if waited.is_err() && code.is_none() {
        return Err("el servidor no respondió".into());
    }
    let path = String::from_utf8_lossy(&out).trim().to_string();
    match code {
        Some(0) if path.starts_with('/') => Ok(path),
        Some(0) => Err("respuesta inesperada del servidor".into()),
        c => {
            let e = String::from_utf8_lossy(&err).trim().to_string();
            Err(if e.is_empty() { format!("el servidor no pudo guardarlo (código {})", c.map(|c| c as i64).unwrap_or(-1)) } else { e })
        }
    }
}

/// Error al abrir el túnel SSH por el agente de AgentDesk.
pub enum TunnelErr {
    /// El servidor tiene contraseña de acceso de AgentDesk y falta o no es correcta.
    NeedDevicePassword(String),
    Other(String),
}

/// Abre el túnel por el relay de AgentDesk hasta el puerto SSH del agente del equipo
/// `device_id`. Devuelve el extremo local (bytes del SSH), la sesión (para cerrarla con
/// [`terminate_session`]) y la tarea que bombea los bytes.
pub async fn open_agent_tunnel(
    server_url: &str,
    auth_token: &str,
    device_id: Uuid,
    device_password: Option<String>,
) -> Result<(tokio::io::DuplexStream, Uuid, tokio::task::JoinHandle<()>), TunnelErr> {
    let other = |e: String| TunnelErr::Other(e);
    let r = reqwest::Client::new()
        .post(format!("{server_url}/api/v1/devices/{device_id}/ssh"))
        .bearer_auth(auth_token)
        .json(&serde_json::json!({ "device_password": device_password }))
        .send()
        .await
        .map_err(|e| other(e.to_string()))?;
    if !r.status().is_success() {
        let t = r.text().await.unwrap_or_default();
        let msg = serde_json::from_str::<serde_json::Value>(&t)
            .ok()
            .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_string))
            .unwrap_or(t);
        return Err(if msg.contains("device_password_required") {
            TunnelErr::NeedDevicePassword("Este servidor tiene contraseña de acceso de AgentDesk: escribila (se guarda cifrada).".into())
        } else if msg.contains("contraseña del servidor incorrecta") {
            TunnelErr::NeedDevicePassword("La contraseña de acceso de AgentDesk no es correcta: escribila de nuevo.".into())
        } else {
            TunnelErr::Other(format!("No se pudo abrir el túnel: {msg}"))
        });
    }
    let t: SshTunnelResponse = r.json().await.map_err(|e| other(e.to_string()))?;
    let url = format!("{}{}?role=viewer&token={}", ws_base(server_url), t.relay_path, t.viewer_relay_token);
    let (ws, _) = agentdesk_transport::connect_ws(url.as_str()).await.map_err(|e| other(e.to_string()))?;
    let (mut wtx, mut wrx) = ws.split();
    let (ours, theirs) = tokio::io::duplex(256 * 1024);
    let (mut tr, mut tw) = tokio::io::split(theirs);
    let session_id = t.session_id;
    let pump = tokio::spawn(async move {
        let up = async {
            let mut buf = vec![0u8; 32 * 1024];
            loop {
                let n = tr.read(&mut buf).await?;
                if n == 0 {
                    break;
                }
                wtx.send(Message::Binary(buf[..n].to_vec().into())).await.map_err(std::io::Error::other)?;
            }
            let _ = wtx.send(Message::Close(None)).await;
            Ok::<_, std::io::Error>(())
        };
        let down = async {
            while let Some(Ok(m)) = wrx.next().await {
                match m {
                    Message::Binary(b) => tw.write_all(&b).await?,
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            let _ = tw.shutdown().await;
            Ok::<_, std::io::Error>(())
        };
        tokio::select! { _ = up => {}, _ = down => {} }
    });
    Ok((ours, session_id, pump))
}

/// Cierra en el servidor la sesión de un túnel por agente.
pub async fn terminate_session(server_url: &str, auth_token: &str, sid: Uuid) {
    let _ = reqwest::Client::new()
        .post(format!("{server_url}/api/v1/sessions/{sid}/terminate"))
        .bearer_auth(auth_token)
        .send()
        .await;
}

async fn end_session(l: &SshLaunch, sid: Uuid) -> Result<(), reqwest::Error> {
    reqwest::Client::new()
        .post(format!("{}/api/v1/sessions/{sid}/terminate", l.server_url))
        .bearer_auth(&l.auth_token)
        .send()
        .await
        .map(|_| ())
}

fn xterm_256(i: u8) -> u32 {
    match i {
        16..=231 => {
            let i = i - 16;
            let lv = |v: u8| if v == 0 { 0 } else { 55 + v as u32 * 40 };
            (lv(i / 36) << 16) | (lv((i / 6) % 6) << 8) | lv(i % 6)
        }
        232..=255 => {
            let g = 8 + (i as u32 - 232) * 10;
            (g << 16) | (g << 8) | g
        }
        _ => ANSI[i as usize],
    }
}

/// Paleta ANSI (tono WezTerm/One Dark).
const ANSI: [u32; 16] = [
    0x1C1F26, 0xE06C75, 0x98C379, 0xE5C07B, 0x61AFEF, 0xC678DD, 0x56B6C2, 0xDCDFE4, 0x5C6370, 0xFF7B86, 0xB5E890,
    0xFFD68A, 0x82C4FF, 0xDA9BF0, 0x7FD6E0, 0xFFFFFF,
];
const FG: u32 = 0xDCDFE4;
const BG: u32 = 0x0D1017;

fn color(c: TColor, fg: bool) -> u32 {
    match c {
        TColor::Spec(Rgb { r, g, b }) => ((r as u32) << 16) | ((g as u32) << 8) | b as u32,
        TColor::Indexed(i) => xterm_256(i),
        TColor::Named(n) => {
            let i = n as usize;
            if i < 16 {
                ANSI[i]
            } else {
                match n {
                    NamedColor::Background => BG,
                    NamedColor::Foreground | NamedColor::BrightForeground => FG,
                    NamedColor::DimForeground => 0x9AA0AA,
                    NamedColor::Cursor => FG,
                    _ => {
                        if fg {
                            0x9AA0AA
                        } else {
                            BG
                        }
                    }
                }
            }
        }
    }
}

impl Render for SshTerm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette();
        if self.want_focus {
            self.want_focus = false;
            window.focus(&self.focus, cx);
        }
        // Ancho real de una celda con la fuente monoespaciada.
        let fid = window.text_system().resolve_font(&font(MONO));
        if let Ok(adv) = window.text_system().advance(fid, px(FONT_SIZE), 'M') {
            self.cell_w = f32::from(adv.width).max(4.);
        }
        self.fit();

        let has_client = self.launch.client.is_some();
        let live_now = self.phase == Phase::Live;
        let bp = DARK;
        let pop = self.ssh_pop;
        let direct = self.launch.direct_addr.is_some();
        let (dot, state_txt) = match &self.phase {
            Phase::Live => (bp.success, "Conectado"),
            Phase::Login | Phase::Connecting => (bp.accent, "Conectando"),
            Phase::Ended(_) => (bp.danger, "Desconectado"),
        };
        let route = if direct { "SSH directo" } else { "SSH por AgentDesk (cifrado de punta a punta)" };
        let ident_name: SharedString = if self.launch.user.is_empty() {
            self.launch.hostname.clone().into()
        } else {
            format!("{}@{}", self.launch.user, self.launch.hostname).into()
        };

        let mut bar = crate::session_info::bar_shell("ssh-toolbar", bp)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_move(cx.listener(|this, _: &MouseMoveEvent, _, _| this.bar_seen = Instant::now()))
            .child(crate::session_info::ident(
                Icon::new(IconName::SquareTerminal).size(px(16.)).text_color(rgb(bp.accent)).into_any_element(),
                ident_name,
                dot,
                format!("{state_txt} · {route} · tocá Info para ver el detalle"),
                false,
                bp,
            ))
            .child(vsep(bp));
        if live_now {
            let sound = crate::ssh_signals::sound_enabled();
            bar = bar
                .child(
                    icon_btn("ssh-files", IconName::FolderUp, "Archivos (SFTP)", false, bp)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.ssh_pop = None;
                            this.open_files(cx);
                        })),
                )
                .child(
                    icon_btn(
                        "ssh-clip",
                        IconName::Clipboard,
                        "Portapapeles: seleccionar copia · Ctrl+Shift+V pega texto o imágenes",
                        pop == Some("clip"),
                        bp,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.ssh_pop = if this.ssh_pop == Some("clip") { None } else { Some("clip") };
                        this.services_open = false;
                        cx.notify();
                    })),
                )
                .child(
                    icon_btn(
                        "ssh-sound",
                        if sound { IconName::Bell } else { IconName::BellOff },
                        if sound {
                            "Sonido cuando un agente de IA termina: activado (clic para silenciar)"
                        } else {
                            "Sonido cuando un agente de IA termina: silenciado (clic para activar)"
                        },
                        false,
                        bp,
                    )
                    .on_click(cx.listener(move |_, _, _, cx| {
                        crate::ssh_signals::set_sound_enabled(!sound);
                        if !sound {
                            crate::ssh_signals::play_sound();
                        }
                        cx.notify();
                    })),
                )
                .child(vsep(bp));
        }
        if has_client {
            let active = crate::service_proxy::active_tunnels_for_key(&self.service_target_key());
            let chip = crate::session_info::chip_service(&self.services, &active);
            let first = chip.as_ref().map(|(s, a)| (s.name.clone(), *a));
            let launch = chip.map(|(s, _)| s);
            let open = self.services_open || pop == Some("svcadd");
            bar = bar.child(crate::session_info::service_chip(
                first,
                open,
                self.services.len(),
                bp,
                Box::new(cx.listener(move |this, _, _, cx| {
                    if let Some(s) = launch.clone() {
                        this.services_open = false;
                        this.ssh_pop = None;
                        this.launch_proxy_service(s, cx);
                    }
                    cx.notify();
                })),
                Box::new(cx.listener(|this, _, window, cx| {
                    if this.services_open || this.ssh_pop == Some("svcadd") {
                        this.services_open = false;
                        this.ssh_pop = None;
                    } else if this.services.is_empty() && !this.services_loading {
                        this.open_add_service(window, cx);
                    } else {
                        this.ssh_pop = None;
                        this.services_open = true;
                        this.services_status.clear();
                        this.load_services(cx);
                    }
                    cx.notify();
                })),
            ));
        }
        if !direct {
            bar = bar.child(
                icon_btn(
                    "ssh-ai",
                    IconName::Bot,
                    "Copiloto IA para este servidor",
                    self.copilot.as_ref().is_some_and(|c| c.read(cx).visible),
                    bp,
                )
                .on_click(cx.listener(|this, _, window, cx| this.toggle_copilot(window, cx))),
            );
        }
        bar = bar
            .child(vsep(bp))
            .child(
                icon_btn("ssh-info", IconName::Info, "Info de la conexión: IP, ID, tiempo y datos consumidos", pop == Some("info"), bp)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.ssh_pop = if this.ssh_pop == Some("info") { None } else { Some("info") };
                        this.services_open = false;
                        cx.notify();
                    })),
            )
            .when(live_now, |b| {
                b.child(
                    icon_btn(
                        "ssh-pin",
                        if self.bar_pinned { IconName::PinOff } else { IconName::Pin },
                        if self.bar_pinned { "Desfijar la barra" } else { "Fijar la barra" },
                        self.bar_pinned,
                        bp,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.bar_pinned = !this.bar_pinned;
                        this.bar_seen = Instant::now();
                        cx.notify();
                    })),
                )
            })
            .child(
                crate::session_info::end_btn("ssh-end", "Desconectar", bp).on_click(cx.listener(|this, _, _, cx| {
                    this.ssh_pop = None;
                    this.services_open = false;
                    this.request_close(cx);
                    cx.notify();
                })),
            );

        let toast = self.toast.clone().map(|(t, err, _)| {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .min_w_0()
                .max_w(px(420.))
                .px(px(8.))
                .py(px(3.))
                .rounded(px(6.))
                .bg(rgb(if err { 0x2A1414 } else { 0x13201A }))
                .text_xs()
                .text_color(rgb(if err { 0xF5C4C4 } else { 0xC9F2D8 }))
                .child(
                    Icon::new(if err { IconName::TriangleAlert } else if self.uploading > 0 { IconName::Upload } else { IconName::ImageUp })
                        .size(px(13.))
                        .text_color(rgb(if err { p.danger } else { p.success })),
                )
                .child(div().min_w_0().truncate().child(t))
        });

        // Conectada, la barra flota sobre la consola (debajo de las pestañas) y se esconde
        // sola a los 3 s sin usarla; queda una lengüeta para volver a mostrarla. Mientras se
        // conecta (o si se cortó) va fija arriba, como antes.
        let open_pop = pop.is_some() || self.services_open;
        if open_pop {
            self.bar_seen = Instant::now();
        }
        let bar_visible = !live_now || self.bar_pinned || open_pop || self.bar_seen.elapsed() < crate::viewer::BAR_IDLE;
        if live_now && bar_visible && !self.bar_pinned && !open_pop && !self.bar_hide_armed {
            self.bar_hide_armed = true;
            let wait = crate::viewer::BAR_IDLE.saturating_sub(self.bar_seen.elapsed()) + Duration::from_millis(60);
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |this, cx| {
                    this.bar_hide_armed = false;
                    cx.notify();
                });
            })
            .detach();
        }
        let handle = div()
            .id("ssh-toolbar-tab")
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .w(px(64.))
            .h(px(18.))
            .rounded_b(px(9.))
            .bg(rgb(bp.accent))
            .text_color(rgb(0xFFFFFF))
            .shadow_md()
            .cursor_pointer()
            .hover(|s| s.h(px(22.)))
            .tooltip(tip("Mostrar la barra de acciones"))
            .child(Icon::new(IconName::ChevronDown).size(px(14.)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_move(cx.listener(|this, _: &MouseMoveEvent, _, cx| this.show_bar(cx)))
            .on_click(cx.listener(|this, _, _, cx| this.show_bar(cx)));
        let header_row = div()
            .flex()
            .flex_none()
            .items_start()
            .child(div().flex_1().min_w_0().pt(px(10.)).px(px(10.)).flex().when_some(toast, |d, t| d.child(t)))
            .map(|d| if bar_visible { d.child(bar) } else { d.child(handle) })
            .child(div().flex_1());
        let (header, overlay) = if live_now {
            (None, Some(header_row.absolute().top(px(Self::STRIP_H)).left_0().right_0()))
        } else {
            (Some(header_row.bg(rgb(0x0B0E14))), None)
        };

        let body: AnyElement = match &self.phase {
            Phase::Login | Phase::Connecting => {
                // Login estilo terminal: `login as:` y `usuario@host's password:`.
                let connecting = self.phase == Phase::Connecting;
                let fg = 0xDCDFE4;
                let dim = 0x8C95A8;
                let cursor = || div().w(px(self.cell_w)).h(px(LINE_H - 3.)).bg(rgb(fg));
                let line = || div().flex().items_center().h(px(LINE_H)).whitespace_nowrap();
                let host = if self.launch.direct_addr.is_some() || self.launch.server_url.starts_with("tcp://") {
                    // «host:puerto» → «host», como lo muestra ssh.
                    let c = self.launch.public_code.clone();
                    c.rsplit_once(':').map(|(h, _)| h.to_string()).unwrap_or(c)
                } else {
                    self.launch.hostname.clone()
                };
                let mut scr = div()
                    .id("ssh-login")
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .pt(px(6.))
                    .pl(px(8.))
                    .bg(rgb(BG))
                    .font_family(MONO)
                    .text_size(px(FONT_SIZE))
                    .line_height(px(LINE_H))
                    .text_color(rgb(fg))
                    .cursor(CursorStyle::IBeam)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            window.focus(&this.focus, cx);
                        }),
                    )
                    .child(line().text_color(rgb(dim)).child(if self.launch.direct_addr.is_some() || self.launch.server_url.starts_with("tcp://") {
                        format!("AgentDesk · SSH directo a {} ({})", self.launch.hostname, self.launch.public_code)
                    } else {
                        format!("AgentDesk · SSH a {} ({}) por el relay", self.launch.hostname, self.launch.public_code)
                    }))
                    .child(line());
                let typing_user = !connecting && self.login_step == LoginStep::User;
                if self.user_editable || !self.launch.user.is_empty() {
                    scr = scr.child(
                        line()
                            .child("login as: ")
                            .child(if typing_user { self.login_buf.clone() } else { self.launch.user.clone() })
                            .when(typing_user, |d| d.child(cursor())),
                    );
                }
                let typing_device = !connecting && self.login_step == LoginStep::DevicePassword;
                if typing_device {
                    // Como cualquier contraseña de terminal: no se muestra lo que se escribe.
                    scr = scr.child(line().child("Contraseña de acceso de AgentDesk: ").child(cursor()));
                } else if !typing_user {
                    scr = scr.child(
                        line()
                            .child(format!("{}@{}'s password: ", self.launch.user, host))
                            .when(!connecting, |d| d.child(cursor())),
                    );
                }
                if connecting {
                    scr = scr.child(line().text_color(rgb(dim)).child(if self.status.is_empty() {
                        "Conectando…".to_string()
                    } else {
                        self.status.clone()
                    }));
                } else if !self.status.is_empty() {
                    scr = scr.child(line()).child(line().text_color(rgb(p.warning)).child(self.status.clone()));
                }
                let hint = if typing_device {
                    "La de AgentDesk de este servidor (no la de Linux) · no se muestra al escribir · Enter conecta · se guarda cifrada"
                } else if typing_user {
                    "Escribí el usuario y Enter"
                } else if self.user_editable {
                    "La contraseña no se muestra al escribir · Enter conecta · Esc cambia el usuario"
                } else {
                    "La contraseña no se muestra al escribir · Enter conecta"
                };
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(scr)
                    .when(!connecting, |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap_3()
                                .h(px(34.))
                                .px(px(12.))
                                .bg(rgb(0x0B0E14))
                                .border_t_1()
                                .border_color(rgb(0x1E2430))
                                .text_xs()
                                .text_color(rgb(dim))
                                .child(div().flex_1().truncate().child(hint))
                                .when(self.launch.on_password_ok.is_some() && !typing_device, |d| {
                                    d.child(
                                        crate::ui::check_row(
                                            "ssh-remember",
                                            "Recordar la contraseña (cifrada)",
                                            self.remember,
                                            p,
                                        )
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.remember = !this.remember;
                                            window.focus(&this.focus, cx);
                                            cx.notify();
                                        })),
                                    )
                                }),
                        )
                    })
                    .into_any_element()
            }
            Phase::Ended(msg) => div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_3()
                .bg(rgb(BG))
                .text_color(rgb(0xE9ECF2))
                .child(div().text_sm().child(msg.clone()))
                .child(ghost_btn("ssh-again", Some(IconName::RotateCcw), "Volver a conectar", p).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.phase = Phase::Login;
                        this.status.clear();
                        let pw = this.last_password.clone();
                        if pw.is_some() || default_key_path().is_some() {
                            this.start(pw, cx);
                        }
                        cx.notify();
                    },
                )))
                .into_any_element(),
            Phase::Live => {
                let content = self.panes[self.active].term.renderable_content();
                let sel = content.selection;
                let cursor = content.cursor.point;
                let off = content.display_offset as i32;
                let mut rows: Vec<Vec<(String, u32, u32, bool, bool)>> = vec![Vec::new(); self.rows];
                for cell in content.display_iter {
                    let row = cell.point.line.0 + off;
                    if row < 0 || row as usize >= self.rows {
                        continue;
                    }
                    if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                        continue;
                    }
                    let mut fg = color(cell.fg, true);
                    let mut bg = color(cell.bg, false);
                    if cell.flags.contains(Flags::INVERSE) {
                        std::mem::swap(&mut fg, &mut bg);
                    }
                    let is_cursor = cell.point == cursor && off == 0;
                    if is_cursor || sel.is_some_and(|s| s.contains(cell.point)) {
                        let (f, b) = if is_cursor { (BG, 0xDCDFE4) } else { (0xFFFFFF, 0x3E5A8A) };
                        fg = f;
                        bg = b;
                    }
                    let ch = if cell.flags.contains(Flags::HIDDEN) || cell.c == '\0' { ' ' } else { cell.c };
                    let bold = cell.flags.contains(Flags::BOLD);
                    let under = cell.flags.intersects(Flags::ALL_UNDERLINES);
                    let runs = &mut rows[row as usize];
                    match runs.last_mut() {
                        Some(r) if r.1 == fg && r.2 == bg && r.3 == bold && r.4 == under => r.0.push(ch),
                        _ => runs.push((ch.to_string(), fg, bg, bold, under)),
                    }
                }
                let cw = self.cell_w;
                let bounds = self.bounds.clone();
                let mut grid = div()
                    .id("ssh-grid")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .pt(px(6.))
                    .pl(px(8.))
                    .bg(rgb(BG))
                    .font_family(MONO)
                    .text_size(px(FONT_SIZE))
                    .line_height(px(LINE_H))
                    .cursor(CursorStyle::IBeam)
                    .child(
                        canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {})
                            .absolute()
                            .inset_0(),
                    );
                for runs in rows {
                    let mut line = div().flex().h(px(LINE_H)).whitespace_nowrap();
                    for (text, fg, bg, bold, under) in runs {
                        let n = text.chars().count() as f32;
                        line = line.child(
                            div()
                                .flex_none()
                                .w(px(n * cw))
                                .overflow_hidden()
                                .text_color(rgb(fg))
                                .when(bg != BG, |d| d.bg(rgb(bg)))
                                .when(bold, |d| d.font_weight(FontWeight::BOLD))
                                .when(under, |d| d.underline())
                                .child(text),
                        );
                    }
                    grid = grid.child(line);
                }
                if let Some(msg) = self.reconnecting.clone() {
                    // Cortada: la pantalla queda como estaba y arriba el aviso; al volver, tmux
                    // la redibuja en el mismo lugar.
                    grid = grid.child(
                        div()
                            .absolute()
                            .top(px(8.))
                            .left_0()
                            .right_0()
                            .flex()
                            .justify_center()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .px(px(12.))
                                    .py(px(6.))
                                    .rounded(px(8.))
                                    .bg(rgb(0x2A2210))
                                    .border_1()
                                    .border_color(rgb(p.warning))
                                    .text_xs()
                                    .text_color(rgb(0xF5E6C4))
                                    .child(Icon::new(IconName::RefreshCw).size(px(14.)).text_color(rgb(p.warning)))
                                    .child(msg)
                                    .child(
                                        div()
                                            .id("ssh-retry-now")
                                            .px(px(8.))
                                            .py(px(2.))
                                            .rounded(px(6.))
                                            .bg(rgb(0x3A3018))
                                            .hover(|s| s.bg(rgb(0x4A3E20)))
                                            .cursor_pointer()
                                            .child("Reintentar ya")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                if !this.closed && this.live_tx.is_none() {
                                                    let pw = this.last_password.clone();
                                                    this.start(pw, cx);
                                                    cx.notify();
                                                }
                                            })),
                                    ),
                            ),
                    );
                }
                grid.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                        this.services_open = false;
                        window.focus(&this.focus, cx);
                        let (pt, side) = this.cell_at(ev.position);
                        let ty = if ev.click_count >= 3 {
                            SelectionType::Lines
                        } else if ev.click_count == 2 {
                            SelectionType::Semantic
                        } else {
                            SelectionType::Simple
                        };
                        this.panes[this.active].term.selection = Some(Selection::new(ty, pt, side));
                        this.selecting = true;
                        cx.notify();
                    }),
                )
                .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                    if this.selecting && ev.pressed_button == Some(MouseButton::Left) {
                        let (pt, side) = this.cell_at(ev.position);
                        if let Some(s) = this.panes[this.active].term.selection.as_mut() {
                            s.update(pt, side);
                        }
                        cx.notify();
                    }
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.selecting = false;
                        // Copiar al seleccionar (como en las terminales de Linux).
                        this.copy_selection(cx);
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, window, cx| {
                        window.focus(&this.focus, cx);
                        this.paste(cx);
                        cx.notify();
                    }),
                )
                .on_scroll(cx.listener(|this, ev: &ScrollWheelEvent, _, cx| {
                    let d = ev.delta.pixel_delta(px(LINE_H));
                    // En Windows, Shift + rueda llega como movimiento horizontal.
                    let dy = f32::from(if ev.modifiers.shift && d.y == px(0.) { d.x } else { d.y });
                    let lines = (dy / LINE_H).round() as i32;
                    if lines != 0 {
                        // Con Shift la rueda queda para AgentDesk aunque el programa use el mouse.
                        let mode = *this.panes[this.active].term.mode();
                        if !ev.modifiers.shift && mode.intersects(TermMode::MOUSE_MODE) {
                            this.panes[this.active].term.scroll_display(Scroll::Bottom);
                            let (pt, _) = this.cell_at(ev.position);
                            if let Some(b) = wheel_report(mode, lines, pt.column.0, pt.line.0.max(0) as usize) {
                                this.send(b);
                            }
                        } else if mode.contains(TermMode::ALT_SCREEN) {
                            let key = if lines > 0 { "\x1b[A" } else { "\x1b[B" };
                            this.send(key.repeat(lines.unsigned_abs() as usize).into_bytes());
                        } else {
                            this.panes[this.active].term.scroll_display(Scroll::Delta(lines));
                        }
                        cx.notify();
                    }
                }))
                .into_any_element()
            }
        };

        let proxies_pop = self.render_services_dropdown(p, cx);
        // Las pestañas se ven siempre (aunque haya una sola consola) y el + va pegado a la última.
        let strip = (self.phase == Phase::Live).then(|| self.render_panes_strip(p, cx));
        let bar_pop = self.render_bar_pop(cx);
        let live = self.phase == Phase::Live;
        let close_ask = self.render_close_ask(p, cx);

        div()
            .id("ssh-term")
            .track_focus(&self.focus)
            .key_context("SshTerminal")
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                // Solo cuando el foco está en la terminal (no en el copiloto u otro campo).
                if this.focus.is_focused(window) {
                    this.on_key(ev, cx);
                }
            }))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .when_some(header, |d, h| d.child(h))
            .when_some(strip, |d, st| d.child(st))
            .child(body)
            .when_some(overlay, |d, o| d.child(o))
            // Arrastrar archivos (capturas, logs) a la consola: se suben y se pega la ruta.
            .when(live, |d| {
                d.drag_over::<ExternalPaths>(move |s, _, _, _| s.border_2().border_color(rgb(p.accent)))
                    .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                        window.focus(&this.focus, cx);
                        this.upload_paths(paths.paths().to_vec(), cx);
                    }))
            })
            .when_some(proxies_pop, |d, pop| d.child(pop))
            .when_some(bar_pop, |d, pop| d.child(pop))
            .when_some(self.copilot.clone(), |d, c| d.child(c))
            .when_some(close_ask, |d, a| d.child(a))
    }
}

/// Lo que se le manda al programa por la rueda si pidió los eventos del mouse (opencode, htop,
/// vim con `mouse=a`): así se mueve su propio historial. `None` = no los pidió. `lines` > 0 es
/// hacia arriba; `col` y `row` cuentan desde 0. Va un evento por muesca (3 líneas), como en
/// las demás terminales: cuánto se mueve con cada uno lo decide el programa.
fn wheel_report(mode: TermMode, lines: i32, col: usize, row: usize) -> Option<Vec<u8>> {
    if lines == 0 || !mode.intersects(TermMode::MOUSE_MODE) {
        return None;
    }
    let button: u8 = if lines > 0 { 64 } else { 65 };
    let one = if mode.contains(TermMode::SGR_MOUSE) {
        format!("\x1b[<{button};{};{}M", col + 1, row + 1).into_bytes()
    } else {
        // Formato viejo: un byte por coordenada, hasta la 223.
        let c = |n: usize| 32 + (n + 1).min(223) as u8;
        vec![0x1b, b'[', b'M', 32 + button, c(col), c(row)]
    };
    Some(one.repeat(lines.unsigned_abs().div_ceil(3) as usize))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Necesita un sshd en 127.0.0.1:2222 (usuario juan / test1234), por ejemplo:
    /// docker run -d -p 2222:2222 -e PASSWORD_ACCESS=true -e USER_PASSWORD=test1234 -e USER_NAME=juan lscr.io/linuxserver/openssh-server
    #[::core::prelude::v1::test]
    #[ignore]
    fn ssh_shell_end_to_end() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let l = SshLaunch {
                device_id: Uuid::nil(),
                hostname: "demo".into(),
                tab_label: String::new(),
                public_code: "DEMO".into(),
                user: "juan".into(),
                device_password: None,
                save_device_password: false,
                server_url: "tcp://127.0.0.1:2222".into(),
                auth_token: String::new(),
                dark: true,
                known_fingerprint: None,
                on_fingerprint: Arc::new(|_, fp| println!("huella {fp}")),
                password: None,
                remember: false,
                on_password_ok: None,
                direct_addr: None,
                persist_key: None,
                persist: Default::default(),
                client: None,
                initial_services: Vec::new(),
                open_files: false,
                command: None,
                sftp_command: None,
                pve_guest: None,
            };
            let (tx, rx) = mpsc::unbounded_channel();
            let (etx, mut erx) = mpsc::unbounded_channel();
            let task = tokio::spawn(run_ssh(l, Some("test1234".into()), vec![(0, String::new())], 80, 24, rx, etx));
            let mut term = Term::new(TermConfig::default(), &Size { cols: 80, rows: 24 }, Listener::new(tx.clone()));
            let mut parser: Processor = Processor::new();
            let mut connected = false;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
            let mut sent = false;
            loop {
                let ev = tokio::time::timeout_at(deadline, erx.recv()).await.expect("timeout").expect("canal");
                match ev {
                    Ev::Connected => connected = true,
                    Ev::Data(_, d) => {
                        parser.advance(&mut term, &d);
                        if !sent {
                            sent = true;
                            tx.send(Cmd::Data(0, b"echo AGENTDESK_$((40+2))\r".to_vec())).unwrap();
                        }
                    }
                    Ev::Closed(e) | Ev::Lost(e) | Ev::AuthFailed(e) | Ev::Fatal(e) | Ev::NeedDevicePassword(e) => panic!("{e}"),
                    Ev::Status(_) | Ev::PaneEnded(..) | Ev::Adopted(_) => {}
                }
                let text: String = term
                    .grid()
                    .display_iter()
                    .map(|c| c.c)
                    .collect();
                if text.contains("AGENTDESK_42") {
                    break;
                }
            }
            assert!(connected);
            tx.send(Cmd::Close(Vec::new())).unwrap();
            let _ = tokio::time::timeout(Duration::from_secs(5), task).await;
        });
    }

    /// Corre una sesión con `persist_key`, escribe `cmd` y espera `want` en pantalla. Devuelve
    /// el canal de comandos y la tarea (para cortarla de golpe o cerrarla).
    async fn persistent_round(
        key: &str,
        cmd: &str,
        want: &str,
    ) -> (mpsc::UnboundedSender<Cmd>, tokio::task::JoinHandle<Result<(), SshErr>>) {
        persistent_round_as(key, "", cmd, want).await
    }

    fn demo_launch(key: &str, owner: &str) -> SshLaunch {
        SshLaunch {
            device_id: Uuid::nil(),
            hostname: "demo".into(),
            tab_label: String::new(),
            public_code: "DEMO".into(),
            user: "juan".into(),
            device_password: None,
            save_device_password: false,
            server_url: "tcp://127.0.0.1:2222".into(),
            auth_token: String::new(),
            dark: true,
            known_fingerprint: None,
            on_fingerprint: Arc::new(|_, _| {}),
            password: None,
            remember: false,
            on_password_ok: None,
            direct_addr: None,
            persist_key: Some(key.into()),
            persist: crate::ssh_persist::Persist { owner: owner.into(), adopt: false },
            client: None,
            initial_services: Vec::new(),
            open_files: false,
            command: None,
            sftp_command: None,
            pve_guest: None,
        }
    }

    async fn persistent_round_as(
        key: &str,
        owner: &str,
        cmd: &str,
        want: &str,
    ) -> (mpsc::UnboundedSender<Cmd>, tokio::task::JoinHandle<Result<(), SshErr>>) {
        let l = demo_launch(key, owner);
        let (tx, rx) = mpsc::unbounded_channel();
        let (etx, mut erx) = mpsc::unbounded_channel();
        let task = tokio::spawn(run_ssh(l, Some("test1234".into()), vec![(0, key.to_string())], 80, 24, rx, etx));
        let mut term = Term::new(TermConfig::default(), &Size { cols: 80, rows: 24 }, Listener::new(tx.clone()));
        let mut parser: Processor = Processor::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        let mut sent = false;
        loop {
            let ev = tokio::time::timeout_at(deadline, erx.recv()).await.expect("timeout").expect("canal");
            match ev {
                Ev::Data(_, d) => {
                    parser.advance(&mut term, &d);
                    if !sent {
                        sent = true;
                        tokio::time::sleep(Duration::from_millis(500)).await;
                        tx.send(Cmd::Data(0, cmd.as_bytes().to_vec())).unwrap();
                    }
                }
                Ev::Closed(e) | Ev::Lost(e) | Ev::AuthFailed(e) | Ev::Fatal(e) | Ev::NeedDevicePassword(e) => panic!("{e}"),
                _ => {}
            }
            let text: String = term.grid().display_iter().map(|c| c.c).collect();
            if text.contains(want) {
                return (tx, task);
            }
        }
    }

    /// La rueda llega al programa que pidió el mouse aunque se vea por tmux, que no activa la
    /// pantalla alternativa en nuestra terminal (así corre opencode).
    #[::core::prelude::v1::test]
    fn wheel_goes_to_program_with_mouse() {
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut term = Term::new(TermConfig::default(), &Size { cols: 80, rows: 24 }, Listener::new(tx));
        let mut parser: Processor = Processor::new();
        assert_eq!(wheel_report(*term.mode(), 3, 0, 0), None);

        // Lo que manda tmux cuando arranca opencode.
        parser.advance(&mut term, b"\x1b[?1006h\x1b[?1000h\x1b[?1002h\x1b[?1003h");
        assert!(!term.mode().contains(TermMode::ALT_SCREEN));
        assert_eq!(wheel_report(*term.mode(), 3, 39, 7).unwrap(), b"\x1b[<64;40;8M");
        assert_eq!(wheel_report(*term.mode(), -6, 39, 7).unwrap(), b"\x1b[<65;40;8M\x1b[<65;40;8M");
        assert_eq!(wheel_report(*term.mode(), 1, 0, 0).unwrap(), b"\x1b[<64;1;1M");
        assert_eq!(wheel_report(*term.mode(), 0, 0, 0), None);

        // Sin SGR, el formato viejo; lejos a la derecha no se pasa de un byte.
        parser.advance(&mut term, b"\x1b[?1006l");
        assert_eq!(wheel_report(*term.mode(), 3, 0, 1).unwrap(), b"\x1b[M\x60\x21\x22");
        assert_eq!(wheel_report(*term.mode(), 3, 390, 0).unwrap(), b"\x1b[M\x60\xff\x21");

        // Al salir, la rueda vuelve a mover el historial de la consola.
        parser.advance(&mut term, b"\x1b[?1000l\x1b[?1002l\x1b[?1003l");
        assert_eq!(wheel_report(*term.mode(), 3, 0, 0), None);
    }

    /// Lo mismo contra un servidor real, por la sesión de tmux que abre AgentDesk (mismo sshd
    /// que `ssh_persistent_reattach`): el programa recibe la rueda.
    #[::core::prelude::v1::test]
    #[ignore]
    fn ssh_wheel_through_tmux() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let key = new_persist_key();
            let (tx, rx) = mpsc::unbounded_channel();
            let (etx, mut erx) = mpsc::unbounded_channel();
            let l = demo_launch(&key, "");
            let task = tokio::spawn(run_ssh(l, Some("test1234".into()), vec![(0, key.clone())], 80, 24, rx, etx));
            let mut term = Term::new(TermConfig::default(), &Size { cols: 80, rows: 24 }, Listener::new(tx.clone()));
            let mut parser: Processor = Processor::new();
            let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
            let (mut started, mut scrolled) = (false, false);
            loop {
                let ev = tokio::time::timeout_at(deadline, erx.recv()).await.expect("timeout").expect("canal");
                let Ev::Data(_, d) = ev else { continue };
                parser.advance(&mut term, &d);
                if !started {
                    started = true;
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    tx.send(Cmd::Data(0, b"printf '\\033[?1049h\\033[?1000h\\033[?1006h'; cat\r".to_vec())).unwrap();
                }
                if !scrolled {
                    if let Some(b) = wheel_report(*term.mode(), 3, 39, 7) {
                        assert!(!term.mode().contains(TermMode::ALT_SCREEN));
                        scrolled = true;
                        tx.send(Cmd::Data(0, b)).unwrap();
                    }
                }
                let text: String = term.grid().display_iter().map(|c| c.c).collect();
                if text.contains("^[[<64;40;8M") {
                    break;
                }
            }
            tx.send(Cmd::Close(vec![key])).unwrap();
            let _ = tokio::time::timeout(Duration::from_secs(5), task).await;
        });
    }

    /// Persistencia con tmux: se corta la conexión de golpe y al volver con la misma clave
    /// sigue la misma shell (con su variable); cerrar a propósito mata la sesión de tmux.
    /// Mismo sshd que el test anterior, con tmux instalado.
    #[::core::prelude::v1::test]
    #[ignore]
    fn ssh_persistent_reattach() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let key = new_persist_key();
            let (_tx, task) = persistent_round(&key, "MARCA=persiste_$((40+2)); echo uno_$((1+1))\r", "uno_2").await;
            // Corte de golpe (como si se cayera la red): se suelta la conexión sin cerrar nada.
            task.abort();
            tokio::time::sleep(Duration::from_millis(800)).await;
            let (tx, task) = persistent_round(&key, "echo vuelta_$MARCA\r", "vuelta_persiste_42").await;
            tx.send(Cmd::Close(vec![key.clone()])).unwrap();
            let _ = tokio::time::timeout(Duration::from_secs(8), task).await;
            let out = std::process::Command::new("sh")
                .arg("-c")
                .arg(format!("su juan -c 'tmux -L agentdesk has-session -t {}' 2>&1; echo rc=$?", tmux_session(&key)))
                .output()
                .unwrap();
            let out = String::from_utf8_lossy(&out.stdout);
            assert!(!out.contains("rc=0"), "la sesión de tmux sigue viva: {out}");
        });
    }


    /// Dejar abierta y volver: la sesión en uso se detecta, sin matarla queda en el servidor, la
    /// encuentra solo su dueño (otro usuario de AgentDesk o de Linux, no) y nunca si alguien la
    /// está viendo. Mismo sshd con tmux, y otro usuario de Linux `ana` con la misma contraseña.
    #[::core::prelude::v1::test]
    #[ignore]
    fn ssh_keep_open_and_adopt_by_owner() {
        async fn connect(user: &str) -> russh::client::Handle<Handler> {
            let mut s = russh::client::connect(
                Arc::new(russh::client::Config::default()),
                "127.0.0.1:2222",
                Handler { known: None, seen: Arc::new(Mutex::new(None)) },
            )
            .await
            .unwrap();
            assert!(s.authenticate_password(user, "test1234").await.unwrap().success());
            s
        }
        async fn probe(tx: &mpsc::UnboundedSender<Cmd>, key: &str) -> Option<Vec<String>> {
            let (rtx, rrx) = tokio::sync::oneshot::channel();
            tx.send(Cmd::Probe(vec![key.into()], rtx)).unwrap();
            rrx.await.unwrap().expect("sin respuesta").remove(&tmux_session(key))
        }
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let key = new_persist_key();
            let (owner, other) = (Uuid::new_v4().to_string(), Uuid::new_v4().to_string());
            let (juan, ana) = (connect("juan").await, connect("ana").await);
            let (tx, task) = persistent_round_as(&key, &owner, "echo listo_$((1+1))\r", "listo_2").await;
            assert_eq!(probe(&tx, &key).await, Some(vec![]), "el shell solo no es algo corriendo");
            assert_eq!(probe(&tx, "noexiste").await, None);
            tx.send(Cmd::Data(0, b"MARCA=sigue_$((40+2)); sleep 987\r".to_vec())).unwrap();
            tokio::time::sleep(Duration::from_millis(700)).await;
            assert_eq!(probe(&tx, &key).await, Some(vec!["sleep 987".to_string()]));
            assert!(kept_sessions(&juan, &owner).await.is_empty(), "alguien la está viendo");

            // Dejarla abierta.
            tx.send(Cmd::Close(Vec::new())).unwrap();
            let _ = tokio::time::timeout(Duration::from_secs(8), task).await;
            tokio::time::sleep(Duration::from_millis(700)).await;
            assert_eq!(kept_sessions(&juan, &owner).await, vec![key.clone()]);
            assert!(kept_sessions(&juan, &other).await.is_empty(), "la ve otro usuario de AgentDesk");
            assert!(kept_sessions(&juan, "").await.is_empty());
            assert!(kept_sessions(&ana, &owner).await.is_empty(), "la ve otro usuario de Linux");

            // Una pestaña nueva (otra clave) vuelve a ella, con lo que estaba corriendo.
            let mut l = demo_launch(&new_persist_key(), &owner);
            l.persist.adopt = true;
            let (tx, rx) = mpsc::unbounded_channel();
            let (etx, mut erx) = mpsc::unbounded_channel();
            let task = tokio::spawn(run_ssh(l, Some("test1234".into()), vec![(0, new_persist_key())], 80, 24, rx, etx));
            let mut adopted = None;
            loop {
                match tokio::time::timeout(Duration::from_secs(10), erx.recv()).await.expect("timeout").expect("canal") {
                    Ev::Adopted(v) => adopted = Some(v),
                    Ev::Connected => break,
                    _ => {}
                }
            }
            assert_eq!(adopted, Some(vec![(0, key.clone())]));
            tokio::time::sleep(Duration::from_millis(500)).await;
            assert_eq!(probe(&tx, &key).await, Some(vec!["sleep 987".to_string()]));

            // Terminar: no queda nada para volver.
            tx.send(Cmd::Close(vec![key.clone()])).unwrap();
            let _ = tokio::time::timeout(Duration::from_secs(8), task).await;
            tokio::time::sleep(Duration::from_millis(500)).await;
            assert!(kept_sessions(&juan, &owner).await.is_empty());
        });
    }

    /// Subpestañas, subida de archivos y avisos por la misma conexión (mismo sshd con tmux):
    /// otra consola con su tmux, `Upload` guarda en ~/.agentdesk/pegadas con permiso 600, la
    /// campana, el título y un OSC 9 envuelto para tmux llegan a la terminal de AgentDesk, y
    /// cerrar la subpestaña termina su sesión de tmux.
    #[::core::prelude::v1::test]
    #[ignore]
    fn ssh_subpanes_upload_and_signals() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (k0, k1) = (new_persist_key(), new_persist_key());
            let l = SshLaunch {
                device_id: Uuid::nil(),
                hostname: "demo".into(),
                tab_label: String::new(),
                public_code: "DEMO".into(),
                user: "juan".into(),
                device_password: None,
                save_device_password: false,
                server_url: "tcp://127.0.0.1:2222".into(),
                auth_token: String::new(),
                dark: true,
                known_fingerprint: None,
                on_fingerprint: Arc::new(|_, _| {}),
                password: None,
                remember: false,
                on_password_ok: None,
                direct_addr: None,
                persist_key: None,
                persist: Default::default(),
                client: None,
                initial_services: Vec::new(),
                open_files: false,
                command: None,
                sftp_command: None,
                pve_guest: None,
            };
            let (tx, rx) = mpsc::unbounded_channel();
            let (etx, mut erx) = mpsc::unbounded_channel();
            let task = tokio::spawn(run_ssh(l, Some("test1234".into()), vec![(0, k0.clone())], 80, 24, rx, etx));
            let ctx: CmdTx = Arc::new(Mutex::new(tx.clone()));
            let mut panes = vec![Pane::new(0, k0.clone(), ctx.clone(), 80, 24), Pane::new(1, k1.clone(), ctx.clone(), 80, 24)];
            let text = |p: &Pane| -> String { p.term.grid().display_iter().map(|c| c.c).collect() };
            let mut osc_msgs: Vec<String> = Vec::new();
            // Espera hasta que `pred` se cumpla procesando la salida de las dos consolas.
            macro_rules! wait_for {
                ($what:expr, $pred:expr) => {{
                    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
                    loop {
                        if $pred(&panes, &osc_msgs) {
                            break;
                        }
                        let ev = tokio::time::timeout_at(deadline, erx.recv()).await.expect($what).expect("canal");
                        match ev {
                            Ev::Data(id, d) => {
                                let p = &mut panes[id as usize];
                                osc_msgs.extend(p.osc.feed(&d));
                                p.parser.advance(&mut p.term, &d);
                                let sig = std::mem::take(&mut *p.sig.lock().unwrap());
                                if sig.bell {
                                    osc_msgs.push(format!("BELL{id}"));
                                }
                                if let Some(t) = sig.title {
                                    p.title = t;
                                }
                            }
                            Ev::Closed(e) | Ev::Lost(e) | Ev::AuthFailed(e) | Ev::Fatal(e) | Ev::NeedDevicePassword(e) => panic!("{e}"),
                            Ev::PaneEnded(id, why) => panic!("consola {id} terminó: {why:?}"),
                            _ => {}
                        }
                    }
                }};
            }
            wait_for!("primera consola", |p: &Vec<Pane>, _: &Vec<String>| text(&p[0]).contains('$'));
            tx.send(Cmd::OpenPane(1, k1.clone())).unwrap();
            wait_for!("segunda consola", |p: &Vec<Pane>, _: &Vec<String>| text(&p[1]).contains('$'));
            tx.send(Cmd::Data(1, b"echo DOS_$((1+1))\r".to_vec())).unwrap();
            tx.send(Cmd::Data(0, b"echo UNO_$((0+1))\r".to_vec())).unwrap();
            wait_for!("eco en cada consola", |p: &Vec<Pane>, _: &Vec<String>| text(&p[1]).contains("DOS_2") && text(&p[0]).contains("UNO_1"));
            assert!(!text(&panes[0]).contains("DOS_2"), "la salida de una consola apareció en la otra");

            // Subida (como una captura pegada).
            let bytes: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
            let (rtx, rrx) = tokio::sync::oneshot::channel();
            tx.send(Cmd::Upload("captura-prueba.png".into(), bytes.clone(), rtx)).unwrap();
            let path = tokio::time::timeout(Duration::from_secs(20), rrx).await.unwrap().unwrap().unwrap();
            assert_eq!(path, "/home/juan/.agentdesk/pegadas/captura-prueba.png");
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
            }

            // Avisos: campana, título y notificación OSC 9 por la pasarela de tmux.
            tx.send(Cmd::Data(0, b"printf '\\a'; printf '\\033]2;mi-titulo\\007'; printf '\\033Ptmux;\\033\\033]9;Agente listo\\007\\033\\\\'\r".to_vec())).unwrap();
            wait_for!("avisos", |p: &Vec<Pane>, m: &Vec<String>| {
                m.iter().any(|x| x == "BELL0") && m.iter().any(|x| x == "Agente listo") && p[0].title == "mi-titulo"
            });

            // Cerrar la subpestaña termina su tmux; la otra sigue.
            tx.send(Cmd::ClosePane(1, true)).unwrap();
            tokio::time::sleep(Duration::from_millis(1500)).await;
            let has = |k: &str| {
                std::process::Command::new("sh")
                    .arg("-c")
                    .arg(format!("su juan -c 'tmux -L agentdesk has-session -t {}' >/dev/null 2>&1; echo $?", tmux_session(k)))
                    .output()
                    .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "0")
                    .unwrap_or(false)
            };
            assert!(!has(&k1), "la sesión de tmux de la subpestaña sigue viva");
            assert!(has(&k0), "la consola principal se cerró");
            tx.send(Cmd::Close(vec![k0.clone()])).unwrap();
            let _ = tokio::time::timeout(Duration::from_secs(8), task).await;
            assert!(!has(&k0));
        });
    }
}

/// ¿La tecla con AltGr dio un carácter propio? (`ñ` con la N, `@` con el 2…). Si el carácter
/// es la misma letra de la tecla o un carácter de control, es un atajo (Ctrl+Alt+letra).
fn altgr_produces_text(key: &str, ch: &str) -> bool {
    if ch.is_empty() || ch.chars().any(|c| c.is_control()) {
        return false;
    }
    !ch.eq_ignore_ascii_case(key)
}

#[cfg(test)]
mod altgr_tests {
    use super::altgr_produces_text;

    #[::core::prelude::v1::test]
    fn altgr_letters_are_text() {
        assert!(altgr_produces_text("n", "ñ"));
        assert!(altgr_produces_text("2", "@"));
        assert!(!altgr_produces_text("n", "n"));
        assert!(!altgr_produces_text("n", "\u{e}"));
    }
}
