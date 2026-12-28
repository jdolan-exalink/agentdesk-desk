//! VMs y contenedores de Proxmox a mano: «Favoritos» arriba del árbol y accesos en las
//! carpetas de la libreta (arrastrando la fila). Todo queda solo en esta PC
//! (`Config::pve_pins`); la VM sigue apareciendo también bajo su nodo en «Proxmox».

use crate::device_menu::MY_DEVICES_GROUP;
use crate::proxmox::{GuestKind, PveGuest, PveGuestPin, PVE_COLOR};
use crate::proxmox_ui::toggle_key;
use crate::shell::MY_DEVICES;
use crate::theme::Palette;
use crate::Client;
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::Icon;
use gpui_kit::*;
use uuid::Uuid;

/// Amarillo de la estrella de «Favoritos».
pub const FAV_COLOR: u32 = 0xF5B301;
/// Clave de «Favoritos» en `tree_collapsed`.
const FAV_KEY: &str = "pve-fav";

/// VM o contenedor que se está arrastrando. También es la vista que sigue al cursor.
#[derive(Clone)]
pub struct PveDrag {
    pub entry: Uuid,
    pub vmid: u32,
    pub kind: GuestKind,
    pub label: String,
    pub p: Palette,
}

impl Render for PveDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(10.))
            .py(px(6.))
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(PVE_COLOR))
            .bg(rgb(p.panel))
            .text_color(rgb(p.text))
            .text_sm()
            .font_medium()
            .shadow_lg()
            .child(Icon::new(kind_icon(self.kind)).size(px(14.)).text_color(rgb(PVE_COLOR)))
            .child(self.label.clone())
    }
}

pub(crate) fn kind_icon(k: GuestKind) -> IconName {
    match k {
        GuestKind::Vm => IconName::Monitor,
        GuestKind::Lxc => IconName::Box,
    }
}

/// Lo que se guarda de cada VM/contenedor marcado, sin lo que cambia con el estado.
fn pin_matches(x: &PveGuestPin, entry: Uuid, vmid: u32) -> bool {
    x.entry == entry && x.vmid == vmid
}

/// Filtro del árbol: nombre, número o nombre del cluster.
fn pin_match(x: &PveGuestPin, q: &str) -> bool {
    q.is_empty() || x.name.to_lowercase().contains(q) || x.vmid.to_string().contains(q)
}

impl Client {
    pub(crate) fn pve_is_favorite(&self, entry: Uuid, vmid: u32) -> bool {
        self.cfg.pve_pins.iter().any(|x| pin_matches(x, entry, vmid) && x.favorite)
    }

    /// Nombre de la carpeta de la libreta donde está la VM, si está en alguna.
    pub(crate) fn pve_guest_folder_name(&self, entry: Uuid, vmid: u32) -> Option<String> {
        let g = self.cfg.pve_pins.iter().find(|x| pin_matches(x, entry, vmid))?.group?;
        Some(self.folder_label(g))
    }

    fn folder_label(&self, g: Uuid) -> String {
        if g == MY_DEVICES_GROUP {
            MY_DEVICES.to_string()
        } else {
            self.groups.iter().find(|x| x.id == g).map(|x| x.name.clone()).unwrap_or_else(|| "carpeta".into())
        }
    }

    /// La marca de la VM, creándola con los datos del inventario si todavía no existe.
    pub(crate) fn pve_pin_mut(&mut self, entry: Uuid, vmid: u32) -> Option<&mut PveGuestPin> {
        if !self.cfg.pve_pins.iter().any(|x| pin_matches(x, entry, vmid)) {
            let g = self.pve.state.get(&entry)?.inv.as_ref()?.guests.iter().find(|g| g.vmid == vmid)?.clone();
            self.cfg.pve_pins.push(PveGuestPin { entry, vmid, name: g.name, kind: g.kind, favorite: false, group: None, services: Vec::new() });
        }
        self.cfg.pve_pins.iter_mut().find(|x| pin_matches(x, entry, vmid))
    }

    /// Se guardan solo las que siguen siendo favoritas, están en una carpeta o tienen servicios.
    pub(crate) fn save_pve_pins(&mut self, cx: &mut Context<Self>) {
        self.cfg.pve_pins.retain(|x| x.favorite || x.group.is_some() || !x.services.is_empty());
        let _ = self.cfg.save(&self.config_path);
        cx.notify();
    }

    pub(crate) fn toggle_pve_favorite(&mut self, entry: Uuid, vmid: u32, cx: &mut Context<Self>) {
        let on = !self.pve_is_favorite(entry, vmid);
        self.set_pve_favorite(entry, vmid, on, cx);
    }

