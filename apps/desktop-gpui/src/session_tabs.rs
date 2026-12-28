//! Ventana de conexiones con pestañas: cada conexión abierta es una pestaña y se puede
//! desacoplar a su propia ventana. La ventana anfitriona maneja el bucle de eventos de
//! todas sus sesiones (antes cada visor tenía su ventana y su bucle).

use crate::ui::{tip, MONO};
use crate::ssh_term::SshTerm;
use crate::theme::Palette;
use crate::viewer::RemoteSession;
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::time::Duration;

/// Una pestaña: escritorio remoto (Windows) o terminal SSH (servidor Linux).
#[derive(Clone)]
pub enum Tab {
    Remote(Entity<RemoteSession>),
    Ssh(Entity<SshTerm>),
    /// Escritorio remoto RDP directo (cliente integrado, sin agente).
    Rdp(Entity<crate::rdp_view::RdpView>),
}

impl Tab {
    fn label(&self, cx: &App) -> String {
        match self {
            Tab::Remote(t) => t.read(cx).label().to_string(),
            Tab::Ssh(t) => t.read(cx).label(),
            Tab::Rdp(t) => t.read(cx).label(),
        }
    }
    fn is_live(&self, cx: &App) -> bool {
        match self {
            Tab::Remote(t) => t.read(cx).is_live(),
            Tab::Ssh(t) => t.read(cx).is_live(),
            Tab::Rdp(t) => t.read(cx).is_live(),
        }
    }
    fn unread(&self, cx: &App) -> usize {
        match self {
            Tab::Remote(t) => t.read(cx).unread_chat() as usize,
            // Consolas con un agente que terminó o espera (sin ver).
            Tab::Ssh(t) => t.read(cx).attention_count(),
            Tab::Rdp(_) => 0,
        }
    }
    fn is_closed(&self, cx: &App) -> bool {
        match self {
            Tab::Remote(t) => t.read(cx).is_closed(),
            Tab::Ssh(t) => t.read(cx).is_closed(),
            Tab::Rdp(t) => t.read(cx).is_closed(),
        }
    }
    fn finish(&self, cx: &mut App) {
        match self {
            Tab::Remote(t) => t.update(cx, |s, _| s.finish_session(false)),
            Tab::Ssh(t) => t.update(cx, |s, _| s.finish()),
            Tab::Rdp(t) => t.update(cx, |s, _| s.finish()),
        }
    }
    fn palette(&self, cx: &App) -> Palette {
        match self {
            Tab::Remote(t) => t.read(cx).palette_pub(),
            Tab::Ssh(t) => t.read(cx).palette(),
            Tab::Rdp(t) => t.read(cx).palette(),
        }
    }
    fn is_ssh(&self) -> bool {
        matches!(self, Tab::Ssh(_))
    }
    /// Identificador estable de la sesión (sigue igual si la pestaña pasa a otra ventana).
    fn key(&self) -> u64 {
        match self {
            Tab::Remote(t) => t.entity_id().as_u64(),
            Tab::Ssh(t) => t.entity_id().as_u64(),
            Tab::Rdp(t) => t.entity_id().as_u64(),
        }
    }
    /// Sistema operativo del equipo; las terminales SSH son siempre servidores Linux.
    fn os_name(&self, cx: &App) -> String {
        match self {
            Tab::Remote(t) => t.read(cx).os_name().to_string(),
            Tab::Ssh(_) => "Linux".into(),
            Tab::Rdp(_) => "Windows".into(),
        }
    }
    /// Para reabrirla al reiniciar el cliente.
    fn saved(&self, cx: &App) -> Option<crate::session_restore::SavedTab> {
        use crate::session_restore::SavedTab;
        use crate::viewer::ReconnectTarget;
        match self {
            Tab::Ssh(t) => t.read(cx).saved(),
            Tab::Rdp(t) => {
                let r = t.read(cx);
                (!r.is_closed()).then(|| SavedTab::DirectRdp { entry_id: r.entry_id() })
            }
            Tab::Remote(t) => {
                let s = t.read(cx);
                if !s.is_active() {
                    return None;
                }
                match s.target_ref()? {
                    ReconnectTarget::Managed { device_id, allow_control, windows_session: None, .. } => {
                        Some(SavedTab::Remote { device_id: Some(*device_id), connection_id: String::new(), allow_control: *allow_control })
                    }
                    ReconnectTarget::Managed { .. } => None,
                    ReconnectTarget::Direct { connection_id, allow_control, .. } => {
                        Some(SavedTab::Remote { device_id: None, connection_id: connection_id.clone(), allow_control: *allow_control })
                    }
                }
            }
        }
    }
    fn element(&self) -> AnyElement {
        match self {
            Tab::Remote(t) => t.clone().into_any_element(),
            Tab::Ssh(t) => t.clone().into_any_element(),
            Tab::Rdp(t) => t.clone().into_any_element(),
        }
    }
}

