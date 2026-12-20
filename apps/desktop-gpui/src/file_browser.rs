//! Explorador de archivos de la sesión: dos paneles (este equipo / equipo remoto) al estilo
//! Midnight Commander, con unidades, carpetas, selección múltiple, arrastrar y soltar en
//! ambos sentidos, cola de copias con progreso y atajos de teclado (F5, F7, F8, F2, Tab...).
//!
//! La ventana no habla con la red: manda `FsCmd` al bucle de la sesión y recibe los
//! `FsEvent` que el visor le reenvía.

use crate::theme::{Palette, DARK, LIGHT};
use crate::ui::{icon_btn_sm, tip};
use agentdesk_protocol::{FsConflict, FsDest, FsDrive, FsEntry, FsOp, FsReply};
use agentdesk_transport::fs::{human_size, list_dir, list_drives, list_places, run_local_op, FsEvent};
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;
use uuid::Uuid;

/// Órdenes de la interfaz al bucle de la sesión.
#[derive(Debug)]
pub enum FsCmd {
    Request(FsOp),
    Push { job: Uuid, paths: Vec<PathBuf>, dest: FsDest, conflict: FsConflict },
    Pull { job: Uuid, paths: Vec<String>, local_dest: PathBuf, conflict: FsConflict },
    Cancel(Uuid),
    /// Remoto sin explorador v2: envío viejo al Escritorio remoto (hasta 64 MB por archivo).
    LegacyPush(Vec<PathBuf>),
}

// ------------------------------------------------------------------------- copias

#[derive(Clone, Debug, PartialEq)]
pub enum TransferState {
    Running,
    Done(String),
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct Transfer {
    pub job: Uuid,
    /// true = del remoto hacia este equipo.
    pub incoming: bool,
    pub clipboard: bool,
    pub label: String,
    pub done: u64,
    pub total: u64,
    pub files_done: u32,
    pub total_files: u32,
    pub current: String,
    pub state: TransferState,
    pub started: Instant,
    pub finished_at: Option<Instant>,
    /// Copias pedidas desde el explorador: lo necesario para reanudarlas si fallan.
    pub retry: Option<(Side, Vec<String>, String)>,
}

impl Transfer {
    pub fn pct(&self) -> f32 {
        if self.total == 0 {
            if matches!(self.state, TransferState::Done(_)) { 100.0 } else { 0.0 }
        } else {
            (self.done as f64 * 100.0 / self.total as f64).clamp(0.0, 100.0) as f32
        }
    }

    pub fn speed(&self) -> f64 {
        let secs = self.finished_at.unwrap_or_else(Instant::now).duration_since(self.started).as_secs_f64();
        if secs < 0.3 { 0.0 } else { self.done as f64 / secs }
    }

    pub fn detail(&self) -> String {
        match &self.state {
            TransferState::Running if self.total == 0 && self.done == 0 => "Preparando…".into(),
            TransferState::Running => {
                let sp = self.speed();
                let mut s = format!("{} de {}", human_size(self.done), human_size(self.total));
                if sp > 0.0 {
                    s.push_str(&format!(" · {}/s", human_size(sp as u64)));
                    if self.total > self.done {
                        let eta = ((self.total - self.done) as f64 / sp) as u64;
                        s.push_str(&format!(" · {}", fmt_eta(eta)));
                    }
                }
                s
            }
            TransferState::Done(m) => m.clone(),
            TransferState::Failed(m) => m.clone(),
        }
    }
}

fn fmt_eta(secs: u64) -> String {
    if secs >= 3600 {
        format!("{} h {} min", secs / 3600, (secs % 3600) / 60)
    } else if secs >= 60 {
        format!("{} min {} s", secs / 60, secs % 60)
    } else {
        format!("{secs} s")
    }
}

/// Registro de copias de la sesión (lo comparten el visor y la ventana del explorador).
#[derive(Clone, Default)]
pub struct TransferBook {
    pub items: Vec<Transfer>,
    /// Versión del explorador del remoto (2 = copias reanudables y verificadas).
    pub remote_fs_version: u32,
}

impl TransferBook {
    pub fn begin(&mut self, job: Uuid, incoming: bool, clipboard: bool, label: String) {
        if self.items.iter().any(|t| t.job == job) {
            return;
        }
        self.items.insert(
            0,
            Transfer {
                job,
                incoming,
                clipboard,
                label,
                done: 0,
                total: 0,
                files_done: 0,
                total_files: 0,
                current: String::new(),
                state: TransferState::Running,
                started: Instant::now(),
                finished_at: None,
                retry: None,
            },
        );
        self.items.truncate(40);
    }

    /// Aplica un evento del motor; devuelve true si cambió algo visible.
    pub fn apply(&mut self, ev: &FsEvent) -> bool {
        match ev {
            FsEvent::Hello(v) => {
                self.remote_fs_version = *v;
                false
            }
            FsEvent::Started { job, incoming, dest, total_bytes, total_files, label } => {
                let clip = *dest == FsDest::Clipboard;
                let label = if clip { "Portapapeles".to_string() } else { label.clone() };
                // Para copias que pidió esta interfaz ya hay fila; el motor solo completa totales.
                let exists = self.items.iter().any(|t| t.job == *job);
                if !exists {
                    self.begin(*job, *incoming, clip, label);
                }
                if let Some(t) = self.items.iter_mut().find(|t| t.job == *job) {
                    t.total = *total_bytes;
                    t.total_files = *total_files;
                    t.clipboard |= clip;
                }
                true
            }
            FsEvent::Progress { job, done_bytes, total_bytes, files_done, total_files, current, .. } => {
                if let Some(t) = self.items.iter_mut().find(|t| t.job == *job) {
                    if t.state == TransferState::Running {
                        t.done = *done_bytes;
                        t.total = (*total_bytes).max(t.total);
                        t.files_done = *files_done;
                        t.total_files = (*total_files).max(t.total_files);
                        if !current.is_empty() {
                            t.current = current.clone();
                        }
                    }
                    true
                } else {
                    false
                }
            }
            FsEvent::Finished { job, ok, message, dest, incoming, .. } => {
                if !self.items.iter().any(|t| t.job == *job) {
                    if *ok {
                        return false;
                    }
                    self.begin(*job, *incoming, *dest == FsDest::Clipboard, "Copia".into());
                }
                if let Some(t) = self.items.iter_mut().find(|t| t.job == *job) {
                    if t.state != TransferState::Running {
                        return false;
                    }
                    t.finished_at = Some(Instant::now());
                    if *ok {
                        t.done = t.total;
                        t.files_done = t.total_files;
                        let msg = if message.is_empty() {
                            format!("{} archivo(s) copiados", t.total_files)
                        } else {
                            message.clone()
                        };
                        t.state = TransferState::Done(format!("{msg} · {}", human_size(t.total)));
                    } else {
                        t.state = TransferState::Failed(message.clone());
                    }
                }
                true
            }
            _ => false,
        }
    }

    pub fn running(&self) -> usize {
        self.items.iter().filter(|t| t.state == TransferState::Running).count()
    }