    pub(crate) fn set_pve_favorite(&mut self, entry: Uuid, vmid: u32, on: bool, cx: &mut Context<Self>) {
        let Some(pin) = self.pve_pin_mut(entry, vmid) else { return };
        if pin.favorite == on {
            return;
        }
        pin.favorite = on;
        let name = pin_label(pin);
        if on {
            self.cfg.tree_collapsed.retain(|k| k != FAV_KEY);
        }
        self.connect_status = if on { format!("{name} → Favoritos") } else { format!("{name}: fuera de Favoritos") };
        self.save_pve_pins(cx);
    }

    /// Pone la VM en una carpeta de la libreta (`None`: solo en «Proxmox»).
    pub(crate) fn move_pve_to_group(&mut self, entry: Uuid, vmid: u32, group: Option<Uuid>, cx: &mut Context<Self>) {
        let Some(pin) = self.pve_pin_mut(entry, vmid) else { return };
        if pin.group == group {
            return;
        }
        pin.group = group;
        let name = pin_label(pin);
        let dest = match group {
            Some(g) => {
                // Que se vea dónde quedó.
                let key = if g == MY_DEVICES_GROUP { "none".to_string() } else { g.to_string() };
                self.cfg.tree_collapsed.retain(|k| *k != key);
                self.folder_label(g)
            }
            None => "Proxmox".into(),
        };
        self.connect_status = format!("{name} → {dest}");
        self.save_pve_pins(cx);
    }

    /// Después de leer un cluster: nombres y tipos al día (se renombran en Proxmox).
    pub(crate) fn sync_pve_pins(&mut self, entry: Uuid) {
        let Some(inv) = self.pve.state.get(&entry).and_then(|s| s.inv.as_ref()) else { return };
        let mut changed = false;
        for pin in self.cfg.pve_pins.iter_mut().filter(|x| x.entry == entry) {
            if let Some(g) = inv.guests.iter().find(|g| g.vmid == pin.vmid) {
                if pin.name != g.name || pin.kind != g.kind {
                    pin.name = g.name.clone();
                    pin.kind = g.kind;
                    changed = true;
                }
            }
        }
        if changed {
            let _ = self.cfg.save(&self.config_path);
        }
    }

    /// VMs puestas en una carpeta (las de clusters que ya no están registrados no cuentan).
    pub(crate) fn pve_pins_in_group(&self, group: Uuid, q: &str) -> Vec<PveGuestPin> {
        let mut v: Vec<PveGuestPin> = self
            .cfg
            .pve_pins
            .iter()
            .filter(|x| x.group == Some(group) && self.cfg.proxmox.iter().any(|e| e.id == x.entry) && pin_match(x, q))
            .cloned()
            .collect();
        v.sort_by_key(|x| (x.name.to_lowercase(), x.vmid));
        v
    }

    /// Cuántas de esas VMs están encendidas (para el «encendidos/total» de la carpeta).
    pub(crate) fn pve_pins_running(&self, pins: &[PveGuestPin]) -> usize {
        pins.iter()
            .filter(|x| {
                self.pve.state.get(&x.entry).and_then(|s| s.inv.as_ref()).is_some_and(|i| i.guests.iter().any(|g| g.vmid == x.vmid && g.running()))
            })
            .count()
    }

    /// Filas de VMs marcadas. Si el cluster todavía no se leyó, se lee; mientras, la fila
    /// muestra lo guardado.
    pub(crate) fn pve_pin_rows(
        &mut self,
        pins: Vec<PveGuestPin>,
        place: &str,
        indent: f32,
        reserve: f32,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut out = Vec::new();
        for pin in pins {
            let st = self.pve.state.get(&pin.entry);
            if st.is_none() {
                self.refresh_pve(pin.entry, cx);
            }
            let st = self.pve.state.get(&pin.entry);
            let multi = st.and_then(|s| s.inv.as_ref()).is_some_and(|i| i.nodes.len() > 1);
            let found = st.and_then(|s| s.inv.as_ref()).and_then(|i| i.guests.iter().find(|g| g.vmid == pin.vmid)).cloned();
            let busy = st.and_then(|s| s.busy.get(&pin.vmid).cloned());
            let entry_title = self.cfg.proxmox.iter().find(|e| e.id == pin.entry).map(|e| e.title()).unwrap_or_default();
            let (g, busy) = match found {
                Some(g) => (g, busy),
                None => {
                    let why = match st {
                        Some(s) if s.loading => "Leyendo el cluster…".to_string(),
                        Some(s) if s.error.is_some() => s.error.clone().unwrap_or_default(),
                        Some(s) if s.inv.is_some() => "Ya no está en el cluster".to_string(),
                        _ => "Leyendo el cluster…".to_string(),
                    };
                    let g = PveGuest {
                        kind: pin.kind,
                        vmid: pin.vmid,
                        name: pin.name.clone(),
                        node: String::new(),
                        status: String::new(),
                        cpu: 0.,
                        maxcpu: 0.,
                        mem: 0,
                        maxmem: 0,
                        uptime: 0,
                        tags: Vec::new(),
                        template: false,
                        lock: None,
                    };
                    (g, Some(why))
                }
            };
            // Dónde está: el nodo si el cluster tiene varios, si no el nombre del Proxmox.
            let where_tag = if multi && !g.node.is_empty() { g.node.clone() } else { entry_title };
            let where_tag = (!where_tag.is_empty()).then_some(where_tag);
            out.push(self.pve_guest_row(pin.entry, &g, busy, place, indent, where_tag, reserve, p, cx).into_any_element());
        }
        out
    }

