//! Piezas comunes de los formularios de alta (equipo, servidor Linux, SSH, RDP, Proxmox y
//! contacto): etiqueta fija sobre cada campo, qué equipo es el ID escrito, grupo con buscador y
//! «crear grupo» en la misma lista, y los botones Cancelar / Agregar y conectar / Agregar.
//! Enter agrega y Esc cierra (primero la lista, si está abierta).

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde::Deserialize;
use uuid::Uuid;

use crate::add_password::{error_text, http};
use crate::agenda_dup::SavedAs;
use crate::ai_config::{drop_btn, drop_float, drop_item, drop_list, field_label};
use crate::client_type::ClientType;
use crate::config::normalize_conn_code;
use crate::device_menu::MY_DEVICES_GROUP;
use crate::shell::MY_DEVICES;
use crate::theme::Palette;
use crate::ui::{dot, ghost_btn, primary_btn};
use crate::{Client, Page};

const NAME_HINT: &str = "Ej.: PC de Sofía";

/// Formulario al que pertenece un selector de grupo.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum GroupFor {
    Device,
    Linux,
    /// SSH y RDP directos: solo cambia esta PC.
    Direct,
    Contact,
}

/// Lista desplegada en un formulario de alta.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Pick {
    Group(GroupFor),
    ContactDevice,
}

/// Lista abierta (una sola a la vez), con su buscador.
pub(crate) struct PickList {
    pub open: Option<Pick>,
    query: Entity<InputState>,
    busy: bool,
    error: String,
}

impl PickList {
    pub fn new(window: &mut Window, cx: &mut Context<Client>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Buscar"));
        cx.subscribe_in(&query, window, |this, _, ev: &InputEvent, _, cx| match ev {
            InputEvent::Change => {
                this.pick.error.clear();
                cx.notify();
            }
            InputEvent::PressEnter { .. } => this.pick_enter(cx),
            _ => {}
        })
        .detach();
        Self { open: None, query, busy: false, error: String::new() }
    }
}

/// Respuesta de `GET /api/v1/devices/lookup`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub(crate) struct DeviceLookup {
    pub exists: bool,
    pub hostname: String,
    pub os_name: String,
    pub online: bool,
    pub only_random: bool,
    pub saved: Option<LookupSaved>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct LookupSaved {
    pub name: String,
    pub folder: String,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum LookupState {
    Waiting,
    Found(DeviceLookup),
    Missing,
    /// El servidor dijo por qué no (por ejemplo, demasiadas búsquedas).
    Refused(String),
    /// Servidor anterior a esta función, o sin conexión: se puede agregar igual.
    Unavailable,
}

/// Búsqueda del ID escrito en el formulario abierto.
#[derive(Debug, Clone)]
pub(crate) struct Lookup {
    code: String,
    pub state: LookupState,
}

/// El ID está completo: 9 dígitos, o prefijo y número en los servidores viejos (AD-106562).
fn code_complete(code: &str) -> bool {
    if code.bytes().all(|b| b.is_ascii_digit()) { code.len() == 9 } else { code.len() >= 8 }
}

fn fetch_lookup(base: &str, token: &str, code: &str) -> LookupState {
    let Ok(client) = http() else { return LookupState::Unavailable };
    let sent = client.get(format!("{base}/api/v1/devices/lookup")).query(&[("connection_id", code)]).bearer_auth(token).send();
    match sent {
        Ok(r) if r.status().is_success() => match r.json::<DeviceLookup>() {
            Ok(d) if d.exists => LookupState::Found(d),
            Ok(_) => LookupState::Missing,
            Err(_) => LookupState::Unavailable,
        },
        Ok(r) if r.status() == reqwest::StatusCode::TOO_MANY_REQUESTS => LookupState::Refused(error_text(r)),
        _ => LookupState::Unavailable,
    }
}

fn matches_query(name: &str, q: &str) -> bool {
    name.to_lowercase().contains(&q.trim().to_lowercase())
}

/// Nombre que se puede crear desde el buscador: lo escrito, si no hay un grupo que se llame así.
fn creatable<'a>(q: &'a str, names: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let q = q.trim();
    (!q.is_empty() && !names.into_iter().any(|n| n.to_lowercase() == q.to_lowercase())).then_some(q)
}