    pub fn clear_finished(&mut self) {
        self.items.retain(|t| t.state == TransferState::Running);
    }
}

/// Barra de progreso fina con el acento del tema.
pub fn progress_bar(pct: f32, color: u32, p: Palette) -> Div {
    div()
        .h(px(4.))
        .w_full()
        .rounded(px(2.))
        .bg(rgb(p.raised))
        .child(div().h_full().rounded(px(2.)).bg(rgb(color)).w(relative(pct.clamp(0.0, 100.0) / 100.0)))
}

// ------------------------------------------------------------------------- paneles

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Side {
    Local,
    Remote,
}

impl Side {
    fn other(self) -> Self {
        match self {
            Side::Local => Side::Remote,
            Side::Remote => Side::Local,
        }
    }
    fn ix(self) -> usize {
        match self {
            Side::Local => 0,
            Side::Remote => 1,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortBy {
    Name,
    Size,
    Date,
}

#[derive(Clone, Debug)]
enum Row {
    Up,
    Drive(FsDrive),
    Entry(FsEntry),
}

impl Row {
    fn name(&self) -> String {
        match self {
            Row::Up => "..".into(),
            Row::Drive(d) => d.path.clone(),
            Row::Entry(e) => e.name.clone(),
        }
    }
}

struct Pane {
    /// "" = vista de unidades.
    path: String,
    entries: Vec<FsEntry>,
    drives: Vec<FsDrive>,
    places: Vec<FsDrive>,
    rows: Vec<Row>,
    selected: HashSet<String>,
    cursor: usize,
    anchor: usize,
    loading: bool,
    error: Option<String>,
    show_hidden: bool,
    sort: SortBy,
    desc: bool,
    scroll: UniformListScrollHandle,
    /// Nombre a enfocar al terminar de cargar (al subir de carpeta).
    focus_name: Option<String>,
    /// Remoto: carpeta pedida que todavía no respondió. `path` no cambia hasta que llega
    /// el listado; si falla (acceso denegado) el panel se queda donde estaba.
    pending: Option<String>,
}

impl Pane {
    fn new() -> Self {
        Self {
            path: String::new(),
            entries: Vec::new(),
            drives: Vec::new(),
            places: Vec::new(),
            rows: Vec::new(),
            selected: HashSet::new(),
            cursor: 0,
            anchor: 0,
            loading: false,
            error: None,
            show_hidden: false,
            sort: SortBy::Name,
            desc: false,
            scroll: UniformListScrollHandle::new(),
            focus_name: None,
            pending: None,
        }
    }

    /// Entra a `path` con su contenido ya leído.
    fn commit(&mut self, path: String, entries: Vec<FsEntry>) {
        if self.path != path {
            self.selected.clear();
            self.cursor = 0;
            self.anchor = 0;
        }
        self.path = path;
        self.entries = entries;
        self.error = None;
        self.loading = false;
        self.rebuild();
    }

    /// No se pudo abrir la carpeta pedida: se queda en la actual y muestra el error.
    fn reject(&mut self, error: String) {
        self.pending = None;
        self.focus_name = None;
        self.loading = false;
        self.error = Some(error);
    }

    fn rebuild(&mut self) {
        let mut rows = Vec::new();
        if self.path.is_empty() {
            rows.extend(self.drives.iter().cloned().map(Row::Drive));
            rows.extend(self.places.iter().cloned().map(Row::Drive));
        } else {
            rows.push(Row::Up);
            let mut ents: Vec<FsEntry> = self.entries.iter().filter(|e| self.show_hidden || !e.hidden).cloned().collect();
            let (sort, desc) = (self.sort, self.desc);
            ents.sort_by(|a, b| {
                let ord = match sort {
                    SortBy::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                    SortBy::Size => a.size.cmp(&b.size).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
                    SortBy::Date => a.mtime_ms.cmp(&b.mtime_ms),
                };
                b.is_dir.cmp(&a.is_dir).then(if desc { ord.reverse() } else { ord })
            });
            rows.extend(ents.into_iter().map(Row::Entry));
        }
        self.rows = rows;
        let names: HashSet<String> = self.rows.iter().map(Row::name).collect();
        self.selected.retain(|n| names.contains(n));
        if let Some(n) = self.focus_name.take() {
            if let Some(i) = self.rows.iter().position(|r| r.name().eq_ignore_ascii_case(&n)) {
                self.cursor = i;
            }
        }
        if self.cursor >= self.rows.len() {
            self.cursor = self.rows.len().saturating_sub(1);
        }
        self.scroll.scroll_to_item(self.cursor, ScrollStrategy::Center);
    }

    /// Rutas completas de lo seleccionado (o de la fila del cursor si no hay selección).
    fn targets(&self) -> Vec<String> {
        if self.path.is_empty() {
            return Vec::new();
        }
        let mut names: Vec<String> = self
            .rows
            .iter()
            .filter_map(|r| match r {
                Row::Entry(e) if self.selected.contains(&e.name) => Some(e.name.clone()),
                _ => None,
            })
            .collect();
        if names.is_empty() {
            if let Some(Row::Entry(e)) = self.rows.get(self.cursor) {
                names.push(e.name.clone());
            }
        }
        names.into_iter().map(|n| join_path(&self.path, &n)).collect()
    }

    fn selection_summary(&self) -> String {
        let n_items = self.rows.iter().filter(|r| matches!(r, Row::Entry(_))).count();
        if self.path.is_empty() {
            return format!("{} unidades", self.drives.len());
        }
        if self.selected.is_empty() {
            return format!("{n_items} elementos");
        }
        let size: u64 = self
            .rows
            .iter()
            .filter_map(|r| match r {
                Row::Entry(e) if self.selected.contains(&e.name) => Some(e.size),
                _ => None,
            })
            .sum();
        format!("{} de {n_items} seleccionados · {}", self.selected.len(), human_size(size))
    }

    fn drive_of_path(&self) -> Option<&FsDrive> {
        let lp = self.path.to_lowercase();
        self.drives.iter().filter(|d| lp.starts_with(&d.path.to_lowercase())).max_by_key(|d| d.path.len())
    }
}

pub fn join_path(dir: &str, name: &str) -> String {
    let sep = if dir.contains('/') && !dir.contains('\\') { '/' } else { '\\' };
    if dir.ends_with(['\\', '/']) {
        format!("{dir}{name}")
    } else {
        format!("{dir}{sep}{name}")
    }
}

pub fn parent_path(path: &str) -> String {
    let t = path.trim_end_matches(['\\', '/']);
    if t.is_empty() || (t.len() <= 2 && t.ends_with(':')) {
        return String::new();
    }
    match t.rfind(['\\', '/']) {
        Some(i) => {
            let p = &t[..i];
            if p.ends_with(':') {
                format!("{p}\\")
            } else if p.is_empty() {
                "/".into()
            } else if p.trim_start_matches('\\').is_empty() {
                String::new()
            } else {
                p.into()
            }
        }
        None => String::new(),
    }
}

fn base_name(path: &str) -> String {
    path.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next().unwrap_or(path).to_string()
}

/// Segmentos clicables de la ruta: (texto, ruta acumulada).
fn crumbs(path: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut acc = String::new();
    for (i, seg) in path.split(['\\', '/']).filter(|s| !s.is_empty()).enumerate() {
        if i == 0 {
            acc = if seg.ends_with(':') { format!("{seg}\\") } else if path.starts_with('/') { format!("/{seg}") } else { seg.to_string() };
        } else {
            acc = join_path(&acc, seg);
        }
        out.push((seg.to_string(), acc.clone()));
    }
    out
}

fn fmt_date(ms: i64) -> String {
    if ms <= 0 {
        return String::new();
    }
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|d| d.with_timezone(&chrono::Local).format("%d/%m/%Y %H:%M").to_string())
        .unwrap_or_default()
}

fn file_icon(name: &str) -> IconName {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "zip" | "rar" | "7z" | "gz" | "tar" | "xz" | "bz2" | "cab" | "iso" => IconName::FileArchive,
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "ico" | "svg" | "tif" | "tiff" | "heic" => IconName::FileImage,
        "rs" | "js" | "ts" | "py" | "ps1" | "bat" | "cmd" | "json" | "xml" | "html" | "css" | "c" | "cpp" | "h" | "cs" | "java"
        | "go" | "sh" | "toml" | "yml" | "yaml" | "ini" | "cfg" | "reg" | "sql" => IconName::FileCode,
        "txt" | "md" | "log" | "csv" | "pdf" | "doc" | "docx" | "rtf" | "odt" | "xls" | "xlsx" => IconName::FileText,
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" => IconName::FileMusic,
        _ => IconName::File,
    }
}

fn drive_icon(d: &FsDrive) -> IconName {
    match d.kind.as_str() {
        "removable" => IconName::Usb,
        "network" => IconName::Network,
        "cdrom" => IconName::Disc3,
        "place" => match d.label.as_str() {
            "Escritorio" => IconName::Monitor,
            "Descargas" => IconName::Download,
            _ => IconName::FileText,
        },
        _ => IconName::HardDrive,
    }
}

/// Lo que se arrastra entre paneles.
#[derive(Clone)]
pub struct FsDrag {
    side: Side,
    paths: Vec<String>,
    dark: bool,
}

struct DragGhost {
    text: String,
    count: usize,
    dark: bool,
}

impl Render for DragGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = if self.dark { DARK } else { LIGHT };
        div()
            .flex()
            .items_center()
            .gap_2()
            .px(px(10.))
            .py(px(6.))
            .rounded(px(8.))
            .bg(rgb(p.accent))
            .text_color(rgb(0xFFFFFF))
            .text_xs()
            .font_semibold()
            .shadow_lg()
            .child(Icon::new(if self.count > 1 { IconName::Copy } else { IconName::File }).size(px(14.)))
            .child(if self.count > 1 { format!("{} elementos", self.count) } else { self.text.clone() })
    }
}

#[derive(Clone)]
enum Prompt {
    Mkdir(Side),
    Rename(Side, String),
    Delete(Side, Vec<String>),
    /// Copia pendiente con nombres repetidos en el destino.
    Conflict { from: Side, paths: Vec<String>, dest: String, clashes: Vec<String> },
}

// ------------------------------------------------------------------------- ventana

pub struct FileBrowser {
    dark: bool,
    remote_label: String,
    cmd: UnboundedSender<FsCmd>,
    /// None = esperando saludo; Some(false) = el remoto no tiene explorador v2.
    remote_ready: Option<bool>,
    panes: [Pane; 2],
    active: Side,
    pub book: TransferBook,
    focus: FocusHandle,
    prompt: Option<Prompt>,
    name_input: Entity<InputState>,
    path_input: Entity<InputState>,
    editing_path: Option<Side>,
    notice: Option<(String, Instant)>,
    /// Lo copiado con Ctrl+C (lado y rutas), para pegar con Ctrl+V en el otro panel.
    clip: Option<(Side, Vec<String>)>,
}