/// Índice de la pestaña activa después de mover `from` a `to`.
fn active_after_move(active: usize, from: usize, to: usize) -> usize {
    if active == from {
        to
    } else if from < active && to >= active {
        active - 1
    } else if from > active && to <= active {
        active + 1
    } else {
        active
    }
}

/// Pestaña que se está arrastrando para cambiarla de lugar.
#[derive(Clone)]
struct TabDrag {
    strip: EntityId,
    from: usize,
    label: String,
}

struct TabDragGhost {
    label: String,
}

impl Render for TabDragGhost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(10.))
            .py(px(5.))
            .rounded(px(7.))
            .bg(rgb(0x151A24))
            .border_1()
            .border_color(rgb(0x3B82F6))
            .text_xs()
            .text_color(rgb(0xE9ECF2))
            .child(self.label.clone())
    }
}

pub struct SessionTabs {
    tabs: Vec<Tab>,
    active: usize,
    /// La ventana principal de pestañas (las nuevas conexiones se abren acá).
    pub primary: bool,
    last_title: String,
    /// Avisos de consolas SSH sin ver (para redibujar los números de las pestañas).
    last_attention: usize,
    /// Última vez que se anotaron las pestañas para reabrirlas al reiniciar.
    last_saved: std::time::Instant,
    /// Se pidió cerrar la ventana y alguna terminal todavía pregunta qué hacer.
    closing: bool,
    /// Ventana nativa (Windows), para registrar una miniatura por pestaña en la barra.
    #[cfg(windows)]
    hwnd: Option<isize>,
    /// Última imagen enviada a cada miniatura y cuándo se enviaron por última vez.
    #[cfg(windows)]
    thumb_seq: std::collections::HashMap<u64, u64>,
    #[cfg(windows)]
    last_thumb: std::time::Instant,
}