/// Campo con la etiqueta fija arriba.
pub(crate) fn field(label: &'static str, optional: bool, input: impl IntoElement, p: Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(5.))
        .min_w_0()
        .child(
            field_label(label, p)
                .flex()
                .gap(px(4.))
                .when(optional, |d| d.child(div().font_weight(FontWeight::NORMAL).child("(opcional)"))),
        )
        .child(input)
}

pub(crate) fn hint(text: impl Into<SharedString>, p: Palette) -> Div {
    div().text_xs().text_color(rgb(p.muted)).child(text.into())
}

/// Tarjeta del formulario, con ícono y título.
pub(crate) fn form_card(icon: IconName, title: impl Into<SharedString>, p: Palette) -> Stateful<Div> {
    div()
        .id("form-card")
        .flex()
        .flex_col()
        .gap(px(14.))
        .max_h(relative(0.94))
        .overflow_y_scroll()
        .w(px(480.))
        .p(px(20.))
        .rounded(px(14.))
        .border_1()
        .border_color(rgb(p.border))
        .bg(rgb(p.panel))
        .shadow_lg()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(9.))
                .child(Icon::new(icon).size(px(18.)).text_color(rgb(p.accent)))
                .child(div().flex_1().min_w_0().truncate().text_base().font_semibold().child(title.into())),
        )
}

impl Client {
    // ------------------------------------------------------------------ campos y teclas