impl FileBrowser {
    pub fn new(
        dark: bool,
        remote_label: String,
        cmd: UnboundedSender<FsCmd>,
        remote_ready: Option<bool>,
        book: TransferBook,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name_input = cx.new(|cx| InputState::new(window, cx).placeholder("Nombre"));
        let path_input = cx.new(|cx| InputState::new(window, cx).placeholder("Escribí una ruta y Enter"));
        cx.subscribe_in(&name_input, window, |this, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.confirm_prompt(None, window, cx);
            }
        })
        .detach();
        cx.subscribe_in(&path_input, window, |this, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                if let Some(side) = this.editing_path.take() {
                    let v = this.path_input.read(cx).value().trim().to_string();
                    if !v.is_empty() {
                        this.navigate(side, v, cx);
                    }
                    window.focus(&this.focus, cx);
                }
                cx.notify();
            }
        })
        .detach();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut this = Self {
            dark,
            remote_label,
            cmd,
            remote_ready,
            panes: [Pane::new(), Pane::new()],
            active: Side::Local,
            book,
            focus,
            prompt: None,
            name_input,
            path_input,
            editing_path: None,
            notice: None,
            clip: None,
        };
        // Este equipo arranca en Descargas (o en las unidades); el remoto, en sus unidades.
        let start = list_places().into_iter().find(|p| p.label == "Descargas").map(|p| p.path).unwrap_or_default();
        this.navigate(Side::Local, start, cx);
        if remote_ready == Some(true) {
            this.navigate(Side::Remote, String::new(), cx);
        }
        // Si el remoto nunca saluda, explicarlo en lugar de quedar "cargando".
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(6)).await;
            let _ = this.update(cx, |this, cx| {
                if this.remote_ready.is_none() {
                    this.remote_ready = Some(false);
                    cx.notify();
                }
            });
        })
        .detach();
        this
    }

    fn palette(&self) -> Palette {
        if self.dark { DARK } else { LIGHT }
    }

    fn pane(&self, side: Side) -> &Pane {
        &self.panes[side.ix()]
    }

    fn pane_mut(&mut self, side: Side) -> &mut Pane {
        &mut self.panes[side.ix()]
    }

    fn send(&self, c: FsCmd) {
        let _ = self.cmd.send(c);
    }

    fn notify_user(&mut self, msg: impl Into<String>) {
        self.notice = Some((msg.into(), Instant::now()));
    }

    // ---------------------------------------------------------------- eventos del motor

    pub fn set_remote_ready(&mut self, cx: &mut Context<Self>) {
        if self.remote_ready != Some(true) {
            self.remote_ready = Some(true);
            self.navigate(Side::Remote, String::new(), cx);
            cx.notify();
        }
    }

    pub fn on_fs_event(&mut self, ev: &FsEvent, cx: &mut Context<Self>) {
        match ev {
            FsEvent::Hello(_) => {
                self.book.apply(ev);
                self.set_remote_ready(cx)
            }
            FsEvent::Reply { result, .. } => {
                let pane = self.pane_mut(Side::Remote);
                match result {
                    Ok(FsReply::Drives { drives, places }) => {
                        pane.drives = drives.clone();
                        pane.places = places.clone();
                        if pane.pending.as_deref() == Some("") {
                            pane.pending = None;
                            pane.commit(String::new(), Vec::new());
                        } else {
                            if pane.path.is_empty() && pane.pending.is_none() {
                                pane.loading = false;
                            }
                            pane.rebuild();
                        }
                    }
                    Ok(FsReply::Listing { path, entries }) => {
                        if pane.pending.as_deref() == Some(path.as_str()) {
                            pane.pending = None;
                            pane.commit(path.clone(), entries.clone());
                        } else if *path == pane.path && pane.pending.is_none() {
                            pane.entries = entries.clone();
                            pane.loading = false;
                            pane.error = None;
                            pane.rebuild();
                        }
                    }
                    Ok(FsReply::Done) => {
                        if pane.loading {
                            // respuesta a Get: nada que refrescar
                        } else {
                            self.refresh(Side::Remote, cx);
                        }
                    }
                    Err(e) => pane.reject(e.clone()),
                }
            }
            FsEvent::Finished { ok: true, incoming, dest: FsDest::Dir(_), .. } => {
                self.book.apply(ev);
                // Refresca el panel de destino para ver lo copiado.
                self.refresh(if *incoming { Side::Local } else { Side::Remote }, cx);
            }
            _ => {
                self.book.apply(ev);
            }
        }
        cx.notify();
    }

    // ---------------------------------------------------------------- navegación

    /// Abre `path`; el panel solo cambia de carpeta si se pudo leer.
    fn navigate(&mut self, side: Side, path: String, cx: &mut Context<Self>) {
        if self.pane(side).path == path && self.pane(side).pending.is_none() {
            self.refresh(side, cx);
            return;
        }
        match side {
            Side::Local => {
                let pane = self.pane_mut(Side::Local);
                pane.drives = list_drives();
                pane.places = list_places();
                let listed = if path.is_empty() { Ok(Vec::new()) } else { list_dir(std::path::Path::new(&path)) };
                match listed {
                    Ok(entries) => pane.commit(path, entries),
                    Err(e) => {
                        pane.reject(e);
                        pane.rebuild();
                    }
                }
            }
            Side::Remote => {
                if self.remote_ready != Some(true) {
                    return;
                }
                let pane = self.pane_mut(Side::Remote);
                pane.pending = Some(path.clone());
                pane.loading = true;
                self.send(FsCmd::Request(FsOp::Drives));
                if !path.is_empty() {
                    self.send(FsCmd::Request(FsOp::List { path }));
                }
            }
        }
        cx.notify();
    }

    fn refresh(&mut self, side: Side, cx: &mut Context<Self>) {
        match side {
            Side::Local => {
                let pane = self.pane_mut(Side::Local);
                pane.drives = list_drives();
                pane.places = list_places();
                if pane.path.is_empty() {
                    pane.error = None;
                } else {
                    match list_dir(std::path::Path::new(&pane.path)) {
                        Ok(e) => {
                            pane.entries = e;
                            pane.error = None;
                        }
                        Err(e) => {
                            pane.entries.clear();
                            pane.error = Some(e);
                        }
                    }
                }
                pane.loading = false;
                pane.rebuild();
            }
            Side::Remote => {
                if self.remote_ready != Some(true) {
                    return;
                }
                let path = self.pane(Side::Remote).path.clone();
                self.pane_mut(Side::Remote).loading = true;
                self.send(FsCmd::Request(FsOp::Drives));
                if !path.is_empty() {
                    self.send(FsCmd::Request(FsOp::List { path }));
                }
            }
        }
        cx.notify();
    }

    fn open_row(&mut self, side: Side, ix: usize, cx: &mut Context<Self>) {
        let Some(row) = self.pane(side).rows.get(ix).cloned() else { return };
        match row {
            Row::Up => self.go_up(side, cx),
            Row::Drive(d) => self.navigate(side, d.path, cx),
            Row::Entry(e) if e.is_dir => {
                let p = join_path(&self.pane(side).path, &e.name);
                self.navigate(side, p, cx);
            }
            Row::Entry(_) => {
                // Archivo: Enter lo copia al otro panel (como F5 sobre un elemento).
                self.copy_to_other(side, cx);
            }
        }
    }

    fn go_up(&mut self, side: Side, cx: &mut Context<Self>) {
        let cur = self.pane(side).path.clone();
        if cur.is_empty() {
            return;
        }
        let parent = parent_path(&cur);
        self.pane_mut(side).focus_name = Some(if parent.is_empty() { cur.clone() } else { base_name(&cur) });
        self.navigate(side, parent, cx);
    }

    // ---------------------------------------------------------------- selección

    fn click_row(&mut self, side: Side, ix: usize, ev: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.active = side;
        window.focus(&self.focus, cx);
        if ev.click_count() >= 2 {
            self.open_row(side, ix, cx);
            return;
        }
        let m = ev.modifiers();
        let pane = self.pane_mut(side);
        let name = match pane.rows.get(ix) {
            Some(Row::Entry(e)) => Some(e.name.clone()),
            _ => None,
        };
        if m.shift {
            let (a, b) = (pane.anchor.min(ix), pane.anchor.max(ix));
            if !m.control {
                pane.selected.clear();
            }
            for r in &pane.rows[a..=b.min(pane.rows.len().saturating_sub(1))] {
                if let Row::Entry(e) = r {
                    pane.selected.insert(e.name.clone());
                }
            }
        } else if m.control {
            if let Some(n) = name {
                if !pane.selected.remove(&n) {
                    pane.selected.insert(n);
                }
            }
            pane.anchor = ix;
        } else {
            pane.selected.clear();
            if let Some(n) = name {
                pane.selected.insert(n);
            }
            pane.anchor = ix;
        }
        pane.cursor = ix;
        cx.notify();
    }

    fn move_cursor(&mut self, delta: isize, extend: bool, cx: &mut Context<Self>) {
        let pane = self.pane_mut(self.active);
        if pane.rows.is_empty() {
            return;
        }
        let max = pane.rows.len() as isize - 1;
        let next = (pane.cursor as isize + delta).clamp(0, max) as usize;
        if extend {
            let (a, b) = (pane.anchor.min(next), pane.anchor.max(next));
            pane.selected.clear();
            for r in &pane.rows[a..=b] {
                if let Row::Entry(e) = r {
                    pane.selected.insert(e.name.clone());
                }
            }
        } else {
            pane.anchor = next;
        }
        pane.cursor = next;
        pane.scroll.scroll_to_item(next, ScrollStrategy::Top);
        cx.notify();
    }

    fn toggle_at_cursor(&mut self, advance: bool, cx: &mut Context<Self>) {
        let pane = self.pane_mut(self.active);
        if let Some(Row::Entry(e)) = pane.rows.get(pane.cursor) {
            let n = e.name.clone();
            if !pane.selected.remove(&n) {
                pane.selected.insert(n);
            }
        }
        if advance {
            self.move_cursor(1, false, cx);
        }
        cx.notify();
    }

    fn select_all(&mut self, cx: &mut Context<Self>) {
        let pane = self.pane_mut(self.active);
        let all: Vec<String> = pane.rows.iter().filter_map(|r| if let Row::Entry(e) = r { Some(e.name.clone()) } else { None }).collect();
        if pane.selected.len() == all.len() {
            pane.selected.clear();
        } else {
            pane.selected = all.into_iter().collect();
        }
        cx.notify();
    }

    // ---------------------------------------------------------------- copias

    /// Ctrl+C: recuerda la selección (o la fila del cursor) del panel activo.
    fn copy_selection(&mut self, cx: &mut Context<Self>) {
        let side = self.active;
        let paths = self.pane(side).targets();
        if paths.is_empty() {
            self.notify_user("Elegí uno o más archivos para copiar");
        } else {
            let n = paths.len();
            if side == Side::Local {
                // También como texto, por si se pega en otro programa.
                cx.write_to_clipboard(ClipboardItem::new_string(paths.join("\n")));
            }
            self.clip = Some((side, paths));
            self.notify_user(format!(
                "{n} {} copiado{}: andá al otro panel y pegá con Ctrl+V",
                if n == 1 { "elemento" } else { "elementos" },
                if n == 1 { "" } else { "s" }
            ));
        }
        cx.notify();
    }

    /// Ctrl+V: pega en la carpeta del panel activo lo copiado del otro panel, o archivos de
    /// este equipo copiados como rutas en el portapapeles (p. ej. desde el Explorador).
    fn paste_here(&mut self, cx: &mut Context<Self>) {
        let onto = self.active;
        let dest = self.pane(onto).path.clone();
        if let Some((from, paths)) = self.clip.clone() {
            if from != onto {
                self.start_copy(from, paths, dest, true, cx);
                return;
            }
        }
        if onto == Side::Remote {
            let text = cx.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default();
            let local: Vec<String> = text
                .lines()
                .map(|l| l.trim().trim_matches('"').to_string())
                .filter(|l| !l.is_empty() && PathBuf::from(l).exists())
                .collect();
            if !local.is_empty() {
                self.start_copy(Side::Local, local, dest, true, cx);
                return;
            }
        }
        self.notify_user(if self.clip.is_some() {
            "Para pegar, pasá al otro panel (Tab) y apretá Ctrl+V"
        } else {
            "No hay nada copiado: elegí archivos y apretá Ctrl+C"
        });
        cx.notify();
    }

    fn copy_to_other(&mut self, from: Side, cx: &mut Context<Self>) {
        let paths = self.pane(from).targets();
        let dest = self.pane(from.other()).path.clone();
        self.start_copy(from, paths, dest, true, cx);
    }

    /// Copia `paths` (del lado `from`) a la carpeta `dest` del otro lado.
    fn start_copy(&mut self, from: Side, paths: Vec<String>, dest: String, check_conflicts: bool, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        if self.remote_ready != Some(true) {
            if from == Side::Local {
                // Remoto viejo: envío clásico al Escritorio.
                let files: Vec<PathBuf> = paths.iter().map(PathBuf::from).filter(|p| p.is_file()).collect();
                if files.is_empty() {
                    self.notify_user("El equipo remoto tiene una versión anterior: solo se pueden enviar archivos (no carpetas) a su Escritorio");
                } else {
                    let n = files.len();
                    self.send(FsCmd::LegacyPush(files));
                    self.notify_user(format!("Enviando {n} archivo(s) al Escritorio remoto…"));
                }
            }
            cx.notify();
            return;
        }
        if dest.is_empty() {
            self.notify_user("Elegí una carpeta de destino en el otro panel");
            cx.notify();
            return;
        }
        if check_conflicts && self.pane(from.other()).path == dest {
            let existing: HashSet<String> = self
                .pane(from.other())
                .entries
                .iter()
                .map(|e| e.name.to_lowercase())
                .collect();
            let clashes: Vec<String> =
                paths.iter().map(|p| base_name(p)).filter(|n| existing.contains(&n.to_lowercase())).collect();
            if !clashes.is_empty() {
                self.prompt = Some(Prompt::Conflict { from, paths, dest, clashes });
                cx.notify();
                return;
            }
        }
        self.launch_copy(from, paths, dest, FsConflict::KeepBoth, cx);
    }

    fn launch_copy(&mut self, from: Side, paths: Vec<String>, dest: String, conflict: FsConflict, cx: &mut Context<Self>) {
        let job = Uuid::new_v4();
        let label = match paths.as_slice() {
            [one] => base_name(one),
            many => format!("{} elementos", many.len()),
        };
        match from {
            Side::Local => {
                self.book.begin(job, false, false, label);
                self.set_retry(job, from, &paths, &dest);
                self.send(FsCmd::Push {
                    job,
                    paths: paths.into_iter().map(PathBuf::from).collect(),
                    dest: FsDest::Dir(dest),
                    conflict,
                });
            }
            Side::Remote => {
                self.book.begin(job, true, false, label);
                self.set_retry(job, from, &paths, &dest);
                self.send(FsCmd::Pull { job, paths, local_dest: PathBuf::from(dest), conflict });
            }
        }
        self.pane_mut(from).selected.clear();
        cx.notify();
    }

    fn on_drop_paths(&mut self, onto: Side, drag: &FsDrag, folder: Option<String>, cx: &mut Context<Self>) {
        if drag.side == onto {
            return;
        }
        let dest = folder.clone().unwrap_or_else(|| self.pane(onto).path.clone());
        self.start_copy(drag.side, drag.paths.clone(), dest, folder.is_none(), cx);
    }

    fn on_drop_external(&mut self, onto: Side, paths: &ExternalPaths, cx: &mut Context<Self>) {
        let list: Vec<String> = paths.paths().iter().map(|p| p.to_string_lossy().into_owned()).collect();
        match onto {
            Side::Remote => {
                let dest = self.pane(Side::Remote).path.clone();
                self.start_copy(Side::Local, list, dest, true, cx);
            }
            Side::Local => {
                // Soltar desde el Explorador en el panel local: abrir esa carpeta.
                if let Some(first) = list.first() {
                    let p = PathBuf::from(first);
                    let dir = if p.is_dir() { p } else { p.parent().map(|x| x.to_path_buf()).unwrap_or(p) };
                    self.navigate(Side::Local, dir.to_string_lossy().into_owned(), cx);
                }
            }
        }
    }

    fn set_retry(&mut self, job: Uuid, from: Side, paths: &[String], dest: &str) {
        if let Some(t) = self.book.items.iter_mut().find(|t| t.job == job) {
            t.retry = Some((from, paths.to_vec(), dest.to_string()));
        }
    }

    /// Vuelve a lanzar una copia que falló. Con un remoto v2 sigue desde donde quedó cada
    /// archivo grande y saltea lo que ya llegó completo.
    fn resume_job(&mut self, job: Uuid, cx: &mut Context<Self>) {
        let Some((from, paths, dest)) = self.book.items.iter().find(|t| t.job == job).and_then(|t| t.retry.clone()) else {
            return;
        };
        self.book.items.retain(|t| t.job != job);
        self.launch_copy(from, paths, dest, FsConflict::Resume, cx);
    }

    fn cancel_job(&mut self, job: Uuid, cx: &mut Context<Self>) {
        self.send(FsCmd::Cancel(job));
        cx.notify();
    }

    // ---------------------------------------------------------------- operaciones

    fn open_prompt(&mut self, prompt: Prompt, window: &mut Window, cx: &mut Context<Self>) {
        let initial = match &prompt {
            Prompt::Rename(_, old) => base_name(old),
            _ => String::new(),
        };
        let needs_input = matches!(prompt, Prompt::Mkdir(_) | Prompt::Rename(..));
        self.prompt = Some(prompt);
        if needs_input {
            self.name_input.update(cx, |st, cx| {
                st.set_value(initial, window, cx);
                st.focus(window, cx);
            });
        }
        cx.notify();
    }

    fn start_mkdir(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let side = self.active;
        if self.pane(side).path.is_empty() || (side == Side::Remote && self.remote_ready != Some(true)) {
            return;
        }
        self.open_prompt(Prompt::Mkdir(side), window, cx);
    }

    fn start_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let side = self.active;
        let pane = self.pane(side);
        if let Some(Row::Entry(e)) = pane.rows.get(pane.cursor) {
            let full = join_path(&pane.path, &e.name);
            self.open_prompt(Prompt::Rename(side, full), window, cx);
        }
    }

    fn start_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let side = self.active;
        let targets = self.pane(side).targets();
        if !targets.is_empty() {
            self.open_prompt(Prompt::Delete(side, targets), window, cx);
        }
    }

    fn run_op(&mut self, side: Side, op: FsOp, cx: &mut Context<Self>) {
        match side {
            Side::Local => {
                if let Err(e) = run_local_op(op) {
                    self.notify_user(e);
                }
                self.refresh(Side::Local, cx);
            }
            Side::Remote => self.send(FsCmd::Request(op)),
        }
    }

    fn confirm_prompt(&mut self, choice: Option<FsConflict>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prompt) = self.prompt.take() else { return };
        let name = self.name_input.read(cx).value().trim().to_string();
        match prompt {
            Prompt::Mkdir(side) => {
                if !name.is_empty() {
                    let path = join_path(&self.pane(side).path, &name);
                    self.pane_mut(side).focus_name = Some(name);
                    self.run_op(side, FsOp::Mkdir { path }, cx);
                }
            }
            Prompt::Rename(side, from) => {
                if !name.is_empty() && name != base_name(&from) {
                    let to = join_path(&parent_path(&from), &name);
                    self.pane_mut(side).focus_name = Some(name);
                    self.run_op(side, FsOp::Rename { from, to }, cx);
                }
            }
            Prompt::Delete(side, paths) => {
                self.pane_mut(side).selected.clear();
                self.run_op(side, FsOp::Delete { paths }, cx);
            }
            Prompt::Conflict { from, paths, dest, .. } => {
                if let Some(c) = choice {
                    self.launch_copy(from, paths, dest, c, cx);
                }
            }
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = ev.keystroke.key.as_str();
        let m = ev.keystroke.modifiers;
        if self.prompt.is_some() {
            match k {
                "escape" => {
                    self.prompt = None;
                    window.focus(&self.focus, cx);
                    cx.notify();
                }
                "enter" if matches!(self.prompt, Some(Prompt::Delete(..))) => self.confirm_prompt(None, window, cx),
                _ => {}
            }
            return;
        }
        if self.editing_path.is_some() {
            if k == "escape" {
                self.editing_path = None;
                window.focus(&self.focus, cx);
                cx.notify();
            }
            return;
        }
        match k {
            "up" => self.move_cursor(-1, m.shift, cx),
            "down" => self.move_cursor(1, m.shift, cx),
            "pageup" => self.move_cursor(-15, m.shift, cx),
            "pagedown" => self.move_cursor(15, m.shift, cx),
            "home" => self.move_cursor(-100_000, m.shift, cx),
            "end" => self.move_cursor(100_000, m.shift, cx),
            "enter" => {
                let c = self.pane(self.active).cursor;
                self.open_row(self.active, c, cx);
            }
            "backspace" => self.go_up(self.active, cx),
            "tab" | "left" | "right" => {
                self.active = match k {
                    "left" => Side::Local,
                    "right" => Side::Remote,
                    _ => self.active.other(),
                };
                cx.notify();
            }
            "space" => self.toggle_at_cursor(false, cx),
            "insert" => self.toggle_at_cursor(true, cx),
            "a" if m.control || m.platform => self.select_all(cx),
            "c" if m.control || m.platform => self.copy_selection(cx),
            "v" if m.control || m.platform => self.paste_here(cx),
            "r" if m.control => self.refresh(self.active, cx),
            "f5" => self.copy_to_other(self.active, cx),
            "f7" => self.start_mkdir(window, cx),
            "f8" | "delete" => self.start_delete(window, cx),
            "f2" => self.start_rename(window, cx),
            "escape" => {
                self.pane_mut(self.active).selected.clear();
                cx.notify();
            }
            _ => {}
        }
    }

    // ---------------------------------------------------------------- render

    fn render_pane(&mut self, side: Side, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let active = self.active == side;
        let ready = side == Side::Local || self.remote_ready == Some(true);
        let pane = self.pane(side);
        let (title, title_icon) = match side {
            Side::Local => ("Este equipo".to_string(), IconName::Laptop),
            Side::Remote => (self.remote_label.clone(), IconName::Monitor),
        };
        let path = pane.path.clone();
        let loading = pane.loading;
        let error = pane.error.clone();
        let summary = pane.selection_summary();
        let free = pane
            .drive_of_path()
            .filter(|d| d.total_bytes > 0)
            .map(|d| format!("{} libres de {}", human_size(d.free_bytes), human_size(d.total_bytes)));
        let row_count = pane.rows.len();
        let show_hidden = pane.show_hidden;
        let (sort, desc) = (pane.sort, pane.desc);
        let mut chips: Vec<FsDrive> = pane.drives.clone();
        chips.extend(pane.places.clone());
        let lp = path.to_lowercase();
        let in_root = path.is_empty();
        let sid = side.ix();

        // --- cabecera
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .px(px(12.))
            .h(px(44.))
            .child(Icon::new(title_icon).size(px(16.)).text_color(rgb(if active { p.accent } else { p.muted })))
            .child(div().flex_1().min_w_0().text_sm().font_semibold().truncate().child(title))
            .when(ready, |d| {
                d.child(icon_btn_sm(("up", sid), IconName::CornerLeftUp, "Subir (Retroceso)", false, p).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.active = side;
                        this.go_up(side, cx);
                    },
                )))
                .child(icon_btn_sm(("drives", sid), IconName::HardDrive, "Unidades", in_root, p).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.active = side;
                        this.navigate(side, String::new(), cx);
                    },
                )))
                .child(icon_btn_sm(("refresh", sid), IconName::RefreshCw, "Actualizar (Ctrl+R)", false, p).on_click(
                    cx.listener(move |this, _, _, cx| this.refresh(side, cx)),
                ))
                .child(icon_btn_sm(("mkdir", sid), IconName::FolderPlus, "Nueva carpeta (F7)", false, p).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.active = side;
                        this.start_mkdir(window, cx);
                    },
                )))
                .child(icon_btn_sm(("rename", sid), IconName::Pencil, "Renombrar (F2)", false, p).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.active = side;
                        this.start_rename(window, cx);
                    },
                )))
                .child(icon_btn_sm(("delete", sid), IconName::Trash, "Eliminar (Supr)", false, p).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.active = side;
                        this.start_delete(window, cx);
                    },
                )))
                .child(
                    icon_btn_sm(
                        ("hidden", sid),
                        if show_hidden { IconName::Eye } else { IconName::EyeOff },
                        if show_hidden { "Ocultar archivos ocultos" } else { "Mostrar archivos ocultos" },
                        show_hidden,
                        p,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let pane = this.pane_mut(side);
                        pane.show_hidden = !pane.show_hidden;
                        pane.rebuild();
                        cx.notify();
                    })),
                )
            });

        // --- unidades y accesos
        let chip_row = div()
            .id(("chips", sid))
            .flex()
            .gap(px(6.))
            .px(px(12.))
            .pb(px(8.))
            .overflow_x_scroll()
            .children(chips.into_iter().enumerate().map(|(i, d)| {
                let on = !lp.is_empty() && lp.starts_with(&d.path.to_lowercase());
                // Accesos rápidos solo con icono (el nombre va en el tooltip).
                let label = if d.kind == "place" { String::new() } else { d.path.trim_end_matches('\\').to_string() };
                let tipt = if d.kind == "place" {
                    format!("{} · {}", d.label, d.path)
                } else if d.total_bytes > 0 {
                    format!("{} · {} libres de {}", d.label, human_size(d.free_bytes), human_size(d.total_bytes))
                } else {
                    d.label.clone()
                };
                let target = d.path.clone();
                div()
                    .id(("chip", sid * 1000 + i))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(5.))
                    .h(px(26.))
                    .px(px(8.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .text_xs()
                    .font_medium()
                    .border_1()
                    .border_color(rgb(if on { p.accent } else { p.border }))
                    .bg(rgb(if on { p.active } else { p.panel }))
                    .text_color(rgb(if on { p.accent } else { p.muted }))
                    .hover(|s| s.bg(rgb(p.raised)))
                    .child(Icon::new(drive_icon(&d)).size(px(13.)))
                    .when(!label.is_empty(), |c| c.child(label))
                    .tooltip(tip(tipt))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.active = side;
                        this.navigate(side, target.clone(), cx);
                    }))
            }));

        // --- ruta
        let editing = self.editing_path == Some(side);
        let crumb_row = div()
            .flex()
            .items_center()
            .gap(px(2.))
            .mx(px(12.))
            .mb(px(8.))
            .h(px(30.))
            .px(px(8.))
            .rounded(px(8.))
            .bg(rgb(p.raised))
            .text_xs()
            .when(editing, |d| d.child(div().flex_1().child(Input::new(&self.path_input).appearance(false))))
            .when(!editing, |d| {
                d.child(
                    div()
                        .id(("crumb-root", sid))
                        .flex_none()
                        .cursor_pointer()
                        .px(px(4.))
                        .text_color(rgb(p.muted))
                        .hover(|s| s.text_color(rgb(p.text)))
                        .child(Icon::new(IconName::HardDrive).size(px(13.)))
                        .tooltip(tip("Unidades"))
                        .on_click(cx.listener(move |this, _, _, cx| this.navigate(side, String::new(), cx))),
                )
                .children(crumbs(&path).into_iter().enumerate().map(|(i, (seg, full))| {
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .child(Icon::new(IconName::ChevronRight).size(px(12.)).text_color(rgb(p.faint)))
                        .child(
                            div()
                                .id(("crumb", sid * 1000 + i))
                                .px(px(4.))
                                .py(px(2.))
                                .rounded(px(5.))
                                .cursor_pointer()
                                .text_color(rgb(p.text))
                                .hover(|s| s.bg(rgb(p.border)))
                                .child(seg)
                                .on_click(cx.listener(move |this, _, _, cx| this.navigate(side, full.clone(), cx))),
                        )
                }))
                .child(div().flex_1())
                .child(
                    div()
                        .id(("edit-path", sid))
                        .flex_none()
                        .cursor_pointer()
                        .text_color(rgb(p.faint))
                        .hover(|s| s.text_color(rgb(p.text)))
                        .child(Icon::new(IconName::Pencil).size(px(12.)))
                        .tooltip(tip("Escribir ruta"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.editing_path = Some(side);
                            let cur = this.pane(side).path.clone();
                            this.path_input.update(cx, |st, cx| {
                                st.set_value(cur, window, cx);
                                st.focus(window, cx);
                            });
                            cx.notify();
                        })),
                )
            });

        // --- cabecera de columnas
        let col_head = |id: &'static str, label: &'static str, by: SortBy, w: Option<f32>, cx: &mut Context<Self>| {
            let on = sort == by;
            div()
                .id((id, sid))
                .flex()
                .items_center()
                .gap(px(3.))
                .cursor_pointer()
                .when_some(w, |d, w| d.w(px(w)).flex_none().justify_end())
                .when(w.is_none(), |d| d.flex_1())
                .text_color(rgb(if on { p.text } else { p.faint }))
                .hover(|s| s.text_color(rgb(p.text)))
                .child(label)
                .when(on, |d| d.child(if desc { "↓" } else { "↑" }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let pane = this.pane_mut(side);
                    if pane.sort == by {
                        pane.desc = !pane.desc;
                    } else {
                        pane.sort = by;
                        pane.desc = by != SortBy::Name;
                    }
                    pane.rebuild();
                    cx.notify();
                }))
        };
        let columns = div()
            .flex()
            .items_center()
            .gap_2()
            .px(px(14.))
            .h(px(26.))
            .text_xs()
            .font_medium()
            .border_b_1()
            .border_color(rgb(p.border))
            .child(div().w(px(18.)).flex_none())
            .child(col_head("h-name", "Nombre", SortBy::Name, None, cx))
            .child(col_head("h-size", "Tamaño", SortBy::Size, Some(78.), cx))
            .child(col_head("h-date", "Modificado", SortBy::Date, Some(112.), cx));

        // --- lista
        let dark = self.dark;
        let list = uniform_list(
            ("rows", sid),
            row_count,
            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                let p = this.palette();
                let pane = this.pane(side);
                let is_active = this.active == side;
                let mut items = Vec::new();
                for ix in range {
                    let Some(row) = pane.rows.get(ix).cloned() else { continue };
                    let name = row.name();
                    let selected = matches!(&row, Row::Entry(_)) && pane.selected.contains(&name);
                    let is_cursor = pane.cursor == ix && is_active;
                    let (icon, icon_color, size_txt, date_txt, hidden) = match &row {
                        Row::Up => (IconName::CornerLeftUp, p.muted, String::new(), String::new(), false),
                        Row::Drive(d) => (
                            drive_icon(d),
                            p.accent,
                            if d.total_bytes > 0 { human_size(d.free_bytes) } else { String::new() },
                            if d.total_bytes > 0 { format!("de {}", human_size(d.total_bytes)) } else { String::new() },
                            false,
                        ),
                        Row::Entry(e) if e.is_dir => (IconName::Folder, p.accent, String::new(), fmt_date(e.mtime_ms), e.hidden),
                        Row::Entry(e) => (file_icon(&e.name), p.muted, human_size(e.size), fmt_date(e.mtime_ms), e.hidden),
                    };
                    let display = match &row {
                        Row::Drive(d) if d.kind == "place" => d.label.clone(),
                        Row::Drive(d) => format!("{}  {}", d.path.trim_end_matches('\\'), d.label),
                        _ => name.clone(),
                    };
                    let folder_target = match &row {
                        Row::Entry(e) if e.is_dir => Some(join_path(&pane.path, &e.name)),
                        _ => None,
                    };
                    let drag_paths: Option<Vec<String>> = match &row {
                        Row::Entry(e) => Some(if selected {
                            pane.targets()
                        } else {
                            vec![join_path(&pane.path, &e.name)]
                        }),
                        _ => None,
                    };
                    let bg = if selected {
                        Some(p.active)
                    } else {
                        None
                    };
                    let mut el = div()
                        .id(("row", sid * 1_000_000 + ix))
                        .w_full()
                        .flex()
                        .items_center()
                        .gap_2()
                        .h(px(28.))
                        .px(px(14.))
                        .text_xs()
                        .cursor_pointer()
                        .when_some(bg, |d, c| d.bg(rgb(c)))
                        .when(is_cursor, |d| d.border_1().border_color(rgb(p.accent)))
                        .when(!is_cursor, |d| d.border_1().border_color(transparent_black()))
                        .when(!selected, |d| d.hover(|s| s.bg(rgb(p.raised))))
                        .when(hidden, |d| d.opacity(0.55))
                        .child(Icon::new(icon).size(px(16.)).text_color(rgb(icon_color)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(rgb(if selected { p.accent } else { p.text }))
                                .when(selected, |d| d.font_semibold())
                                .child(display),
                        )
                        .child(div().w(px(78.)).flex_none().text_right().text_color(rgb(p.muted)).child(size_txt))
                        .child(div().w(px(112.)).flex_none().text_right().text_color(rgb(p.faint)).child(date_txt))
                        .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| this.click_row(side, ix, ev, window, cx)));
                    if let Some(paths) = drag_paths {
                        let text = name.clone();
                        el = el.on_drag(FsDrag { side, paths, dark }, move |d, _, _, cx| {
                            let count = d.paths.len();
                            let text = text.clone();
                            let dark = d.dark;
                            cx.new(|_| DragGhost { text, count, dark })
                        });
                    }
                    if let Some(folder) = folder_target {
                        el = el
                            .drag_over::<FsDrag>(move |s, d, _, _| {
                                if d.side != side { s.bg(rgb(p.active)).border_color(rgb(p.accent)) } else { s }
                            })
                            .on_drop(cx.listener(move |this, d: &FsDrag, _, cx| {
                                cx.stop_propagation();
                                this.on_drop_paths(side, d, Some(folder.clone()), cx);
                            }));
                    }
                    items.push(el);
                }
                items
            }),
        )
        .track_scroll(&self.pane(side).scroll)
        .w_full()
        .flex_1()
        .min_h_0();

        let body = div()
            .id(("pane-body", sid))
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                if this.active != side {
                    this.active = side;
                    cx.notify();
                }
            }))
            .drag_over::<FsDrag>(move |s, d, _, _| if d.side != side { s.bg(rgb(p.active)) } else { s })
            .drag_over::<ExternalPaths>(move |s, _, _, _| if side == Side::Remote { s.bg(rgb(p.active)) } else { s })
            .on_drop(cx.listener(move |this, d: &FsDrag, _, cx| this.on_drop_paths(side, d, None, cx)))
            .on_drop(cx.listener(move |this, d: &ExternalPaths, _, cx| this.on_drop_external(side, d, cx)))
            .child(list)
            .when(loading && row_count == 0, |d| {
                d.child(center_note(IconName::RefreshCw, "Cargando…", p))
            })
            .when(!ready, |d| {
                let waiting = self.remote_ready.is_none();
                d.child(center_note(
                    if waiting { IconName::RefreshCw } else { IconName::CircleAlert },
                    if waiting {
                        "Conectando con el equipo remoto…"
                    } else {
                        "El equipo remoto no ofrece el explorador (versión anterior o sesión sin control). Podés soltar archivos acá para enviarlos a su Escritorio."
                    },
                    p,
                ))
            })
            .when_some(error, |d, e| {
                d.child(
                    div()
                        .absolute()
                        .bottom(px(8.))
                        .left(px(12.))
                        .right(px(12.))
                        .flex()
                        .items_center()
                        .gap_2()
                        .px(px(10.))
                        .py(px(8.))
                        .rounded(px(8.))
                        .bg(rgb(p.bad_soft))
                        .text_xs()
                        .text_color(rgb(p.danger))
                        .child(Icon::new(IconName::CircleAlert).size(px(14.)))
                        .child(div().flex_1().child(e)),
                )
            });

        let status = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .px(px(14.))
            .h(px(28.))
            .border_t_1()
            .border_color(rgb(p.border))
            .text_xs()
            .text_color(rgb(p.faint))
            .child(summary)
            .when_some(free, |d, f| d.child(f));

        div()
            .flex()
            .flex_col()
            .flex_1()
            .w(px(0.))
            .min_w_0()
            .min_h_0()
            .rounded(px(12.))
            .border_1()
            .border_color(rgb(if active { p.line2 } else { p.border }))
            .bg(rgb(p.panel))
            .overflow_hidden()
            .child(header)
            .when(ready, |d| d.child(chip_row).child(crumb_row))
            .child(columns)
            .child(body)
            .child(status)
    }

    fn render_transfers(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        let p = self.palette();
        if self.book.items.is_empty() {
            return None;
        }
        let any_done = self.book.items.iter().any(|t| t.state != TransferState::Running);
        let rows = self.book.items.iter().take(6).cloned().collect::<Vec<_>>();
        Some(
            div()
                .flex()
                .flex_col()
                .mx(px(14.))
                .mb(px(12.))
                .rounded(px(12.))
                .border_1()
                .border_color(rgb(p.border))
                .bg(rgb(p.panel))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px(px(12.))
                        .h(px(34.))
                        .text_xs()
                        .font_semibold()
                        .text_color(rgb(p.muted))
                        .child(Icon::new(IconName::ArrowRightLeft).size(px(14.)))
                        .child(format!("Copias · {} en curso", self.book.running()))
                        .child(div().flex_1())
                        .when(any_done, |d| {
                            d.child(icon_btn_sm("clear-done", IconName::CircleCheck, "Quitar terminadas", false, p).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.book.clear_finished();
                                    cx.notify();
                                }),
                            ))
                        }),
                )
                .children(rows.into_iter().enumerate().map(|(i, t)| {
                    let resume_tip = if self.book.remote_fs_version >= 2 { "Reanudar desde donde quedó" } else { "Reintentar" };
                    let (icon, color) = match &t.state {
                        TransferState::Running => (
                            if t.clipboard { IconName::ClipboardCopy } else if t.incoming { IconName::Download } else { IconName::Upload },
                            p.accent,
                        ),
                        TransferState::Done(_) => (IconName::CircleCheck, p.success),
                        TransferState::Failed(_) => (IconName::CircleX, p.danger),
                    };
                    let dir_txt = if t.incoming { "← al equipo local" } else { "→ al equipo remoto" };
                    let running = t.state == TransferState::Running;
                    let can_resume = matches!(t.state, TransferState::Failed(_)) && t.retry.is_some();
                    let job = t.job;
                    let pct = t.pct();
                    let files_txt = if t.total_files > 1 { format!(" · {}/{}", t.files_done, t.total_files) } else { String::new() };
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .px(px(12.))
                        .py(px(8.))
                        .border_t_1()
                        .border_color(rgb(p.border))
                        .child(Icon::new(icon).size(px(16.)).text_color(rgb(color)))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .gap(px(4.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .text_xs()
                                        .child(div().font_semibold().text_color(rgb(p.text)).truncate().child(t.label.clone()))
                                        .child(div().text_color(rgb(p.faint)).flex_none().child(format!("{dir_txt}{files_txt}")))
                                        .child(div().flex_1())
                                        .when(running, |d| {
                                            d.child(div().font_semibold().text_color(rgb(p.accent)).child(format!("{pct:.0}%")))
                                        }),
                                )
                                .when(running, |d| d.child(progress_bar(pct, p.accent, p)))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(if matches!(t.state, TransferState::Failed(_)) { p.danger } else { p.muted }))
                                        .truncate()
                                        .child(if running && !t.current.is_empty() {
                                            format!("{} · {}", t.current, t.detail())
                                        } else {
                                            t.detail()
                                        }),
                                ),
                        )
                        .when(running, |d| {
                            d.child(icon_btn_sm(("cancel", i), IconName::X, "Cancelar", false, p).on_click(
                                cx.listener(move |this, _, _, cx| this.cancel_job(job, cx)),
                            ))
                        })
                        .when(can_resume, |d| {
                            d.child(icon_btn_sm(("resume", i), IconName::RotateCcw, resume_tip, false, p).on_click(
                                cx.listener(move |this, _, _, cx| this.resume_job(job, cx)),
                            ))
                        })
                })),
        )
    }

    fn render_prompt(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        let p = self.palette();
        let prompt = self.prompt.clone()?;
        let (icon, title, body, danger): (IconName, String, Option<String>, bool) = match &prompt {
            Prompt::Mkdir(s) => (IconName::FolderPlus, format!("Nueva carpeta en {}", side_name(*s)), None, false),
            Prompt::Rename(_, old) => (IconName::Pencil, format!("Renombrar «{}»", base_name(old)), None, false),
            Prompt::Delete(s, paths) => (
                IconName::Trash,
                format!("¿Eliminar {} elemento(s) de {}?", paths.len(), side_name(*s)),
                Some(format!(
                    "{}{}\nNo se puede deshacer: no pasa por la papelera.",
                    paths.iter().take(4).map(|p| base_name(p)).collect::<Vec<_>>().join(", "),
                    if paths.len() > 4 { "…" } else { "" }
                )),
                true,
            ),
            Prompt::Conflict { clashes, .. } => (
                IconName::Copy,
                format!("{} elemento(s) ya existen en el destino", clashes.len()),
                Some(clashes.iter().take(4).cloned().collect::<Vec<_>>().join(", ") + if clashes.len() > 4 { "…" } else { "" }),
                false,
            ),
        };
        let needs_input = matches!(prompt, Prompt::Mkdir(_) | Prompt::Rename(..));
        let is_conflict = matches!(prompt, Prompt::Conflict { .. });
        let resumable = self.book.remote_fs_version >= 2;
        let btn = |id: &'static str, label: &'static str, primary: bool, red: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .h(px(32.))
                .px(px(12.))
                .rounded(px(8.))
                .cursor_pointer()
                .text_xs()
                .font_semibold()
                .when(primary, |d| d.bg(rgb(if red { p.danger } else { p.accent })).text_color(rgb(0xFFFFFF)).hover(|s| s.opacity(0.9)))
                .when(!primary, |d| d.border_1().border_color(rgb(p.border)).text_color(rgb(p.text)).hover(|s| s.bg(rgb(p.raised))))
                .child(label)
        };
        let actions = div()
            .flex()
            .justify_end()
            .gap_2()
            .child(btn("pr-cancel", "Cancelar", false, false).on_click(cx.listener(|this, _, window, cx| {
                this.prompt = None;
                window.focus(&this.focus, cx);
                cx.notify();
            })))
            .when(is_conflict && resumable, |d| {
                d.child(btn("pr-resume", "Reanudar", false, false).on_click(
                    cx.listener(|this, _, window, cx| this.confirm_prompt(Some(FsConflict::Resume), window, cx)),
                ))
            })
            .when(is_conflict, |d| {
                d.child(btn("pr-skip", "Omitir", false, false).on_click(
                    cx.listener(|this, _, window, cx| this.confirm_prompt(Some(FsConflict::Skip), window, cx)),
                ))
                .child(btn("pr-both", "Mantener ambos", false, false).on_click(
                    cx.listener(|this, _, window, cx| this.confirm_prompt(Some(FsConflict::KeepBoth), window, cx)),
                ))
                .child(btn("pr-over", "Reemplazar", true, false).on_click(
                    cx.listener(|this, _, window, cx| this.confirm_prompt(Some(FsConflict::Overwrite), window, cx)),
                ))
            })
            .when(!is_conflict, |d| {
                d.child(btn("pr-ok", if danger { "Eliminar" } else { "Aceptar" }, true, danger).on_click(
                    cx.listener(|this, _, window, cx| this.confirm_prompt(None, window, cx)),
                ))
            });
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x0000_0088))
                .child(
                    div()
                        .id("prompt-card")
                        .w(px(420.))
                        .flex()
                        .flex_col()
                        .gap(px(14.))
                        .p(px(18.))
                        .rounded(px(14.))
                        .border_1()
                        .border_color(rgb(p.border))
                        .bg(rgb(p.panel))
                        .shadow_lg()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(Icon::new(icon).size(px(18.)).text_color(rgb(if danger { p.danger } else { p.accent })))
                                .child(div().text_sm().font_semibold().child(title)),
                        )
                        .when_some(body, |d, b| d.child(div().text_xs().text_color(rgb(p.muted)).child(b)))
                        .when(needs_input, |d| d.child(Input::new(&self.name_input)))
                        .child(actions),
                ),
        )
    }
}