impl SessionTabs {
    pub fn new(tabs: Vec<Tab>, primary: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Un solo bucle por ventana: procesa los eventos de todas las pestañas.
        let weak = cx.entity().downgrade();
        window
            .spawn(cx, async move |cx| loop {
                cx.background_executor().timer(Duration::from_millis(8)).await;
                let keep = cx
                    .update(|window, cx| {
                        let Some(host) = weak.upgrade() else { return false };
                        host.update(cx, |this, cx| this.tick(window, cx))
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            })
            .detach();
        Self {
            tabs,
            active: 0,
            primary,
            last_title: String::new(),
            last_attention: 0,
            last_saved: std::time::Instant::now() - Duration::from_secs(10),
            closing: false,
            #[cfg(windows)]
            hwnd: crate::taskbar_tabs::hwnd_of(window),
            #[cfg(windows)]
            thumb_seq: Default::default(),
            #[cfg(windows)]
            last_thumb: std::time::Instant::now() - Duration::from_secs(10),
        }
    }

    pub fn add(&mut self, view: Tab, cx: &mut Context<Self>) {
        self.tabs.push(view);
        self.active = self.tabs.len() - 1;
        cx.notify();
    }

    /// Pestaña de conexión remota activa que cumple `pred`, si hay.
    pub fn find_remote(&self, cx: &App, pred: &dyn Fn(&RemoteSession) -> bool) -> Option<usize> {
        self.tabs.iter().position(|t| match t {
            Tab::Remote(r) => {
                let s = r.read(cx);
                // Una pestaña congelada no cuenta: la reemplaza la conexión nueva.
                s.is_active() && !s.is_stale() && pred(s)
            }
            _ => false,
        })
    }

    /// Las sesiones remotas de esta ventana.
    pub fn remotes(&self) -> Vec<Entity<RemoteSession>> {
        self.tabs
            .iter()
            .filter_map(|t| match t {
                Tab::Remote(r) => Some(r.clone()),
                _ => None,
            })
            .collect()
    }

    /// Muestra un aviso (toast) en la pestaña remota `idx`.
    pub fn notify_remote(&mut self, idx: usize, text: String, cx: &mut Context<Self>) {
        if let Some(Tab::Remote(r)) = self.tabs.get(idx) {
            r.update(cx, |s, cx| {
                s.show_notice(text);
                cx.notify();
            });
        }
    }

    /// Cierra las pestañas remotas ya cortadas que cumplen `pred` (se reemplazan por la nueva).
    pub fn drop_ended_remote(&mut self, cx: &mut Context<Self>, pred: &dyn Fn(&RemoteSession) -> bool) {
        for t in &self.tabs {
            if let Tab::Remote(r) = t {
                let dead = {
                    let s = r.read(cx);
                    !s.is_closed() && (!s.is_active() || s.is_stale()) && pred(s)
                };
                if dead {
                    r.update(cx, |s, _| s.finish_session(false));
                }
            }
        }
    }

    /// Cierra las demás pestañas remotas del mismo equipo que `keep` (una sola por equipo:
    /// si dos conexiones se cruzaron, gana la más nueva).
    pub fn drop_other_remote(
        &mut self,
        keep: EntityId,
        cx: &mut Context<Self>,
        pred: &dyn Fn(&RemoteSession) -> bool,
    ) {
        for t in &self.tabs {
            if let Tab::Remote(r) = t {
                if r.entity_id() == keep {
                    continue;
                }
                let dup = {
                    let s = r.read(cx);
                    !s.is_closed() && pred(s)
                };
                if dup {
                    r.update(cx, |s, _| s.finish_session(false));
                }
            }
        }
    }

    /// Mueve la pestaña `from` al lugar `to`; la activa sigue siendo la misma conexión.
    fn move_tab(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if from == to || from >= self.tabs.len() || to >= self.tabs.len() {
            return;
        }
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = active_after_move(self.active, from, to);
        cx.notify();
    }

    pub fn select(&mut self, idx: usize, cx: &mut Context<Self>) {
        if idx < self.tabs.len() {
            self.active = idx;
            cx.notify();
        }
    }

    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    /// Cierra todas las sesiones (cerrar la ventana termina sus conexiones).
    pub fn finish_all(&mut self, cx: &mut Context<Self>) {
        for t in self.tabs.clone() {
            t.finish(cx);
        }
    }

    /// Cerrar la ventana. `true` = ya se puede; `false` = las terminales SSH están viendo si
    /// tienen algo corriendo (y preguntan): [`Self::drive_closing`] sigue desde ahí.
    fn request_close_window(&mut self, cx: &mut Context<Self>) -> bool {
        let mut done = true;
        for t in self.tabs.clone() {
            if let Tab::Ssh(s) = t {
                done &= s.update(cx, |s, cx| s.request_close(cx));
            }
        }
        if done {
            self.finish_all(cx);
        }
        self.closing = !done;
        done
    }

    /// Cierre de la ventana en curso: muestra la terminal que pregunta y, cuando no queda
    /// ninguna, termina las demás conexiones. Cancelar una pregunta cancela el cierre.
    fn drive_closing(&mut self, cx: &mut Context<Self>) {
        let ssh: Vec<(usize, Entity<SshTerm>)> = self
            .tabs
            .iter()
            .enumerate()
            .filter_map(|(i, t)| match t {
                Tab::Ssh(s) => Some((i, s.clone())),
                _ => None,
            })
            .collect();
        if ssh.is_empty() {
            self.closing = false;
            self.finish_all(cx);
        } else if ssh.iter().any(|(_, s)| !s.read(cx).is_closing()) {
            self.closing = false;
            for (_, s) in ssh {
                s.update(cx, |s, cx| s.cancel_close(cx));
            }
        } else if !ssh.iter().any(|(i, s)| *i == self.active && s.read(cx).is_asking()) {
            if let Some((i, _)) = ssh.iter().find(|(_, s)| s.read(cx).is_asking()) {
                self.active = *i;
                cx.notify();
            }
        }
    }

    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let front = window.is_window_active();
        let mut attention = 0;
        let mut ring = false;
        for (i, t) in self.tabs.clone().into_iter().enumerate() {
            match t {
                Tab::Remote(t) => t.update(cx, |s, cx| s.drain_events(window, cx)),
                // Consolas SSH: si se ven (para los avisos de los agentes) y sus avisos.
                Tab::Ssh(t) => {
                    let shown = front && i == self.active;
                    let (n, r) = t.update(cx, |s, cx| {
                        s.set_shown(shown, cx);
                        (s.attention_count(), s.take_attention_request())
                    });
                    attention += n;
                    ring |= r;
                }
                Tab::Rdp(_) => {}
            }
        }
        if attention != self.last_attention {
            self.last_attention = attention;
            cx.notify();
        }
        if ring && !front {
            // Un agente terminó con la ventana en segundo plano: parpadea en la barra de tareas.
            window.request_attention();
        }
        // Sesiones cerradas (Desconectar en la barra, o terminó del otro lado y se cerró).
        let before = self.tabs.len();
        self.tabs.retain(|t| !t.is_closed(cx));
        if self.tabs.len() != before {
            self.active = self.active.min(self.tabs.len().saturating_sub(1));
            cx.notify();
        }
        if self.closing {
            self.drive_closing(cx);
        }
        if self.tabs.is_empty() {
            crate::session_restore::report(cx.entity_id().as_u64(), Vec::new());
            self.unpublish(cx);
            window.remove_window();
            return false;
        }
        self.publish_sessions(window, cx);
        if self.last_saved.elapsed() >= Duration::from_secs(1) {
            self.last_saved = std::time::Instant::now();
            let saved: Vec<_> = self.tabs.iter().filter_map(|t| t.saved(cx)).collect();
            crate::session_restore::report(cx.entity_id().as_u64(), saved);
        }
        let title = format!("{} — AgentDesk", self.tabs[self.active].label(cx));
        if title != self.last_title {
            window.set_window_title(&title);
            self.last_title = title;
        }
        true
    }

    /// Publica las pestañas para los menús del sistema (barra de tareas, Dock, bandeja) y
    /// atiende lo que se haya pedido desde ahí: mostrar una sesión o desconectarla.
    fn publish_sessions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::session_switcher::{self as sw, Entry, Request};
        let entries: Vec<Entry> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(i, t)| Entry {
                key: t.key(),
                label: t.label(cx),
                live: t.is_live(cx),
                ssh: t.is_ssh(),
                active: i == self.active,
            })
            .collect();
        let keys: Vec<u64> = entries.iter().map(|e| e.key).collect();
        #[cfg(windows)]
        if let Some(hwnd) = self.hwnd {
            let tabs: Vec<(u64, String)> = entries.iter().map(|e| (e.key, e.label.clone())).collect();
            crate::taskbar_tabs::sync(hwnd, tabs, keys.get(self.active).copied());
        }
        sw::publish(cx.entity_id().as_u64(), entries);