    /// Enter en el campo envía el formulario de alta que esté abierto.
    pub(crate) fn bind_form_enter(input: &Entity<InputState>, window: &mut Window, cx: &mut Context<Self>) {
        cx.subscribe_in(input, window, |this, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.submit_form(false, window, cx);
            }
        })
        .detach();
    }

    /// Campo nuevo de un formulario de alta, con Enter.
    pub(crate) fn form_input(
        window: &mut Window,
        cx: &mut Context<Self>,
        placeholder: impl Into<SharedString>,
        value: impl Into<SharedString>,
        masked: bool,
    ) -> Entity<InputState> {
        let (placeholder, value) = (placeholder.into(), value.into());
        let input = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder(placeholder);
            if !value.is_empty() {
                st = st.default_value(value);
            }
            if masked { st.masked(true) } else { st }
        });
        Self::bind_form_enter(&input, window, cx);
        input
    }

    /// Campo de ID: además busca qué equipo es mientras se escribe.
    fn id_input(window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        let input = Self::form_input(window, cx, "123 456 789", "", false);
        cx.subscribe_in(&input, window, |this, st, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::Change) {
                let code = st.read(cx).value().to_string();
                this.sync_lookup(&code, window, cx);
            }
        })
        .detach();
        input
    }

    /// Deja vacíos los campos de alta por ID (los comparten «Agregar equipo», la ficha de
    /// Dispositivos y «Agregar servidor Linux»).
    pub(crate) fn reset_add_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.assign_conn_id = Self::id_input(window, cx);
        self.agent_assign_id_in = Self::id_input(window, cx);
        self.assign_email = Self::form_input(window, cx, "usuario@empresa.com", "", false);
        self.assign_alias = Self::form_input(window, cx, NAME_HINT, "", false);
        self.assign_pw = Self::form_input(window, cx, "", "", true);
        self.lookup = None;
        self.pick.open = None;
        self.add_pw_pending = None;
        self.add_error.clear();
    }

    /// Envía el formulario de alta abierto. `connect`: además se conecta.
    pub(crate) fn submit_form(&mut self, connect: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.add_pw_pending.is_some() {
            self.retry_add_password(window, cx);
        } else if self.direct_ssh_edit.is_some() {
            self.save_direct_ssh(connect, cx);
        } else if self.direct_rdp_edit.is_some() {
            self.save_direct_rdp(connect, cx);
        } else if self.pve.edit.is_some() {
            self.save_pve(connect, cx);
        } else if self.add_contact_modal_group.is_some() {
            self.create_agenda_entry(window, cx);
        } else if self.agent_install_open || self.add_computer_modal_group.is_some() || self.show_add_device_form {
            self.assign_device(connect, window, cx);
        }
    }

    /// Esc o Cancelar: cierra la lista abierta o, si no hay, el formulario. `false` = nada abierto.
    pub(crate) fn close_form(&mut self, cx: &mut Context<Self>) -> bool {
        if self.pick.open.is_some() {
            self.pick.open = None;
        } else if self.add_pw_pending.is_some() {
            self.skip_add_password();
        } else if self.direct_ssh_edit.is_some() || self.direct_rdp_edit.is_some() || self.pve.edit.is_some() {
            self.direct_ssh_edit = None;
            self.direct_rdp_edit = None;
            self.pve.edit = None;
        } else if self.agent_install_open
            || self.add_computer_modal_group.is_some()
            || self.add_contact_modal_group.is_some()
            || (self.show_add_device_form && matches!(self.page, Page::Devices | Page::Agenda))
        {
            self.close_add_dialogs();
        } else {
            return false;
        }
        cx.notify();
        true
    }

    /// El formulario sobre el fondo oscuro. Un clic afuera de la lista abierta la cierra.
    pub(crate) fn form_window(&self, card: Stateful<Div>, cx: &mut Context<Self>) -> Div {
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000088))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close_group_list(cx)))
            .child(card)
    }

    /// Botones al pie: Cancelar, … y conectar, y el principal (el de Enter). `delete`: al editar,
    /// el botón para eliminar va a la izquierda.
    pub(crate) fn form_footer(&self, delete: Option<Stateful<Div>>, enabled: bool, p: Palette, cx: &mut Context<Self>) -> Div {
        let busy = self.assign_busy;
        let on = enabled && !busy;
        let (both, main) = if delete.is_some() { ("Guardar y conectar", "Guardar") } else { ("Agregar y conectar", "Agregar") };
        let main = if busy { "Agregando…" } else { main };
        div()
            .flex()
            .items_center()
            .gap_2()
            .pt(px(14.))
            .border_t_1()
            .border_color(rgb(p.border))
            .children(delete)
            .child(div().flex_1())
            .child(self.cancel_btn(p, cx))
            .child(
                ghost_btn("form-connect", None, both, p)
                    .when(!on, |d| d.opacity(0.45))
                    .when(on, |d| d.on_click(cx.listener(|this, _, window, cx| this.submit_form(true, window, cx)))),
            )
            .child(self.main_btn(main, on, p, cx))
    }

    pub(crate) fn cancel_btn(&self, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        ghost_btn("form-cancel", None, "Cancelar", p).on_click(cx.listener(|this, _, _, cx| {
            this.pick.open = None;
            this.close_form(cx);
        }))
    }

    pub(crate) fn main_btn(&self, label: &'static str, on: bool, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        primary_btn("form-main", None, label, p)
            .h(px(34.))
            .when(!on, |d| d.opacity(0.45))
            .when(on, |d| d.on_click(cx.listener(|this, _, window, cx| this.submit_form(false, window, cx))))
    }

    // ------------------------------------------------------------------ qué equipo es

    /// Busca el ID escrito cuando está completo y deja de escribirse. Lo que ya está en la lista
    /// de esta cuenta se resuelve acá, sin preguntarle al servidor.
    pub(crate) fn sync_lookup(&mut self, code: &str, window: &mut Window, cx: &mut Context<Self>) {
        let code = normalize_conn_code(code);
        if self.lookup.as_ref().is_some_and(|l| l.code == code) {
            return;
        }
        self.add_error.clear();
        self.lookup = None;
        self.assign_alias.update(cx, |st, cx| st.set_placeholder(NAME_HINT, window, cx));
        cx.notify();
        let Some(token) = self.auth.as_ref().map(|a| a.token.clone()) else { return };
        if !code_complete(&code) || self.saved_as(&code).is_some() {
            return;
        }
        let base = self.base_url(cx);
        self.lookup = Some(Lookup { code: code.clone(), state: LookupState::Waiting });
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
            let current = |this: &Self| this.lookup.as_ref().is_some_and(|l| l.code == code);
            if !this.update(cx, |this, _| current(this)).unwrap_or(false) {
                return;
            }
            let asked = code.clone();
            let state = cx.background_executor().spawn(async move { fetch_lookup(&base, &token, &asked) }).await;
            this.update_in(cx, |this, window, cx| {
                if !current(this) {
                    return;
                }
                if let LookupState::Found(d) = &state {
                    let name = d.hostname.clone();
                    this.assign_alias.update(cx, |st, cx| st.set_placeholder(name, window, cx));
                }
                this.lookup = Some(Lookup { code: code.clone(), state });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Se puede agregar: hay un ID, no está repetido y el servidor no dijo que no existe.
    pub(crate) fn can_add(&self, code: &str) -> bool {
        !normalize_conn_code(code).is_empty()
            && self.saved_as(code).is_none()
            && match self.lookup.as_ref().map(|l| &l.state) {
                Some(LookupState::Missing) => false,
                Some(LookupState::Found(d)) => d.saved.is_none(),
                _ => true,
            }
    }

    /// Renglón debajo del ID. Mide siempre lo mismo, así el formulario no salta.
    pub(crate) fn render_id_status(&self, code: &str, p: Palette, cx: &mut Context<Self>) -> Div {
        let line = div().flex().items_center().gap(px(7.)).h(px(20.)).min_w_0().text_xs().text_color(rgb(p.muted));
        if let Some(saved) = self.saved_as(code) {
            return self.render_saved_line(saved, p, cx);
        }
        match self.lookup.as_ref().map(|l| &l.state) {
            None if code_complete(&normalize_conn_code(code)) => line,
            None => line.child("Al completar el ID te mostramos qué equipo es."),
            Some(LookupState::Waiting) => line.child("Buscando el equipo…"),
            Some(LookupState::Unavailable) => line,
            Some(LookupState::Refused(e)) => line.text_color(rgb(p.warning)).child(div().min_w_0().truncate().child(e.clone())),
            Some(LookupState::Missing) => line.text_color(rgb(p.danger)).child("No encontramos ese ID. Revisalo en el otro equipo."),
            Some(LookupState::Found(d)) => match &d.saved {
                Some(s) => line.text_color(rgb(p.warning)).child(
                    div().min_w_0().truncate().child(format!("Ya está en «{}» como «{}».", s.folder, s.name)),
                ),
                None => {
                    let state = if d.online { "en línea" } else { "desconectado" };
                    let about = if d.os_name.is_empty() { state.to_string() } else { format!("{} · {state}", d.os_name) };
                    line.child(dot(if d.online { p.success } else { p.faint }))
                        .child(div().font_semibold().text_color(rgb(p.text)).child(d.hostname.clone()))
                        .child(div().min_w_0().truncate().child(about))
                }
            },
        }
    }

    /// Aviso «ya está agendado», con el enlace para verlo.
    pub(crate) fn render_saved_line(&self, saved: SavedAs, p: Palette, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(20.))
            .min_w_0()
            .text_xs()
            .child(div().min_w_0().truncate().text_color(rgb(p.warning)).child(saved.message()))
            .child(
                div()
                    .id("saved-show")
                    .flex_none()
                    .font_semibold()
                    .text_color(rgb(p.accent))
                    .cursor_pointer()
                    .hover(|s| s.underline())
                    .child("Ver equipo")
                    .on_click(cx.listener(move |this, _, _, cx| this.show_saved_device(&saved, cx))),
            )
    }

    // ------------------------------------------------------------------ grupo

    fn group_of(&self, f: GroupFor) -> Option<Uuid> {
        match f {
            GroupFor::Device => self.assign_group,
            GroupFor::Linux => self.agent_install_group,
            GroupFor::Direct => self.direct_new_group,
            GroupFor::Contact => self.contact_group,
        }
    }

    fn set_group(&mut self, f: GroupFor, gid: Option<Uuid>, cx: &mut Context<Self>) {
        self.pick.open = None;
        match f {
            GroupFor::Device => self.assign_group = gid,
            GroupFor::Direct => self.direct_new_group = gid,
            GroupFor::Contact => self.contact_group = gid,
            GroupFor::Linux => {
                // El comando de instalación lleva el grupo adentro.
                if self.agent_install_group != gid {
                    self.agent_install_group = gid;
                    self.request_agent_install(cx);
                }
            }
        }
        cx.notify();
    }

    /// Grupos para elegir y cuántos equipos tiene cada uno. Un equipo solo puede ir a los que esta
    /// cuenta modifica; una conexión directa, a cualquiera, o a su carpeta de tipo (`None`).
    fn group_options(&self, f: GroupFor) -> Vec<(Option<Uuid>, String, Option<usize>)> {
        let direct = f == GroupFor::Direct;
        let visible = |id: Option<Uuid>| id.filter(|id| self.groups.iter().any(|g| g.id == *id));
        let count = |id: Option<Uuid>| Some(self.devices.iter().filter(|d| visible(d.group_id) == id).count());
        let type_folder = direct.then(|| (None, self.direct_kind().label().to_string(), None));
        type_folder
            .into_iter()
            .chain(std::iter::once((direct.then_some(MY_DEVICES_GROUP), MY_DEVICES.to_string(), count(None))))
            .chain(
                self.groups
                    .iter()
                    .filter(|g| direct || g.my_permission != "read_only")
                    .map(|g| (Some(g.id), g.name.clone(), count(Some(g.id)))),
            )
            .collect()
    }

    fn direct_kind(&self) -> ClientType {
        if self.direct_rdp_edit.is_some() { ClientType::Rdp } else { ClientType::Ssh }
    }

    fn toggle_pick(&mut self, which: Pick, window: &mut Window, cx: &mut Context<Self>) {
        self.pick.open = (self.pick.open != Some(which)).then_some(which);
        self.pick.error.clear();
        if self.pick.open.is_some() {
            let hint = if which == Pick::ContactDevice { "Buscar un equipo" } else { "Buscar o crear un grupo" };
            self.pick.query.update(cx, |st, cx| {
                st.set_placeholder(hint, window, cx);
                st.set_value("", window, cx);
                st.focus(window, cx);
            });
        }
        cx.notify();
    }

    /// Enter en el buscador: el primero de la lista o, si no hay ninguno, crea el grupo.
    fn pick_enter(&mut self, cx: &mut Context<Self>) {
        let q = self.pick.query.read(cx).value().to_string();
        match self.pick.open {
            Some(Pick::Group(f)) => match self.group_options(f).into_iter().find(|(_, n, _)| matches_query(n, &q)) {
                Some((gid, _, _)) => self.set_group(f, gid, cx),
                None => self.create_picked_group(f, cx),
            },
            Some(Pick::ContactDevice) => {
                if let Some(id) = self.devices.iter().find(|d| matches_query(&device_label(d), &q)).map(|d| d.id) {
                    self.contact_device = Some(id);
                    self.pick.open = None;
                    cx.notify();
                }
            }
            None => {}
        }
    }

    /// Crea el grupo con el nombre escrito en el buscador y lo deja elegido.
    fn create_picked_group(&mut self, f: GroupFor, cx: &mut Context<Self>) {
        let name = self.pick.query.read(cx).value().trim().to_string();
        let Some(token) = self.auth.as_ref().map(|a| a.token.clone()) else { return };
        if self.pick.busy {
            return;
        }
        if name.is_empty() {
            self.pick.error = "Escribí arriba el nombre del grupo nuevo.".into();
            cx.notify();
            return;
        }
        self.pick.busy = true;
        self.pick.error.clear();
        cx.notify();
        let base = self.base_url(cx);
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { create_group(&base, &token, &name) }).await;
            this.update(cx, |this, cx| {
                this.pick.busy = false;
                match res {
                    Ok(g) => {
                        let id = g.id;
                        this.expanded_groups.insert(id);
                        if !this.groups.iter().any(|x| x.id == id) {
                            this.groups.push(g);
                        }
                        // Si mientras tanto se cerró la lista, el grupo queda creado sin elegirlo.
                        if this.pick.open == Some(Pick::Group(f)) {
                            this.set_group(f, Some(id), cx);
                        }
                        this.load_agenda_groups(cx);
                    }
                    Err(e) => this.pick.error = format!("No se creó el grupo: {e}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Lista flotante con el buscador arriba y, opcional, un renglón al final.
    fn pick_float(&self, rows: Vec<Stateful<Div>>, last: Option<Stateful<Div>>, p: Palette) -> Deferred {
        let empty = rows.is_empty();
        drop_float(
            div()
                .flex()
                .flex_col()
                .rounded(px(10.))
                .border_1()
                .border_color(rgb(p.line2))
                .bg(rgb(p.panel))
                .shadow_lg()
                .child(
                    div()
                        .p(px(6.))
                        .border_b_1()
                        .border_color(rgb(p.border))
                        .child(Input::new(&self.pick.query).prefix(Icon::new(IconName::Search).size(px(14.)))),
                )
                .when(empty && last.is_none(), |d| d.child(hint("No hay ninguno con ese nombre.", p).p(px(10.))))
                .when(!empty, |d| {
                    d.child(rows.into_iter().fold(drop_list("pick-rows", 156., p).border_0().shadow_none(), |l, r| l.child(r)))
                })
                .when(!self.pick.error.is_empty(), |d| {
                    d.child(div().px(px(12.)).pb(px(6.)).text_xs().text_color(rgb(p.danger)).child(self.pick.error.clone()))
                })
                .children(last.map(|l| div().p(px(4.)).border_t_1().border_color(rgb(p.border)).child(l))),
        )
    }

    fn pick_field(
        &self,
        which: Pick,
        label: &'static str,
        icon: IconName,
        value: String,
        list: Option<Deferred>,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let open = self.pick.open == Some(which);
        let button = drop_btn("pick-btn", icon, value, open, p)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| this.toggle_pick(which, window, cx)));
        field(label, false, div().id(label).relative().child(button).children(list), p)
    }

    /// Selector de grupo: buscar, elegir o crear uno.
    pub(crate) fn render_group_picker(&self, f: GroupFor, p: Palette, cx: &mut Context<Self>) -> Div {
        let current = self.group_of(f);
        let options = self.group_options(f);
        // Un grupo que ya no se ve cuenta como la primera opción.
        let label = options.iter().find(|(id, _, _)| *id == current).or(options.first()).map(|(_, n, _)| n.clone()).unwrap_or_default();
        let which = Pick::Group(f);
        let list = (self.pick.open == Some(which)).then(|| {
            let q = self.pick.query.read(cx).value().to_string();
            let new = match creatable(&q, options.iter().map(|(_, n, _)| n.as_str())) {
                _ if self.pick.busy => "Creando…".to_string(),
                Some(n) => format!("Crear «{n}»"),
                None => "Nuevo grupo".to_string(),
            };
            let rows = options
                .into_iter()
                .filter(|(_, n, _)| matches_query(n, &q))
                .map(|(gid, name, n)| {
                    let id = SharedString::from(format!("pick-g-{}", gid.map_or("none".to_string(), |g| g.to_string())));
                    let count = n.map(|n| if n == 1 { "1 equipo".to_string() } else { format!("{n} equipos") });
                    drop_item(id, name, current == gid, p)
                        .children(count.map(|c| div().flex_none().text_xs().text_color(rgb(p.muted)).child(c)))
                        .on_click(cx.listener(move |this, _, _, cx| this.set_group(f, gid, cx)))
                })
                .collect();
            let create = drop_item("pick-new", new, false, p)
                .text_color(rgb(p.accent))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.pick.query.update(cx, |st, cx| st.focus(window, cx));
                    this.create_picked_group(f, cx);
                }));
            self.pick_float(rows, Some(create), p)
        });
        self.pick_field(which, "Grupo", IconName::Folder, label, list, p, cx)
    }

    /// Equipo vinculado a un contacto: buscar y elegir, o ninguno.
    pub(crate) fn render_contact_device_picker(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let current = self.contact_device;
        let label = current.and_then(|id| self.devices.iter().find(|d| d.id == id)).map_or("Sin equipo vinculado".to_string(), device_label);
        let list = (self.pick.open == Some(Pick::ContactDevice)).then(|| {
            let q = self.pick.query.read(cx).value().to_string();
            let options = std::iter::once((None, "Sin equipo vinculado".to_string()))
                .chain(self.devices.iter().map(|d| (Some(d.id), device_label(d))));
            let rows = options
                .filter(|(_, n)| matches_query(n, &q))
                .map(|(id, name)| {
                    let key = SharedString::from(format!("pick-d-{}", id.map_or("none".to_string(), |g| g.to_string())));
                    drop_item(key, name, current == id, p).on_click(cx.listener(move |this, _, _, cx| {
                        this.contact_device = id;
                        this.pick.open = None;
                        cx.notify();
                    }))
                })
                .collect();
            self.pick_float(rows, None, p)
        });
        self.pick_field(Pick::ContactDevice, "Equipo", IconName::Monitor, label, list, p, cx)
    }

    /// Un clic afuera de la lista abierta la cierra.
    pub(crate) fn close_group_list(&mut self, cx: &mut Context<Self>) {
        if self.pick.open.take().is_some() {
            cx.notify();
        }
    }

    // ------------------------------------------------------------------ formularios

    /// AGENTDESK_DEMO_PAGE=form-found|form-dup|form-missing|form-group|form-retry|form-inline|
    /// form-linux|form-ssh|form-rdp|form-pve|form-contact: cada formulario con datos de ejemplo.
    pub(crate) fn demo_form(&mut self, page: &str, window: &mut Window, cx: &mut Context<Self>) {
        let group = self.groups.first().map(|g| g.id);
        match page {
            "form-linux" => {
                self.open_agent_install(group, window, cx);
                self.agent_install = serde_json::from_value(serde_json::json!({
                    "curl": "curl -fsSL https://agentdesk.example.com/i/9f3c1a7be2 | sudo sh", "available": true, "expires_hours": 24, "max_uses": 10,
                    "token": "", "group_id": group, "version": ""
                }))
                .ok();
                self.agent_install_status = "Vale 24 h y sirve para hasta 10 servidores.".into();
            }
            "form-ssh" => self.open_direct_ssh_dialog(None, window, cx),
            "form-rdp" => self.open_direct_rdp_dialog(None, window, cx),
            "form-pve" => self.open_pve_dialog(None, window, cx),
            "form-contact" => self.open_add_contact_modal(group, window, cx),
            "form-inline" => {
                self.reset_add_inputs(window, cx);
                self.show_add_device_form = true;
            }
            _ => {
                self.open_add_computer_modal(group, window, cx);
                let known = self.devices.first().map(|d| d.public_code.clone()).unwrap_or_default();
                let code = if page == "form-dup" { known } else { "108 048 193".into() };
                self.assign_conn_id.update(cx, |st, cx| st.set_value(code.clone(), window, cx));
                let found = DeviceLookup {
                    exists: true,
                    hostname: "PC-CONTADURIA".into(),
                    os_name: "Windows 11".into(),
                    online: true,
                    only_random: true,
                    saved: None,
                };
                let state = if page == "form-missing" { LookupState::Missing } else { LookupState::Found(found) };
                self.lookup = (page != "form-dup").then(|| Lookup { code: normalize_conn_code(&code), state });
                match page {
                    "form-group" => self.toggle_pick(Pick::Group(GroupFor::Device), window, cx),
                    "form-retry" => {
                        self.add_pw_pending = self.devices.first().map(|d| crate::add_password::PendingPassword::demo(d.id));
                        self.add_error = "El equipo se agregó. Falta la contraseña: no es la contraseña del equipo; no se guardó".into();
                    }
                    _ => {}
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn render_add_computer_modal(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        self.add_computer_modal_group?;
        if self.add_pw_pending.is_some() {
            return self.render_pending_password(p, cx);
        }
        let code = self.assign_conn_id.read(cx).value().to_string();
        let on = self.can_add(&code);
        let card = form_card(IconName::Monitor, "Agregar equipo", p)
            .child(field("ID del equipo", false, Input::new(&self.assign_conn_id), p).child(self.render_id_status(&code, p, cx)))
            .child(field("Nombre", true, Input::new(&self.assign_alias), p))
            .child(self.render_group_picker(GroupFor::Device, p, cx))
            .child(self.render_new_password("Contraseña", p, cx))
            .children(self.render_add_error(p))
            .child(self.form_footer(None, on, p, cx));
        Some(self.form_window(card, cx))
    }

    /// La misma alta dentro de la página Dispositivos, que además puede cambiar el dueño.
    pub(crate) fn render_add_inline(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let code = self.assign_conn_id.read(cx).value().to_string();
        // Con un email se cambia el dueño de un equipo que ya existe: no es un alta repetida.
        let owner = !self.assign_email.read(cx).value().trim().is_empty();
        let on = if owner { !normalize_conn_code(&code).is_empty() } else { self.can_add(&code) };
        let status = if owner { div().h(px(20.)) } else { self.render_id_status(&code, p, cx) };
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close_group_list(cx)))
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(field("ID del equipo", false, Input::new(&self.assign_conn_id), p).flex_1().child(status))
                    .child(field("Email del dueño", true, Input::new(&self.assign_email), p).flex_1())
                    .child(field("Nombre", true, Input::new(&self.assign_alias), p).flex_1()),
            )
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(self.render_group_picker(GroupFor::Device, p, cx).flex_1())
                    .child(self.render_new_password("Contraseña", p, cx).flex_1()),
            )
            .children(self.render_add_error(p))
            .child(self.form_footer(None, on, p, cx))
    }

    pub(crate) fn render_add_contact_modal(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        self.add_contact_modal_group?;
        let saved = self.contact_device_saved();
        let on = saved.is_none();
        let card = form_card(IconName::UserPlus, "Agregar contacto", p)
            .child(field("Nombre", false, Input::new(&self.agenda_alias_in), p))
            .child(self.render_contact_device_picker(p, cx).children(saved.map(|s| self.render_saved_line(s, p, cx))))
            .child(self.render_group_picker(GroupFor::Contact, p, cx))
            .child(field("Empresa", true, Input::new(&self.agenda_company_in), p))
            .child(field("Contacto", true, Input::new(&self.agenda_contact_in), p))
            .child(field("Notas", true, Input::new(&self.agenda_notes_in), p))
            .children(self.render_add_error(p))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .pt(px(14.))
                    .border_t_1()
                    .border_color(rgb(p.border))
                    .child(self.cancel_btn(p, cx))
                    .child(self.main_btn("Agregar", on, p, cx)),
            );
        Some(self.form_window(card, cx))
    }
}

