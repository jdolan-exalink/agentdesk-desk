//! Conexiones RDP directas (Escritorio remoto de Windows por host:puerto, sin agente).
//! Igual que el SSH directo: se guardan en esta PC y la contraseña va cifrada con la
//! clave del usuario (DPAPI en Windows). Al conectar se abre el cliente RDP del sistema
//! (mstsc en Windows, FreeRDP en Linux/macOS) ya con usuario y contraseña.

use crate::rdp_addr::{self, valid_rdp_user};
use crate::rdp_view::{RdpLaunch, RdpSave};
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

/// Color de las conexiones RDP (azul Windows), para distinguirlas del SSH.
pub const RDP_COLOR: u32 = 0x3B82F6;

impl Client {
    pub fn open_direct_rdp_dialog(&mut self, id: Option<Uuid>, window: &mut Window, cx: &mut Context<Self>) {
        self.add_hub = None;
        self.plus_menu_open = false;
        self.direct_new_group = None;
        let e = id.and_then(|id| self.cfg.direct_rdp.iter().find(|e| e.id == id).cloned());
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
        let port = e.as_ref().map(|e| e.port.to_string()).unwrap_or_else(|| "3389".into());
        let user = e.as_ref().map(|e| e.user.clone()).unwrap_or_default();
        self.drdp_name_in = mk(window, cx, "Nombre (ej. Servidor de archivos)", name, false);
        self.drdp_host_in = mk(window, cx, "Host o IP", host, false);
        self.drdp_port_in = mk(window, cx, "3389", port, false);
        self.drdp_user_in = mk(window, cx, "Usuario, DOMINIO\\usuario o usuario@dominio", user, false);
        let ph = if has_pw { "●●●●●●●●  guardada · escribí otra para cambiarla" } else { "Contraseña (opcional)" };
        self.drdp_pw_in = mk(window, cx, ph, String::new(), true);
        self.drdp_status.clear();
        self.drdp_fullscreen = e.as_ref().is_some_and(|e| e.fullscreen);
        self.drdp_clipboard = e.as_ref().is_none_or(|e| e.clipboard);
        self.drdp_share = e.as_ref().is_none_or(|e| e.share_folder);
        let folder = e.as_ref().and_then(|e| e.shared_folder.clone()).unwrap_or_default();
        let ph = crate::rdp_channels::shared_folder_path(None).display().to_string();
        self.drdp_folder_in = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder(SharedString::from(ph));
            if !folder.is_empty() {
                st = st.default_value(folder);
            }
            st
        });
        self.direct_rdp_edit = Some(id);
        self.drdp_host_in.update(cx, |st, cx| st.focus(window, cx));
        cx.notify();
    }

    /// Carpeta escrita en la ficha, o la predeterminada (Descargas\\AgentDesk).
    fn direct_rdp_folder(&self, cx: &App) -> std::path::PathBuf {
        let typed = self.drdp_folder_in.read(cx).value().trim().to_string();
        crate::rdp_channels::shared_folder_path(Some(typed.as_str()).filter(|s| !s.is_empty()))
    }

    /// Explorador de carpetas para elegir qué se comparte con el equipo remoto.
    fn pick_direct_rdp_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Compartir".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(dir) = paths.into_iter().next() else { return };
            this.update_in(cx, |this, window, cx| {
                let v = dir.display().to_string();
                this.drdp_folder_in.update(cx, |st, cx| st.set_value(v, window, cx));
                this.drdp_share = true;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Abre la carpeta compartida en el explorador de archivos de esta PC (la crea si falta).
    fn open_direct_rdp_folder(&mut self, cx: &mut Context<Self>) {
        let dir = self.direct_rdp_folder(cx);
        if let Err(e) = std::fs::create_dir_all(&dir) {
            self.drdp_status = format!("No se pudo crear {}: {e}", dir.display());
            cx.notify();
            return;
        }
        crate::rdp_view::reveal_folder(&dir);
    }

    fn save_direct_rdp(&mut self, connect: bool, cx: &mut Context<Self>) {
        let Some(id) = self.direct_rdp_edit else { return };
        let mut host = self.drdp_host_in.read(cx).value().trim().trim_start_matches("rdp://").trim_end_matches('/').to_string();
        let mut user = self.drdp_user_in.read(cx).value().trim().to_string();
        let mut port_txt = self.drdp_port_in.read(cx).value().trim().to_string();
        // «usuario@host» no se acepta acá (el @ es del UPN), pero «host:puerto» sí.
        if !host.starts_with('[') && host.matches(':').count() == 1 {
            if let Some((h, p)) = host.clone().split_once(':') {
                host = h.to_string();
                port_txt = p.to_string();
            }
        }
        let host = host.trim_start_matches('[').trim_end_matches(']').to_string();
        let port: u16 = if port_txt.is_empty() { 3389 } else { port_txt.parse().unwrap_or(0) };
        if host.is_empty() || host.contains(char::is_whitespace) || host.contains('/') || host.contains('@') {
            self.drdp_status = "Escribí el host o la IP del equipo Windows.".into();
            cx.notify();
            return;
        }
        if port == 0 {
            self.drdp_status = "Puerto inválido.".into();
            cx.notify();
            return;
        }
        user = user.replace('/', "\\");
        if !user.is_empty() && !valid_rdp_user(&user) {
            self.drdp_status = "Usuario inválido (usuario, DOMINIO\\usuario o usuario@dominio).".into();
            cx.notify();
            return;
        }
        let name = self.drdp_name_in.read(cx).value().trim().to_string();
        let pw = self.drdp_pw_in.read(cx).value().to_string();
        let id = id.unwrap_or_else(Uuid::new_v4);
        // La huella del certificado se mantiene mientras sea el mismo host y puerto.
        let old_fp = self
            .cfg
            .direct_rdp
            .iter()
            .find(|e| e.id == id && e.host.eq_ignore_ascii_case(&host) && e.port == port)
            .and_then(|e| e.cert_fingerprint.clone());
        let entry = crate::config::DirectRdp {
            id,
            name,
            host,
            port,
            user,
            fullscreen: self.drdp_fullscreen,
            cert_fingerprint: old_fp,
            clipboard: self.drdp_clipboard,
            share_folder: self.drdp_share,
            shared_folder: Some(self.drdp_folder_in.read(cx).value().trim().to_string()).filter(|s| !s.is_empty()),
            group: self.cfg.direct_rdp.iter().find(|e| e.id == id).map(|e| e.group).unwrap_or(self.direct_new_group),
        };
        if let Some(e) = self.cfg.direct_rdp.iter_mut().find(|e| e.id == id) {
            *e = entry.clone();
        } else {
            self.cfg.direct_rdp.push(entry.clone());
        }
        if !pw.is_empty() {
            self.cfg.set_secret(&entry.secret_key(), Some(&pw));
        }
        let _ = self.cfg.save(&self.config_path);
        self.direct_rdp_edit = None;
        self.drdp_status.clear();
        if connect {
            self.open_direct_rdp(id, cx);
        }
        cx.notify();
    }

    pub fn delete_direct_rdp(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if let Some(e) = self.cfg.direct_rdp.iter().find(|e| e.id == id).cloned() {
            self.cfg.set_secret(&e.secret_key(), None);
        }
        self.cfg.direct_rdp.retain(|e| e.id != id);
        let _ = self.cfg.save(&self.config_path);
        if self.direct_rdp_edit == Some(Some(id)) {
            self.direct_rdp_edit = None;
        }
        cx.notify();
    }

    /// Abre la conexión RDP directa guardada en una pestaña (cliente integrado).
    pub fn open_direct_rdp(&mut self, id: Uuid, cx: &mut Context<Self>) {
        self.open_direct_rdp_opts(id, None, cx);
    }

    /// Igual, eligiendo pantalla completa o ventana solo esta vez (menú del botón derecho).
    pub fn open_direct_rdp_opts(&mut self, id: Uuid, fullscreen: Option<bool>, cx: &mut Context<Self>) {
        if !self.ensure_logged_in_for_outgoing(cx) {
            return;
        }
        let Some(e) = self.cfg.direct_rdp.iter().find(|e| e.id == id).cloned() else { return };
        self.remember_recent(
            crate::config::RecentTarget::Rdp { id },
            if e.name.trim().is_empty() { e.host.clone() } else { e.name.clone() },
        );
        let password = if e.user.is_empty() { None } else { self.cfg.secret(&e.secret_key()) };
        let launch = RdpLaunch {
            entry_id: e.id,
            title: if e.name.trim().is_empty() { e.host.clone() } else { e.name.clone() },
            host: e.host.clone(),
            port: e.port,
            user: e.user.clone(),
            password,
            known_fingerprint: e.cert_fingerprint.clone(),
            fullscreen: fullscreen.unwrap_or(e.fullscreen),
            clipboard: e.clipboard,
            shared_folder: e.share_folder.then(|| crate::rdp_channels::shared_folder_path(e.shared_folder.as_deref())),
            dark: self.dark,
            save_tx: self.direct_rdp_save_tx.clone(),
            vnc: None,
        };
        self.open_rdp_tab(launch, cx);
    }

    /// Lo que piden guardar las pestañas RDP: contraseña recordada y huella del certificado.
    pub fn drain_direct_rdp_saves(&mut self, mut rx: tokio::sync::mpsc::UnboundedReceiver<RdpSave>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            while let Some(msg) = rx.recv().await {
                let ok = this
                    .update(cx, |this, cx| {
                        match msg {
                            RdpSave::Password { id, user, password } => {
                                if let Some(e) = this.cfg.direct_rdp.iter_mut().find(|e| e.id == id) {
                                    e.user = user;
                                    let key = e.secret_key();
                                    this.cfg.set_secret(&key, Some(&password));
                                }
                            }
                            RdpSave::Fingerprint { id, fp } => {
                                if let Some(e) = this.cfg.direct_rdp.iter_mut().find(|e| e.id == id) {
                                    e.cert_fingerprint = Some(fp);
                                }
                            }
                        }
                        let _ = this.cfg.save(&this.config_path);
                        cx.notify();
                    })
                    .is_ok();
                if !ok {
                    break;
                }
            }
        })
        .detach();
    }

    /// Filas de las conexiones RDP directas (libreta en lista y en árbol).
    pub fn direct_rdp_rows(&mut self, indent: f32, p: Palette, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
        let entries = self.cfg.direct_rdp.clone();
        entries
            .into_iter()
            .map(|e| {
                let id = e.id;
                let has_pw = self.cfg.device_passwords.contains_key(&e.secret_key());
                let addr = rdp_addr::address(&e.host, e.port);
                let target = if e.user.is_empty() { addr } else { format!("{} · {addr}", e.user) };
                let title = if e.name.trim().is_empty() { e.host.clone() } else { e.name.clone() };
                let title_drag = title.clone();
                div()
                    .id(SharedString::from(format!("drdp-{id}")))
                    .group("drdp-row")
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
                    .child(crate::os_icons::os_logo("windows").size(px(16.)).text_color(rgb(RDP_COLOR)))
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
                        div().invisible().group_hover("drdp-row", |s| s.visible()).flex().items_center().gap(px(2.)).child(
                            icon_btn_sm(SharedString::from(format!("drdp-ed-{id}")), IconName::Pencil, "Editar", false, p).on_click(cx.listener(
                                move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.open_direct_rdp_dialog(Some(id), window, cx);
                                },
                            )),
                        ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.open_direct_rdp(id, cx)))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            this.open_direct_menu(crate::client_type::ClientType::Rdp, id, ev.position, cx)
                        }),
                    )
                    .on_drag(
                        crate::device_menu::DirectDrag { kind: crate::client_type::ClientType::Rdp, id, label: title_drag, p },
                        |d, _, _, cx| cx.new(|_| d.clone()),
                    )
            })
            .collect()
    }

    pub fn render_direct_rdp_dialog(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let id = self.direct_rdp_edit?;
        let editing = id.is_some();
        let has_pw = id
            .and_then(|id| self.cfg.direct_rdp.iter().find(|e| e.id == id))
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
                    .bg(rgba((RDP_COLOR << 8) | 0x22))
                    .text_color(rgb(RDP_COLOR))
                    .child(crate::os_icons::os_logo("windows").size(px(18.))),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .child(div().text_base().font_semibold().child(if editing {
                        "Conexión RDP directa"
                    } else {
                        "Nueva conexión RDP directa"
                    }))
                    .child(div().text_xs().text_color(rgb(p.muted)).child("Escritorio remoto de Windows desde esta PC, sin agente")),
            )
            .child(icon_btn_sm("drdp-close", IconName::X, "Cerrar", false, p).on_click(cx.listener(|this, _, _, cx| {
                this.direct_rdp_edit = None;
                cx.notify();
            })));
        let chip = |id: &'static str, icon: IconName, lbl: &'static str, tip_on: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(9.))
                .h(px(28.))
                .rounded(px(7.))
                .border_1()
                .border_color(rgb(if tip_on { RDP_COLOR } else { p.border }))
                .bg(rgb(if tip_on { p.active } else { p.raised }))
                .text_xs()
                .text_color(rgb(if tip_on { p.text } else { p.muted }))
                .cursor_pointer()
                .child(Icon::new(icon).size(px(13.)))
                .child(lbl)
        };
        let fp = id.and_then(|id| self.cfg.direct_rdp.iter().find(|e| e.id == id)).and_then(|e| e.cert_fingerprint.clone());
        let options = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .child(chip("drdp-fs", IconName::Maximize, "Abrir a pantalla completa", self.drdp_fullscreen).on_click(cx.listener(|this, _, _, cx| {
                this.drdp_fullscreen = !this.drdp_fullscreen;
                cx.notify();
            })))
            .child(
                chip("drdp-clip", IconName::ClipboardCopy, "Portapapeles compartido", self.drdp_clipboard)
                    .tooltip(tip("Copiar y pegar entre esta PC y el equipo: texto, imágenes y archivos (en Mac, solo texto)."))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.drdp_clipboard = !this.drdp_clipboard;
                        cx.notify();
                    })),
            )
            .child(
                chip("drdp-share", IconName::FolderOpen, "Compartir carpeta", self.drdp_share)
                    .tooltip(tip("La carpeta de abajo se ve en el equipo remoto como la unidad «AgentDesk» (\\\\tsclient\\AgentDesk), para llevar y traer archivos."))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.drdp_share = !this.drdp_share;
                        cx.notify();
                    })),
            )
            .when_some(id.zip(fp), |d, (id, fp)| {
                d.child(
                    chip("drdp-fp", IconName::ShieldCheck, "Olvidar certificado", false)
                        .tooltip(tip(format!("Certificado aceptado en la primera conexión:\n{fp}\nOlvidalo si el equipo se reinstaló o cambió su certificado.")))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(e) = this.cfg.direct_rdp.iter_mut().find(|e| e.id == id) {
                                e.cert_fingerprint = None;
                            }
                            let _ = this.cfg.save(&this.config_path);
                            cx.notify();
                        })),
                )
            });
        let client_hint = "Se abre en una pestaña de AgentDesk, con la resolución de la ventana. Ctrl+Alt+Fin envía Ctrl+Alt+Supr. La carpeta compartida vacía usa Descargas\\AgentDesk.";
        let footer = div()
            .flex()
            .items_center()
            .gap_2()
            .pt(px(4.))
            .when_some(id, |d, id| {
                d.child(
                    ghost_btn("drdp-del", Some(IconName::Trash), "Eliminar", p)
                        .on_click(cx.listener(move |this, _, _, cx| this.delete_direct_rdp(id, cx))),
                )
            })
            .child(div().flex_1())
            .child(ghost_btn("drdp-save", None, "Guardar", p).on_click(cx.listener(|this, _, _, cx| this.save_direct_rdp(false, cx))))
            .child(
                primary_btn("drdp-connect", Some(IconName::AppWindow), "Guardar y conectar", p)
                    .on_click(cx.listener(|this, _, _, cx| this.save_direct_rdp(true, cx))),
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
                        this.direct_rdp_edit = None;
                        cx.notify();
                    }),
                )
                .child(
                    floating(p)
                        .id("drdp-dialog")
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .w(px(470.))
                        .max_h(relative(0.9))
                        .p(px(20.))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(header)
                        .child(Input::new(&self.drdp_name_in).prefix(Icon::new(IconName::Tag).size(px(15.))))
                        .child(
                            div()
                                .flex()
                                .gap(px(8.))
                                .child(div().flex_1().child(Input::new(&self.drdp_host_in).prefix(Icon::new(IconName::Globe).size(px(15.)))))
                                .child(div().w(px(92.)).child(Input::new(&self.drdp_port_in).prefix(Icon::new(IconName::Hash).size(px(14.))))),
                        )
                        .child(Input::new(&self.drdp_user_in).prefix(Icon::new(IconName::User).size(px(15.))))
                        .child(Input::new(&self.drdp_pw_in).mask_toggle().prefix(Icon::new(IconName::Lock).size(px(15.))))
                        .child(div().text_xs().text_color(rgb(p.faint)).child(if has_pw {
                            "La contraseña está guardada cifrada en esta PC."
                        } else {
                            "Sin contraseña (o sin usuario), los pide el Escritorio remoto al conectar."
                        }))
                        .child(options)
                        .when(self.drdp_share, |d| {
                            d.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(div().flex_1().child(Input::new(&self.drdp_folder_in).prefix(Icon::new(IconName::Folder).size(px(15.)))))
                                    .child(
                                        icon_btn("drdp-folder-pick", IconName::FolderOpen, "Elegir carpeta…", false, p)
                                            .on_click(cx.listener(|this, _, window, cx| this.pick_direct_rdp_folder(window, cx))),
                                    )
                                    .child(
                                        icon_btn("drdp-folder-open", IconName::ExternalLink, "Abrir la carpeta en esta PC", false, p)
                                            .on_click(cx.listener(|this, _, _, cx| this.open_direct_rdp_folder(cx))),
                                    ),
                            )
                        })
                        .child(div().text_xs().text_color(rgb(p.faint)).child(client_hint))
                        .when(!self.drdp_status.is_empty(), |d| {
                            d.child(div().text_xs().text_color(rgb(p.warning)).child(self.drdp_status.clone()))
                        })
                        .child(footer),
                ),
        )
    }
}
