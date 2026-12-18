//! Conexiones SSH directas (host:puerto, sin agente). Se guardan en esta PC; la
//! contraseña, cifrada con la clave del usuario (DPAPI en Windows).

use crate::ssh::valid_ssh_user;
use crate::theme::Palette;
use crate::ui::*;
use crate::Client;
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use uuid::Uuid;

impl Client {
    pub fn open_direct_ssh_dialog(&mut self, id: Option<Uuid>, window: &mut Window, cx: &mut Context<Self>) {
        self.add_hub = None;
        self.plus_menu_open = false;
        self.direct_new_group = None;
        let e = id.and_then(|id| self.cfg.direct_ssh.iter().find(|e| e.id == id).cloned());
        let has_pw = e.as_ref().is_some_and(|e| self.cfg.device_passwords.contains_key(&e.secret_key()));
        let mk = |window: &mut Window, cx: &mut Context<Self>, ph: &'static str, val: String, mask: bool| {
            cx.new(|cx| {
                let mut st = InputState::new(window, cx).placeholder(ph);
                if !val.is_empty() {
                    st = st.default_value(val);
                }
                if mask {
                    st = st.masked(true);
                }
                st
            })
        };
        let name = e.as_ref().map(|e| e.name.clone()).unwrap_or_default();
        let host = e.as_ref().map(|e| e.host.clone()).unwrap_or_default();
        let port = e.as_ref().map(|e| e.port.to_string()).unwrap_or_else(|| "22".into());
        let user = e.as_ref().map(|e| e.user.clone()).unwrap_or_default();
        self.dssh_name_in = mk(window, cx, "Nombre (ej. VPS producción)", name, false);
        self.dssh_host_in = mk(window, cx, "Host o IP", host, false);
        self.dssh_port_in = mk(window, cx, "22", port, false);
        self.dssh_user_in = mk(window, cx, "Usuario (vacío: lo pide la terminal)", user, false);
        let ph = if has_pw { "●●●●●●●●  guardada · escribí otra para cambiarla" } else { "Contraseña (opcional)" };
        self.dssh_pw_in = mk(window, cx, ph, String::new(), true);
        self.dssh_status.clear();
        self.dssh_services = e.as_ref().map(|e| e.services.clone()).unwrap_or_default();
        self.dssh_svc_scheme = "http".into();
        self.dssh_svc_name_in = mk(window, cx, "Nombre (ej. Frigate)", String::new(), false);
        self.dssh_svc_host_in = mk(window, cx, "127.0.0.1 o LAN", "127.0.0.1".into(), false);
        self.dssh_svc_port_in = mk(window, cx, "Puerto", String::new(), false);
        self.dssh_svc_path_in = mk(window, cx, "/", "/".into(), false);
        self.dssh_svc_editing = None;
        self.direct_ssh_edit = Some(id);
        self.dssh_host_in.update(cx, |st, cx| st.focus(window, cx));
        cx.notify();
    }

    /// Vacía el formulario de servicios del SSH directo y vuelve al modo "Agregar".
    pub fn reset_direct_ssh_service_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dssh_svc_editing = None;
        self.dssh_svc_scheme = "http".into();
        self.dssh_svc_name_in.update(cx, |st, cx| st.set_value("", window, cx));
        self.dssh_svc_host_in.update(cx, |st, cx| st.set_value("127.0.0.1", window, cx));
        self.dssh_svc_port_in.update(cx, |st, cx| st.set_value("", window, cx));
        self.dssh_svc_path_in.update(cx, |st, cx| st.set_value("/", window, cx));
    }

    /// Carga un servicio local del SSH directo en el formulario para editarlo.
    pub fn begin_edit_direct_ssh_service(
        &mut self,
        svc: &crate::config::LocalServiceEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dssh_svc_editing = Some(svc.id);
        self.dssh_svc_scheme = svc.scheme.clone();
        let path = if svc.path.is_empty() { "/".to_string() } else { svc.path.clone() };
        self.dssh_svc_name_in.update(cx, |st, cx| st.set_value(svc.name.clone(), window, cx));
        self.dssh_svc_host_in.update(cx, |st, cx| st.set_value(svc.remote_host.clone(), window, cx));
        self.dssh_svc_port_in.update(cx, |st, cx| st.set_value(svc.remote_port.to_string(), window, cx));
        self.dssh_svc_path_in.update(cx, |st, cx| st.set_value(path, window, cx));
        cx.notify();
    }

    fn save_direct_ssh(&mut self, connect: bool, cx: &mut Context<Self>) {
        let Some(id) = self.direct_ssh_edit else { return };
        let mut host = self.dssh_host_in.read(cx).value().trim().trim_start_matches("ssh://").to_string();
        let mut user = self.dssh_user_in.read(cx).value().trim().to_string();
        // «usuario@host» en el campo del host también vale.
        if let Some((u, h)) = host.clone().split_once('@') {
            if user.is_empty() {
                user = u.to_string();
            }
            host = h.to_string();
        }
        let port_txt = self.dssh_port_in.read(cx).value().trim().to_string();
        let port: u16 = if port_txt.is_empty() { 22 } else { port_txt.parse().unwrap_or(0) };
        if host.is_empty() || host.contains(char::is_whitespace) || host.contains('/') {
            self.dssh_status = "Escribí el host o la IP del servidor.".into();
            cx.notify();
            return;
        }
        if port == 0 {
            self.dssh_status = "Puerto inválido.".into();
            cx.notify();
            return;
        }
        if !user.is_empty() && !valid_ssh_user(&user) {
            self.dssh_status = "Usuario inválido (solo letras, números, punto, guion y guion bajo).".into();
            cx.notify();
            return;
        }
        let name = self.dssh_name_in.read(cx).value().trim().to_string();
        let pw = self.dssh_pw_in.read(cx).value().to_string();
        let id = id.unwrap_or_else(Uuid::new_v4);
        let entry = crate::config::DirectSsh {
            id,
            name,
            host,
            port,
            user,
            services: self.dssh_services.clone(),
            group: self.cfg.direct_ssh.iter().find(|e| e.id == id).map(|e| e.group).unwrap_or(self.direct_new_group),
        };
        if let Some(e) = self.cfg.direct_ssh.iter_mut().find(|e| e.id == id) {
            *e = entry.clone();
        } else {
            self.cfg.direct_ssh.push(entry.clone());
        }
        if !pw.is_empty() {
            self.cfg.set_secret(&entry.secret_key(), Some(&pw));
        }
        let _ = self.cfg.save(&self.config_path);
        self.direct_ssh_edit = None;
        self.dssh_status.clear();
        if connect {
            self.open_direct_ssh(id, cx);
        }
        cx.notify();
    }

    pub fn delete_direct_ssh(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if let Some(e) = self.cfg.direct_ssh.iter().find(|e| e.id == id).cloned() {
            self.cfg.set_secret(&e.secret_key(), None);
        }
        self.cfg.direct_ssh.retain(|e| e.id != id);
        let _ = self.cfg.save(&self.config_path);
        if self.direct_ssh_edit == Some(Some(id)) {
            self.direct_ssh_edit = None;
        }
        cx.notify();
    }

    /// Filas de las conexiones SSH directas (libreta en lista y en árbol).
    pub fn direct_ssh_rows(&mut self, indent: f32, p: Palette, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
        let entries = self.cfg.direct_ssh.clone();
        entries
            .into_iter()
            .map(|e| {
                let id = e.id;
                let has_pw = self.cfg.device_passwords.contains_key(&e.secret_key());
                let target = if e.user.is_empty() {
                    format!("{}:{}", e.host, e.port)
                } else {
                    format!("{}@{}:{}", e.user, e.host, e.port)
                };
                let title = if e.name.trim().is_empty() { e.host.clone() } else { e.name.clone() };
                let title_drag = title.clone();
                div()
                    .id(SharedString::from(format!("dssh-{id}")))
                    .group("dssh-row")
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .h(px(38.))
                    .pl(px(10. + indent))
                    .pr(px(4.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .text_sm()
                    .text_color(rgb(p.muted))
                    .hover(|s| s.bg(rgb(p.raised)).text_color(rgb(p.text)))
                    .child(Icon::new(IconName::SquareTerminal).size(px(16.)).text_color(rgb(p.accent)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().truncate().line_height(px(16.)).child(title))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(10.5))
                                    .line_height(px(13.))
                                    .font_family(MONO)
                                    .text_color(rgb(p.faint))
                                    .child(target),
                            ),
                    )
                    .when(has_pw, |d| d.child(Icon::new(IconName::KeyRound).size(px(12.)).text_color(rgb(p.faint))))
                    .child(
                        div().invisible().group_hover("dssh-row", |s| s.visible()).flex().items_center().gap(px(2.))
                            .child(
                                icon_btn_sm(SharedString::from(format!("dssh-files-{id}")), IconName::FolderUp, "Archivos (SFTP)", false, p).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.open_direct_ssh_files(id, cx);
                                    }),
                                ),
                            )
                            .child(
                                icon_btn_sm(SharedString::from(format!("dssh-svc-{id}")), IconName::Globe, "Servicios web / proxy", !e.services.is_empty(), p).on_click(
                                    cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.open_service_popup_for_direct_ssh(id, window, cx);
                                    }),
                                ),
                            )
                            .child(
                                icon_btn_sm(SharedString::from(format!("dssh-ed-{id}")), IconName::Pencil, "Editar", false, p).on_click(
                                    cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.open_direct_ssh_dialog(Some(id), window, cx);
                                    }),
                                ),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.open_direct_ssh(id, cx)))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            this.open_direct_menu(crate::client_type::ClientType::Ssh, id, ev.position, cx)
                        }),
                    )
                    .on_drag(
                        crate::device_menu::DirectDrag { kind: crate::client_type::ClientType::Ssh, id, label: title_drag, p },
                        |d, _, _, cx| cx.new(|_| d.clone()),
                    )
            })
            .collect()
    }

    pub fn render_direct_ssh_dialog(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let id = self.direct_ssh_edit?;
        let editing = id.is_some();
        let has_pw = id
            .and_then(|id| self.cfg.direct_ssh.iter().find(|e| e.id == id))
            .is_some_and(|e| self.cfg.device_passwords.contains_key(&e.secret_key()));
        let header = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(34.))
                    .rounded(px(9.))
                    .bg(rgba((p.accent << 8) | 0x22))
                    .text_color(rgb(p.accent))
                    .child(Icon::new(IconName::SquareTerminal).size(px(18.))),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .child(div().text_base().font_semibold().child(if editing {
                        "Conexión SSH directa"
                    } else {
                        "Nueva conexión SSH directa"
                    }))
                    .child(div().text_xs().text_color(rgb(p.muted)).child("Desde esta PC al servidor, sin agente de AgentDesk")),
            )
            .child(icon_btn_sm("dssh-close", IconName::X, "Cerrar", false, p).on_click(cx.listener(|this, _, _, cx| {
                this.direct_ssh_edit = None;
                cx.notify();
            })));
        let footer = div()
            .flex()
            .items_center()
            .gap_2()
            .pt(px(4.))
            .when_some(id, |d, id| {
                d.child(
                    ghost_btn("dssh-del", Some(IconName::Trash), "Eliminar", p)
                        .on_click(cx.listener(move |this, _, _, cx| this.delete_direct_ssh(id, cx))),
                )
            })
            .child(div().flex_1())
            .child(ghost_btn("dssh-save", None, "Guardar", p).on_click(cx.listener(|this, _, _, cx| this.save_direct_ssh(false, cx))))
            .child(
                primary_btn("dssh-connect", Some(IconName::SquareTerminal), "Guardar y conectar", p)
                    .on_click(cx.listener(|this, _, _, cx| this.save_direct_ssh(true, cx))),
            );
        let mut svc_list = div().flex().flex_col().gap(px(4.));
        for svc in self.dssh_services.clone() {
            let sid = svc.id;
            let editing_this = self.dssh_svc_editing == Some(sid);
            let edit_src = svc.clone();
            let addr = if svc.scheme == "tcp" {
                format!("tcp://{}:{}", svc.remote_host, svc.remote_port)
            } else {
                format!("{}://{}:{}{}", svc.scheme, svc.remote_host, svc.remote_port, svc.path)
            };
            svc_list = svc_list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(7.))
                    .border_1()
                    .border_color(rgb(if editing_this { p.accent } else { p.border }))
                    .bg(rgb(if editing_this { p.active } else { p.canvas }))
                    .child(Icon::new(IconName::Globe).size(px(13.)).text_color(rgb(p.accent)))
                    .child(div().text_xs().font_semibold().child(svc.name))
                    .child(div().flex_1().truncate().text_size(px(10.5)).font_family(MONO).text_color(rgb(p.faint)).child(addr))
                    .child(
                        icon_btn_sm(SharedString::from(format!("dssh-svc-ed-{sid}")), IconName::Pencil, "Editar", editing_this, p)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.begin_edit_direct_ssh_service(&edit_src, window, cx);
                            })),
                    )
                    .child(
                        icon_btn_sm(SharedString::from(format!("dssh-svc-del-{sid}")), IconName::Trash, "Quitar", false, p)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.dssh_services.retain(|s| s.id != sid);
                                if this.dssh_svc_editing == Some(sid) {
                                    this.reset_direct_ssh_service_form(window, cx);
                                }
                                cx.notify();
                            })),
                    ),
            );
        }
        let dssh_scheme = |id: &'static str, lbl: &'static str, on: bool| {
            div()
                .id(id)
                .px(px(7.))
                .h(px(26.))
                .flex()
                .items_center()
                .rounded(px(6.))
                .border_1()
                .border_color(rgb(if on { p.accent } else { p.border }))
                .bg(rgb(if on { p.active } else { p.raised }))
                .text_xs()
                .text_color(rgb(if on { p.text } else { p.muted }))
                .cursor_pointer()
                .child(lbl)
        };
        let services_box = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .pt(px(4.))
            .border_t_1()
            .border_color(rgb(p.border))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_xs()
                    .font_semibold()
                    .text_color(rgb(p.muted))
                    .child(Icon::new(IconName::Globe).size(px(13.)).text_color(rgb(p.accent)))
                    .child("Servicios web / proxy (locales en esta PC)"),
            )
            .child(svc_list)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().flex_1().child(Input::new(&self.dssh_svc_name_in)))
                    .child(dssh_scheme("dssh-sc-http", "http", self.dssh_svc_scheme == "http").on_click(cx.listener(|this, _, _, cx| {
                        this.dssh_svc_scheme = "http".into();
                        cx.notify();
                    })))
                    .child(dssh_scheme("dssh-sc-https", "https", self.dssh_svc_scheme == "https").on_click(cx.listener(|this, _, _, cx| {
                        this.dssh_svc_scheme = "https".into();
                        cx.notify();
                    })))
                    .child(dssh_scheme("dssh-sc-tcp", "tcp", self.dssh_svc_scheme == "tcp").on_click(cx.listener(|this, _, _, cx| {
                        this.dssh_svc_scheme = "tcp".into();
                        cx.notify();
                    }))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().flex_1().child(Input::new(&self.dssh_svc_host_in)))
                    .child(div().w(px(72.)).child(Input::new(&self.dssh_svc_port_in)))
                    .when(self.dssh_svc_scheme != "tcp", |d| d.child(div().w(px(78.)).child(Input::new(&self.dssh_svc_path_in))))
                    .child(
                        ghost_btn(
                            "dssh-svc-add",
                            Some(if self.dssh_svc_editing.is_some() { IconName::Check } else { IconName::Plus }),
                            if self.dssh_svc_editing.is_some() { "Listo" } else { "Agregar" },
                            p,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            let name = this.dssh_svc_name_in.read(cx).value();
                            let host = this.dssh_svc_host_in.read(cx).value();
                            let port = this.dssh_svc_port_in.read(cx).value();
                            let path = this.dssh_svc_path_in.read(cx).value();
                            match crate::service_proxy::normalize_service_inputs(&name, &this.dssh_svc_scheme, &host, &port, &path) {
                                Ok((name, scheme, remote_host, remote_port, path)) => {
                                    let entry = crate::config::LocalServiceEntry {
                                        id: this.dssh_svc_editing.unwrap_or_else(Uuid::new_v4),
                                        name,
                                        scheme,
                                        remote_host,
                                        remote_port,
                                        path,
                                    };
                                    if let Some(slot) = this.dssh_services.iter_mut().find(|s| s.id == entry.id) {
                                        *slot = entry;
                                        this.dssh_status = "Servicio actualizado. Tocá Guardar para conservar los cambios.".into();
                                    } else {
                                        this.dssh_services.push(entry);
                                        this.dssh_status.clear();
                                    }
                                    this.reset_direct_ssh_service_form(window, cx);
                                }
                                Err(e) => this.dssh_status = e,
                            }
                            cx.notify();
                        })),
                    )
                    .when(self.dssh_svc_editing.is_some(), |d| {
                        d.child(icon_btn_sm("dssh-svc-cancel", IconName::X, "Cancelar edición", false, p).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.reset_direct_ssh_service_form(window, cx);
                                cx.notify();
                            }),
                        ))
                    }),
            );

        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x0000009A))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.direct_ssh_edit = None;
                        cx.notify();
                    }),
                )
                .child(
                    floating(p)
                        .id("dssh-dialog")
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .w(px(470.))
                        .max_h(relative(0.9))
                        .p(px(20.))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(header)
                        .child(Input::new(&self.dssh_name_in).prefix(Icon::new(IconName::Tag).size(px(15.))))
                        .child(
                            div()
                                .flex()
                                .gap(px(8.))
                                .child(div().flex_1().child(Input::new(&self.dssh_host_in).prefix(Icon::new(IconName::Globe).size(px(15.)))))
                                .child(div().w(px(84.)).child(Input::new(&self.dssh_port_in).prefix(Icon::new(IconName::Hash).size(px(14.))))),
                        )
                        .child(Input::new(&self.dssh_user_in).prefix(Icon::new(IconName::User).size(px(15.))))
                        .child(Input::new(&self.dssh_pw_in).mask_toggle().prefix(Icon::new(IconName::Lock).size(px(15.))))
                        .child(div().text_xs().text_color(rgb(p.faint)).child(if has_pw {
                            "La contraseña está guardada cifrada en esta PC. Sin usuario, la terminal pide usuario y contraseña."
                        } else {
                            "Sin contraseña, la terminal la pide al conectar (y podés recordarla). Sin usuario, pide los dos."
                        }))
                        .child(services_box)
                        .when(!self.dssh_status.is_empty(), |d| {
                            d.child(div().text_xs().text_color(rgb(p.warning)).child(self.dssh_status.clone()))
                        })
                        .child(footer),
                ),
        )
    }
}
