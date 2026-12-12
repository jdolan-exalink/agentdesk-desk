//! Orden de las carpetas de Dispositivos (se arrastran para cambiarlas de lugar) y ancho de
//! la columna izquierda de la vista de lista. Las dos cosas son preferencias de esta PC.

use crate::theme::Palette;
use crate::{Client, DeviceGroupDto};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::base::StyledExt;
use gpui_kit::*;
use uuid::Uuid;

/// Ancho de fábrica de la columna izquierda y sus límites.
pub const COL_W: f32 = 210.;
const COL_MIN: f32 = 160.;
const COL_MAX: f32 = 480.;
/// Lugar que siempre le queda a la lista de equipos.
const LIST_MIN: f32 = 540.;

pub fn clamp_col_w(w: f32, available: f32) -> f32 {
    if !w.is_finite() {
        return COL_W;
    }
    w.min(available - LIST_MIN).clamp(COL_MIN, COL_MAX)
}

/// Lugar de una carpeta: primero las ordenadas a mano y después el resto por nombre.
fn rank(order: &[String], id: Uuid) -> usize {
    let id = id.to_string();
    order.iter().position(|o| *o == id).unwrap_or(usize::MAX)
}

/// Pasa `from` al lugar de `to` (hacia abajo queda después; hacia arriba, antes).
fn move_to(ids: &mut Vec<Uuid>, from: Uuid, to: Uuid) -> bool {
    let (Some(a), Some(b)) = (ids.iter().position(|x| *x == from), ids.iter().position(|x| *x == to)) else {
        return false;
    };
    if a == b {
        return false;
    }
    let id = ids.remove(a);
    ids.insert(b, id);
    true
}

/// Carpeta que se está arrastrando. También es la vista que sigue al cursor.
#[derive(Clone)]
pub struct GroupDrag {
    pub id: Uuid,
    /// Mía o compartida conmigo: solo se ordena dentro de su sección.
    pub mine: bool,
    /// Lugar actual en la lista.
    pub index: usize,
    pub label: String,
    pub color: u32,
    pub p: Palette,
}

impl Render for GroupDrag {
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
            .border_color(rgb(p.accent))
            .bg(rgb(p.panel))
            .text_color(rgb(p.text))
            .text_sm()
            .font_medium()
            .shadow_lg()
            .child(Icon::new(IconName::Folder).size(px(16.)).text_color(rgb(self.color)))
            .child(self.label.clone())
    }
}

/// Arrastre del borde de la columna izquierda (no muestra nada junto al cursor).
#[derive(Clone)]
pub struct ColResize;

impl Render for ColResize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

impl Client {
    /// Orden de las carpetas en toda la app: las mías, después las compartidas conmigo, y en
    /// cada parte el orden elegido a mano (las que no se movieron, por nombre al final).
    pub fn sort_groups(&self, groups: &mut [DeviceGroupDto]) {
        groups.sort_by_cached_key(|g| (!self.group_is_mine(g), rank(&self.cfg.group_order, g.id), g.name.to_lowercase()));
    }

    /// Carpeta arrastrada sobre otra: toma su lugar.
    fn reorder_group(&mut self, from: Uuid, to: Uuid, cx: &mut Context<Self>) {
        let mut groups = self.groups.clone();
        self.sort_groups(&mut groups);
        let mut ids: Vec<Uuid> = groups.iter().map(|g| g.id).collect();
        if move_to(&mut ids, from, to) {
            self.cfg.group_order = ids.iter().map(|i| i.to_string()).collect();
            let _ = self.cfg.save(&self.config_path);
            cx.notify();
        }
    }

