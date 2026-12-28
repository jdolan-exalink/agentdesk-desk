//! Aviso «ese ID ya está agendado»: antes de agregar un equipo se busca en la lista del
//! usuario y, si ya está, se dice con qué nombre y en qué carpeta. Solo mira lo que esta
//! cuenta ya ve (`devices` y `agenda`), así que nunca muestra datos de otro usuario.

use agentdesk_protocol::{AddressBookEntryDto, DeviceDto, DeviceGroupDto};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use uuid::Uuid;

use crate::config::normalize_conn_code;
use crate::shell::MY_DEVICES;
use crate::theme::Palette;
use crate::ui::ghost_btn;
use crate::Client;

/// Dónde está guardado un equipo que se quiso agregar de nuevo.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SavedAs {
    pub device_id: Uuid,
    pub name: String,
    /// Carpeta donde se ve en la libreta; `None` = «Mis Dispositivos».
    pub group: Option<(Uuid, String)>,
}

impl SavedAs {
    pub fn folder(&self) -> &str {
        self.group.as_ref().map_or(MY_DEVICES, |(_, n)| n.as_str())
    }

    pub fn message(&self) -> String {
        format!("Ese ID ya está agendado como «{}» en «{}».", self.name, self.folder())
    }
}

/// Busca `code` (con o sin espacios) entre los equipos y contactos que ve el usuario.
pub(crate) fn find_saved(
    code: &str,
    devices: &[DeviceDto],
    agenda: &[AddressBookEntryDto],
    groups: &[DeviceGroupDto],
) -> Option<SavedAs> {
    let code = normalize_conn_code(code);
    if code.is_empty() {
        return None;
    }
    let dev = devices.iter().find(|d| normalize_conn_code(&d.public_code) == code);
    let entries: Vec<&AddressBookEntryDto> = agenda
        .iter()
        .filter(|a| match (a.device_id, dev) {
            (Some(id), Some(d)) => id == d.id,
            (Some(_), None) => a.device_public_code.as_deref().is_some_and(|c| normalize_conn_code(c) == code),
            _ => false,
        })
        .collect();
    let device_id = dev.map(|d| d.id).or_else(|| entries.first().and_then(|a| a.device_id))?;
    let name = entries
        .iter()
        .map(|a| a.alias.trim())
        .chain(dev.map(|d| d.hostname.trim()))
        .find(|s| !s.is_empty())
        .unwrap_or(&code)
        .to_string();
    // La libreta ubica el equipo por su carpeta; una carpeta que el usuario no ve no se nombra.
    let group = dev
        .and_then(|d| d.group_id)
        .into_iter()
        .chain(entries.iter().filter_map(|a| a.group_id).filter(|_| dev.is_none()))
        .find_map(|id| groups.iter().find(|g| g.id == id))
        .map(|g| (g.id, g.name.clone()));
    Some(SavedAs { device_id, name, group })
}

impl Client {
    pub(crate) fn saved_as(&self, code: &str) -> Option<SavedAs> {
        find_saved(code, &self.devices, &self.agenda, &self.groups)
    }

    /// En «Añadir contacto»: el equipo elegido ya tiene su ficha en la agenda. Uno que solo
    /// está en la lista, sin ficha, sí se puede completar con un contacto.
    pub(crate) fn contact_device_saved(&self) -> Option<SavedAs> {
        let d = self.devices.get(self.new_agenda_device_idx.checked_sub(1)?)?;
        self.agenda.iter().any(|a| a.device_id == Some(d.id)).then(|| self.saved_as(&d.public_code))?
    }

    pub(crate) fn render_add_error(&self, p: Palette) -> Option<Div> {
        (!self.add_error.is_empty()).then(|| div().text_sm().text_color(rgb(p.danger)).child(self.add_error.clone()))
    }

    fn close_add_dialogs(&mut self) {
        self.add_computer_modal_group = None;
        self.add_contact_modal_group = None;
        self.show_add_device_form = false;
        self.agent_install_open = false;
        self.add_error.clear();
    }

    /// Cierra el diálogo y muestra el equipo en la libreta, con su carpeta abierta.
    fn show_saved_device(&mut self, saved: &SavedAs, cx: &mut Context<Self>) {
        self.close_add_dialogs();
        let key = saved.group.as_ref().map_or("none".to_string(), |(id, _)| id.to_string());
        self.cfg.tree_collapsed.retain(|k| *k != key);
        self.selected_device_id = Some(saved.device_id);
        self.devices_filter = crate::shell::DevFilter::All;
        self.go(crate::Page::Devices, cx);
    }

