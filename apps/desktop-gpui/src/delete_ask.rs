//! Confirmación antes de eliminar un grupo, un contacto o un reciente. Un grupo con equipos
//! adentro no se elimina: en lugar de la confirmación se muestra el motivo.
//! (Los equipos del servidor y las conexiones directas tienen su propio diálogo.)

use agentdesk_protocol::DeviceDto;
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use uuid::Uuid;

use crate::device_menu::DirectItem;
use crate::theme::Palette;
use crate::ui::{ghost_btn, primary_btn};
use crate::{Client, OcSelection};

/// Lo que se está por eliminar.
#[derive(Clone, Debug, PartialEq)]
pub enum DeleteAsk {
    Group(Uuid, String),
    Contact(Uuid, String),
    /// Conexión reciente: el ID (la posición puede cambiar con el diálogo abierto) y el nombre.
    Recent(String, String),
    /// No se puede eliminar: título y motivo.
    Denied(String, String),
}

/// Qué preguntar al eliminar el grupo, según lo que se ve adentro. Los equipos que esta
/// cuenta no ve los controla el servidor.
fn ask_for_group(gid: Uuid, name: &str, devices: &[DeviceDto], directs: &[DirectItem]) -> DeleteAsk {
    let n = devices.iter().filter(|d| d.group_id == Some(gid)).count()
        + directs.iter().filter(|d| d.group == Some(gid)).count();
    if n == 0 {
        return DeleteAsk::Group(gid, name.to_string());
    }
    let has = if n == 1 { "1 equipo".to_string() } else { format!("{n} equipos") };
    DeleteAsk::Denied(denied_title(name), format!("Tiene {has}. Movelos a otro grupo o eliminalos primero."))
}

fn denied_title(name: &str) -> String {
    format!("No se puede eliminar «{name}»")
}

impl Client {
    pub fn ask_delete_group(&mut self, gid: Uuid, cx: &mut Context<Self>) {
        self.delete_ask = self.group_delete_ask(gid);
        cx.notify();
    }

    pub fn group_delete_ask(&self, gid: Uuid) -> Option<DeleteAsk> {
        let g = self.groups.iter().find(|g| g.id == gid)?;
        Some(ask_for_group(gid, &g.name, &self.devices, &self.direct_items()))
    }

    pub fn ask_delete_contact(&mut self, aid: Uuid, cx: &mut Context<Self>) {
        let Some(name) = self.agenda.iter().find(|a| a.id == aid).map(|a| a.alias.clone()) else { return };
        self.delete_ask = Some(DeleteAsk::Contact(aid, name));
        cx.notify();
    }

    pub fn ask_remove_recent(&mut self, idx: usize, cx: &mut Context<Self>) {
        let Some(h) = self.cfg.connection_history.get(idx) else { return };
        let name = if h.hostname.trim().is_empty() { h.connection_id.clone() } else { h.hostname.clone() };
        self.delete_ask = Some(DeleteAsk::Recent(h.connection_id.clone(), name));
        cx.notify();
    }

    fn confirm_delete_ask(&mut self, cx: &mut Context<Self>) {
        match self.delete_ask.take() {
            Some(DeleteAsk::Group(gid, name)) => self.delete_group(gid, name, cx),
            Some(DeleteAsk::Contact(aid, _)) => {
                self.oc_selection = None;
                self.delete_agenda_entry(aid, cx);
            }
            Some(DeleteAsk::Recent(code, _)) => {
                if let Some(idx) = self.cfg.connection_history.iter().position(|h| h.connection_id == code) {
                    self.remove_history_entry(idx, cx);
                }
            }
            Some(DeleteAsk::Denied(..)) | None => {}
        }
        cx.notify();
    }