    /// Hace que la fila de una carpeta se pueda arrastrar y recibir a otra de su sección. Una
    /// línea arriba o abajo marca dónde va a quedar. `pad` = margen lateral de la fila.
    pub fn group_reorderable(&self, row: Stateful<Div>, g: &DeviceGroupDto, index: usize, pad: f32, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let gid = g.id;
        let mine = self.group_is_mine(g);
        let drag = GroupDrag { id: gid, mine, index, label: g.name.clone(), color: self.group_color(gid, p), p };
        row.on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()))
            .drag_over::<GroupDrag>(move |s, d, _, _| {
                if d.mine != mine || d.id == gid {
                    return s;
                }
                let s = s.border_0().rounded_none().px(px(pad + 1.)).border_color(rgb(p.accent));
                if d.index > index { s.border_t_2() } else { s.border_b_2() }
            })
            .on_drop(cx.listener(move |this, d: &GroupDrag, _, cx| {
                if d.mine == mine {
                    this.reorder_group(d.id, gid, cx);
                }
            }))
    }

    pub fn groups_col_w(&self) -> f32 {
        clamp_col_w(self.cfg.groups_col_w, f32::INFINITY)
    }

    /// Borde derecho de la columna izquierda: se arrastra para cambiar el ancho y con doble
    /// clic vuelve al de fábrica.
    pub fn groups_col_handle(&self, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("groups-col-resize")
            .group("groups-col-resize")
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(self.groups_col_w() - 4.))
            .w(px(8.))
            .occlude()
            .flex()
            .justify_center()
            .cursor_col_resize()
            .child(div().w(px(2.)).h_full().group_hover("groups-col-resize", move |s| s.bg(rgb(p.accent))))
            .on_drag(ColResize, |d, _, _, cx| cx.new(|_| d.clone()))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::groups_col_released))
            .on_click(cx.listener(|this, ev: &ClickEvent, _, cx| {
                if ev.click_count() == 2 {
                    this.cfg.groups_col_w = COL_W;
                    let _ = this.cfg.save(&this.config_path);
                    cx.notify();
                }
            }))
    }

    /// Mientras se arrastra el borde: el ancho sigue al mouse (se guarda al soltar).
    pub fn groups_col_dragged(&mut self, ev: &DragMoveEvent<ColResize>, _: &mut Window, cx: &mut Context<Self>) {
        let w = clamp_col_w(f32::from(ev.event.position.x - ev.bounds.left()), f32::from(ev.bounds.size.width));
        self.groups_col_dirty = true;
        if (w - self.cfg.groups_col_w).abs() >= 1. {
            self.cfg.groups_col_w = w;
            cx.notify();
        }
    }

    pub fn groups_col_released(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        if std::mem::take(&mut self.groups_col_dirty) {
            let _ = self.cfg.save(&self.config_path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{clamp_col_w, move_to, rank, COL_MAX, COL_MIN, COL_W};
    use uuid::Uuid;

    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    #[test]
    fn moves_folder_to_the_target_place() {
        let mut v = vec![id(1), id(2), id(3), id(4)];
        assert!(move_to(&mut v, id(1), id(3)));
        assert_eq!(v, [id(2), id(3), id(1), id(4)]);
        assert!(move_to(&mut v, id(4), id(2)));
        assert_eq!(v, [id(4), id(2), id(3), id(1)]);
        assert!(!move_to(&mut v, id(4), id(4)));
        assert!(!move_to(&mut v, id(9), id(4)));
    }

    #[test]
    fn unordered_folders_go_last_by_name() {
        let order = vec![id(3).to_string(), id(1).to_string()];
        let mut v = vec![(id(1), "a"), (id(2), "z"), (id(3), "c"), (id(4), "b")];
        v.sort_by_key(|(i, n)| (rank(&order, *i), *n));
        assert_eq!(v.iter().map(|x| x.1).collect::<String>(), "cabz");
    }

    #[test]
    fn column_width_has_limits() {
        assert_eq!(clamp_col_w(300., 1200.), 300.);
        assert_eq!(clamp_col_w(20., 1200.), COL_MIN);
        assert_eq!(clamp_col_w(900., 2000.), COL_MAX);
        assert_eq!(clamp_col_w(400., 880.), 340.);
        assert_eq!(clamp_col_w(400., 300.), COL_MIN);
        assert_eq!(clamp_col_w(f32::NAN, 1200.), COL_W);
    }
}