fn side_name(s: Side) -> &'static str {
    match s {
        Side::Local => "este equipo",
        Side::Remote => "el equipo remoto",
    }
}

fn center_note(icon: IconName, text: &'static str, p: Palette) -> Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_2()
        .px(px(32.))
        .text_xs()
        .text_center()
        .text_color(rgb(p.muted))
        .child(Icon::new(icon).size(px(22.)).text_color(rgb(p.faint)))
        .child(text)
}

impl Render for FileBrowser {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette();
        let local = self.render_pane(Side::Local, cx);
        let remote = self.render_pane(Side::Remote, cx);
        let transfers = self.render_transfers(cx);
        let prompt = self.render_prompt(cx);
        let notice = self.notice.clone().filter(|(_, at)| at.elapsed() < Duration::from_secs(6)).map(|(m, _)| m);
        let can_copy = self.remote_ready == Some(true);
        let mid_btn = |id: &'static str, icon: IconName, label: &'static str| {
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .size(px(34.))
                .rounded(px(9.))
                .cursor_pointer()
                .border_1()
                .border_color(rgb(p.border))
                .bg(rgb(p.panel))
                .text_color(rgb(p.accent))
                .hover(|s| s.bg(rgb(p.active)))
                .child(Icon::new(icon).size(px(17.)))
                .tooltip(tip(label))
        };
        div()
            .id("file-browser")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| this.on_key(ev, window, cx)))
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(p.win))
            .text_color(rgb(p.text))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap(px(10.))
                    .p(px(14.))
                    .child(local)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .justify_center()
                            .gap(px(8.))
                            .child(mid_btn("to-remote", IconName::ArrowRight, "Copiar selección al equipo remoto (F5)").on_click(
                                cx.listener(|this, _, _, cx| this.copy_to_other(Side::Local, cx)),
                            ))
                            .child(
                                mid_btn("to-local", IconName::ArrowLeft, "Copiar selección a este equipo (F5)")
                                    .when(!can_copy, |d| d.opacity(0.4))
                                    .on_click(cx.listener(|this, _, _, cx| this.copy_to_other(Side::Remote, cx))),
                            )
                            .child(div().h(px(10.)))
                            .child(mid_btn("fb-copy", IconName::Copy, "Copiar selección del panel activo (Ctrl+C)").on_click(
                                cx.listener(|this, _, _, cx| this.copy_selection(cx)),
                            ))
                            .child(mid_btn("fb-paste", IconName::ClipboardPaste, "Pegar en el panel activo (Ctrl+V)").on_click(
                                cx.listener(|this, _, _, cx| this.paste_here(cx)),
                            )),
                    )
                    .child(remote),
            )
            .children(transfers)
            .when_some(notice, |d, n| {
                d.child(
                    div()
                        .absolute()
                        .bottom(px(18.))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .max_w(px(560.))
                                .px(px(12.))
                                .py(px(9.))
                                .rounded(px(10.))
                                .border_1()
                                .border_color(rgb(p.border))
                                .bg(rgb(p.raised))
                                .shadow_lg()
                                .text_xs()
                                .child(Icon::new(IconName::Info).size(px(14.)).text_color(rgb(p.accent)))
                                .child(n),
                        ),
                )
            })
            .children(prompt)
    }
}