        for req in sw::take_for(&keys) {
            match req {
                Request::Focus(k) => {
                    if let Some(i) = self.tabs.iter().position(|t| t.key() == k) {
                        self.active = i;
                        #[cfg(target_os = "macos")]
                        cx.activate(true);
                        window.activate_window();
                        cx.notify();
                    }
                }
                // Mouse sobre la miniatura de la barra de tareas: la ventana pasa a esa pestaña
                // (así la vista previa muestra la pestaña correcta), sin robar el foco.
                Request::Show(k) => {
                    if let Some(i) = self.tabs.iter().position(|t| t.key() == k) {
                        if self.active != i {
                            self.active = i;
                            cx.notify();
                        }
                    }
                }
                Request::Close(k) => {
                    if let Some(i) = self.tabs.iter().position(|t| t.key() == k) {
                        self.close_tab(i, cx);
                    }
                }
            }
        }

        // Miniaturas de la barra de tareas: la imagen de cada sesión, cada 2 s como mucho.
        #[cfg(windows)]
        if let Some(hwnd) = self.hwnd {
            if crate::taskbar_tabs::is_registered(hwnd) && self.last_thumb.elapsed() >= Duration::from_secs(2) {
                self.last_thumb = std::time::Instant::now();
                for t in &self.tabs {
                    let key = t.key();
                    match t {
                        Tab::Remote(r) => {
                            if let Some((seq, w, h, bgra)) = r.read(cx).last_frame() {
                                if self.thumb_seq.get(&key) != Some(&seq) {
                                    self.thumb_seq.insert(key, seq);
                                    crate::taskbar_tabs::set_frame(key, w, h, bgra);
                                }
                            }
                        }
                        // Consola SSH: se dibuja el texto de la terminal tal como se ve.
                        Tab::Ssh(s) => {
                            if let Some((seq, bg, rows)) = s.read(cx).thumb_rows() {
                                if self.thumb_seq.get(&key) != Some(&seq) {
                                    self.thumb_seq.insert(key, seq);
                                    crate::taskbar_tabs::set_term_frame(key, &rows, bg);
                                }
                            }
                        }
                        Tab::Rdp(r) => {
                            if let Some((seq, w, h, bgra)) = r.read(cx).last_frame() {
                                if self.thumb_seq.get(&key) != Some(&seq) {
                                    self.thumb_seq.insert(key, seq);
                                    crate::taskbar_tabs::set_frame(key, w, h, bgra);
                                }
                            }
                        }
                    }
                }
                self.thumb_seq.retain(|k, _| keys.contains(k));
                let all: Vec<u64> = sw::snapshot().iter().map(|e| e.key).collect();
                crate::taskbar_tabs::retain_frames(&all);
            }
        }
    }

    /// La ventana se cierra: sus sesiones dejan de figurar en los menús del sistema.
    fn unpublish(&mut self, cx: &mut Context<Self>) {
        crate::session_switcher::remove(cx.entity_id().as_u64());
        #[cfg(windows)]
        if let Some(hwnd) = self.hwnd {
            crate::taskbar_tabs::forget(hwnd);
        }
    }

    fn close_tab(&mut self, idx: usize, cx: &mut Context<Self>) {
        let Some(t) = self.tabs.get(idx).cloned() else { return };
        match t {
            // RDP con la sesión viva: la pestaña pregunta si desconectar o cerrar sesión.
            Tab::Rdp(r) => {
                if !r.update(cx, |s, cx| {
                    let done = s.request_close();
                    cx.notify();
                    done
                }) {
                    self.active = idx;
                    cx.notify();
                }
            }
            // Terminal SSH: si hay algo corriendo pregunta si dejarlo abierto en el servidor.
            Tab::Ssh(s) => {
                if !s.update(cx, |s, cx| s.request_close(cx)) {
                    self.active = idx;
                    cx.notify();
                }
            }
            t => t.finish(cx),
        }
    }

    /// Saca la pestaña a una ventana propia.
    fn detach(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.len() < 2 || idx >= self.tabs.len() {
            return;
        }
        let view = self.tabs.remove(idx);
        self.active = self.active.min(self.tabs.len() - 1);
        let b = window.bounds();
        let origin = point(b.origin.x + px(48.), b.origin.y + px(48.));
        open_tabs_window(vec![view], false, Some(Bounds { origin, size: b.size }), cx);
        cx.notify();
    }
}