fn device_label(d: &agentdesk_protocol::DeviceDto) -> String {
    format!("{} ({})", d.hostname, d.public_code)
}

fn create_group(base: &str, token: &str, name: &str) -> Result<agentdesk_protocol::DeviceGroupDto, String> {
    let r = http()?
        .post(format!("{base}/api/v1/groups"))
        .bearer_auth(token)
        .json(&serde_json::json!({ "name": name, "description": "" }))
        .send()
        .map_err(|e| e.to_string())?;
    if r.status().is_success() { r.json().map_err(|e| e.to_string()) } else { Err(error_text(r)) }
}

#[cfg(test)]
mod tests {
    // Sin `super::*`: gpui trae su propio `#[test]`.
    use super::{code_complete, create_group, creatable, fetch_lookup, matches_query, LookupState};
    use crate::add_password::tests::server;

    #[test]
    fn busca_solo_con_el_id_completo() {
        for ok in ["108048193", "AD106562"] {
            assert!(code_complete(ok), "{ok}");
        }
        for no in ["", "10804819", "1080481930", "AD10656"] {
            assert!(!code_complete(no), "{no}");
        }
    }

    #[test]
    fn dice_que_equipo_es() {
        let body = r#"{"exists":true,"hostname":"PC-CONTADURIA","os_name":"Windows 11","kind":"desktop","online":true,"only_random":true,"saved":null}"#;
        let (base, rx) = server(vec![(200, body.into())]);
        let LookupState::Found(d) = fetch_lookup(&base, "t", "108048193") else { panic!() };
        assert_eq!((d.hostname.as_str(), d.online, d.only_random, d.saved), ("PC-CONTADURIA", true, true, None));
        assert!(rx.recv().unwrap().starts_with("GET /api/v1/devices/lookup?connection_id=108048193 "));
    }