/// `agentdesk-desktop-gpui --fs-demo`: abre el explorador con "el remoto" en este mismo
/// equipo (dos motores conectados en memoria). Sirve para probar la interfaz sin sesión.
/// `FS_DEMO_KBPS` frena la copia para ver el progreso.
pub fn run_demo(theme: impl Fn(&mut App) + 'static) {
    use agentdesk_protocol::{ControlMessage, DataPacket};
    use agentdesk_transport::fs::{FsEngine, FsRole};
    let kbps: u64 = std::env::var("FS_DEMO_KBPS").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    application().with_assets(crate::os_icons::AppAssets).run(move |cx| {
        gpui_kit::init(cx);
        let _ = cx.text_system().add_fonts(vec![std::borrow::Cow::Borrowed(
            include_bytes!("../../desktop/assets/fonts/Inter.ttf").as_slice(),
        ), std::borrow::Cow::Borrowed(crate::ui::MONO_FONT_BYTES)]);
        theme(cx);
        let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::unbounded_channel::<FsCmd>();
        let (ev_tx, ev_rx) = std::sync::mpsc::channel::<FsEvent>();
        crate::host::runtime().spawn(async move {
            let (mut viewer, mut v_out, mut v_ev) = FsEngine::new(FsRole::Viewer);
            let (mut host, mut h_out, _h_ev) = FsEngine::new(FsRole::Host { allow: true });
            host.accept_hello();
            loop {
                tokio::select! {
                    Some(cmd) = cmd_rx.recv() => match cmd {
                        FsCmd::Request(op) => { viewer.request(op); }
                        FsCmd::Push { job, paths, dest, conflict } => viewer.push(job, paths, dest, conflict),
                        FsCmd::Pull { job, paths, local_dest, conflict } => viewer.pull(job, paths, local_dest, conflict),
                        FsCmd::Cancel(job) => viewer.cancel(job),
                        FsCmd::LegacyPush(_) => {}
                    },
                    Some(DataPacket::Control(m)) = v_out.recv() => {
                        if kbps > 0 {
                            if let ControlMessage::FsData { data, .. } = &m {
                                tokio::time::sleep(Duration::from_micros(data.len() as u64 * 1_000_000 / (kbps * 1024))).await;
                            }
                        }
                        host.handle(m)
                    }
                    Some(DataPacket::Control(m)) = h_out.recv() => {
                        if kbps > 0 {
                            if let ControlMessage::FsData { data, .. } = &m {
                                tokio::time::sleep(Duration::from_micros(data.len() as u64 * 1_000_000 / (kbps * 1024))).await;
                            }
                        }
                        viewer.handle(m)
                    }
                    Some(ev) = v_ev.recv() => { let _ = ev_tx.send(ev); }
                    else => break,
                }
            }
        });
        let opened = cx.open_window(
            WindowOptions {
                icon: crate::ui::window_icon(),
                app_id: crate::ui::window_app_id(),
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: point(px(120.), px(80.)),
                    size: size(px(1180.), px(720.)),
                })),
                titlebar: Some(TitlebarOptions { title: Some("Archivos · demo — AgentDesk".into()), ..Default::default() }),
                ..Default::default()
            },
            move |window, cx| {
                cx.new(|cx| {
                    FileBrowser::new(true, "Remoto (este equipo)".into(), cmd_tx, None, TransferBook::default(), window, cx)
                })
            },
        );
        if let Ok(handle) = opened {
            cx.spawn(async move |cx| loop {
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
                    cx.update(|cx| cx.quit());
                    break;
                }
            })
            .detach();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn path_helpers() {
        assert_eq!(join_path("C:\\", "Users"), "C:\\Users");
        assert_eq!(join_path("C:\\Users", "juan"), "C:\\Users\\juan");
        assert_eq!(join_path("/home", "x"), "/home/x");
        assert_eq!(parent_path("C:\\Users\\juan"), "C:\\Users");
        assert_eq!(parent_path("C:\\Users"), "C:\\");
        assert_eq!(parent_path("C:\\"), "");
        assert_eq!(parent_path("/home/x"), "/home");
        assert_eq!(parent_path("/home"), "/");
        assert_eq!(base_name("C:\\Users\\juan\\"), "juan");
        let c = crumbs("C:\\Users\\juan");
        assert_eq!(c[0], ("C:".to_string(), "C:\\".to_string()));
        assert_eq!(c[2].1, "C:\\Users\\juan");
    }

    /// Una carpeta que no se puede abrir no cambia la ruta: volver a intentarlo no acumula
    /// "AvigilonData\AvigilonData\..." (bug de 0.1.12).
    #[::core::prelude::v1::test]
    fn denied_folder_keeps_current_path() {
        let mut pane = Pane::new();
        pane.commit("D:\\".into(), vec![FsEntry { name: "AvigilonData".into(), is_dir: true, size: 0, mtime_ms: 0, hidden: false }]);
        for _ in 0..3 {
            let target = join_path(&pane.path, "AvigilonData");
            assert_eq!(target, r"D:\AvigilonData");
            pane.pending = Some(target);
            pane.reject(r"D:\AvigilonData: acceso denegado".into());
            assert_eq!(pane.path, "D:\\");
            assert!(pane.pending.is_none());
            assert_eq!(pane.rows.len(), 2);
        }
        assert!(pane.error.as_deref().unwrap().contains("acceso denegado"));
    }

    #[::core::prelude::v1::test]
    fn book_tracks_progress() {
        let mut b = TransferBook::default();
        let job = Uuid::new_v4();
        b.begin(job, true, false, "x".into());
        b.apply(&FsEvent::Started { job, incoming: true, dest: FsDest::Dir("C:\\".into()), total_bytes: 100, total_files: 2, label: "".into() });
        b.apply(&FsEvent::Progress { job, incoming: true, done_bytes: 50, total_bytes: 100, files_done: 1, total_files: 2, current: "a".into() });
        assert_eq!(b.items[0].pct(), 50.0);
        b.apply(&FsEvent::Finished { job, incoming: true, ok: true, message: String::new(), dest: FsDest::Dir("C:\\".into()), top_level: vec![] });
        assert!(matches!(b.items[0].state, TransferState::Done(_)));
        assert_eq!(b.running(), 0);
    }
}