    /// Aviso con el nombre y la carpeta, «Ver equipo» y, si se eligió otra carpeta, «Mover a…».
    pub(crate) fn render_saved_notice(&self, saved: SavedAs, target: Option<Uuid>, p: Palette, cx: &mut Context<Self>) -> Div {
        let current = saved.group.as_ref().map(|(id, _)| *id);
        // Sacarlo de una carpeta compartida solo para lectura lo rechaza el servidor.
        let can_move = self.groups.iter().find(|g| Some(g.id) == current).is_none_or(|g| g.my_permission != "read_only");
        let move_to = target
            .filter(|t| can_move && Some(*t) != current)
            .and_then(|t| self.groups.iter().find(|g| g.id == t))
            .map(|g| (g.id, g.name.clone()));
        let did = saved.device_id;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p(px(10.))
            .rounded(px(10.))
            .bg(rgb(p.warn_soft))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap_2()
                    .child(Icon::new(IconName::TriangleAlert).size(px(16.)).flex_none().text_color(rgb(p.warning)))
                    .child(div().flex_1().min_w_0().text_sm().text_color(rgb(p.text)).child(saved.message())),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap_2()
                    .when_some(move_to, |d, (gid, name)| {
                        d.child(
                            ghost_btn("saved-move", Some(IconName::FolderInput), format!("Mover a «{name}»"), p).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.close_add_dialogs();
                                    this.expanded_groups.insert(gid);
                                    this.move_device_to_group(did, Some(gid), cx);
                                    cx.notify();
                                },
                            )),
                        )
                    })
                    .child(
                        ghost_btn("saved-show", Some(IconName::ArrowRight), "Ver equipo", p)
                            .on_click(cx.listener(move |this, _, _, cx| this.show_saved_device(&saved, cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    // Sin `super::*`: gpui trae su propio `#[test]`.
    use super::{find_saved, AddressBookEntryDto, DeviceDto, DeviceGroupDto, Uuid, MY_DEVICES};
    use serde_json::json;

    const DEV: Uuid = Uuid::from_u128(10);
    const GRP: Uuid = Uuid::from_u128(1);

    fn device(group: Option<Uuid>) -> DeviceDto {
        serde_json::from_value(json!({
            "id": DEV, "organization_id": Uuid::nil(), "public_code": "322 263 248", "ed25519_pubkey": "", "hostname": "DESKTOP-AD",
            "os_name": "", "os_arch": "", "agent_version": "", "kind": "desktop", "screen_width": 0, "screen_height": 0,
            "private_mem_mb": 0.0, "status": "offline", "last_heartbeat_at": "2026-12-28T00:00:00Z", "group_id": group
        }))
        .unwrap()
    }

    fn entry(group: Option<Uuid>) -> AddressBookEntryDto {
        serde_json::from_value(json!({
            "id": Uuid::from_u128(20), "organization_id": Uuid::nil(), "device_id": DEV, "group_id": group, "alias": "AD",
            "client_company": "", "contact_name": "", "contact_email": "", "group_name": "Privado de otro", "is_favorite": false,
            "notes": "", "created_at": "2026-12-28T00:00:00Z", "updated_at": "2026-12-28T00:00:00Z", "device_public_code": "322 263 248"
        }))
        .unwrap()
    }

    fn groups() -> Vec<DeviceGroupDto> {
        serde_json::from_value(json!([{
            "id": GRP, "organization_id": Uuid::nil(), "name": "Menendez", "description": "", "owner_user_id": Uuid::nil(),
            "owner_email": "", "my_permission": "full_control", "device_count": 1, "shares": [], "created_at": "2026-12-28T00:00:00Z"
        }]))
        .unwrap()
    }

    #[test]
    fn says_name_and_folder_with_or_without_spaces() {
        for code in ["322263248", " 322 263 248 ", "322-263-248"] {
            let s = find_saved(code, &[device(Some(GRP))], &[entry(Some(GRP))], &groups()).unwrap();
            assert_eq!(s.message(), "Ese ID ya está agendado como «AD» en «Menendez».");
        }
    }

    #[test]
    fn new_partial_or_empty_id_gives_no_warning() {
        for code in ["", "  ", "322", "931418404"] {
            assert_eq!(find_saved(code, &[device(None)], &[entry(None)], &groups()), None);
        }
    }

    #[test]
    fn without_agenda_entry_uses_hostname_and_my_devices() {
        let s = find_saved("322263248", &[device(None)], &[], &groups()).unwrap();
        assert_eq!((s.name.as_str(), s.folder()), ("DESKTOP-AD", MY_DEVICES));
    }

    #[test]
    fn entry_without_visible_device_still_warns() {
        let s = find_saved("322263248", &[], &[entry(Some(GRP))], &groups()).unwrap();
        assert_eq!((s.name.as_str(), s.folder()), ("AD", "Menendez"));
    }

    #[test]
    fn folder_the_user_cannot_see_is_not_named() {
        let hidden = Uuid::from_u128(99);
        let s = find_saved("322263248", &[device(Some(hidden))], &[entry(Some(hidden))], &groups()).unwrap();
        assert_eq!(s.folder(), MY_DEVICES);
    }
}
