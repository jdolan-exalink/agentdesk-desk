//! Pestaña de Escritorio remoto RDP integrada (conexiones «RDP directo», sin agente).
//! La imagen y la entrada van por `rdp_engine` (IronRDP); el teclado se traduce con el
//! mismo modelo que el visor de AgentDesk (`remote_keys`), así se comporta igual.

use crate::rdp_engine::{self, RdpCmd, RdpEvent, RdpParams};
use crate::remote_keys;
use crate::theme::{Palette, DARK, LIGHT};
use crate::ui::*;
use agentdesk_protocol::InputEvent;
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use ironrdp_input::{MouseButton as RdpButton, Operation, WheelRotations};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// Lo que la pestaña le avisa a la ventana principal para guardar.
pub enum RdpSave {
    /// Usuario y contraseña que entraron bien con «Recordar».
    Password { id: Uuid, user: String, password: String },
    /// Huella del certificado de un equipo nuevo (se fija para la próxima).
    Fingerprint { id: Uuid, fp: String },
}

/// Datos para abrir la pestaña.
#[derive(Clone)]
pub struct RdpLaunch {
    pub entry_id: Uuid,
    pub title: String,
    pub host: String,
    pub port: u16,
    /// Como se guardó: `usuario`, `DOMINIO\usuario` o `usuario@dominio`.
    pub user: String,
    pub password: Option<String>,
    pub known_fingerprint: Option<String>,
    pub fullscreen: bool,
    /// Portapapeles compartido (texto, imágenes y archivos).
    pub clipboard: bool,
    /// Carpeta de esta PC que se ve en el remoto como unidad (`None`: no se comparte).
    pub shared_folder: Option<std::path::PathBuf>,
    pub dark: bool,
    pub save_tx: tokio::sync::mpsc::UnboundedSender<RdpSave>,
    /// Consola VNC de una VM de Proxmox (en vez de RDP): sin login ni opciones de Windows.
    pub vnc: Option<crate::vnc_engine::VncParams>,
}

#[derive(Clone, PartialEq)]
enum Phase {
    /// Faltan usuario o contraseña: formulario.
    Login,
    Connecting,
    Live,
    Ended(Option<String>),
}

pub struct RdpView {
    launch: RdpLaunch,
    phase: Phase,
    cmd: Option<tokio::sync::mpsc::UnboundedSender<RdpCmd>>,
    /// Sesión actual (las viejas que siguen mandando eventos se ignoran).
    gen: u64,
    frame: Option<Arc<RenderImage>>,
    /// Copia de la imagen para la miniatura de la barra de tareas (como mucho cada 2 s):
    /// (número de copia, ancho, alto, BGRA).
    thumb: Option<(u64, u32, u32, Vec<u8>)>,
    thumb_at: Option<Instant>,
    dims: (u16, u16),
    focus: FocusHandle,
    want_focus: bool,
    kb: remote_keys::RemoteKeyboard,
    viewport: Rc<Cell<Bounds<Pixels>>>,
    last_move: Instant,
    closed: bool,
    user_in: Entity<InputState>,
    pw_in: Entity<InputState>,
    remember: bool,
    /// Usuario y contraseña de esta conexión (para reconectar y para «Recordar»).
    creds: Option<(String, String)>,
    /// La contraseña de `creds` es la guardada (no se escribió en esta pestaña).
    creds_saved: bool,
    save_on_connect: bool,
    went_fullscreen: bool,
    login_error: Option<String>,
    /// Aviso corto en la barra (carpeta compartida, archivos enviados…).
    notice: Option<(String, Instant)>,
    /// Se pidió cerrar la pestaña con la sesión viva: preguntar Desconectar o Cerrar sesión.
    close_prompt: bool,
    /// Se está cerrando la sesión de Windows; al terminar se cierra la pestaña.
    logging_off: bool,
    /// Barra flotante: popup abierto, fijada y última vez que se usó (se oculta sola).
    rdp_pop: Option<&'static str>,
    bar_pinned: bool,
    bar_seen: Instant,
    /// Ya hay un redibujo programado para esconder la barra.
    bar_hide_armed: bool,
    /// Bytes de la sesión y desde cuándo está conectada (para Info).
    traffic: Arc<agentdesk_transport::TrafficCounters>,
    live_since: Option<Instant>,
}