    #[test]
    fn inexistente_frenado_o_servidor_viejo() {
        let ask = |code: u16, body: &str| fetch_lookup(&server(vec![(code, body.into())]).0, "t", "108048193");
        assert_eq!(ask(200, r#"{"exists":false}"#), LookupState::Missing);
        assert_eq!(ask(429, r#"{"error":"Demasiadas búsquedas"}"#), LookupState::Refused("Demasiadas búsquedas".into()));
        // Un servidor anterior no tiene la ruta: no se bloquea el alta.
        for code in [404, 405, 500] {
            assert_eq!(ask(code, ""), LookupState::Unavailable);
        }
    }

    #[test]
    fn buscador_de_grupos() {
        assert!(matches_query("Clientes ÑANDÚ", " ñandú ") && matches_query("Clientes", "") && !matches_query("Clientes", "norte"));
        assert_eq!(creatable("  Obra ", ["Clientes"]), Some("Obra"));
        assert_eq!(creatable("clientes", ["Clientes"]), None);
        assert_eq!(creatable("  ", ["Clientes"]), None);
    }

    #[test]
    fn crear_grupo_dice_por_que_no() {
        let (base, rx) = server(vec![(403, r#"{"error":"sin permiso"}"#.into())]);
        assert_eq!(create_group(&base, "t", "Obra").unwrap_err(), "sin permiso");
        assert!(rx.recv().unwrap().contains(r#""name":"Obra""#));
    }
}
