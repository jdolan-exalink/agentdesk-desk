//! Ajustes → "Acceso desatendido": instalar AgentDesk en este equipo (servicio estilo
//! TeamViewer) o desinstalarlo. La lógica vive en `winsvc::install`.

use crate::theme::Palette;
use crate::{action_button, subtle_button, winsvc, Client};
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::sync::atomic::Ordering;

impl Client {
    pub fn render_unattended_install(&mut self, p: Palette, cx: &mut Context<Self>) -> Div {
        let installed = winsvc::service_installed_cached();
        let here = winsvc::running_installed();
        let busy = winsvc::INSTALL_BUSY.load(Ordering::Relaxed);
        let (icon, title, desc) = if installed {
            (
                IconName::ShieldCheck,
                "Instalado en este equipo",
                if cfg!(windows) {
                    "El servicio AgentDesk atiende las conexiones: el técnico ve y acepta el UAC, la pantalla de bloqueo y las ventanas de administrador."
                } else {
                    "El servicio systemd AgentDesk atiende las conexiones en segundo plano para soporte desatendido."
                },
            )
        } else {
            (
                IconName::Download,
                "Instalar en este equipo",
                if cfg!(windows) {
                    "Pide permiso de administrador una vez. Deja AgentDesk en Program Files con un servicio, para soporte desatendido y ventanas de administrador (UAC)."
                } else {
                    "Pide permiso de administrador una vez (Polkit). Instala AgentDesk en /opt/agentdesk con un servicio systemd para soporte desatendido."
                },
            )
        };
        let right = if busy {
            div().text_xs().text_color(rgb(p.muted)).child("Esperando permiso de administrador…")
        } else if installed {
            div().flex().items_center().gap_2().when(!here, |d| {
                d.child(
                    subtle_button("Abrir la copia instalada", "open-installed", p)
                        .id("open-installed")
                        .on_click(cx.listener(|this, _, _, _| {
                            let _ = this.cfg.save(&this.config_path);
                            winsvc::install::launch_installed_and_exit();
                        })),
                )
            })
            .child(
                subtle_button("Desinstalar", "uninstall-agentdesk", p)
                    .id("uninstall-agentdesk")
                    .on_click(cx.listener(|this, _, _, cx| this.start_uninstall(cx))),
            )
        } else {
            div().child(
                action_button("Instalar en este equipo", "install-agentdesk", p)
                    .id("install-agentdesk")
                    .on_click(cx.listener(|this, _, _, cx| this.start_install(cx))),
            )
        };
        let row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .py_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .flex_1()
                    .min_w_0()
                    .child(Icon::new(icon).size(px(18.)).text_color(rgb(if installed { p.accent } else { p.muted })))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().font_semibold().child(title))
                            .child(div().text_xs().text_color(rgb(p.muted)).child(desc)),
                    ),
            )
            .child(right.flex_none());
        let col = div().flex().flex_col().child(row);
        #[cfg(windows)]
        let col = col.when(installed, |d| d.child(self.render_repair(busy, p, cx)));
        col
    }

    /// «Reparar este equipo»: para cuando queda en «Asignando…» o sin conexión.
    #[cfg(windows)]
    fn render_repair(&mut self, busy: bool, p: Palette, cx: &mut Context<Self>) -> Div {
        let confirm = self.repair_confirm_new_id;
        let buttons = if busy {
            div()
        } else if confirm {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(subtle_button("Cancelar", "repair-cancel", p).id("repair-cancel").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.repair_confirm_new_id = false;
                        cx.notify();
                    },
                )))
                .child(
                    action_button("Sí, ID nuevo", "repair-new-ok", p)
                        .id("repair-new-ok")
                        .on_click(cx.listener(|this, _, _, cx| this.start_repair(true, cx))),
                )
        } else {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(subtle_button("Empezar con un ID nuevo", "repair-new", p).id("repair-new").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.repair_confirm_new_id = true;
                        this.repair_msg.clear();
                        cx.notify();
                    },
                )))
                .child(
                    subtle_button("Reparar", "repair-agentdesk", p)
                        .id("repair-agentdesk")
                        .on_click(cx.listener(|this, _, _, cx| this.start_repair(false, cx))),
                )
        };
        let desc = if confirm {
            "El equipo pierde el ID actual y la contraseña fija. Después hay que agendarlo de nuevo y borrar la entrada vieja. ¿Seguimos?"
        } else {
            "Si queda en «Asignando…» o sin conexión: «Reparar» rehace el servicio y conserva el ID. Corta la sesión remota que esté abierta."
        };
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .py_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .flex_1()
                    .min_w_0()
                    .child(Icon::new(IconName::Settings).size(px(18.)).text_color(rgb(p.muted)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().font_semibold().child("Reparar este equipo"))
                            .child(div().text_xs().text_color(rgb(p.muted)).child(desc))
                            .when(!self.repair_msg.is_empty(), |d| {
                                d.child(div().text_xs().text_color(rgb(p.text)).child(self.repair_msg.clone()))
                            }),
                    ),
            )
            .child(buttons.flex_none())
    }

    #[cfg(windows)]
    fn start_repair(&mut self, new_id: bool, cx: &mut Context<Self>) {
        if winsvc::INSTALL_BUSY.swap(true, Ordering::AcqRel) {
            return;
        }
        self.repair_confirm_new_id = false;
        self.repair_msg = "Reparando… aceptá el permiso de administrador. Puede tardar un minuto.".into();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { winsvc::install::repair_from_ui(new_id) })
                .await;
            winsvc::INSTALL_BUSY.store(false, Ordering::Release);
            this.update(cx, |this, cx| {
                this.repair_msg = match res {
                    Ok(id) => format!("Listo: el equipo está registrado con el ID {id}."),
                    Err(e) if new_id => format!("No se pudo reparar: {e}"),
                    Err(e) => format!("No se pudo reparar: {e}. Podés probar con «Empezar con un ID nuevo»."),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn start_install(&mut self, cx: &mut Context<Self>) {
        if winsvc::INSTALL_BUSY.swap(true, Ordering::AcqRel) {
            return;
        }
        let server = self.base_url(cx);
        let owner = self.cfg.owner_email.clone();
        let _ = self.cfg.save(&self.config_path);
        self.server_status = "Instalando AgentDesk… aceptá el permiso de administrador".into();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { winsvc::install::install_from_ui(&server, &owner) })
                .await;
            winsvc::INSTALL_BUSY.store(false, Ordering::Release);
            this.update(cx, |this, cx| {
                match res {
                    // Pasar a la copia instalada (usa el servicio para el ID y la contraseña).
                    Ok(()) => winsvc::install::launch_installed_and_exit(),
                    Err(e) => this.server_status = e,
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn start_uninstall(&mut self, cx: &mut Context<Self>) {
        if winsvc::INSTALL_BUSY.swap(true, Ordering::AcqRel) {
            return;
        }
        let _ = self.cfg.save(&self.config_path);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { winsvc::install::uninstall_from_ui() })
                .await;
            winsvc::INSTALL_BUSY.store(false, Ordering::Release);
            this.update(cx, |this, cx| {
                match res {
                    // Si esta UI corría desde Program Files ya no existe: cerrar.
                    Ok(()) if winsvc::running_installed() => std::process::exit(0),
                    Ok(()) => {
                        this.server_status = "AgentDesk se desinstaló de este equipo".into();
                        this.restart_host(cx);
                    }
                    Err(e) => this.server_status = e,
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}