impl RdpView {
    pub fn new(launch: RdpLaunch, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let user = launch.user.clone();
        let user_in = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder("Usuario, DOMINIO\\usuario o usuario@dominio");
            if !user.is_empty() {
                st = st.default_value(user.clone());
            }
            st
        });
        let pw_in = cx.new(|cx| InputState::new(window, cx).placeholder("Contraseña").masked(true));
        let creds = match (&launch.password, user.is_empty()) {
            _ if launch.vnc.is_some() => Some((user.clone(), String::new())),
            (Some(pw), false) => Some((user.clone(), pw.clone())),
            _ => None,
        };
        agentdesk_protocol::telemetry::tlog(
            "viewer",
            format!(
                "rdp: abrir {}:{} usuario {} · contraseña guardada: {}",
                launch.host,
                launch.port,
                if user.is_empty() { "(vacío)" } else { "sí" },
                if launch.password.is_some() { "sí" } else { "no" }
            ),
        );
        let mut this = Self {
            phase: Phase::Login,
            cmd: None,
            gen: 0,
            frame: None,
            thumb: None,
            thumb_at: None,
            dims: (0, 0),
            focus: cx.focus_handle(),
            want_focus: true,
            kb: remote_keys::RemoteKeyboard::new(cfg!(target_os = "macos")),
            viewport: Rc::new(Cell::new(Bounds::default())),
            last_move: Instant::now(),
            closed: false,
            user_in,
            pw_in,
            remember: true,
            creds_saved: creds.is_some() && launch.vnc.is_none(),
            creds,
            save_on_connect: false,
            went_fullscreen: false,
            login_error: None,
            notice: None,
            close_prompt: false,
            logging_off: false,
            rdp_pop: None,
            bar_pinned: false,
            bar_seen: Instant::now(),
            bar_hide_armed: false,
            traffic: Arc::new(agentdesk_transport::TrafficCounters::default()),
            live_since: None,
            launch,
        };
        // Al perder el foco se suelta todo en el remoto (que no quede Alt o Ctrl apretado).
        let focus = this.focus.clone();
        cx.on_blur(&focus, window, |this, _, _| {
            if this.phase == Phase::Live {
                this.release_all();
            }
        })
        .detach();
        if this.creds.is_some() {
            this.connect(window, cx);
        }
        this
    }

    /// Icono de la sesión: Windows (RDP) o la pantalla de una VM de Proxmox.
    fn ident_icon(&self, size: f32) -> AnyElement {
        if self.launch.vnc.is_some() {
            Icon::new(IconName::Monitor).size(px(size)).text_color(rgb(crate::proxmox::PVE_COLOR)).into_any_element()
        } else {
            crate::os_icons::os_logo("windows").size(px(size)).text_color(rgb(crate::direct_rdp::RDP_COLOR)).into_any_element()
        }
    }

    pub fn label(&self) -> String {
        if self.launch.vnc.is_some() {
            return format!("{} (consola)", self.launch.title);
        }
        format!("{} (RDP)", self.launch.title)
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
    /// Última imagen guardada para la miniatura de la barra de tareas.
    pub fn last_frame(&self) -> Option<(u64, u32, u32, &[u8])> {
        self.thumb.as_ref().map(|(s, w, h, b)| (*s, *w, *h, b.as_slice()))
    }
    pub fn entry_id(&self) -> Uuid {
        self.launch.entry_id
    }
    pub fn finish(&mut self) {
        if let Some(tx) = self.cmd.take() {
            let _ = tx.send(RdpCmd::Close);
        }
        self.closed = true;
    }

    /// Muestra la barra flotante y la vuelve a ocultar sola a los 3 s sin usarla.
    fn show_bar(&mut self, cx: &mut Context<Self>) {
        self.bar_seen = Instant::now();
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(crate::viewer::BAR_IDLE + Duration::from_millis(100)).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    /// Popups de la barra (pantalla, teclado, archivos, portapapeles, Info, Más) y avisos.
    fn render_bar_pop(&mut self, live: bool, cx: &mut Context<Self>) -> Option<Div> {
        use crate::session_info::{fmt_bytes, fmt_elapsed, InfoRow, InfoStat};
        let p = DARK;
        let wrap = |el: AnyElement| Some(div().absolute().top(px(52.)).left_0().right_0().flex().justify_center().child(el));
        let Some(pop) = self.rdp_pop else {
            let msg = self.notice.as_ref().map(|(m, _)| m.clone())?;
            return wrap(
                div()
                    .max_w(px(520.))
                    .px(px(10.))
                    .py(px(5.))
                    .rounded(px(8.))
                    .bg(rgba(0x13161DEE))
                    .border_1()
                    .border_color(rgb(p.border))
                    .text_xs()
                    .text_color(rgb(0xF5C451))
                    .child(msg)
                    .into_any_element(),
            );
        };
        let menu = || {
            floating(p)
                .occlude()
                .w(px(300.))
                .p(px(6.))
                .flex()
                .flex_col()
                .text_color(rgb(p.text))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        };
        let note = |t: String| div().px(px(10.)).py(px(6.)).text_xs().text_color(rgb(p.faint)).child(t);
        let el: AnyElement = match pop {
            "mon" if live => menu()
                .id("rdp-pop-mon")
                .child(menu_head("Pantalla", p))
                .child(menu_item("rdp-res", IconName::Monitor, format!("{}×{}", self.dims.0, self.dims.1), None, true, p))
                .child(
                    menu_item("rdp-fit", IconName::Scaling, "Ajustar a esta ventana", Some("reconecta".into()), false, p).on_click(
                        cx.listener(|this, _, window, cx| {
                            this.rdp_pop = None;
                            this.connect(window, cx);
                        }),
                    ),
                )
                .into_any_element(),
            "kbd" if live => menu()
                .id("rdp-pop-kbd")
                .child(menu_head("Atajos", p))
                .child(
                    menu_item("rdp-cad", IconName::Activity, "Ctrl+Alt+Supr", Some("Ctrl Alt Fin".into()), false, p).on_click(
                        cx.listener(|this, _, window, cx| {
                            this.rdp_pop = None;
                            this.send_cad();
                            window.focus(&this.focus, cx);
                            cx.notify();
                        }),
                    ),
                )
                .child(note("Ctrl+Alt+Fin en esta PC manda Ctrl+Alt+Supr al equipo.".into()))
                .into_any_element(),
            "files" if live => menu()
                .id("rdp-pop-files")
                .child(menu_item("rdp-send", IconName::Upload, "Enviar archivos al equipo", None, false, p).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.rdp_pop = None;
                        this.send_files(cx);
                    },
                )))
                .child(
                    menu_item("rdp-folder", IconName::FolderOpen, "Abrir la carpeta compartida", None, false, p).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.rdp_pop = None;
                            this.open_shared_folder();
                            cx.notify();
                        }),
                    ),
                )
                .child(note("En el equipo es la unidad «AgentDesk» de Este equipo (\\\\tsclient\\AgentDesk).".into()))
                .into_any_element(),
            "clip" if live => menu()
                .id("rdp-pop-clip")
                .child(menu_item("rdp-clip-on", IconName::ClipboardCopy, "Portapapeles compartido", None, true, p))
                .child(note(clip_hint().into()))
                .into_any_element(),
            "more" if live => menu()
                .id("rdp-pop-more")
                .when(self.launch.vnc.is_none(), |m| m.child(
                    menu_item("rdp-logoff", IconName::LogOut, "Cerrar sesión de Windows", None, self.logging_off, p).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.rdp_pop = None;
                            this.logoff();
                            cx.notify();
                        }),
                    ),
                ))
                .child(
                    menu_item("rdp-reconnect-fit", IconName::RefreshCw, "Reconectar", None, false, p).on_click(cx.listener(
                        |this, _, window, cx| {
                            this.rdp_pop = None;
                            this.connect(window, cx);
                        },
                    )),
                )
                .into_any_element(),
            "info" => {
                let (rx, tx) = self.traffic.totals();
                let addr = crate::rdp_addr::address(&self.launch.host, self.launch.port);
                let rows = vec![
                    InfoRow::copy(IconName::Server, "Dirección", addr),
                    InfoRow::copy(IconName::User, "Usuario", self.creds.as_ref().map(|c| c.0.clone()).unwrap_or_else(|| self.launch.user.clone())),
                    InfoRow::new(IconName::ArrowUpDown, "Tráfico", format!("↓ {} · ↑ {}", fmt_bytes(rx), fmt_bytes(tx))),
                    InfoRow::new(
                        IconName::ShieldCheck,
                        "Ruta",
                        if self.launch.vnc.is_some() { "Proxmox · consola VNC por SSH" } else { "RDP directo · TLS" },
                    ),
                    InfoRow::fingerprint(IconName::KeyRound, "Certificado", self.launch.known_fingerprint.clone()),
                    InfoRow::new(IconName::Monitor, "Pantalla", if live { format!("{}×{}", self.dims.0, self.dims.1) } else { String::new() }),
                    InfoRow::new(
                        IconName::Settings2,
                        "Opciones",
                        [
                            self.launch.clipboard.then_some("portapapeles compartido"),
                            self.launch.shared_folder.is_some().then_some("carpeta compartida"),
                        ]
                        .into_iter()
                        .flatten()
                        .collect::<Vec<_>>()
                        .join(" · "),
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
                        value: if live { "En línea".into() } else { "Sin conexión".into() },
                        label: "Estado",
                        color: Some(if live { p.success } else { p.warning }),
                    },
                ];
                crate::session_info::info_card(
                    self.launch.title.clone().into(),
                    None,
                    stats,
                    rows,
                    p,
                    Box::new(cx.listener(|this, _, _, cx| {
                        this.rdp_pop = None;
                        cx.notify();
                    })),
                )
                .into_any_element()
            }
            _ => return None,
        };
        wrap(el)
    }

    /// Cerrar la pestaña: con la sesión viva primero pregunta si solo desconectar (Windows
    /// la deja abierta) o cerrar la sesión de Windows. Devuelve `true` si ya se cerró.
    pub fn request_close(&mut self) -> bool {
        if self.phase == Phase::Live && !self.logging_off && self.launch.vnc.is_none() {
            self.close_prompt = true;
            return false;
        }
        self.finish();
        true
    }

    /// Cierra la sesión de Windows (logoff) y después la pestaña.
    fn logoff(&mut self) {
        self.close_prompt = false;
        if self.phase != Phase::Live || self.logging_off {
            return;
        }
        let ev = self.kb.release_all();
        self.send_keys(ev);
        if let Some(tx) = &self.cmd {
            let _ = tx.send(RdpCmd::Logoff);
            self.logging_off = true;
            self.notice = Some(("Cerrando la sesión de Windows…".into(), Instant::now()));
        }
    }

    /// Tamaño del escritorio remoto: el del área visible de la pestaña (o la pantalla entera).
    fn desired_size(&self, window: &Window, cx: &App) -> (u16, u16) {
        let vb = self.viewport.get();
        let (mut w, mut h) = if self.launch.fullscreen {
            let s = window.display(cx).map(|d| d.bounds().size);
            match s {
                Some(s) => (f32::from(s.width), f32::from(s.height)),
                None => (f32::from(window.viewport_size().width), f32::from(window.viewport_size().height)),
            }
        } else if vb.size.width > px(100.) {
            (f32::from(vb.size.width), f32::from(vb.size.height))
        } else {
            let v = window.viewport_size();
            (f32::from(v.width), f32::from(v.height) - 40.)
        };
        let scale = window.scale_factor().max(1.0);
        w *= scale;
        h *= scale;
        let w = (w as u32).clamp(800, 3840) & !1;
        let h = (h as u32).clamp(600, 2160) & !1;
        (w as u16, h as u16)
    }

    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((user, password)) = self.creds.clone() else {
            self.phase = Phase::Login;
            cx.notify();
            return;
        };
        if let Some(tx) = self.cmd.take() {
            let _ = tx.send(RdpCmd::Close);
        }
        if let Some(mut vp) = self.launch.vnc.clone() {
            vp.traffic = self.traffic.clone();
            let (etx, erx) = tokio::sync::mpsc::unbounded_channel();
            self.cmd = Some(crate::vnc_engine::spawn(vp, etx));
            self.listen(erx, window, cx);
            return;
        }
        let (domain, plain_user) = match crate::rdp_addr::split_domain(&user) {
            (Some(d), u) => (Some(d.to_string()), u.to_string()),
            (None, u) => (None, u.to_string()),
        };
        let (width, height) = self.desired_size(window, cx);
        let params = RdpParams {
            host: self.launch.host.clone(),
            port: self.launch.port,
            user: plain_user,
            domain,
            password,
            width,
            height,
            known_fingerprint: self.launch.known_fingerprint.clone(),
            client_name: client_name(),
            clipboard: self.launch.clipboard,
            shared_folder: self.launch.shared_folder.clone().filter(|d| std::fs::create_dir_all(d).is_ok()),
            share_name: "AgentDesk".into(),
            traffic: self.traffic.clone(),
        };
        let (etx, erx) = tokio::sync::mpsc::unbounded_channel();
        self.cmd = Some(rdp_engine::spawn(params, etx));
        self.listen(erx, window, cx);
    }

    /// Escucha los eventos del motor (RDP o VNC) de la sesión que se acaba de abrir.
    fn listen(&mut self, mut erx: tokio::sync::mpsc::UnboundedReceiver<RdpEvent>, window: &mut Window, cx: &mut Context<Self>) {
        self.gen += 1;
        let gen = self.gen;
        self.phase = Phase::Connecting;
        self.kb = remote_keys::RemoteKeyboard::new(cfg!(target_os = "macos"));
        cx.spawn_in(window, async move |this, cx| {
            while let Some(ev) = erx.recv().await {
                // Junta los cuadros que se acumularon: solo interesa el último.
                let mut batch = vec![ev];
                while let Ok(more) = erx.try_recv() {
                    batch.push(more);
                }
                let alive = this
                    .update_in(cx, |this, window, cx| {
                        if this.gen != gen {
                            return false;
                        }
                        for ev in batch {
                            this.on_event(ev, window, cx);
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !alive {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn on_event(&mut self, ev: RdpEvent, window: &mut Window, _cx: &mut Context<Self>) {
        match ev {
            RdpEvent::NewFingerprint(fp) => {
                self.launch.known_fingerprint = Some(fp.clone());
                let _ = self.launch.save_tx.send(RdpSave::Fingerprint { id: self.launch.entry_id, fp });
            }
            RdpEvent::Connected { width, height } => {
                self.dims = (width, height);
                self.phase = Phase::Live;
                self.live_since.get_or_insert_with(Instant::now);
                self.bar_seen = Instant::now();
                self.want_focus = true;
                if self.save_on_connect {
                    self.save_on_connect = false;
                    if let Some((user, password)) = self.creds.clone() {
                        let _ = self.launch.save_tx.send(RdpSave::Password { id: self.launch.entry_id, user, password });
                    }
                }
                if self.launch.fullscreen && !self.went_fullscreen && !window.is_fullscreen() {
                    self.went_fullscreen = true;
                    window.toggle_fullscreen();
                }
            }
            RdpEvent::Frame { width, height, bgra } => {
                self.dims = (width, height);
                if cfg!(windows) && self.thumb_at.map_or(true, |t| t.elapsed() >= Duration::from_secs(2)) {
                    self.thumb_at = Some(Instant::now());
                    let seq = self.thumb.as_ref().map_or(1, |t| t.0 + 1);
                    self.thumb = Some((seq, width as u32, height as u32, bgra.clone()));
                }
                if let Some(buf) = image::RgbaImage::from_raw(width as u32, height as u32, bgra) {
                    let next = Arc::new(RenderImage::new(vec![image::Frame::new(buf)]));
                    if let Some(old) = self.frame.replace(next) {
                        let _ = window.drop_image(old);
                    }
                }
            }
            RdpEvent::Notice(msg) => {
                self.notice = Some((msg, Instant::now()));
            }
            RdpEvent::Closed(reason) => {
                agentdesk_protocol::telemetry::tlog(
                    "viewer",
                    format!("rdp: {}:{} cerrada: {}", self.launch.host, self.launch.port, reason.as_deref().unwrap_or("sin motivo")),
                );
                self.cmd = None;
                self.close_prompt = false;
                // La guardada no entró (la cambiaron en el servidor): el formulario directo,
                // y la que se escriba ahí reemplaza a la guardada.
                if self.creds_saved && self.live_since.is_none() && reason.as_deref().is_some_and(|r| r.contains("contraseña")) {
                    self.creds_saved = false;
                    self.creds = None;
                    self.remember = true;
                    self.login_error = Some(format!(
                        "La contraseña guardada no entró: {}. Escribila de nuevo (reemplaza a la guardada).",
                        reason.as_deref().unwrap_or_default().trim_end_matches('.')
                    ));
                    self.phase = Phase::Login;
                    return;
                }
                if std::mem::take(&mut self.logging_off) {
                    // Al cerrar la sesión Windows corta la conexión (a veces sin aviso): listo.
                    // Solo se queda abierta la pestaña si no se pudo cerrar la sesión.
                    let gave_up = reason.as_deref().is_some_and(|r| r.starts_with("No se pudo cerrar la sesión"));
                    if !gave_up {
                        self.closed = true;
                        return;
                    }
                }
                self.phase = Phase::Ended(reason);
            }
        }
    }

    fn send_ops(&self, ops: Vec<Operation>) {
        if ops.is_empty() || self.phase != Phase::Live {
            return;
        }
        if let Some(tx) = &self.cmd {
            let _ = tx.send(RdpCmd::Input(ops));
        }
    }

    /// Eventos del modelo de teclado del visor → operaciones RDP.
    fn send_keys(&self, events: Vec<InputEvent>) {
        let mut ops = Vec::new();
        for e in events {
            match e {
                InputEvent::Key { vk, pressed } => {
                    if let Some(sc) = rdp_engine::vk_to_scancode(vk) {
                        ops.push(if pressed { Operation::KeyPressed(sc) } else { Operation::KeyReleased(sc) });
                    }
                }
                InputEvent::UnicodeChar { ch } => {
                    if ch == '\n' || ch == '\r' {
                        let sc = rdp_engine::vk_to_scancode(0x0D).expect("Enter");
                        ops.push(Operation::KeyPressed(sc));
                        ops.push(Operation::KeyReleased(sc));
                    } else {
                        ops.push(Operation::UnicodeKeyPressed(ch));
                        ops.push(Operation::UnicodeKeyReleased(ch));
                    }
                }
                _ => {}
            }
        }
        self.send_ops(ops);
    }

    /// Posición de la ventana → coordenadas del escritorio remoto (la imagen va centrada y
    /// escalada sin deformar).
    fn remote_pos(&self, pos: Point<Pixels>) -> Option<(u16, u16)> {
        let b = self.viewport.get();
        let (fw, fh) = (self.dims.0.max(1) as f32, self.dims.1.max(1) as f32);
        let (bw, bh) = (f32::from(b.size.width), f32::from(b.size.height));
        if bw < 2. || bh < 2. {
            return None;
        }
        let scale = (bw / fw).min(bh / fh);
        let ox = f32::from(b.origin.x) + (bw - fw * scale) / 2.;
        let oy = f32::from(b.origin.y) + (bh - fh * scale) / 2.;
        let x = ((f32::from(pos.x) - ox) / scale).clamp(0., fw - 1.);
        let y = ((f32::from(pos.y) - oy) / scale).clamp(0., fh - 1.);
        Some((x as u16, y as u16))
    }

    fn mouse_move(&mut self, pos: Point<Pixels>, force: bool) {
        if !force && self.last_move.elapsed() < Duration::from_millis(8) {
            return;
        }
        if let Some((x, y)) = self.remote_pos(pos) {
            self.last_move = Instant::now();
            self.send_ops(vec![rdp_engine::mouse_move(x, y)]);
        }
    }

    fn mouse_button(&mut self, pos: Point<Pixels>, button: MouseButton, pressed: bool) {
        let b = match button {
            MouseButton::Left => RdpButton::Left,
            MouseButton::Right => RdpButton::Right,
            MouseButton::Middle => RdpButton::Middle,
            MouseButton::Navigate(NavigationDirection::Back) => RdpButton::X1,
            MouseButton::Navigate(NavigationDirection::Forward) => RdpButton::X2,
        };
        let mut ops = Vec::new();
        if let Some((x, y)) = self.remote_pos(pos) {
            ops.push(rdp_engine::mouse_move(x, y));
        }
        ops.push(if pressed { Operation::MouseButtonPressed(b) } else { Operation::MouseButtonReleased(b) });
        self.send_ops(ops);
    }

    fn submit_login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let user = self.user_in.read(cx).value().trim().replace('/', "\\");
        let pw = self.pw_in.read(cx).value().to_string();
        if user.is_empty() || !crate::rdp_addr::valid_rdp_user(&user) {
            self.login_error = Some("Escribí un usuario válido (usuario, DOMINIO\\usuario o usuario@dominio).".into());
            cx.notify();
            return;
        }
        if pw.is_empty() {
            self.login_error = Some("Escribí la contraseña.".into());
            cx.notify();
            return;
        }
        self.login_error = None;
        self.creds = Some((user, pw));
        self.creds_saved = false;
        self.save_on_connect = self.remember;
        self.connect(window, cx);
    }

    fn release_all(&mut self) {
        let ev = self.kb.release_all();
        self.send_keys(ev);
        if let Some(tx) = &self.cmd {
            let _ = tx.send(RdpCmd::ReleaseAll);
        }
    }

    /// Ctrl+Alt+Supr dentro de la sesión remota.
    fn send_cad(&mut self) {
        let keys = [0x11u16, 0x12, 0x2E];
        let mut ops = Vec::new();
        for vk in keys {
            if let Some(sc) = rdp_engine::vk_to_scancode(vk) {
                ops.push(Operation::KeyPressed(sc));
            }
        }
        for vk in keys.iter().rev() {
            if let Some(sc) = rdp_engine::vk_to_scancode(*vk) {
                ops.push(Operation::KeyReleased(sc));
            }
        }
        self.send_ops(ops);
    }

    /// Elige archivos de esta PC y los copia a la carpeta compartida (en el remoto quedan en
    /// \\tsclient\AgentDesk).
    fn send_files(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = self.launch.shared_folder.clone() else { return };
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Enviar".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let res = cx
                .background_executor()
                .spawn(async move {
                    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                    let mut n = 0usize;
                    for src in paths {
                        let Some(name) = src.file_name() else { continue };
                        std::fs::copy(&src, dir.join(name)).map_err(|e| format!("{}: {e}", src.display()))?;
                        n += 1;
                    }
                    Ok::<usize, String>(n)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let msg = match res {
                    Ok(1) => "Archivo copiado: en el equipo remoto está en \\\\tsclient\\AgentDesk.".to_string(),
                    Ok(n) => format!("{n} archivos copiados: en el equipo remoto están en \\\\tsclient\\AgentDesk."),
                    Err(e) => format!("No se pudo copiar: {e}"),
                };
                this.notice = Some((msg, Instant::now()));
                cx.notify();
            });
        })
        .detach();
    }

    fn open_shared_folder(&mut self) {
        let Some(dir) = self.launch.shared_folder.clone() else { return };
        let _ = std::fs::create_dir_all(&dir);
        reveal_folder(&dir);
    }

    fn render_login(&mut self, p: Palette, error: Option<String>, cx: &mut Context<Self>) -> AnyElement {
        let remember = self.remember;
        div()
            .flex()
            .flex_1()
            .items_center()
            .justify_center()
            .bg(rgb(0x090B0E))
            .child(
                floating(p)
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .w(px(380.))
                    .p(px(20.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(self.ident_icon(20.))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(div().text_base().font_semibold().child(self.launch.title.clone()))
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_family(MONO)
                                            .text_color(rgb(p.faint))
                                            .child(crate::rdp_addr::address(&self.launch.host, self.launch.port)),
                                    ),
                            ),
                    )
                    .child(Input::new(&self.user_in).prefix(Icon::new(IconName::User).size(px(15.))))
                    .child(Input::new(&self.pw_in).mask_toggle().prefix(Icon::new(IconName::Lock).size(px(15.))))
                    .child(
                        div()
                            .id("rdp-remember")
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .cursor_pointer()
                            .text_xs()
                            .text_color(rgb(p.muted))
                            .child(Icon::new(if remember { IconName::SquareCheck } else { IconName::Square }).size(px(14.)))
                            .child("Recordar en esta PC (cifrada)")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.remember = !this.remember;
                                cx.notify();
                            })),
                    )
                    .when_some(error, |d, e| d.child(div().text_xs().text_color(rgb(p.warning)).child(e)))
                    .child(
                        div().flex().justify_end().child(
                            primary_btn("rdp-login", Some(IconName::LogIn), "Conectar", p)
                                .on_click(cx.listener(|this, _, window, cx| this.submit_login(window, cx))),
                        ),
                    ),
            )
            .into_any_element()
    }
}