    /// Carpeta «Favoritos» del árbol: las VMs y contenedores marcados con la estrella, de
    /// todos los Proxmox. Soltar una VM encima la agrega.
    pub(crate) fn render_pve_favorites(&mut self, q: &str, reserve: f32, p: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = Vec::new();
        let mut favs: Vec<PveGuestPin> = self
            .cfg
            .pve_pins
            .iter()
            .filter(|x| x.favorite && self.cfg.proxmox.iter().any(|e| e.id == x.entry))
            .cloned()
            .collect();
        favs.sort_by_key(|x| (x.name.to_lowercase(), x.vmid));
        if !q.is_empty() && !"favoritos".contains(q) {
            favs.retain(|x| pin_match(x, q));
            if favs.is_empty() {
                return out;
            }
        }
        // Sin favoritos y sin Proxmox registrado no se muestra la carpeta.
        if favs.is_empty() && self.cfg.proxmox.is_empty() {
            return out;
        }
        let collapsed = q.is_empty() && self.cfg.tree_collapsed.iter().any(|k| k == FAV_KEY);
        out.push(
            div()
                .id("tree-g-fav")
                .flex()
                .items_center()
                .gap(px(8.))
                .h(px(36.))
                .px(px(8.))
                .ml(px(18.))
                .mt(px(2.))
                .rounded(px(8.))
                .border_1()
                .border_color(transparent_black())
                .cursor_pointer()
                .hover(|s| s.bg(rgb(p.raised)))
                .child(Icon::new(if collapsed { IconName::ChevronRight } else { IconName::ChevronDown }).size(px(14.)).text_color(rgb(p.faint)))
                .child(Icon::new(IconName::StarFill).size(px(18.)).text_color(rgb(FAV_COLOR)))
                .child(div().text_sm().font_semibold().child("Favoritos"))
                .child(div().flex_1())
                .child(div().text_xs().text_color(rgb(p.faint)).child(favs.len().to_string()))
                .drag_over::<PveDrag>(move |s, _, _, _| s.bg(rgb(p.active)).border_color(rgb(FAV_COLOR)))
                .on_drop(cx.listener(|this, d: &PveDrag, _, cx| {
                    this.set_pve_favorite(d.entry, d.vmid, true, cx);
                }))
                .on_click(cx.listener(|this, _, _, cx| {
                    toggle_key(this, FAV_KEY.to_string());
                    cx.notify();
                }))
                .into_any_element(),
        );
        if collapsed {
            return out;
        }
        if favs.is_empty() {
            out.push(
                div()
                    .pl(px(70.))
                    .py(px(6.))
                    .text_xs()
                    .text_color(rgb(p.faint))
                    .child("Marcá una VM o contenedor con la estrella, o arrastralo acá")
                    .into_any_element(),
            );
            return out;
        }
        out.extend(self.pve_pin_rows(favs, "-fav", 44., reserve, p, cx));
        out
    }
}

fn pin_label(x: &PveGuestPin) -> String {
    if x.name.is_empty() {
        format!("{} {}", x.kind.label(), x.vmid)
    } else {
        x.name.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::{pin_label, pin_match};
    use crate::proxmox::{GuestKind, PveGuestPin};

    #[test]
    fn pins_se_guardan_y_filtran() {
        let pin = PveGuestPin { entry: uuid::Uuid::nil(), vmid: 101, name: "web".into(), kind: GuestKind::Lxc, favorite: true, group: None, services: Vec::new() };
        let j = serde_json::to_string(&pin).unwrap();
        assert!(j.contains("\"kind\":\"lxc\""), "{j}");
        let back: PveGuestPin = serde_json::from_str(&j).unwrap();
        assert_eq!(back, pin);
        // Lo viejo sin favorito ni carpeta se lee igual.
        let old: PveGuestPin = serde_json::from_str(r#"{"entry":"00000000-0000-0000-0000-000000000000","vmid":7,"kind":"vm"}"#).unwrap();
        assert!(!old.favorite && old.group.is_none());
        assert_eq!(pin_label(&old), "VM 7");
        assert!(pin_match(&pin, "we") && pin_match(&pin, "101") && !pin_match(&pin, "db"));
    }
}
