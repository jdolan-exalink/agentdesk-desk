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
use std::time::Duration;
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
    pub public_code: String,
    pub user: String,
    pub device_password: Option<String>,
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
    /// Cliente principal (para leer proxys configurados y abrir/reutilizar túneles compartidos).
    pub client: Option<WeakEntity<crate::Client>>,
    /// Servicios iniciales cargados antes de abrir la pestaña (para SSH directo sin leer `Client` en `new`).
    pub initial_services: Vec<crate::service_proxy::ServiceItem>,
    /// Abrir el explorador de archivos (SFTP) apenas entre la sesión.
    pub open_files: bool,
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
fn persistent_shell_cmd(key: &str) -> String {
    let n = tmux_session(key);
    format!(
        "exec sh -c 'N={n}; set -f; \
if command -v tmux >/dev/null 2>&1; then \
T=\"tmux -u -L agentdesk -f /dev/null\"; \
$T has-session -t $N 2>/dev/null || $T new-session -d -s $N 2>/dev/null; \
if $T has-session -t $N 2>/dev/null; then \
for o in \"status off\" \"prefix None\" \"prefix2 None\" \"history-limit 20000\" \"mouse off\" \"set-clipboard off\" \"destroy-unattached off\"; do $T set -g $o >/dev/null 2>&1; done; \
$T set -s escape-time 0 >/dev/null 2>&1; \
$T show -g terminal-overrides 2>/dev/null | grep -q smcup@ || $T set -ga terminal-overrides \",xterm*:smcup@:rmcup@\" >/dev/null 2>&1; \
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
    Data(Vec<u8>),
    Resize(u16, u16),
    /// Cortar; `true` además termina la sesión persistente del servidor.
    Close(bool),
    /// Abrir un canal con el subsistema SFTP en esta conexión (para el explorador de archivos).
    OpenSftp(tokio::sync::oneshot::Sender<Result<crate::sftp_files::SftpStream, String>>),
}

enum Ev {
    Status(String),
    Connected,
    Data(Vec<u8>),
    Closed(String),
    /// Se cortó el transporte (p. ej. el agente se reinició): reconectar sola.
    Lost(String),
    AuthFailed(String),
    /// Error que no se arregla reintentando (huella cambiada, falta la contraseña del equipo).
    Fatal(String),
}

/// Respuestas de la terminal hacia el servidor. El canal se cambia en cada reconexión sin
/// recrear la terminal (así no se pierde el historial).
#[derive(Clone)]
struct Listener(Arc<Mutex<mpsc::UnboundedSender<Cmd>>>);
impl Listener {
    fn new(tx: mpsc::UnboundedSender<Cmd>) -> Self {
        Self(Arc::new(Mutex::new(tx)))
    }
}
impl EventListener for Listener {
    fn send_event(&self, ev: TermEvent) {
        if let TermEvent::PtyWrite(s) = ev {
            let _ = self.0.lock().unwrap().send(Cmd::Data(s.into_bytes()));
        }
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
}

#[derive(PartialEq)]
enum Phase {
    Login,
    Connecting,
    Live,
    Ended(String),
}

pub struct SshTerm {
    launch: SshLaunch,
    phase: Phase,
    status: String,
    term: Term<Listener>,
    parser: Processor,
    /// Canal que usa la terminal para responder (se apunta al de cada conexión).
    listener: Listener,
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
    /// Ventana del explorador de archivos (SFTP) de este servidor.
    files_win: Option<WindowHandle<crate::file_browser::FileBrowser>>,
}

impl SshTerm {
    pub fn new(launch: SshLaunch, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (cmd_tx, _) = mpsc::unbounded_channel();
        let listener = Listener::new(cmd_tx);
        let term = Term::new(TermConfig::default(), &Size { cols: 100, rows: 30 }, listener.clone());
        let focus = cx.focus_handle();
        let mut launch = launch;
        if launch.persist_key.as_deref().is_none_or(|k| k.is_empty()) {
            launch.persist_key = Some(new_persist_key());
        }
        let initial_services = launch.initial_services.clone();
        let mut s = Self {
            launch,
            phase: Phase::Login,
            status: String::new(),
            term,
            parser: Processor::new(),
            listener,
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
        if s.launch.client.is_some() && s.launch.direct_addr.is_none() {
            s.load_services(cx);
        }
        s
    }

    fn service_target_key(&self) -> String {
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
                    if is_direct {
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

    fn render_services_dropdown(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        if !self.services_open {
            return None;
        }
        let client_weak = self.launch.client.as_ref()?.clone();
        let active_list = crate::service_proxy::active_tunnels_for_key(&self.service_target_key());
        let target = self.service_popup_target();

        let mut rows = div().id("ssh-proxies-list").max_h(px(260.)).overflow_y_scroll().flex().flex_col().gap(px(5.));
        if self.services_loading && self.services.is_empty() {
            rows = rows.child(div().text_xs().text_color(rgb(p.muted)).py(px(6.)).child("Cargando proxys…"));
        } else if self.services.is_empty() {
            rows = rows.child(
                div()
                    .text_xs()
                    .text_color(rgb(p.muted))
                    .py(px(6.))
                    .child("Sin proxys configurados para este equipo."),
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
                    .child(div().flex_1().text_xs().font_semibold().child("Proxys configurados"))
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
            );

        Some(
            div()
                .absolute()
                .top(px(42.))
                .right(px(12.))
                .child(card),
        )
    }

    pub fn label(&self) -> String {
        format!("{} (SSH)", self.launch.hostname)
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
        let content = self.term.renderable_content();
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
    /// Cierra la pestaña. `end_remote` también termina la sesión persistente del servidor
    /// (cerrar a propósito); sin eso queda viva para volver (p. ej. al reiniciar el cliente).
    pub fn finish_with(&mut self, end_remote: bool) {
        if let Some(tx) = &self.live_tx {
            let _ = tx.send(Cmd::Close(end_remote));
        }
        self.closed = true;
    }
    pub fn finish(&mut self) {
        self.finish_with(true);
    }

    /// Lo necesario para volver a abrir esta pestaña al reiniciar el cliente.
    pub fn saved(&self) -> Option<crate::session_restore::SavedTab> {
        if self.closed || matches!(self.phase, Phase::Ended(_)) || self.launch.server_url.starts_with("tcp://") {
            return None;
        }
        let key = self.launch.persist_key.clone().unwrap_or_default();
        Some(if self.launch.direct_addr.is_some() {
            crate::session_restore::SavedTab::DirectSsh { entry_id: self.launch.device_id, user: self.launch.user.clone(), persist_key: key }
        } else {
            crate::session_restore::SavedTab::Ssh { device_id: self.launch.device_id, user: self.launch.user.clone(), persist_key: key }
        })
    }

    /// Espera antes del reintento `n` (1, 2, 4, 8, 15 y después cada 30 s).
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
        *self.listener.0.lock().unwrap() = tx.clone();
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
        crate::host::runtime().spawn(async move {
            let res = run_ssh(l, password, cols, rows, rx, ev_tx.clone()).await;
            let _ = ev_tx.send(match res {
                Ok(()) => Ev::Closed("La sesión SSH terminó.".into()),
                Err(SshErr::Auth(e)) => Ev::AuthFailed(e),
                Err(SshErr::Lost(e)) => Ev::Lost(e),
                Err(SshErr::Fatal(e)) => Ev::Fatal(e),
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
                                this.retries = 0;
                                this.reconnecting = None;
                                this.was_live = true;
                                this.phase = Phase::Live;
                                this.want_focus = true;
                                this.status.clear();
                                if std::mem::take(&mut this.launch.open_files) {
                                    this.open_files(cx);
                                }
                            }
                            Ev::Data(d) => {
                                this.parser.advance(&mut this.term, &d);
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
        let sender = self.listener.0.clone();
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

    fn send(&self, bytes: Vec<u8>) {
        if let Some(tx) = &self.live_tx {
            let _ = tx.send(Cmd::Data(bytes));
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else { return };
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        if self.term.mode().contains(TermMode::BRACKETED_PASTE) {
            self.send(format!("\x1b[200~{text}\x1b[201~").into_bytes());
        } else {
            self.send(text.into_bytes());
        }
        self.term.scroll_display(Scroll::Bottom);
    }

    fn copy_selection(&mut self, cx: &mut Context<Self>) -> bool {
        if let Some(s) = self.term.selection_to_string().filter(|s| !s.is_empty()) {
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
        let off = self.term.grid().display_offset() as i32;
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
                }
            }
            "backspace" => {
                self.login_buf.pop();
            }
            "escape" => {
                self.login_buf.clear();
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
                _ => {}
            }
        }
        if m.shift && k.key == "insert" {
            self.paste(cx);
            return;
        }
        if m.shift && (k.key == "pageup" || k.key == "pagedown") {
            self.term.scroll_display(if k.key == "pageup" { Scroll::PageUp } else { Scroll::PageDown });
            cx.notify();
            return;
        }
        let app = self.term.mode().contains(TermMode::APP_CURSOR);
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
        let bytes: Option<Vec<u8>> = if let Some(s) = seq {
            Some(s.into_bytes())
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
        if let Some(b) = bytes {
            self.term.selection = None;
            self.term.scroll_display(Scroll::Bottom);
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
            self.term.resize(Size { cols, rows });
            if let Some(tx) = &self.live_tx {
                let _ = tx.send(Cmd::Resize(cols as u16, rows as u16));
            }
        }
    }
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
    let seen = Arc::new(Mutex::new(None));
    let config = Arc::new(russh::client::Config {
        keepalive_interval: Some(Duration::from_secs(30)),
        ..Default::default()
    });
    let mut session = russh::client::connect_stream(
        config,
        tcp,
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
        let r = reqwest::Client::new()
            .post(format!("{}/api/v1/devices/{}/ssh", l.server_url, l.device_id))
            .bearer_auth(&l.auth_token)
            .json(&serde_json::json!({ "device_password": l.device_password }))
            .send()
            .await?;
        if !r.status().is_success() {
            let t = r.text().await.unwrap_or_default();
            let msg = serde_json::from_str::<serde_json::Value>(&t)
                .ok()
                .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_string))
                .unwrap_or(t);
            return Err(if msg.contains("device_password_required") {
                SshErr::Fatal("Este servidor tiene contraseña de acceso: cerrá la pestaña y volvé a abrir SSH escribiéndola.".into())
            } else {
                SshErr::Other(format!("No se pudo abrir el túnel: {msg}"))
            });
        }
        let t: SshTunnelResponse = r.json().await?;
        let url = format!("{}{}?role=viewer&token={}", ws_base(&l.server_url), t.relay_path, t.viewer_relay_token);
        let (ws, _) = agentdesk_transport::connect_ws(url.as_str()).await?;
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
    let mut ch = session.channel_open_session().await?;
    ch.request_pty(false, "xterm-256color", cols, rows, 0, 0, &[]).await?;
    match l.persist_key.as_deref().filter(|k| !k.is_empty()) {
        Some(k) => ch.exec(false, persistent_shell_cmd(k)).await?,
        None => ch.request_shell(false).await?,
    }
    let _ = ev.send(Ev::Connected);
    let mut exited = false;
    loop {
        tokio::select! {
            msg = ch.wait() => match msg {
                Some(russh::ChannelMsg::Data { data }) => { let _ = ev.send(Ev::Data(data.to_vec())); }
                Some(russh::ChannelMsg::ExtendedData { data, .. }) => { let _ = ev.send(Ev::Data(data.to_vec())); }
                Some(russh::ChannelMsg::ExitStatus { .. }) | Some(russh::ChannelMsg::Eof) | Some(russh::ChannelMsg::Close) => { exited = true; break }
                None => break,
                _ => {}
            },
            c = cmds.recv() => match c {
                Some(Cmd::Data(b)) => { ch.data(&b[..]).await?; }
                Some(Cmd::Resize(c, r)) => { let _ = ch.window_change(c as u32, r as u32, 0, 0).await; }
                Some(Cmd::OpenSftp(reply)) => {
                    let r = async {
                        let sc = session.channel_open_session().await.map_err(|e| format!("SFTP: {e}"))?;
                        sc.request_subsystem(true, "sftp").await.map_err(|e| format!("SFTP: {e}"))?;
                        Ok::<crate::sftp_files::SftpStream, String>(Box::new(sc.into_stream()))
                    }
                    .await;
                    let _ = reply.send(r);
                }
                Some(Cmd::Close(kill)) => {
                    if kill {
                        if let Some(k) = l.persist_key.as_deref().filter(|k| !k.is_empty()) {
                            if let Ok(kc) = session.channel_open_session().await {
                                let _ = kc.exec(true, kill_cmd(k)).await;
                                let mut kc = kc;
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
                    }
                    exited = true;
                    break
                }
                None => { exited = true; break }
            }
        }
    }
    let _ = ch.close().await;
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

        let active_proxy_count = crate::service_proxy::active_tunnels_for_key(&self.service_target_key()).len();
        let svc_total = self.services.len();
        let has_client = self.launch.client.is_some();

        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(px(40.))
            .px(px(12.))
            .bg(rgb(0x0B0E14))
            .border_b_1()
            .border_color(rgb(0x1E2430))
            .text_color(rgb(0xE9ECF2))
            .child(Icon::new(IconName::SquareTerminal).size(px(16.)).text_color(rgb(p.accent)))
            .child(div().text_sm().font_semibold().child(if self.launch.user.is_empty() {
                self.launch.hostname.clone()
            } else {
                format!("{}@{}", self.launch.user, self.launch.hostname)
            }))
            .child(div().text_xs().text_color(rgb(0x8C95A8)).font_family(MONO).child(self.launch.public_code.clone()))
            .child(div().flex_1())
            .child(div().text_xs().text_color(rgb(0x8C95A8)).child("Seleccionar copia · clic derecho pega · Ctrl+Shift+C/V"))
            .when(has_client, |d| {
                let open = self.services_open;
                let badge = if active_proxy_count > 0 && svc_total > 0 {
                    Some(format!("{active_proxy_count}/{svc_total}"))
                } else if active_proxy_count > 0 {
                    Some(active_proxy_count.to_string())
                } else if svc_total > 0 {
                    Some(svc_total.to_string())
                } else {
                    None
                };
                d.child(
                    div()
                        .id("ssh-proxies")
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .h(px(26.))
                        .px(px(9.))
                        .rounded(px(7.))
                        .border_1()
                        .border_color(rgb(if open || active_proxy_count > 0 { p.accent } else { 0x1E2430 }))
                        .bg(rgb(if open { 0x151A24 } else { 0x0F131B }))
                        .cursor_pointer()
                        .text_xs()
                        .text_color(rgb(0xE9ECF2))
                        .hover(|s| s.bg(rgb(0x151A24)))
                        .tooltip(tip("Proxys y servicios configurados para este equipo"))
                        .child(
                            Icon::new(IconName::Globe)
                                .size(px(13.))
                                .text_color(rgb(if active_proxy_count > 0 { p.success } else { p.accent })),
                        )
                        .child("Proxys")
                        .when_some(badge, |d, b| {
                            d.child(
                                div()
                                    .px(px(5.))
                                    .rounded_full()
                                    .bg(rgb(if active_proxy_count > 0 { p.success } else { 0x222838 }))
                                    .text_color(rgb(if active_proxy_count > 0 { 0x0B0E14 } else { 0xDCDFE4 }))
                                    .text_size(px(10.))
                                    .font_family(MONO)
                                    .child(b),
                            )
                        })
                        .child(
                            Icon::new(if open { IconName::ChevronUp } else { IconName::ChevronDown })
                                .size(px(12.))
                                .text_color(rgb(0x8C95A8)),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.services_open = !this.services_open;
                            if this.services_open {
                                this.services_status.clear();
                                this.load_services(cx);
                            }
                            cx.notify();
                        })),
                )
            })
            .when(self.phase == Phase::Live, |d| {
                d.child(
                    icon_btn_sm("ssh-files", IconName::FolderUp, "Archivos (subir y bajar por SFTP)", false, p)
                        .on_click(cx.listener(|this, _, _, cx| this.open_files(cx))),
                )
            })
            .child(icon_btn_sm("ssh-copy", IconName::Copy, "Copiar selección", false, p).on_click(cx.listener(|this, _, _, cx| {
                this.copy_selection(cx);
            })))
            .child(icon_btn_sm("ssh-paste", IconName::ClipboardPaste, "Pegar", false, p).on_click(cx.listener(|this, _, window, cx| {
                this.paste(cx);
                window.focus(&this.focus, cx);
            })))
            .when(self.launch.direct_addr.is_none(), |d| d.child(
                icon_btn_sm(
                    "ssh-ai",
                    IconName::Bot,
                    "Copiloto IA para este servidor",
                    self.copilot.as_ref().is_some_and(|c| c.read(cx).visible),
                    p,
                )
                .on_click(cx.listener(|this, _, window, cx| this.toggle_copilot(window, cx))),
            ));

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
                if !typing_user {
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
                let hint = if typing_user {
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
                                .when(self.launch.on_password_ok.is_some(), |d| {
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
                let content = self.term.renderable_content();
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
                        this.term.selection = Some(Selection::new(ty, pt, side));
                        this.selecting = true;
                        cx.notify();
                    }),
                )
                .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                    if this.selecting && ev.pressed_button == Some(MouseButton::Left) {
                        let (pt, side) = this.cell_at(ev.position);
                        if let Some(s) = this.term.selection.as_mut() {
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
                    let dy = f32::from(ev.delta.pixel_delta(px(LINE_H)).y);
                    let lines = (dy / LINE_H).round() as i32;
                    if lines != 0 {
                        if this.term.mode().contains(TermMode::ALT_SCREEN) {
                            let key = if lines > 0 { "\x1b[A" } else { "\x1b[B" };
                            this.send(key.repeat(lines.unsigned_abs() as usize).into_bytes());
                        } else {
                            this.term.scroll_display(Scroll::Delta(lines));
                        }
                        cx.notify();
                    }
                }))
                .into_any_element()
            }
        };

        let proxies_pop = self.render_services_dropdown(p, cx);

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
            .child(header)
            .child(body)
            .when_some(proxies_pop, |d, pop| d.child(pop))
            .when_some(self.copilot.clone(), |d, c| d.child(c))
    }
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
                public_code: "DEMO".into(),
                user: "juan".into(),
                device_password: None,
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
                client: None,
                initial_services: Vec::new(),
                open_files: false,
            };
            let (tx, rx) = mpsc::unbounded_channel();
            let (etx, mut erx) = mpsc::unbounded_channel();
            let task = tokio::spawn(run_ssh(l, Some("test1234".into()), 80, 24, rx, etx));
            let mut term = Term::new(TermConfig::default(), &Size { cols: 80, rows: 24 }, Listener::new(tx.clone()));
            let mut parser: Processor = Processor::new();
            let mut connected = false;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
            let mut sent = false;
            loop {
                let ev = tokio::time::timeout_at(deadline, erx.recv()).await.expect("timeout").expect("canal");
                match ev {
                    Ev::Connected => connected = true,
                    Ev::Data(d) => {
                        parser.advance(&mut term, &d);
                        if !sent {
                            sent = true;
                            tx.send(Cmd::Data(b"echo AGENTDESK_$((40+2))\r".to_vec())).unwrap();
                        }
                    }
                    Ev::Closed(e) | Ev::Lost(e) | Ev::AuthFailed(e) | Ev::Fatal(e) => panic!("{e}"),
                    Ev::Status(_) => {}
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
            tx.send(Cmd::Close(true)).unwrap();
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
        let l = SshLaunch {
            device_id: Uuid::nil(),
            hostname: "demo".into(),
            public_code: "DEMO".into(),
            user: "juan".into(),
            device_password: None,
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
            client: None,
            initial_services: Vec::new(),
            open_files: false,
        };
        let (tx, rx) = mpsc::unbounded_channel();
        let (etx, mut erx) = mpsc::unbounded_channel();
        let task = tokio::spawn(run_ssh(l, Some("test1234".into()), 80, 24, rx, etx));
        let mut term = Term::new(TermConfig::default(), &Size { cols: 80, rows: 24 }, Listener::new(tx.clone()));
        let mut parser: Processor = Processor::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        let mut sent = false;
        loop {
            let ev = tokio::time::timeout_at(deadline, erx.recv()).await.expect("timeout").expect("canal");
            match ev {
                Ev::Data(d) => {
                    parser.advance(&mut term, &d);
                    if !sent {
                        sent = true;
                        tokio::time::sleep(Duration::from_millis(500)).await;
                        tx.send(Cmd::Data(cmd.as_bytes().to_vec())).unwrap();
                    }
                }
                Ev::Closed(e) | Ev::Lost(e) | Ev::AuthFailed(e) | Ev::Fatal(e) => panic!("{e}"),
                _ => {}
            }
            let text: String = term.grid().display_iter().map(|c| c.c).collect();
            if text.contains(want) {
                return (tx, task);
            }
        }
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
            tx.send(Cmd::Close(true)).unwrap();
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

}