/// Nombre de este equipo para el servidor RDP (máx. 15 caracteres, como NetBIOS).
fn clip_hint() -> &'static str {
    if cfg!(windows) {
        "Portapapeles compartido: copiá y pegá texto, imágenes y archivos entre esta PC y el equipo (Ctrl+C / Ctrl+V)."
    } else if cfg!(target_os = "macos") {
        "Portapapeles compartido: copiá y pegá texto entre esta Mac y el equipo. Para archivos usá la carpeta compartida."
    } else {
        "Portapapeles compartido: copiá y pegá texto e imágenes entre esta PC y el equipo. Para archivos usá la carpeta compartida."
    }
}

fn client_name() -> String {
    let n = hostname_guess();
    let n: String = n.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(15).collect();
    if n.is_empty() { "AgentDesk".into() } else { n }
}

fn hostname_guess() -> String {
    hostname::get().map(|h| h.to_string_lossy().into_owned()).unwrap_or_default()
}

fn mods_of(m: &Modifiers) -> remote_keys::Mods {
    remote_keys::Mods { control: m.control, alt: m.alt, shift: m.shift, platform: m.platform }
}

impl EntityInputHandler for RdpView {
    fn text_for_range(&mut self, _r: std::ops::Range<usize>, _a: &mut Option<std::ops::Range<usize>>, _w: &mut Window, _cx: &mut Context<Self>) -> Option<String> {
        None
    }
    fn selected_text_range(&mut self, _i: bool, _w: &mut Window, _cx: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: 0..0, reversed: false })
    }
    fn marked_text_range(&self, _w: &mut Window, _cx: &mut Context<Self>) -> Option<std::ops::Range<usize>> {
        None
    }
    fn unmark_text(&mut self, _w: &mut Window, _cx: &mut Context<Self>) {}
    fn replace_text_in_range(&mut self, _r: Option<std::ops::Range<usize>>, text: &str, _w: &mut Window, _cx: &mut Context<Self>) {
        if text.is_empty() || self.phase != Phase::Live {
            return;
        }
        let ev = self.kb.text(text);
        self.send_keys(ev);
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        _r: Option<std::ops::Range<usize>>,
        _t: &str,
        _s: Option<std::ops::Range<usize>>,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) {
    }
    fn bounds_for_range(&mut self, _r: std::ops::Range<usize>, b: Bounds<Pixels>, _w: &mut Window, _cx: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        Some(b)
    }
    fn character_index_for_point(&mut self, _p: Point<Pixels>, _w: &mut Window, _cx: &mut Context<Self>) -> Option<usize> {
        None
    }
}