    fn delete_group(&mut self, gid: Uuid, name: String, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        cx.spawn(async move |this, cx| {
            let res: Result<(), String> = cx
                .background_executor()
                .spawn(async move {
                    let r = reqwest::blocking::Client::new()
                        .delete(format!("{base}/api/v1/groups/{gid}"))
                        .bearer_auth(tok)
                        .send()
                        .map_err(|e| e.to_string())?;
                    if r.status().is_success() {
                        return Ok(());
                    }
                    let txt = r.text().unwrap_or_default();
                    Err(serde_json::from_str::<serde_json::Value>(&txt)
                        .ok()
                        .and_then(|v| v.get("error")?.as_str().map(str::to_string))
                        .unwrap_or(txt))
                })
                .await;
            this.update(cx, |this, cx| {
                match res {
                    Ok(()) => {
                        if this.oc_selection == Some(OcSelection::Group(gid)) {
                            this.oc_selection = None;
                        }
                        this.group_action_msg = "Grupo eliminado.".into();
                    }
                    Err(e) => this.delete_ask = Some(DeleteAsk::Denied(denied_title(&name), e)),
                }
                this.load_agenda_groups(cx);
                this.load_devices(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn render_delete_ask(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let (title, text, denied) = match self.delete_ask.clone()? {
            DeleteAsk::Group(_, n) => (
                format!("Eliminar el grupo «{n}»"),
                "No tiene equipos adentro. Deja de verlo también quien lo tenga compartido.".to_string(),
                false,
            ),
            DeleteAsk::Contact(_, n) => (format!("Eliminar {n}"), "Se quita de tu libreta.".to_string(), false),
            DeleteAsk::Recent(_, n) => {
                (format!("Quitar {n}"), "Se quita de las conexiones recientes de esta PC. El equipo remoto no cambia.".to_string(), false)
            }
            DeleteAsk::Denied(title, text) => (title, text, true),
        };
        let close = |this: &mut Self, cx: &mut Context<Self>| {
            this.delete_ask = None;
            cx.notify();
        };
        Some(
            div()
                .id("del-ask-backdrop")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x00000088))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| close(this, cx)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .w(px(420.))
                        .p(px(20.))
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
                                .gap(px(10.))
                                .child(Icon::new(IconName::Trash).size(px(18.)).text_color(rgb(p.danger)))
                                .child(div().flex_1().min_w_0().truncate().text_base().font_semibold().child(title)),
                        )
                        .child(div().text_sm().text_color(rgb(p.muted)).child(text))
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap_2()
                                .child(
                                    ghost_btn("del-ask-cancel", None, if denied { "Entendido" } else { "Cancelar" }, p)
                                        .on_click(cx.listener(move |this, _, _, cx| close(this, cx))),
                                )
                                .when(!denied, |d| {
                                    d.child(
                                        primary_btn("del-ask-go", Some(IconName::Trash), "Eliminar", p)
                                            .bg(rgb(p.danger))
                                            .on_click(cx.listener(|this, _, _, cx| this.confirm_delete_ask(cx))),
                                    )
                                }),
                        ),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    // Sin `*`: gpui exporta su propio atributo `test`.
    use super::{ask_for_group, DeleteAsk, DeviceDto, DirectItem, Uuid};
    use crate::client_type::ClientType;
    use serde_json::json;

    const GRP: Uuid = Uuid::from_u128(1);

    fn device(group: Option<Uuid>) -> DeviceDto {
        serde_json::from_value(json!({
            "id": Uuid::new_v4(), "organization_id": Uuid::nil(), "public_code": "322 263 248", "ed25519_pubkey": "", "hostname": "AD",
            "os_name": "", "os_arch": "", "agent_version": "", "kind": "desktop", "screen_width": 0, "screen_height": 0,
            "private_mem_mb": 0.0, "status": "offline", "last_heartbeat_at": "2026-12-28T00:00:00Z", "group_id": group
        }))
        .unwrap()
    }

    fn direct(group: Option<Uuid>) -> DirectItem {
        DirectItem {
            kind: ClientType::Ssh,
            id: Uuid::new_v4(),
            title: "VPS".into(),
            target: "root@10.0.0.1:22".into(),
            has_pw: false,
            group,
            has_services: false,
        }
    }

    #[test]
    fn empty_group_asks_for_confirmation() {
        let other = Some(Uuid::from_u128(2));
        let a = ask_for_group(GRP, "AXION", &[device(None), device(other)], &[direct(None), direct(other)]);
        assert_eq!(a, DeleteAsk::Group(GRP, "AXION".into()));
    }

    #[test]
    fn group_with_devices_or_direct_connections_is_denied() {
        let DeleteAsk::Denied(title, one) = ask_for_group(GRP, "AXION", &[], &[direct(Some(GRP))]) else { panic!() };
        assert_eq!(title, "No se puede eliminar «AXION»");
        assert!(one.starts_with("Tiene 1 equipo."));
        let DeleteAsk::Denied(_, two) = ask_for_group(GRP, "AXION", &[device(Some(GRP))], &[direct(Some(GRP))]) else { panic!() };
        assert!(two.starts_with("Tiene 2 equipos."));
    }
}
