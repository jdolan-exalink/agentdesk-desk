//! Conexiones directas (SSH / RDP guardadas en esta PC) dentro de las carpetas de la
//! libreta: arrastrar y soltar, «Mover a» y el menú del botón derecho.

use crate::client_type::{type_chip, ClientType};
use crate::shell::{MY_DEVICES, MY_DEVICES_COLOR};
use crate::theme::Palette;
use crate::ui::*;
use crate::Client;
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use uuid::Uuid;

/// Carpeta de una conexión directa: `Some(MY_DEVICES_GROUP)` = «Mis Dispositivos».
pub const MY_DEVICES_GROUP: Uuid = Uuid::nil();

/// Conexión directa que se está arrastrando. También es la vista que sigue al cursor.
#[derive(Clone)]
pub struct DirectDrag {
    pub kind: ClientType,
    pub id: Uuid,
    pub label: String,
    pub p: Palette,
}

impl Render for DirectDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let col = self.kind.color(p);
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(10.))
            .py(px(6.))
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(col))
            .bg(rgb(p.panel))
            .text_color(rgb(p.text))
            .text_sm()
            .font_medium()
            .shadow_lg()
            .child(Icon::new(self.kind.icon()).size(px(14.)).text_color(rgb(col)))
            .child(self.label.clone())
    }
}

/// Datos de una conexión directa para dibujarla en la libreta.
#[derive(Clone)]
pub struct DirectItem {
    pub kind: ClientType,
    pub id: Uuid,
    pub title: String,
    /// `usuario@host:puerto` (SSH) o `usuario · host:puerto` (RDP).
    pub target: String,
    pub has_pw: bool,
    pub group: Option<Uuid>,
    pub has_services: bool,
}

impl Client {
    /// Todas las conexiones directas guardadas en esta PC, SSH primero.
    pub fn direct_items(&self) -> Vec<DirectItem> {
        let ssh = self.cfg.direct_ssh.iter().map(|e| DirectItem {
            kind: ClientType::Ssh,
            id: e.id,
            title: if e.name.trim().is_empty() { e.host.clone() } else { e.name.clone() },
            target: if e.user.is_empty() {
                format!("{}:{}", e.host, e.port)
            } else {
                format!("{}@{}:{}", e.user, e.host, e.port)
            },
            has_pw: self.cfg.device_passwords.contains_key(&e.secret_key()),
            group: e.group,
            has_services: !e.services.is_empty(),
        });
        let rdp = self.cfg.direct_rdp.iter().map(|e| {
            let addr = crate::rdp_addr::address(&e.host, e.port);
            DirectItem {
                kind: ClientType::Rdp,
                id: e.id,
                title: if e.name.trim().is_empty() { e.host.clone() } else { e.name.clone() },
                target: if e.user.is_empty() { addr } else { format!("{} · {addr}", e.user) },
                has_pw: self.cfg.device_passwords.contains_key(&e.secret_key()),
                group: e.group,
                has_services: false,
            }
        });
        ssh.chain(rdp).collect()
    }

    /// La conexión va en su carpeta de tipo («SSH directo» / «RDP directo»): no tiene
    /// carpeta o la carpeta ya no existe (se borró, o dejaron de compartirla).
    pub fn direct_in_type_folder(&self, group: Option<Uuid>) -> bool {
        match group {
            None => true,
            Some(g) if g == MY_DEVICES_GROUP => false,
            // Sin la lista de carpetas todavía (sin sesión) no se sabe: se deja donde está.
            Some(g) => !self.groups.is_empty() && !self.groups.iter().any(|x| x.id == g),
        }
    }

    /// Mueve una conexión directa a otra carpeta (`None`: su carpeta de tipo). Solo cambia
    /// esta PC: las carpetas compartidas no la muestran a los demás.
    pub fn move_direct_to_group(&mut self, kind: ClientType, id: Uuid, group: Option<Uuid>, cx: &mut Context<Self>) {
        let (name, changed) = match kind {
            ClientType::Ssh => match self.cfg.direct_ssh.iter_mut().find(|e| e.id == id) {
                Some(e) => {
                    let ch = e.group != group;
                    e.group = group;
                    (if e.name.trim().is_empty() { e.host.clone() } else { e.name.clone() }, ch)
                }
                None => return,
            },
            ClientType::Rdp => match self.cfg.direct_rdp.iter_mut().find(|e| e.id == id) {
                Some(e) => {
                    let ch = e.group != group;
                    e.group = group;
                    (if e.name.trim().is_empty() { e.host.clone() } else { e.name.clone() }, ch)
                }
                None => return,
            },
            _ => return,
        };
        if !changed {
            return;
        }
        let _ = self.cfg.save(&self.config_path);
        let dest = match group {
            None => kind.label().to_string(),
            Some(g) if g == MY_DEVICES_GROUP => MY_DEVICES.to_string(),
            Some(g) => self.groups.iter().find(|x| x.id == g).map(|x| x.name.clone()).unwrap_or_default(),
        };
        // Que se vea dónde quedó.
        let key = match group {
            None if kind == ClientType::Ssh => "dssh".to_string(),
            None => "drdp".to_string(),
            Some(g) if g == MY_DEVICES_GROUP => "none".to_string(),
            Some(g) => g.to_string(),
        };
        self.cfg.tree_collapsed.retain(|k| *k != key);
        let _ = self.cfg.save(&self.config_path);
        self.connect_status = format!("{name} → {dest}");
        cx.notify();
    }