impl Render for RdpView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette();
        if self.want_focus && self.phase == Phase::Live {
            self.want_focus = false;
            window.focus(&self.focus, cx);
        }
        let live = self.phase == Phase::Live;
        if self.notice.as_ref().is_some_and(|(_, t)| t.elapsed() > Duration::from_secs(12)) {
            self.notice = None;
        }
        let status: Option<(IconName, String)> = match &self.phase {
            Phase::Connecting => Some((IconName::LoaderCircle, format!("Conectando a {}…", self.launch.title))),
            Phase::Ended(None) => Some((IconName::CircleCheck, "La sesión terminó.".into())),
            Phase::Ended(Some(e)) => Some((IconName::TriangleAlert, e.clone())),
            _ => None,
        };

        let bp = DARK;
        let pop = self.rdp_pop;
        let (dot, state_txt) = match &self.phase {
            Phase::Live => (bp.success, "Conectado"),
            Phase::Login | Phase::Connecting => (bp.accent, "Conectando"),
            Phase::Ended(_) => (bp.danger, "Desconectado"),
        };
        let pop_btn = |id: &'static str, icon: IconName, label: &'static str, key: &'static str| {
            icon_btn(id, icon, label, pop == Some(key), bp)
        };
        let toggle = |key: &'static str| {
            move |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                this.rdp_pop = if this.rdp_pop == Some(key) { None } else { Some(key) };
                this.bar_seen = Instant::now();
                cx.notify();
            }
        };
        let mut bar = crate::session_info::bar_shell("rdp-toolbar", bp)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_move(cx.listener(|this, _: &MouseMoveEvent, _, _| this.bar_seen = Instant::now()))
            .child(crate::session_info::ident(
                self.ident_icon(16.),
                self.launch.title.clone().into(),
                dot,
                format!(
                    "{state_txt} · {} · tocá Info para ver el detalle",
                    if self.launch.vnc.is_some() { "consola de Proxmox" } else { "RDP directo" }
                ),
                false,
                bp,
            ))
            .child(vsep(bp));
        if live {
            bar = bar
                .child(pop_btn("rdp-mon", IconName::Monitor, "Pantalla: resolución", "mon").on_click(cx.listener(toggle("mon"))))
                .child(
                    icon_btn("rdp-fs", IconName::Maximize, "Pantalla completa", window.is_fullscreen(), bp)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.rdp_pop = None;
                            window.toggle_fullscreen();
                            cx.notify();
                        })),
                )
                .child(pop_btn("rdp-kbd", IconName::Keyboard, "Teclado: Ctrl+Alt+Supr", "kbd").on_click(cx.listener(toggle("kbd"))))
                .child(vsep(bp))
                .when(self.launch.shared_folder.is_some(), |b| {
                    b.child(pop_btn("rdp-files", IconName::FolderUp, "Archivos: enviar y carpeta compartida", "files").on_click(cx.listener(toggle("files"))))
                })
                .when(self.launch.clipboard, |b| {
                    b.child(pop_btn("rdp-clip", IconName::Clipboard, "Portapapeles compartido", "clip").on_click(cx.listener(toggle("clip"))))
                })
                .child(vsep(bp));
        }
        bar = bar
            .child(
                pop_btn("rdp-info", IconName::Info, "Info de la conexión: dirección, tiempo y datos consumidos", "info")
                    .on_click(cx.listener(toggle("info"))),
            )
            .when(live, |b| b.child(pop_btn("rdp-more", IconName::Ellipsis, "Más: cerrar sesión de Windows, reconectar", "more").on_click(cx.listener(toggle("more")))))
            .child(
                icon_btn(
                    "rdp-pin",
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
            .child(crate::session_info::end_btn("rdp-end", "Desconectar", bp).on_click(cx.listener(|this, _, _, cx| {
                this.rdp_pop = None;
                if this.request_close() {
                    cx.notify();
                } else {
                    cx.notify();
                }
            })));

        if pop.is_some() {
            self.bar_seen = Instant::now();
        }
        let bar_visible = !live
            || self.bar_pinned
            || pop.is_some()
            || self.bar_seen.elapsed() < crate::viewer::BAR_IDLE;
        // Visible sólo por uso reciente: redibujar al cumplirse los 3 s para esconderla aunque
        // la pantalla remota no cambie.
        if live && bar_visible && !self.bar_pinned && pop.is_none() && !self.bar_hide_armed {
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
        let toolbar = if bar_visible {
            div().absolute().top_0().left_0().right_0().flex().justify_center().child(bar)
        } else {
            div().absolute().top_0().left_0().right_0().flex().justify_center().child(
                div()
                    .id("rdp-toolbar-tab")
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
                    .tooltip(tip("Mostrar la barra de herramientas"))
                    .child(Icon::new(IconName::ChevronDown).size(px(14.)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_move(cx.listener(|this, _: &MouseMoveEvent, _, cx| {
                        this.show_bar(cx);
                    }))
                    .on_click(cx.listener(|this, _, _, cx| this.show_bar(cx))),
            )
        };
        let bar_pop = self.render_bar_pop(live, cx);

        if self.phase == Phase::Login {
            let err = self.login_error.clone();
            let body = self.render_login(p, err, cx);
            return div()
                .relative()
                .flex()
                .flex_col()
                .size_full()
                .bg(rgb(0x090B0E))
                .child(div().h(px(48.)).flex_none())
                .child(body)
                .child(toolbar)
                .when_some(bar_pop, |d, b| d.child(b));
        }

        let bounds_cell = self.viewport.clone();
        let input_focus = self.focus.clone();
        let input_entity = cx.entity();
        let viewport = div()
            .id("rdp-viewport")
            .track_focus(&self.focus)
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .items_center()
            .justify_center()
            .bg(rgb(0x090B0E))
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                // Mouse pegado al borde de arriba: mostrar la barra.
                let top = f32::from(this.viewport.get().origin.y);
                if f32::from(ev.position.y) - top < 6. && this.bar_seen.elapsed() > Duration::from_millis(400) {
                    this.show_bar(cx);
                }
                this.mouse_move(ev.position, false)
            }))
            .on_any_mouse_down(cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                window.focus(&this.focus, cx);
                this.mouse_button(ev.position, ev.button, true);
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, ev: &MouseUpEvent, _, _| this.mouse_button(ev.position, ev.button, false)))
            .on_mouse_up(MouseButton::Right, cx.listener(|this, ev: &MouseUpEvent, _, _| this.mouse_button(ev.position, ev.button, false)))
            .on_mouse_up(MouseButton::Middle, cx.listener(|this, ev: &MouseUpEvent, _, _| this.mouse_button(ev.position, ev.button, false)))
            // Soltar fuera del área (arrastres que terminan afuera) también suelta en el remoto.
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, ev: &MouseUpEvent, _, _| this.mouse_button(ev.position, ev.button, false)))
            .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, _| {
                let (dx, dy) = match ev.delta {
                    ScrollDelta::Lines(pt) => (pt.x * 120., pt.y * 120.),
                    ScrollDelta::Pixels(pt) => (f32::from(pt.x) * 2., f32::from(pt.y) * 2.),
                };
                let mut ops = Vec::new();
                if dy.abs() >= 1. {
                    ops.push(Operation::WheelRotations(WheelRotations { is_vertical: true, rotation_units: dy.clamp(-720., 720.) as i16 }));
                }
                if dx.abs() >= 1. {
                    ops.push(Operation::WheelRotations(WheelRotations { is_vertical: false, rotation_units: (-dx).clamp(-720., 720.) as i16 }));
                }
                this.send_ops(ops);
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if this.phase != Phase::Live {
                    return;
                }
                let k = &ev.keystroke;
                // Ctrl+Alt+Fin = Ctrl+Alt+Supr (como en Escritorio remoto).
                if k.key == "end" && k.modifiers.control && k.modifiers.alt && !k.modifiers.platform {
                    this.send_cad();
                    cx.stop_propagation();
                    return;
                }
                let (events, handled) = this.kb.key_down(&k.key, mods_of(&k.modifiers), k.key_char.as_deref(), ev.prefer_character_input);
                this.send_keys(events);
                if handled {
                    cx.stop_propagation();
                }
            }))
            .on_key_up(cx.listener(|this, ev: &KeyUpEvent, _, _| {
                if this.phase != Phase::Live {
                    return;
                }
                let events = this.kb.key_up(&ev.keystroke.key);
                this.send_keys(events);
            }))
            .on_modifiers_changed(cx.listener(|this, ev: &ModifiersChangedEvent, window, _| {
                if this.phase != Phase::Live || !this.focus.is_focused(window) {
                    return;
                }
                let events = this.kb.modifiers_changed(mods_of(&ev.modifiers));
                this.send_keys(events);
            }))
            .when_some(self.frame.clone(), |d, frame| d.child(img(ImageSource::Render(frame)).size_full().object_fit(ObjectFit::Contain)))
            .child(
                canvas(
                    move |bounds, _, _| bounds_cell.set(bounds),
                    move |bounds, (), window, cx| {
                        window.handle_input(&input_focus, ElementInputHandler::new(bounds, input_entity.clone()), cx);
                    },
                )
                .absolute()
                .inset_0(),
            )
            .when_some(status, |d, (icon, msg)| {
                let ended = matches!(self.phase, Phase::Ended(_));
                let auth_failed = matches!(&self.phase, Phase::Ended(Some(e)) if e.contains("contraseña"));
                d.child(
                    div().absolute().inset_0().occlude().flex().items_center().justify_center().bg(rgba(0x090B0ECC)).child(
                        floating(p)
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(12.))
                            .max_w(px(520.))
                            .p(px(20.))
                            .child(Icon::new(icon).size(px(22.)).text_color(rgb(if ended { p.warning } else { crate::direct_rdp::RDP_COLOR })))
                            .child(div().text_sm().text_center().text_color(rgb(p.text)).child(msg))
                            .when(ended, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .gap_2()
                                        .when(auth_failed, |d| {
                                            d.child(ghost_btn("rdp-relogin", Some(IconName::KeyRound), "Otra contraseña", p).on_click(
                                                cx.listener(|this, _, _, cx| {
                                                    this.creds = None;
                                                    this.phase = Phase::Login;
                                                    cx.notify();
                                                }),
                                            ))
                                        })
                                        .child(primary_btn("rdp-reconnect", Some(IconName::RefreshCw), "Reconectar", p).on_click(
                                            cx.listener(|this, _, window, cx| this.connect(window, cx)),
                                        )),
                                )
                            }),
                    ),
                )
            })
            .when(self.close_prompt && live, |d| {
                d.child(
                    div().absolute().inset_0().flex().items_center().justify_center().bg(rgba(0x090B0ECC)).child(
                        floating(p)
                            .flex()
                            .flex_col()
                            .gap(px(12.))
                            .max_w(px(460.))
                            .p(px(20.))
                            .child(div().text_sm().font_semibold().child("¿Cómo querés cerrar?"))
                            .child(div().text_xs().text_color(rgb(p.muted)).child(
                                "Desconectar deja la sesión abierta en Windows (podés volver a ella). Cerrar sesión cierra los programas del usuario y libera la sesión.",
                            ))
                            .child(
                                div()
                                    .flex()
                                    .justify_end()
                                    .gap_2()
                                    .child(ghost_btn("rdp-close-cancel", None, "Cancelar", p).on_click(cx.listener(|this, _, window, cx| {
                                        this.close_prompt = false;
                                        window.focus(&this.focus, cx);
                                        cx.notify();
                                    })))
                                    .child(ghost_btn("rdp-close-disc", Some(IconName::Unlink), "Desconectar", p).on_click(cx.listener(|this, _, _, cx| {
                                        this.close_prompt = false;
                                        this.finish();
                                        cx.notify();
                                    })))
                                    .child(primary_btn("rdp-close-logoff", Some(IconName::LogOut), "Cerrar sesión de Windows", p).on_click(cx.listener(|this, _, _, cx| {
                                        this.logoff();
                                        cx.notify();
                                    }))),
                            ),
                    ),
                )
            });

        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(0x090B0E))
            .child(viewport)
            .child(toolbar)
            .when_some(bar_pop, |d, b| d.child(b))
    }
}


/// Abre una carpeta en el explorador de archivos del sistema.
pub fn reveal_folder(dir: &std::path::Path) {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer.exe").arg(dir).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(dir).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
}