/// Abre una ventana de pestañas con estas sesiones ya creadas.
pub fn open_tabs_window(
    tabs: Vec<Tab>,
    primary: bool,
    bounds: Option<Bounds<Pixels>>,
    cx: &mut App,
) -> Option<WindowHandle<SessionTabs>> {
    let label = tabs.first().map(|t| t.label(cx)).unwrap_or_default();
    open_session_window(primary, bounds, label, cx, move |_, _| tabs)
}

/// Abre una ventana de pestañas y crea dentro las sesiones con `make`.
pub fn open_session_window(
    primary: bool,
    bounds: Option<Bounds<Pixels>>,
    label: String,
    cx: &mut App,
    make: impl FnOnce(&mut Window, &mut App) -> Vec<Tab> + 'static,
) -> Option<WindowHandle<SessionTabs>> {
    let title = format!("{label} — AgentDesk");
    let mut make = Some(make);
    cx.open_window(
        WindowOptions {
            icon: crate::ui::window_icon(),
            app_id: crate::ui::window_app_id(),
            window_bounds: Some(WindowBounds::Windowed(bounds.unwrap_or(Bounds {
                origin: point(px(100.), px(70.)),
                size: size(px(1340.), px(840.)),
            }))),
            titlebar: Some(TitlebarOptions { title: Some(title.clone().into()), ..Default::default() }),
            ..Default::default()
        },
        move |window, cx| {
            #[cfg(windows)]
            let _ = crate::apply_win32_window_branding(window, &title);
            let tabs = (make.take().expect("una sola vez"))(window, cx);
            let host = cx.new(|cx| SessionTabs::new(tabs, primary, window, cx));
            // Cerrar la ventana con la X termina todas sus conexiones; las terminales SSH con
            // algo corriendo preguntan antes.
            let weak = host.downgrade();
            window.on_window_should_close(cx, move |_, cx| {
                weak.update(cx, |this, cx| {
                    let done = this.request_close_window(cx);
                    if done {
                        this.unpublish(cx);
                    }
                    done
                })
                .unwrap_or(true)
            });
            host
        },
    )
    .ok()
}