    pub fn open_direct(&mut self, kind: ClientType, id: Uuid, cx: &mut Context<Self>) {
        match kind {
            ClientType::Ssh => self.open_direct_ssh(id, cx),
            ClientType::Rdp => self.open_direct_rdp(id, cx),
            _ => {}
        }
    }

    pub fn edit_direct(&mut self, kind: ClientType, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        match kind {
            ClientType::Ssh => self.open_direct_ssh_dialog(Some(id), window, cx),
            ClientType::Rdp => self.open_direct_rdp_dialog(Some(id), window, cx),
            _ => {}
        }
    }

    /// Abre el menú del botón derecho de una conexión directa.
    pub fn open_direct_menu(&mut self, kind: ClientType, id: Uuid, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(it) = self.direct_items().into_iter().find(|x| x.id == id) else { return };
        self.grp_ctx_menu = None;
        self.selected_direct = Some(id);
        self.dev_ctx_menu = Some(crate::DeviceContextMenu {
            pos,
            device_id: None,
            agenda_id: None,
            history_idx: None,
            hostname: it.title,
            connection_id: String::new(),
            submenu: None,
            direct: Some((kind, id)),
        });
        cx.notify();
    }

    pub fn render_direct_context_menu(
        &mut self,
        menu: crate::DeviceContextMenu,
        p: Palette,
        viewport: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (kind, id) = menu.direct?;
        let it = self.direct_items().into_iter().find(|x| x.id == id)?;
        const MENU_W: f32 = 236.;
        const SUB_W: f32 = 250.;
        const ROW: f32 = 32.;
        const HEAD: f32 = 62.;
        let n_items = 5 + usize::from(kind == ClientType::Ssh);
        let menu_h = HEAD + n_items as f32 * ROW + 28.;
        let (x, y): (f32, f32) = (menu.pos.x.into(), menu.pos.y.into());
        let (vw, vh): (f32, f32) = (viewport.width.into(), viewport.height.into());
        let left_px = x.min(vw - MENU_W - SUB_W - 12.).max(8.);
        let top_px = y.min(vh - menu_h - 8.).max(8.);

        let item = |id: &'static str, icon: IconName, label: &'static str, danger: bool, sub: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(10.))
                .h(px(ROW - 2.))
                .px(px(10.))
                .rounded(px(7.))
                .cursor_pointer()
                .text_sm()
                .text_color(rgb(if danger { p.danger } else { p.text }))
                .hover(|s| s.bg(rgb(p.raised)))
                .child(Icon::new(icon).size(px(16.)).text_color(rgb(if danger { p.danger } else { p.muted })))
                .child(div().flex_1().child(label))
                .when(sub, |d| d.child(Icon::new(IconName::ChevronRight).size(px(14.)).text_color(rgb(p.faint))))
        };
        let sub_box = || {
            div()
                .w(px(SUB_W))
                .flex()
                .flex_col()
                .gap(px(2.))
                .p(px(6.))
                .rounded(px(10.))
                .border_1()
                .border_color(rgb(p.border))
                .bg(rgb(p.panel))
                .shadow_lg()
        };
        fn open_sub(this: &mut Client, which: &'static str, cx: &mut Context<Client>) {
            if let Some(m) = &mut this.dev_ctx_menu {
                if m.submenu != Some(which) {
                    m.submenu = Some(which);
                    cx.notify();
                }
            }
        }
        fn close_sub(this: &mut Client, hovered: &bool, cx: &mut Context<Client>) {
            if *hovered {
                if let Some(m) = &mut this.dev_ctx_menu {
                    if m.submenu.is_some() {
                        m.submenu = None;
                        cx.notify();
                    }
                }
            }
        }

        let mut sub_div: Option<Div> = None;
        if menu.submenu == Some("connect") {
            let mut b = sub_box().mt(px(HEAD));
            if kind == ClientType::Ssh {
                b = b
                    .child(item("dctx-ssh-term", IconName::SquareTerminal, "Terminal SSH", false, false).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.dev_ctx_menu = None;
                            this.open_direct_ssh(id, cx);
                        },
                    )))
                    .child(item("dctx-ssh-files", IconName::FolderUp, "Transferir archivos (SFTP)", false, false).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.dev_ctx_menu = None;
                            this.open_direct_ssh_files(id, cx);
                        }),
                    ))
                    .child(item("dctx-ssh-svc", IconName::Globe, "Servicios web / proxy", false, false).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.dev_ctx_menu = None;
                            this.open_service_popup_for_direct_ssh(id, window, cx);
                        },
                    )));
            } else {
                b = b
                    .child(
                        div()
                            .id("dctx-rdp-win")
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .h(px(ROW - 2.))
                            .px(px(10.))
                            .rounded(px(7.))
                            .cursor_pointer()
                            .text_sm()
                            .hover(|s| s.bg(rgb(p.raised)))
                            .child(crate::os_icons::os_logo("windows").size(px(16.)).text_color(rgb(p.muted)))
                            .child(div().flex_1().child("Autenticación de Windows"))
                            .tooltip(tip(if it.has_pw {
                                "Entra con el usuario y la contraseña de Windows guardados"
                            } else {
                                "Windows te pide usuario y contraseña al conectar"
                            }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.dev_ctx_menu = None;
                                this.open_direct_rdp(id, cx);
                            })),
                    )
                    .child(item("dctx-rdp-full", IconName::Maximize, "Pantalla completa", false, false).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.dev_ctx_menu = None;
                            this.open_direct_rdp_opts(id, Some(true), cx);
                        },
                    )))
                    .child(item("dctx-rdp-tab", IconName::AppWindow, "En una pestaña", false, false).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.dev_ctx_menu = None;
                            this.open_direct_rdp_opts(id, Some(false), cx);
                        },
                    )));
            }
            sub_div = Some(b);
        } else if menu.submenu == Some("move") {
            sub_div = Some(self.render_direct_move_box(kind, id, it.group, p, cx).mt(px(HEAD + 2. * ROW)));
        }

        let target = it.target.clone();
        let header = div()
            .h(px(HEAD - 6.))
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(10.))
            .mb(px(4.))
            .border_b_1()
            .border_color(rgb(p.border))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .flex_1()
                    .min_w_0()
                    .child(div().text_sm().font_semibold().truncate().child(it.title.clone()))
                    .child(div().font_family(MONO).text_xs().text_color(rgb(p.faint)).truncate().child(target.clone())),
            )
            .child(type_chip("dctx-type", kind, false, p));

        let main = div()
            .w(px(MENU_W))
            .flex()
            .flex_col()
            .gap(px(2.))
            .p(px(6.))
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(p.border))
            .bg(rgb(p.panel))
            .shadow_lg()
            .child(header)
            .child(
                item("dctx-connect", IconName::Cable, "Conectar", false, true)
                    .when(menu.submenu == Some("connect"), |d| d.bg(rgb(p.raised)))
                    .on_hover(cx.listener(|this, h: &bool, _, cx| {
                        if *h {
                            open_sub(this, "connect", cx);
                        }
                    }))
                    .on_click(cx.listener(|this, _, _, cx| open_sub(this, "connect", cx))),
            )
            .child(
                item("dctx-edit", IconName::Pencil, "Editar", false, false)
                    .on_hover(cx.listener(|this, h: &bool, _, cx| close_sub(this, h, cx)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.dev_ctx_menu = None;
                        this.edit_direct(kind, id, window, cx);
                    })),
            )
            .child(
                item("dctx-move", IconName::FolderInput, "Mover a", false, true)
                    .when(menu.submenu == Some("move"), |d| d.bg(rgb(p.raised)))
                    .on_hover(cx.listener(|this, h: &bool, _, cx| {
                        if *h {
                            open_sub(this, "move", cx);
                        }
                    }))
                    .on_click(cx.listener(|this, _, _, cx| open_sub(this, "move", cx))),
            )
            .child(
                item("dctx-copy", IconName::Copy, "Copiar dirección", false, false)
                    .on_hover(cx.listener(|this, h: &bool, _, cx| close_sub(this, h, cx)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.dev_ctx_menu = None;
                        cx.write_to_clipboard(ClipboardItem::new_string(target.clone()));
                        this.server_status = "Dirección copiada al portapapeles".into();
                        cx.notify();
                    })),
            )
            .child(div().my(px(3.)).h(px(1.)).bg(rgb(p.border)))
            .child(
                item("dctx-delete", IconName::Trash, "Eliminar", true, false)
                    .on_hover(cx.listener(|this, h: &bool, _, cx| close_sub(this, h, cx)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.dev_ctx_menu = None;
                        this.direct_delete_confirm = Some((kind, id));
                        cx.notify();
                    })),
            );

        Some(
            div()
                .absolute()
                .inset_0()
                .child(
                    div()
                        .id("dctx-backdrop")
                        .absolute()
                        .inset_0()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.dev_ctx_menu = None;
                                cx.notify();
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|this, _, _, cx| {
                                this.dev_ctx_menu = None;
                                cx.notify();
                            }),
                        ),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(left_px))
                        .top(px(top_px))
                        .flex()
                        .items_start()
                        .gap(px(4.))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(main)
                        .when_some(sub_div, |d, s| d.child(s)),
                )
                .into_any_element(),
        )
    }

    /// Submenú «Mover a» de una conexión directa: su carpeta de tipo, «Mis Dispositivos»
    /// y las carpetas.
    fn render_direct_move_box(&mut self, kind: ClientType, id: Uuid, cur: Option<Uuid>, p: Palette, cx: &mut Context<Self>) -> Div {
        let in_type = self.direct_in_type_folder(cur);
        let row = |eid: SharedString, icon: Icon, label: String, on: bool| {
            div()
                .id(eid)
                .flex()
                .items_center()
                .gap(px(10.))
                .h(px(30.))
                .px(px(10.))
                .rounded(px(7.))
                .cursor_pointer()
                .text_sm()
                .hover(|s| s.bg(rgb(p.raised)))
                .child(icon.size(px(16.)))
                .child(div().flex_1().min_w_0().truncate().child(label))
                .when(on, |d| d.child(Icon::new(IconName::Check).size(px(14.)).text_color(rgb(p.accent))))
        };
        let mut b = div()
            .w(px(250.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .p(px(6.))
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(p.border))
            .bg(rgb(p.panel))
            .shadow_lg()
            .child(
                row("dctx-mv-type".into(), Icon::new(kind.icon()).text_color(rgb(kind.color(p))), kind.label().to_string(), in_type)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.dev_ctx_menu = None;
                        this.move_direct_to_group(kind, id, None, cx);
                    })),
            )
            .child(
                row(
                    "dctx-mv-mine".into(),
                    Icon::new(IconName::House).text_color(rgb(MY_DEVICES_COLOR)),
                    MY_DEVICES.to_string(),
                    cur == Some(MY_DEVICES_GROUP),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.dev_ctx_menu = None;
                    this.move_direct_to_group(kind, id, Some(MY_DEVICES_GROUP), cx);
                })),
            );
        let mut groups = self.groups.clone();
        groups.sort_by_key(|g| (!self.group_is_mine(g), g.name.to_lowercase()));
        for g in groups {
            let gid = g.id;
            let color = self.group_color(gid, p);
            b = b.child(
                row(
                    SharedString::from(format!("dctx-mv-{gid}")),
                    Icon::new(IconName::Folder).text_color(rgb(color)),
                    g.name.clone(),
                    cur == Some(gid),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.dev_ctx_menu = None;
                    this.move_direct_to_group(kind, id, Some(gid), cx);
                })),
            );
        }
        b
    }

    /// Confirmación para borrar una conexión directa (y su contraseña guardada).
    pub fn render_direct_delete_confirm(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let (kind, id) = self.direct_delete_confirm?;
        let it = self.direct_items().into_iter().find(|x| x.id == id)?;
        Some(
            div()
                .id("del-direct-backdrop")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x00000088))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.direct_delete_confirm = None;
                        cx.notify();
                    }),
                )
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
                                .child(div().flex_1().min_w_0().truncate().text_base().font_semibold().child(format!("Eliminar {}", it.title)))
                                .child(type_chip("del-direct-type", kind, true, p)),
                        )
                        .child(div().text_sm().text_color(rgb(p.muted)).child(format!(
                            "Se borra de esta PC {} y su contraseña guardada. El equipo remoto no cambia.",
                            it.target
                        )))
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap_2()
                                .child(ghost_btn("del-direct-cancel", None, "Cancelar", p).on_click(cx.listener(|this, _, _, cx| {
                                    this.direct_delete_confirm = None;
                                    cx.notify();
                                })))
                                .child(primary_btn("del-direct-go", Some(IconName::Trash), "Eliminar", p).bg(rgb(p.danger)).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.direct_delete_confirm = None;
                                        match kind {
                                            ClientType::Ssh => this.delete_direct_ssh(id, cx),
                                            ClientType::Rdp => this.delete_direct_rdp(id, cx),
                                            _ => {}
                                        }
                                    }),
                                )),
                        ),
                ),
        )
    }
}