impl Render for SessionTabs {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(active) = self.tabs.get(self.active).cloned() else {
            return div().size_full().bg(rgb(0x090B0E));
        };
        let p = active.palette(cx);
        let multi = self.tabs.len() > 1;
        let strip_id = cx.entity_id();
        let mut strip = div()
            .id("session-tab-strip")
            .flex()
            .flex_none()
            .items_end()
            .gap(px(2.))
            .h(px(34.))
            .px(px(8.))
            .bg(rgb(0x0B0E14))
            .border_b_1()
            .border_color(rgb(0x1E2430))
            .overflow_x_scroll();
        for (i, t) in self.tabs.iter().enumerate() {
            let on = i == self.active;
            let label = t.label(cx);
            let (live, unread, ssh) = (t.is_live(cx), t.unread(cx), t.is_ssh());
            let os_name = t.os_name(cx);
            let drag = TabDrag { strip: strip_id, from: i, label: label.clone() };
            strip = strip.child(
                div()
                    .id(SharedString::from(format!("stab-{i}")))
                    .group(SharedString::from(format!("stabg-{i}")))
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .h(px(28.))
                    .max_w(px(240.))
                    .pl(px(10.))
                    .pr(px(4.))
                    .rounded_t(px(8.))
                    .cursor_pointer()
                    .text_xs()
                    .bg(rgb(if on { 0x151A24 } else { 0x0B0E14 }))
                    .text_color(rgb(if on { 0xE9ECF2 } else { 0x8C95A8 }))
                    .hover(|s| s.text_color(rgb(0xE9ECF2)))
                    .when(on, |d| d.border_t_2().border_color(rgb(p.accent)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.active = i;
                        cx.notify();
                    }))
                    // Arrastrar una pestaña sobre otra la cambia de lugar.
                    .on_drag(drag, |d, _, _, cx| cx.new(|_| TabDragGhost { label: d.label.clone() }))
                    .drag_over::<TabDrag>(move |s, d, _, _| {
                        if d.strip == strip_id && d.from != i {
                            s.bg(rgb(0x1C2433)).border_color(rgb(p.accent))
                        } else {
                            s
                        }
                    })
                    .on_drop(cx.listener(move |this, d: &TabDrag, _, cx| {
                        if d.strip == strip_id {
                            this.move_tab(d.from, i, cx);
                        }
                    }))
                    .child(div().flex_none().size(px(7.)).rounded_full().bg(rgb(if live { p.success } else { p.warning })))
                    .when(!os_name.is_empty(), |d| {
                        d.child(
                            div()
                                .id(SharedString::from(format!("stab-os-{i}")))
                                .flex_none()
                                .tooltip(tip(crate::os_icons::os_label_short(&os_name)))
                                .child(crate::os_icons::os_logo(&os_name).size(px(13.))),
                        )
                    })
                    .when(ssh, |d| d.child(Icon::new(IconName::SquareTerminal).size(px(12.))))
                    .child(div().min_w_0().truncate().child(label))
                    .when(unread > 0, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .px(px(5.))
                                .rounded_full()
                                .bg(rgb(0xEF4444))
                                .text_color(rgb(0xFFFFFF))
                                .text_size(px(10.))
                                .font_family(MONO)
                                .child(unread.to_string()),
                        )
                    })
                    .child(
                        div()
                            .id(SharedString::from(format!("stab-pop-{i}")))
                            .flex_none()
                            .p(px(3.))
                            .rounded(px(5.))
                            .text_color(rgb(0x8C95A8))
                            .hover(|s| s.bg(rgb(0x222838)).text_color(rgb(0xE9ECF2)))
                            .tooltip(tip("Abrir en otra ventana"))
                            .child(Icon::new(IconName::ExternalLink).size(px(12.)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.detach(i, window, cx);
                            })),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("stab-x-{i}")))
                            .flex_none()
                            .p(px(3.))
                            .rounded(px(5.))
                            .text_color(rgb(0x8C95A8))
                            .hover(|s| s.bg(rgb(0x3A1D22)).text_color(rgb(0xFF6B6B)))
                            .tooltip(tip("Desconectar"))
                            .child(Icon::new(IconName::X).size(px(12.)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.close_tab(i, cx);
                            })),
                    ),
            );
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0x090B0E))
            .when(multi, |d| d.child(strip))
            .child(div().flex_1().min_h_0().child(active.element()))
    }
}

#[cfg(test)]
mod tests {
    use super::active_after_move;

    #[::core::prelude::v1::test]
    fn active_tab_follows_reorder() {
        // [A B C], activa B (1)
        assert_eq!(active_after_move(1, 1, 2), 2); // muevo la activa
        assert_eq!(active_after_move(1, 0, 2), 0); // A al final: [B C A]
        assert_eq!(active_after_move(1, 2, 0), 2); // C al principio: [C A B]
        assert_eq!(active_after_move(1, 2, 1), 2); // C antes de B: [A C B]
        assert_eq!(active_after_move(0, 1, 2), 0); // no toca a la activa
    }
}
