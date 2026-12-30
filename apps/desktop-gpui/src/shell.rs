//! Estructura principal del rediseño: riel de iconos de 60 px, barra superior con
//! búsqueda central y Ctrl+K, paleta de comandos, menú "Nuevo", Inicio y
//! Dispositivos. Reaprovecha la lógica existente del cliente (conexión, grupos,
//! agenda, RMM) y solo cambia cómo se presenta.

use crate::config::{fmt_elapsed, normalize_conn_code, now_unix};
use crate::theme::{render_hardware_resources, Palette};
use crate::ui::*;
use crate::{Client, Page};
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::input::Input;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use uuid::Uuid;

gpui_kit::actions!(agentdesk, [TogglePalette, CloseOverlays]);

/// Filtro de la columna izquierda de Dispositivos.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DevFilter {
    All,
    Favorites,
    Recent,
    /// «Mis Dispositivos»: equipos sin grupo.
    Ungrouped,
    Group(Uuid),
    /// Conexiones SSH guardadas en esta PC (sin agente).
    Ssh,
    /// Conexiones RDP guardadas en esta PC (sin agente).
    Rdp,
}

/// Acción de un ítem de la paleta de comandos.
#[derive(Clone)]
pub enum PalAction {
    ConnectDevice(Uuid, String),
    ConnectId(String),
    History(usize),
    Wol(Uuid, String),
    CopyId,
    NewPassword,
    SendFiles,
    NewTicket,
    AddContact,
    AddComputer,
    NewGroup,
    Go(Page),
    GoTerminal,
    ToggleTheme,
}

#[derive(Clone)]
pub struct PalItem {
    pub section: &'static str,
    pub icon: IconName,
    pub text: String,
    pub hint: String,
    pub action: PalAction,
}

fn device_icon(kind: &str) -> IconName {
    match kind.trim().to_ascii_lowercase().as_str() {
        "server" | "database" => IconName::Server,
        "laptop" | "notebook" => IconName::Laptop,
        "network" => IconName::Network,
        "cloud" => IconName::Globe,
        "camera" => IconName::Camera,
        _ => IconName::Monitor,
    }
}

/// Igual que `os_tile` pero con el color identificador del equipo, si tiene.
fn os_tile_c(icon: impl Into<Icon>, size: f32, accent: bool, color: &str, p: Palette) -> Div {
    match hex_color(color) {
        Some(c) => div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(size))
            .rounded(px(size * 0.26))
            .bg(rgba((c << 8) | 0x2E))
            .text_color(rgb(c))
            .child(Icon::new(icon).size(px(size * 0.46))),
        None => os_tile(icon, size, accent, p),
    }
}

fn os_tile(icon: impl Into<Icon>, size: f32, accent: bool, p: Palette) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded(px(size * 0.26))
        .bg(rgb(if accent { p.active } else { p.raised }))
        .text_color(rgb(if accent { p.accent } else { p.muted }))
        .child(Icon::new(icon).size(px(size * 0.46)))
}

impl Page {
    /// Página del riel que se resalta para cada página (las secciones viejas
    /// quedaron agrupadas dentro de las 7 nuevas).
    pub fn rail_page(self) -> Page {
        match self {
            Page::Agenda => Page::Devices,
            Page::Sessions | Page::Calendar => Page::Support,
            // "IA y automatización" reemplazó a Monitoreo (0.2.8): ahí viven los scripts,
            // las automatizaciones, la configuración de IA, las alertas y la terminal.
            Page::Monitoring | Page::Ai => Page::Automation,
            Page::UsersMfa => Page::Settings,
            other => other,
        }
    }
}

impl Client {
    pub fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        self.dark = !self.dark;
        self.cfg.set_dark(self.dark);
        let _ = self.cfg.save(&self.config_path);
        crate::apply_theme(
            cx,
            if self.dark {
                gpui_kit::component::ThemeMode::Dark
            } else {
                gpui_kit::component::ThemeMode::Light
            },
        );
        cx.notify();
    }

    pub fn go(&mut self, page: Page, cx: &mut Context<Self>) {
        self.page = page;
        self.palette_open = false;
        self.plus_menu_open = false;
        match page {
            Page::Support if self.auth.is_some() => self.load_tickets(cx),
            Page::Sessions if self.auth.is_some() => self.load_sessions(cx),
            Page::Monitoring if self.auth.is_some() => {
                // La vista de métricas se fue con Monitoreo: la salud de cada equipo está en Informes.
                if self.monitor_tab == "metrics" {
                    self.monitor_tab = "alerts";
                }
                self.load_device_alerts(cx)
            }
            Page::Ai if self.auth.is_some() => self.load_ai_settings(cx),
            Page::Automation if self.auth.is_some() => {
                self.load_calendar_docs(cx);
                self.load_scripts(cx);
            }
            Page::Reports if self.auth.is_some() => {
                self.load_audit(cx);
                self.load_alert_feed(cx);
                self.load_pve_reports(cx);
                if self.report_device.is_some() {
                    self.load_device_report(cx);
                }
            }
            Page::UsersMfa if self.auth.is_some() => self.load_users(cx),
            Page::Agenda if self.auth.is_some() => self.load_agenda_groups(cx),
            Page::Calendar if self.auth.is_some() => self.open_calendar(cx),
            _ => {}
        }
        cx.notify();
    }

    pub fn on_toggle_palette(&mut self, _: &TogglePalette, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette_open {
            self.palette_open = false;
        } else {
            self.open_palette(window, cx);
        }
        cx.notify();
    }

    pub fn on_close_overlays(&mut self, _: &CloseOverlays, _: &mut Window, cx: &mut Context<Self>) {
        if self.palette_open
            || self.plus_menu_open
            || self.account_menu_open
            || self.ai_cfg_open
            || self.add_hub.is_some()
            || self.service_popup.is_some()
            || self.force_update_popup.is_some()
            || self.dev_ctx_menu.is_some()
            || self.grp_ctx_menu.is_some()
            || self.direct_delete_confirm.is_some()
            || self.delete_ask.is_some()
        {
            self.add_hub = None;
            self.dev_ctx_menu = None;
            self.grp_ctx_menu = None;
            self.direct_delete_confirm = None;
            self.delete_ask = None;
            self.ai_cfg_open = false;
            self.palette_open = false;
            self.plus_menu_open = false;
            self.account_menu_open = false;
            self.service_popup = None;
            self.force_update_popup = None;
            cx.notify();
        } else {
            cx.propagate();
        }
    }

    pub fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette_open = true;
        self.palette_sel = 0;
        self.plus_menu_open = false;
        self.palette_query.update(cx, |st, cx| {
            st.set_value("", window, cx);
            st.focus(window, cx);
        });
        cx.notify();
    }

    // ------------------------------------------------------------------
    // Riel de navegación
    // ------------------------------------------------------------------

    pub fn render_rail(&mut self, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let cur = self.page.rail_page();
        let has_open_tickets = self
            .tickets
            .iter()
            .any(|t| t.status != "resolved" && t.status != "closed");
        let nav = [
            (Page::Home, IconName::House, "Inicio"),
            (Page::Devices, IconName::Monitor, "Dispositivos"),
            (Page::Support, IconName::LifeBuoy, "Soporte"),
            (Page::Automation, IconName::Sparkles, "IA y automatización"),
            (Page::Reports, IconName::ChartNoAxesColumn, "Informes"),
        ];

        div()
            .flex()
            .flex_col()
            .flex_none()
            .items_center()
            .gap_1()
            .w(px(60.))
            .h_full()
            .pt(px(10.))
            .pb(px(12.))
            .bg(rgb(p.win))
            .child(
                img(self.brand_logo.clone())
                    .size(px(30.))
                    .rounded(px(8.))
                    .mb(px(14.)),
            )
            .children(nav.into_iter().map(|(page, icon, label)| {
                rail_btn(SharedString::from(format!("rail-{label}")), icon, label, cur == page, p)
                    .when(page == Page::Support && has_open_tickets, |d| {
                        d.relative().child(
                            div()
                                .absolute()
                                .top(px(8.))
                                .right(px(8.))
                                .size(px(9.))
                                .rounded_full()
                                .border_2()
                                .border_color(rgb(p.win))
                                .bg(rgb(p.danger)),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.go(page, cx)))
            }))
            .child(div().flex_1())
            .child(
                rail_btn("rail-settings", IconName::Settings, "Ajustes", cur == Page::Settings, p)
                    .on_click(cx.listener(|this, _, _, cx| this.go(Page::Settings, cx))),
            )
            .child({
                let logged = self.auth.is_some();
                let label: SharedString = match &self.auth {
                    Some(a) => format!("{} · cuenta, contraseña, cerrar sesión", a.user.display_name).into(),
                    None => "Cuenta · iniciar sesión".into(),
                };
                div()
                    .id("rail-avatar")
                    .relative()
                    .mt(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(32.))
                    .rounded_full()
                    .cursor_pointer()
                    .bg(rgb(if logged { p.accent } else { p.raised }))
                    .text_color(rgb(if logged { 0xFFFFFF } else { p.muted }))
                    .text_xs()
                    .font_semibold()
                    .child(if logged {
                        self.account_initials().into_any_element()
                    } else {
                        Icon::new(IconName::UserRound).size(px(16.)).into_any_element()
                    })
                    .child(
                        div()
                            .absolute()
                            .bottom(px(-1.))
                            .right(px(-1.))
                            .size(px(9.))
                            .rounded_full()
                            .border_2()
                            .border_color(rgb(p.win))
                            .bg(rgb(if logged { p.success } else { p.faint })),
                    )
                    .aria_label(label.clone())
                    .tooltip(tip(label))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.account_menu_open = !this.account_menu_open;
                        this.plus_menu_open = false;
                        cx.notify();
                    }))
            })
    }

    // ------------------------------------------------------------------
    // Barra superior
    // ------------------------------------------------------------------

    fn page_title(&self) -> &'static str {
        match self.page.rail_page() {
            Page::Home => "Inicio",
            Page::Devices => "Dispositivos",
            Page::Support => "Soporte",
            Page::Automation => "IA y automatización",
            Page::Reports => "Informes",
            _ => "Ajustes",
        }
    }

    /// Selector de icono propio de cada página agrupada (pestañas).
    fn render_page_tabs(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        let p = self.palette();
        let tabs: Vec<(Page, &'static str, IconName, &'static str)> = match self.page.rail_page() {
            Page::Support => vec![
                (Page::Support, "", IconName::Inbox, "Tickets y chat"),
                (Page::Sessions, "", IconName::RotateCcwClock, "Historial de sesiones"),
                (Page::Calendar, "", IconName::CalendarDays, "Calendario de técnicos"),
            ],
            Page::Automation => vec![
                (Page::Automation, "", IconName::Workflow, "Scripts y automatizaciones"),
                (Page::Ai, "", IconName::Sparkles, "Configuración de IA"),
                (Page::Monitoring, "alerts", IconName::Bell, "Alertas y umbrales"),
                (Page::Monitoring, "terminal", IconName::SquareTerminal, "Terminal remota"),
            ],
            _ => return None,
        };
        let cur_page = self.page;
        let cur_tab = self.monitor_tab;
        Some(seg(p).children(tabs.into_iter().enumerate().map(|(i, (page, sub, icon, label))| {
            let on = cur_page == page && (sub.is_empty() || cur_tab == sub);
            seg_btn(SharedString::from(format!("ptab-{i}")), icon, label, on, p).on_click(cx.listener(
                move |this, _, _, cx| {
                    if !sub.is_empty() {
                        this.monitor_tab = sub;
                    }
                    this.go(page, cx);
                },
            ))
        })))
    }

    pub fn render_topbar(&mut self, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let show_notif = self.show_notifications;
        let has_unread = self.has_active_alerts()
            || self.tickets.iter().any(|t| t.status != "resolved" && t.status != "closed");
        let tabs = self.render_page_tabs(cx);
        let update_badge = self.render_update_badge(cx);

        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .h(px(56.))
            .px(px(20.))
            .child(
                div()
                    .min_w(px(140.))
                    .text_size(px(15.))
                    .font_semibold()
                    .child(self.page_title()),
            )
            .child(div().flex_1())
            .child(
                div()
                    .id("topbar-search")
                    .flex()
                    .items_center()
                    .gap_2()
                    .w(px(420.))
                    .h(px(34.))
                    .pl(px(10.))
                    .pr(px(6.))
                    .rounded(px(9.))
                    .border_1()
                    .border_color(rgb(p.border))
                    .bg(rgb(p.raised))
                    .text_color(rgb(p.faint))
                    .child(Icon::new(IconName::Search).size(px(16.)))
                    .child(
                        Input::new(&self.global_search)
                            .appearance(false)
                            .flex_1()
                            .text_sm()
                            .aria_label("Buscar equipos, IDs o acciones"),
                    )
                    .child(
                        div()
                            .id("topbar-ctrlk")
                            .flex_none()
                            .px(px(5.))
                            .py(px(1.))
                            .rounded(px(5.))
                            .border_1()
                            .border_color(rgb(p.line2))
                            .font_family(MONO)
                            .text_xs()
                            .text_color(rgb(p.muted))
                            .cursor_pointer()
                            .child("Ctrl K")
                            .tooltip(tip("Paleta de comandos"))
                            .on_click(cx.listener(|this, _, window, cx| this.open_palette(window, cx))),
                    ),
            )
            .child(div().flex_1())
            .when_some(tabs, |d, t| d.child(t))
            .when_some(update_badge, |d, b| d.child(b))
            .child(
                icon_btn("topbar-ai", IconName::Bot, "AgentDesk AI", self.show_ai, p).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.show_ai = !this.show_ai;
                        if this.show_ai {
                            this.show_notifications = false;
                            if this.auth.is_some() {
                                this.load_ai_settings(cx);
                                this.load_ai_chat_sessions(cx);
                                this.load_ai_usage(cx);
                            }
                        }
                        cx.notify();
                    },
                )),
            )
            .child(
                icon_btn("topbar-bell", IconName::Bell, "Notificaciones", show_notif, p)
                    .relative()
                    .when(has_unread, |d| {
                        d.child(
                            div()
                                .absolute()
                                .top(px(7.))
                                .right(px(7.))
                                .size(px(7.))
                                .rounded_full()
                                .bg(rgb(p.danger)),
                        )
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_notifications = !this.show_notifications;
                        if this.show_notifications {
                            this.show_ai = false;
                            this.load_alert_feed(cx);
                        }
                        cx.notify();
                    })),
            )
            .child(
                icon_btn(
                    "topbar-plus",
                    IconName::Plus,
                    "Nuevo: equipo, contacto, grupo o ticket",
                    self.plus_menu_open,
                    p,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.plus_menu_open = !this.plus_menu_open;
                    this.account_menu_open = false;
                    cx.notify();
                })),
            )
    }

    pub fn render_plus_menu(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        if !self.plus_menu_open {
            return None;
        }
        let logged = self.auth.is_some();
        let item = |id: &'static str, icon: IconName, text: &'static str| menu_item(id, icon, text, None, false, p);
        Some(
            div()
                .absolute()
                .inset_0()
                .child(
                    div()
                        .id("plus-backdrop")
                        .absolute()
                        .inset_0()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.plus_menu_open = false;
                                cx.notify();
                            }),
                        ),
                )
                .child(
                    floating(p)
                        .id("plus-menu")
                        .absolute()
                        .top(px(52.))
                        .right(px(20.))
                        .w(px(250.))
                        .p(px(6.))
                        .flex()
                        .flex_col()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(menu_head("Nuevo", p))
                        .child(item("plus-computer", IconName::Monitor, "Agregar equipo").on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.plus_menu_open = false;
                                if this.auth.is_none() {
                                    this.login_open = true;
                                } else {
                                    this.open_add_computer_modal(None, window, cx);
                                }
                                cx.notify();
                            },
                        )))
                        .child(item("plus-linux", IconName::SquareTerminal, "Agregar servidor Linux").on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.plus_menu_open = false;
                                if this.auth.is_none() {
                                    this.login_open = true;
                                    cx.notify();
                                } else {
                                    this.open_agent_install(None, window, cx);
                                }
                            },
                        )))
                        .child(item("plus-dssh", IconName::SquareTerminal, "Conexión SSH directa").on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.plus_menu_open = false;
                                this.open_direct_ssh_dialog(None, window, cx);
                            },
                        )))
                        .child(item("plus-drdp", IconName::AppWindow, "Conexión RDP directa").on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.plus_menu_open = false;
                                this.open_direct_rdp_dialog(None, window, cx);
                            },
                        )))
                        .child(item("plus-contact", IconName::UserPlus, "Agregar contacto").on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.plus_menu_open = false;
                                if this.auth.is_none() {
                                    this.login_open = true;
                                } else {
                                    this.open_add_contact_modal(None, window, cx);
                                }
                                cx.notify();
                            },
                        )))
                        .child(item("plus-group", IconName::FolderPlus, "Nuevo grupo").on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.plus_menu_open = false;
                                if this.auth.is_none() {
                                    this.login_open = true;
                                } else {
                                    this.open_create_group_modal(window, cx);
                                }
                                cx.notify();
                            },
                        )))
                        .child(item("plus-assign", IconName::Hash, "Asignar equipo por ID o email").on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.plus_menu_open = false;
                                this.show_add_device_form = true;
                                this.devices_filter = DevFilter::All;
                                this.go(Page::Devices, cx);
                            }),
                        ))
                        .child(item("plus-enroll", IconName::KeyRound, "Token de enrolamiento").on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.plus_menu_open = false;
                                if this.auth.is_none() {
                                    this.login_open = true;
                                    cx.notify();
                                } else {
                                    this.create_enrollment(cx);
                                    this.go(Page::Devices, cx);
                                }
                            },
                        )))
                        .child(item("plus-event", IconName::CalendarPlus, "Nueva cita en el calendario").on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.plus_menu_open = false;
                                if this.auth.is_none() {
                                    this.login_open = true;
                                    cx.notify();
                                } else {
                                    this.go(Page::Calendar, cx);
                                    this.open_cal_editor(None, None, window, cx);
                                }
                            },
                        )))
                        .child(menu_head("Libreta", p))
                        .child(item("plus-csv-in", IconName::Upload, "Importar libreta (CSV)").on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.plus_menu_open = false;
                                if this.auth.is_none() {
                                    this.login_open = true;
                                } else {
                                    this.pick_agenda_csv(cx);
                                }
                                cx.notify();
                            },
                        )))
                        .child(item("plus-csv-out", IconName::Download, "Exportar libreta (CSV)").on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.plus_menu_open = false;
                                if this.auth.is_none() {
                                    this.login_open = true;
                                } else {
                                    this.export_agenda_csv(cx);
                                }
                                cx.notify();
                            },
                        )))
                        .child(item("plus-ticket", IconName::Ticket, "Tickets de soporte").on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.plus_menu_open = false;
                                this.go(Page::Support, cx);
                            },
                        )))
                        .when(!logged, |d| {
                            d.child(
                                div()
                                    .px(px(10.))
                                    .py_1()
                                    .text_xs()
                                    .text_color(rgb(p.faint))
                                    .child("Iniciá sesión para gestionar equipos y grupos."),
                            )
                        }),
                ),
        )
    }

    // ------------------------------------------------------------------
    // Paleta de comandos (Ctrl+K)
    // ------------------------------------------------------------------

    pub fn palette_items(&self, cx: &App) -> Vec<PalItem> {
        let q = self.palette_query.read(cx).value().trim().to_lowercase();
        let qn = normalize_conn_code(&q).to_lowercase();
        let mut out = Vec::new();
        let matches = |t: &str, h: &str| {
            q.is_empty()
                || t.to_lowercase().contains(&q)
                || h.to_lowercase().contains(&q)
                || (!qn.is_empty() && normalize_conn_code(h).to_lowercase().contains(&qn))
        };

        // Equipos gestionados
        for d in &self.devices {
            let online = d.status.to_lowercase().contains("online");
            let (text, action, icon) = if online {
                (
                    format!("Conectar a {}", d.hostname),
                    PalAction::ConnectDevice(d.id, d.hostname.clone()),
                    device_icon(&d.icon_kind),
                )
            } else {
                (
                    format!("Encender {}", d.hostname),
                    PalAction::Wol(d.id, d.hostname.clone()),
                    IconName::Power,
                )
            };
            let hint = if online { group_id(&d.public_code) } else { "Wake-on-LAN".to_string() };
            if matches(&text, &d.public_code) {
                out.push(PalItem { section: "Equipos", icon, text, hint, action });
            }
        }
        // Historial reciente que no esté entre los gestionados
        for (idx, h) in self.cfg.connection_history.iter().enumerate().take(10) {
            let norm = normalize_conn_code(&h.connection_id);
            if self.devices.iter().any(|d| normalize_conn_code(&d.public_code) == norm) {
                continue;
            }
            let text = format!("Conectar a {}", h.hostname);
            if matches(&text, &h.connection_id) {
                out.push(PalItem {
                    section: "Equipos",
                    icon: IconName::RotateCcwClock,
                    text,
                    hint: group_id(&h.connection_id),
                    action: PalAction::History(idx),
                });
            }
        }
        // ID tecleado directamente
        if qn.len() >= 6 && qn.chars().all(|c| c.is_ascii_digit()) && out.is_empty() {
            out.push(PalItem {
                section: "Equipos",
                icon: IconName::Cast,
                text: format!("Conectar al ID {}", group_id(&qn.to_uppercase())),
                hint: "Enter".into(),
                action: PalAction::ConnectId(qn.to_uppercase()),
            });
        }

        let actions = [
            (IconName::Copy, "Copiar mi ID", group_id(&self.local_connection_id), PalAction::CopyId),
            (IconName::RefreshCw, "Nueva contraseña aleatoria", String::new(), PalAction::NewPassword),
            (IconName::FolderUp, "Enviar archivos a un equipo", String::new(), PalAction::SendFiles),
            (IconName::Ticket, "Nuevo ticket", String::new(), PalAction::NewTicket),
            (IconName::Monitor, "Agregar equipo", String::new(), PalAction::AddComputer),
            (IconName::UserPlus, "Agregar contacto", String::new(), PalAction::AddContact),
            (IconName::FolderPlus, "Nuevo grupo", String::new(), PalAction::NewGroup),
        ];
        for (icon, text, hint, action) in actions {
            if matches(text, &hint) {
                out.push(PalItem { section: "Acciones", icon, text: text.into(), hint, action });
            }
        }
        let nav = [
            (IconName::House, "Inicio", PalAction::Go(Page::Home)),
            (IconName::Monitor, "Dispositivos", PalAction::Go(Page::Devices)),
            (IconName::BookUser, "Ordenadores y contactos", PalAction::Go(Page::Agenda)),
            (IconName::LifeBuoy, "Soporte · tickets", PalAction::Go(Page::Support)),
            (IconName::RotateCcwClock, "Soporte · historial de sesiones", PalAction::Go(Page::Sessions)),
            (IconName::Workflow, "IA y automatización · scripts y calendario", PalAction::Go(Page::Automation)),
            (IconName::Sparkles, "IA y automatización · configuración de IA", PalAction::Go(Page::Ai)),
            (IconName::Bell, "Alertas y umbrales", PalAction::Go(Page::Monitoring)),
            (IconName::SquareTerminal, "Terminal remota", PalAction::GoTerminal),
            (IconName::ChartNoAxesColumn, "Informes", PalAction::Go(Page::Reports)),
            (IconName::Settings, "Ajustes · servidor", PalAction::Go(Page::Settings)),
            (IconName::Users, "Ajustes · usuarios y MFA", PalAction::Go(Page::UsersMfa)),
            (if self.dark { IconName::Sun } else { IconName::Moon }, "Cambiar tema", PalAction::ToggleTheme),
        ];
        for (icon, text, action) in nav {
            if matches(text, "") {
                out.push(PalItem { section: "Ir a", icon, text: text.into(), hint: String::new(), action });
            }
        }
        out
    }

    pub fn run_palette_action(&mut self, action: PalAction, window: &mut Window, cx: &mut Context<Self>) {
        self.palette_open = false;
        match action {
            PalAction::ConnectDevice(did, host) => self.start_managed_session(did, None, true, host, cx),
            PalAction::ConnectId(id) => self.initiate_connect_by_id(id, true, Some(window), cx),
            PalAction::History(idx) => self.reconnect_from_history(idx, Some(window), cx),
            PalAction::Wol(did, host) => self.trigger_wol(did, host, cx),
            PalAction::CopyId => {
                cx.write_to_clipboard(ClipboardItem::new_string(self.local_connection_id.clone()));
                self.connect_status = "ID copiado al portapapeles".into();
            }
            PalAction::NewPassword => self.rotate_local_password(cx),
            PalAction::SendFiles => {
                self.connect_mode = 2;
                self.partner_allow_control = true;
                self.go(Page::Home, cx);
                self.quick_id.update(cx, |st, cx| st.focus(window, cx));
            }
            PalAction::NewTicket => self.go(Page::Support, cx),
            PalAction::AddComputer => {
                if self.auth.is_none() {
                    self.login_open = true;
                } else {
                    self.open_add_computer_modal(None, window, cx);
                }
            }
            PalAction::AddContact => {
                if self.auth.is_none() {
                    self.login_open = true;
                } else {
                    self.open_add_contact_modal(None, window, cx);
                }
            }
            PalAction::NewGroup => {
                if self.auth.is_none() {
                    self.login_open = true;
                } else {
                    self.open_create_group_modal(window, cx);
                }
            }
            PalAction::Go(page) => {
                if page == Page::Monitoring {
                    self.monitor_tab = "alerts";
                }
                self.go(page, cx)
            }
            PalAction::GoTerminal => {
                self.monitor_tab = "terminal";
                self.go(Page::Monitoring, cx)
            }
            PalAction::ToggleTheme => self.toggle_theme(cx),
        }
        cx.notify();
    }

    pub fn run_palette_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = self.palette_items(cx);
        if let Some(it) = items.get(self.palette_sel.min(items.len().saturating_sub(1))).cloned() {
            self.run_palette_action(it.action, window, cx);
        }
    }

    pub fn render_command_palette(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        if !self.palette_open {
            return None;
        }
        let items = self.palette_items(cx);
        let sel = self.palette_sel.min(items.len().saturating_sub(1));
        let mut list = div()
            .id("palette-results")
            .flex()
            .flex_col()
            .max_h(px(380.))
            .overflow_y_scrollbar()
            .p(px(6.));
        let mut last_section = "";
        for (i, it) in items.iter().enumerate() {
            if it.section != last_section {
                last_section = it.section;
                list = list.child(
                    div()
                        .px(px(12.))
                        .pt(px(8.))
                        .pb(px(4.))
                        .text_xs()
                        .text_color(rgb(p.faint))
                        .child(it.section.to_uppercase()),
                );
            }
            let action = it.action.clone();
            list = list.child(
                div()
                    .id(SharedString::from(format!("pal-it-{i}")))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .h(px(38.))
                    .px(px(12.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .text_sm()
                    .when(i == sel, |d| d.bg(rgb(p.raised)))
                    .hover(|s| s.bg(rgb(p.raised)))
                    .child(Icon::new(it.icon).size(px(17.)).text_color(rgb(p.muted)))
                    .child(div().flex_1().min_w_0().truncate().child(it.text.clone()))
                    .child(div().font_family(MONO).text_xs().text_color(rgb(p.faint)).child(it.hint.clone()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.run_palette_action(action.clone(), window, cx);
                    })),
            );
        }
        if items.is_empty() {
            list = list.child(
                div()
                    .px(px(12.))
                    .py_4()
                    .text_sm()
                    .text_color(rgb(p.muted))
                    .child("Sin resultados. Escribí un ID de 9 dígitos para conectar."),
            );
        }
        let total = items.len();
        Some(div().absolute().inset_0().child(
            div()
                .id("palette-scrim")
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(90.))
                .bg(rgba(0x0A0C1252))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.palette_open = false;
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .id("palette")
                        .w(px(560.))
                        .rounded(px(14.))
                        .border_1()
                        .border_color(rgb(p.border))
                        .bg(rgb(p.panel))
                        .shadow_lg()
                        .overflow_hidden()
                        .aria_label("Paleta de comandos")
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, window, cx| {
                            match ev.keystroke.key.as_str() {
                                "down" => {
                                    if total > 0 {
                                        this.palette_sel = (this.palette_sel + 1).min(total - 1);
                                    }
                                    cx.stop_propagation();
                                    cx.notify();
                                }
                                "up" => {
                                    this.palette_sel = this.palette_sel.saturating_sub(1);
                                    cx.stop_propagation();
                                    cx.notify();
                                }
                                "escape" => {
                                    this.palette_open = false;
                                    cx.stop_propagation();
                                    cx.notify();
                                }
                                _ => {}
                            }
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .h(px(52.))
                                .px(px(16.))
                                .border_b_1()
                                .border_color(rgb(p.border))
                                .child(Icon::new(IconName::Search).size(px(18.)).text_color(rgb(p.muted)))
                                .child(
                                    Input::new(&self.palette_query)
                                        .appearance(false)
                                        .flex_1()
                                        .text_size(px(15.))
                                        .aria_label("Buscar"),
                                )
                                .child(div().font_family(MONO).text_xs().text_color(rgb(p.faint)).child("Esc")),
                        )
                        .child(list),
                ),
        ))
    }

    // ------------------------------------------------------------------
    // Inicio
    // ------------------------------------------------------------------

    pub fn render_home_v2(&mut self, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let host = hostname::get()
            .ok()
            .and_then(|h| h.into_string().ok())
            .unwrap_or_else(|| "este equipo".into())
            .to_uppercase();
        let registered = self.local_device_id.is_some();
        let pw_text = if self.local_password.is_empty() {
            "—".into()
        } else if self.show_local_password {
            self.local_password.clone()
        } else {
            "••••••••".into()
        };
        let easy = self.show_easy_access || self.cfg.personal_password_set;
        let owner_set = !self.cfg.owner_email.trim().is_empty();
        let mode = self.connect_mode;
        // Con el panel IA o de avisos abierto queda menos ancho.
        let narrow = self.show_ai || self.show_notifications;

        let mut root = div().flex().flex_col().gap_3();

        if let Some((target, _, attempts)) = &self.auto_reconnect {
            root = root.child(
                card(p)
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py_3()
                    .border_color(rgb(p.warning))
                    .bg(rgb(p.warn_soft))
                    .child(Icon::new(IconName::RotateCcw).size(px(17.)).text_color(rgb(p.warning)))
                    .child(div().flex_1().text_sm().text_color(rgb(p.text)).child(format!(
                        "Reconectando con {} (intento {}). Se reintenta cada 4 s.",
                        target.display_name(),
                        attempts
                    )))
                    .child(ghost_btn("cancel-auto-reconn", None, "Cancelar", p).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.auto_reconnect = None;
                            this.connect_status = "Reconexión automática cancelada".into();
                            cx.notify();
                        },
                    ))),
            );
        }

        // --- Tarjeta "Este equipo" ---
        let me_card = card(p)
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(12.))
            .px(px(22.))
            .py(px(18.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .child(label_row(IconName::MonitorSmartphone, format!("Este equipo · {host}"), p)),
                    )
                    .child(match (registered, narrow) {
                        (true, false) => status_pill("Listo para recibir", p.success, p.badge_ok_bg),
                        (false, false) => status_pill("Registrando…", p.warning, p.warn_soft),
                        (r, true) => div().flex_none().child(dot(if r { p.success } else { p.warning })),
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .font_family(MONO)
                            .text_size(px(36.))
                            .font_medium()
                            .text_color(rgb(p.text))
                            .child(group_id(&self.local_connection_id)),
                    )
                    .child(icon_btn("copy-local-id", IconName::Copy, "Copiar ID", false, p).on_click(cx.listener(
                        |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(this.local_connection_id.clone()));
                            this.connect_status = "ID copiado al portapapeles".into();
                            cx.notify();
                        },
                    ))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .mr_2()
                            .font_family(MONO)
                            .text_size(px(20.))
                            .text_color(rgb(p.text))
                            .child(pw_text),
                    )
                    .child(
                        icon_btn_sm(
                            "toggle-local-password",
                            if self.show_local_password { IconName::EyeOff } else { IconName::Eye },
                            if self.show_local_password { "Ocultar contraseña" } else { "Mostrar contraseña" },
                            false,
                            p,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_local_password = !this.show_local_password;
                            cx.notify();
                        })),
                    )
                    .child(
                        icon_btn_sm("rotate-local-password", IconName::RefreshCw, "Nueva contraseña aleatoria", false, p)
                            .on_click(cx.listener(|this, _, _, cx| this.rotate_local_password(cx))),
                    )
                    .child(
                        icon_btn_sm("copy-local-password", IconName::Copy, "Copiar contraseña", false, p).on_click(
                            cx.listener(|this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(this.local_password.clone()));
                                this.connect_status = "Contraseña copiada".into();
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        icon_btn_sm(
                            "personal-password",
                            IconName::KeyRound,
                            "Fijar contraseña personal",
                            self.show_easy_access,
                            p,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_easy_access = !this.show_easy_access;
                            cx.notify();
                        })),
                    ),
            )
            .child(div().h(px(1.)).bg(rgb(p.border)))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .child(
                        toggle_chip(
                            "chip-allow-control",
                            IconName::Hand,
                            Some("Control"),
                            if self.incoming_control.is_some() {
                                "Control remoto entrante activo"
                            } else {
                                "Se permite el control remoto con ID y contraseña"
                            },
                            registered,
                            p,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.connect_status = if this.local_device_id.is_some() {
                                "Este equipo acepta control remoto con su ID y contraseña.".into()
                            } else {
                                "El equipo todavía se está registrando en el servidor.".into()
                            };
                            cx.notify();
                        })),
                    )
                    .child(
                        toggle_chip(
                            "chip-easy-access",
                            IconName::Zap,
                            Some("Acceso fácil"),
                            "Acceso fácil y contraseña personal para tu cuenta",
                            easy,
                            p,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_easy_access = !this.show_easy_access;
                            cx.notify();
                        })),
                    )
                    .child(
                        toggle_chip(
                            "chip-owner",
                            IconName::UserRoundCheck,
                            None,
                            if owner_set {
                                format!("Email propietario: {}", self.cfg.owner_email)
                            } else {
                                "Asignar email propietario".to_string()
                            },
                            owner_set,
                            p,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_easy_access = !this.show_easy_access;
                            cx.notify();
                        })),
                    )
                    .child(
                        toggle_chip(
                            "chip-prelogin",
                            IconName::ShieldCheck,
                            None,
                            "Servicio pre-login (UAC y pantalla de bloqueo) · se instala en Ajustes",
                            false,
                            p,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.settings_section = "general";
                            this.go(Page::Settings, cx);
                        })),
                    )
                    .child(
                        toggle_chip(
                            "chip-autostart",
                            IconName::Power,
                            None,
                            if self.cfg.start_with_windows {
                                "Inicia con el sistema (activado)"
                            } else {
                                "Iniciar con el sistema"
                            },
                            self.cfg.start_with_windows,
                            p,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            let next = !this.cfg.start_with_windows;
                            match crate::config::set_windows_autostart(next) {
                                Ok(()) => {
                                    this.cfg.start_with_windows = next;
                                    let _ = this.cfg.save(&this.config_path);
                                    this.connect_status = if next {
                                        "AgentDesk iniciará con el sistema".into()
                                    } else {
                                        "Inicio automático desactivado".into()
                                    };
                                }
                                Err(e) => this.connect_status = format!("No se pudo cambiar el inicio: {e}"),
                            }
                            cx.notify();
                        })),
                    ),
            )
            .when(self.show_easy_access, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .p_3()
                        .rounded(px(10.))
                        .bg(rgb(p.raised))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(Input::new(&self.personal_pw_input).flex_1().mask_toggle())
                                .child(
                                    icon_btn_sm("home-set-ppw", IconName::Check, "Fijar contraseña personal", false, p)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.set_personal_password(true, Some(window), cx);
                                        })),
                                )
                                .when(self.cfg.personal_password_set, |b| {
                                    b.child(
                                        icon_btn_sm("home-clr-ppw", IconName::X, "Quitar contraseña personal", false, p)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.set_personal_password(false, Some(window), cx);
                                            })),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(Input::new(&self.owner_email_input).flex_1())
                                .child(
                                    icon_btn_sm("home-assign-owner", IconName::UserRoundCheck, "Guardar email propietario", false, p)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.cfg.owner_email =
                                                this.owner_email_input.read(cx).value().trim().to_string();
                                            let _ = this.cfg.save(&this.config_path);
                                            this.restart_host(cx);
                                            this.connect_status = "Email propietario guardado y re-registrado".into();
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
            })
            .child(div().text_xs().text_color(rgb(p.faint)).child(self.local_access_status.clone()));

        // --- Tarjeta "Conectar a otro equipo" ---
        let quick_menu = self.render_quick_menu(p, cx);
        let connect_card = card(p)
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(12.))
            .px(px(22.))
            .py(px(18.))
            .bg(linear_gradient(
                180.,
                linear_color_stop(rgb(p.active), 0.),
                linear_color_stop(rgb(p.panel), 0.7),
            ))
            .child(label_row(IconName::Cast, "Conectar a otro equipo", p))
            .child(
                div()
                    .id("quick-id-row")
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(64.))
                    // Clic en el cuadro: abre las últimas conexiones; flechas/Esc/Enter las manejan.
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.quick_menu_open = true;
                            cx.notify();
                        }),
                    )
                    .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                        if this.quick_menu_key(ev.keystroke.key.as_str(), window, cx) {
                            cx.stop_propagation();
                        }
                    }))
                    .pl(px(18.))
                    .pr(px(8.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(p.line2))
                    .bg(rgb(p.canvas))
                    .relative()
                    .child(div().absolute().top(px(64.)).left(px(0.)).children(quick_menu))
                    .child(
                        Input::new(&self.quick_id)
                            .appearance(false)
                            .flex_1()
                            .font_family(MONO)
                            .text_size(px(if narrow { 19. } else { 24. }))
                            .aria_label("ID del asociado"),
                    )
                    .child(
                        div()
                            .id("connect-go")
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(48.))
                            .rounded(px(10.))
                            .cursor_pointer()
                            .bg(rgb(p.accent))
                            .text_color(rgb(0xFFFFFF))
                            .hover(|s| s.opacity(0.92))
                            .child(Icon::new(IconName::ArrowRight).size(px(22.)))
                            .aria_label("Conectar")
                            .tooltip(tip("Conectar (Enter)"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.pending_viewer_panel = if this.connect_mode == 2 { Some("files") } else { None };
                                this.initiate_connect_from_home(Some(window), cx)
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        seg(p)
                            .child(
                                seg_btn("mode-control", IconName::MousePointer2, "Control remoto", mode == 0, p)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.connect_mode = 0;
                                        this.partner_allow_control = true;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                seg_btn("mode-view", IconName::Eye, "Solo ver", mode == 1, p).on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.connect_mode = 1;
                                        this.partner_allow_control = false;
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                seg_btn("mode-files", IconName::FolderUp, "Transferir archivos", mode == 2, p)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.connect_mode = 2;
                                        this.partner_allow_control = true;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                icon_btn_sm("home-wol", IconName::Power, "Encender con Wake-on-LAN", false, p)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let raw = this.quick_id.read(cx).value().to_string();
                                        let norm = normalize_conn_code(&raw);
                                        if let Some(d) = this
                                            .devices
                                            .iter()
                                            .find(|d| !norm.is_empty() && normalize_conn_code(&d.public_code) == norm)
                                            .cloned()
                                        {
                                            this.trigger_wol(d.id, d.hostname, cx);
                                        } else {
                                            this.connect_status = "Wake-on-LAN: escribí el ID de un equipo gestionado o usá Dispositivos.".into();
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                icon_btn_sm("home-history", IconName::RotateCcwClock, "Historial de conexiones", false, p)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.devices_filter = DevFilter::Recent;
                                        this.go(Page::Devices, cx);
                                    })),
                            ),
                    ),
            )
            .child(div().text_xs().text_color(rgb(p.faint)).child(if self.connect_status.is_empty() {
                "Conexión segura E2EE · P2P directo si es posible, relay si no".to_string()
            } else {
                self.connect_status.clone()
            }));

        root = root.child(div().mt_1().flex().gap_4().child(me_card).child(connect_card));

        // --- Recientes y Sesiones activas, lado a lado para que entren en la
        // ventana por defecto sin barra de desplazamiento ---
        let now = now_unix();
        // La misma lista que «Recientes» de Dispositivos (equipos, ID sueltos, SSH y RDP).
        let recents = self.recent_items();
        let mut recent_col = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(28.))
                    .child(section_head(IconName::Clock, "Recientes", p))
                    .child(
                        icon_btn_sm("recent-all", IconName::List, "Ver todo el historial", false, p).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.devices_filter = DevFilter::Recent;
                                this.go(Page::Devices, cx);
                            }),
                        ),
                    ),
            );
        if recents.is_empty() {
            recent_col = recent_col.child(
                card(p)
                    .px_4()
                    .py_4()
                    .text_sm()
                    .text_color(rgb(p.muted))
                    .child("Todavía no te conectaste a otros equipos. Escribí un ID arriba para empezar."),
            );
        } else {
            let mut list = card(p).flex().flex_col().p(px(4.));
            for (idx, r, v) in recents {
                use crate::config::RecentTarget;
                let icon = match (&r.target, &v.device) {
                    (_, Some(d)) => crate::os_icons::device_os_icon(&d.icon_kind, &d.os_name, &d.kind),
                    (RecentTarget::Ssh { .. }, _) => Icon::new(IconName::SquareTerminal),
                    (RecentTarget::Rdp { .. }, _) => crate::os_icons::os_logo("windows"),
                    _ => crate::os_icons::device_os_icon("", "windows", "desktop"),
                };
                let dot_col = match v.online {
                    Some(true) => p.success,
                    Some(false) => p.faint,
                    None => p.border,
                };
                // Un servidor Linux abre SSH: no tiene «Solo ver». RDP directo solo se controla.
                let linux_server =
                    v.device.as_ref().is_some_and(|d| d.kind == "server" && !d.os_name.to_ascii_lowercase().starts_with("windows"));
                let can_view = !linux_server && matches!(r.target, RecentTarget::Device { .. } | RecentTarget::Code { .. });
                let can_files = !matches!(r.target, RecentTarget::Rdp { .. });
                let (t_open, t_ctl, t_view, t_files) = (r.target.clone(), r.target.clone(), r.target.clone(), r.target);
                let (l_open, l_ctl, l_view, l_files) = (v.label.clone(), v.label.clone(), v.label.clone(), v.label.clone());
                let gname = SharedString::from(format!("tile-{idx}"));
                list = list.child(
                    div()
                        .id(SharedString::from(format!("recent-tile-{idx}")))
                        .group(gname.clone())
                        .relative()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .h(px(48.))
                        .px(px(10.))
                        .rounded(px(10.))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(p.raised)))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_recent(t_open.clone(), l_open.clone(), window, cx);
                        }))
                        .child(os_tile(icon, 32., false, p))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(1.))
                                .child(div().text_sm().font_semibold().truncate().child(v.label.clone()))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .text_xs()
                                        .text_color(rgb(p.muted))
                                        .child(dot(dot_col))
                                        .child(div().font_family(MONO).child(v.detail.clone()))
                                        .child(div().truncate().text_color(rgb(p.faint)).child(format!("· {}", fmt_elapsed(now - v.at)))),
                                ),
                        )
                        .child(
                            // Acciones flotantes: no ocupan lugar cuando están ocultas.
                            div()
                                .absolute()
                                .right(px(8.))
                                .top(px(10.))
                                .flex()
                                .gap(px(2.))
                                .rounded(px(8.))
                                .bg(rgb(p.raised))
                                .opacity(0.)
                                .group_hover(gname, |s| s.opacity(1.))
                                .child(
                                    icon_btn_sm(SharedString::from(format!("rt-ctl-{idx}")), IconName::MousePointer2, "Controlar", false, p)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.open_recent(t_ctl.clone(), l_ctl.clone(), window, cx);
                                        })),
                                )
                                .children(can_view.then(|| {
                                    icon_btn_sm(SharedString::from(format!("rt-view-{idx}")), IconName::Eye, "Solo ver", false, p)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.view_recent(t_view.clone(), l_view.clone(), window, cx);
                                        }))
                                }))
                                .children(can_files.then(|| {
                                    icon_btn_sm(SharedString::from(format!("rt-files-{idx}")), IconName::FolderUp, "Archivos", false, p)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.open_recent_files(t_files.clone(), l_files.clone(), window, cx);
                                        }))
                                })),
                        ),
                );
            }
            recent_col = recent_col.child(list);
        }

        // --- Sesiones activas (siempre visible, con estado vacío) ---
        let live_server: Vec<_> = self
            .sessions
            .iter()
            .filter(|s| session_is_live(&s.status))
            .take(4)
            .cloned()
            .collect();
        let live_count = live_server.len() + usize::from(self.active_viewer_count > 0) + self.active_tunnels.len();
        let mut sess_col = div()
            .w(px(if narrow { 230. } else { 360. }))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(px(28.))
                    .child(section_head(IconName::Radio, "Sesiones activas", p))
                    .when(live_count > 0, |d| d.child(tag(live_count.to_string(), p))),
            );
        let mut sess_list = card(p).flex().flex_col().p(px(4.));
        if live_count == 0 {
            sess_list = sess_list.child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px(px(10.))
                    .py(px(14.))
                    .text_sm()
                    .text_color(rgb(p.muted))
                    .child(Icon::new(IconName::CircleDashed).size(px(18.)).text_color(rgb(p.faint)))
                    .child("Sin sesiones en curso"),
            );
        }
        if self.active_viewer_count > 0 {
            sess_list = sess_list.child(
                div()
                    .id("hs-open-viewers")
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(44.))
                    .px(px(10.))
                    .rounded(px(10.))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(p.raised)))
                    .tooltip(tip("Traer las conexiones al frente"))
                    .on_click(cx.listener(|this, _, _, cx| this.focus_viewers(cx)))
                    .child(dot(p.success))
                    .child(div().flex_1().min_w_0().truncate().text_sm().font_semibold().child(format!(
                        "{} {} en este equipo",
                        self.active_viewer_count,
                        if self.active_viewer_count == 1 { "visor abierto" } else { "visores abiertos" },
                    )))
                    .child(Icon::new(IconName::AppWindow).size(px(15.)).text_color(rgb(p.muted))),
            );
        }
        for t in self.active_tunnels.clone() {
            let tid = t.id;
            let url = t.local_url();
            let url_cp = url.clone();
            let scheme = t.scheme.clone();
            sess_list = sess_list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(44.))
                    .px(px(10.))
                    .child(Icon::new(IconName::Globe).size(px(15.)).text_color(rgb(p.accent)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .text_sm()
                                    .font_semibold()
                                    .child(format!("{} · {}", t.device_name, t.service_name)),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .font_family(MONO)
                                    .text_xs()
                                    .text_color(rgb(p.muted))
                                    .child(format!("127.0.0.1:{}", t.local_port)),
                            ),
                    )
                    .when(scheme != "tcp", |d| {
                        let u = url.clone();
                        d.child(
                            icon_btn_sm(SharedString::from(format!("hs-tun-open-{tid}")), IconName::ExternalLink, "Abrir popup", false, p)
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    crate::service_proxy::open_web_popup(&u, cx);
                                })),
                        )
                    })
                    .child(
                        icon_btn_sm(SharedString::from(format!("hs-tun-copy-{tid}")), IconName::Copy, "Copiar URL", false, p)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(url_cp.clone()));
                                this.connect_status = format!("URL copiada: {url_cp}");
                                cx.notify();
                            })),
                    )
                    .child(
                        icon_btn_sm(SharedString::from(format!("hs-tun-stop-{tid}")), IconName::Square, "Cerrar túnel", false, p)
                            .on_click(cx.listener(move |this, _, _, cx| this.close_service_tunnel(tid, cx))),
                    ),
            );
        }
        for s in live_server {
            let sid = s.id;
            let dev_name = self
                .devices
                .iter()
                .find(|d| d.id == s.device_id)
                .map(|d| d.hostname.clone())
                .unwrap_or_else(|| format!("Sesión {}", &sid.to_string()[..8]));
            sess_list = sess_list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(44.))
                    .px(px(10.))
                    .child(dot(p.success))
                    .child(div().flex_1().min_w_0().truncate().text_sm().font_semibold().child(dev_name))
                    .child(
                        div()
                            .font_family(MONO)
                            .text_xs()
                            .text_color(rgb(p.muted))
                            .child(session_start_label(s.created_at.with_timezone(&chrono::Local), chrono::Local::now())),
                    )
                    .child(
                        Icon::new(if s.allow_control { IconName::MousePointer2 } else { IconName::Eye })
                            .size(px(14.))
                            .text_color(rgb(p.muted)),
                    )
                    .child(
                        icon_btn_sm(SharedString::from(format!("hs-term-{sid}")), IconName::Square, "Terminar sesión", false, p)
                            .on_click(cx.listener(move |this, _, _, cx| this.terminate_server_session(sid, cx))),
                    ),
            );
        }
        sess_col = sess_col.child(sess_list);

        root = root.child(div().mt_1().flex().items_start().gap_4().child(recent_col).child(sess_col));
        root
    }

    /// Aviso flotante abajo a la derecha cuando alguien controla este equipo.
    pub fn render_incoming_banner(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let inc = self.incoming_control.clone()?;
        Some(
            div()
                .absolute()
                .right(px(16.))
                .bottom(px(16.))
                .flex()
                .items_center()
                .gap_3()
                .pl(px(14.))
                .pr(px(10.))
                .py(px(10.))
                .rounded(px(12.))
                .bg(rgb(p.text))
                .text_color(rgb(p.canvas))
                .shadow_lg()
                .text_sm()
                .child(Icon::new(if inc.allow_control { IconName::MousePointer2 } else { IconName::Eye }).size(px(17.)))
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .child(div().font_semibold().child(inc.caller_name.clone()))
                        .child(if inc.allow_control {
                            "está controlando este equipo"
                        } else {
                            "está viendo este equipo"
                        }),
                )
                .child(
                    div()
                        .id("cut-incoming")
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .h(px(30.))
                        .px(px(10.))
                        .rounded(px(8.))
                        .cursor_pointer()
                        .bg(rgb(p.danger))
                        .text_color(rgb(0xFFFFFF))
                        .text_xs()
                        .font_semibold()
                        .child(Icon::new(IconName::Hand).size(px(15.)))
                        .child("Cortar")
                        .aria_label("Cortar el control remoto entrante")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let _ = inc.stop_tx.send(true);
                            this.incoming_control = None;
                            this.local_access_status = "Control remoto cortado localmente".into();
                            cx.notify();
                        })),
                ),
        )
    }

    // ------------------------------------------------------------------
    // Dispositivos
    // ------------------------------------------------------------------

    fn render_groups_column(&mut self, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let filter = self.devices_filter;
        let on_agenda = self.page == Page::Agenda;
        let fav_count = self.agenda.iter().filter(|a| a.is_favorite).count();
        let row = |id: SharedString, icon: IconName, text: String, count: String, on: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(9.))
                .h(px(34.))
                .px(px(10.))
                .rounded(px(8.))
                .border_1()
                .border_color(transparent_black())
                .cursor_pointer()
                .text_sm()
                .text_color(rgb(if on { p.text } else { p.muted }))
                .when(on, |d| d.bg(rgb(p.raised)).font_medium())
                .hover(|s| s.bg(rgb(p.raised)))
                .child(Icon::new(icon).size(px(16.)))
                .child(div().flex_1().min_w_0().truncate().child(text))
                .child(div().text_xs().text_color(rgb(p.faint)).child(count))
        };
        let sec = |text: &'static str, btn: Option<Stateful<Div>>| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .px(px(10.))
                .pt(px(14.))
                .pb(px(6.))
                .text_xs()
                .text_color(rgb(p.faint))
                .child(text.to_uppercase())
                .when_some(btn, |d, b| d.child(b))
        };

        // Barra de herramientas arriba de todos los grupos.
        let ctx_group = match filter {
            DevFilter::Group(g) => Some(g),
            _ => None,
        };
        let toolbar = div()
            .flex()
            .items_center()
            .gap(px(2.))
            .pb(px(8.))
            .mb(px(6.))
            .border_b_1()
            .border_color(rgb(p.border))
            .child(add_btn("grp-tb-add", p).on_click(cx.listener(move |this, _, _, cx| {
                this.open_add_hub(ctx_group, cx);
            })))
            .child(
                icon_btn_sm("grp-tb-folder", IconName::FolderPlus, "Nuevo grupo", false, p).on_click(cx.listener(
                    |this, _, window, cx| {
                        if this.auth.is_none() {
                            this.login_open = true;
                            cx.notify();
                        } else {
                            this.open_create_group_modal(window, cx);
                        }
                    },
                )),
            )
            .child(
                icon_btn_sm("grp-tb-user", IconName::UserPlus, "Agregar usuario", false, p).on_click(cx.listener(
                    move |this, _, window, cx| {
                        if this.auth.is_none() {
                            this.login_open = true;
                            cx.notify();
                        } else {
                            this.open_add_contact_modal(ctx_group, window, cx);
                        }
                    },
                )),
            )
            .child(div().flex_1())
            .child(
                icon_btn_sm("grp-tb-refresh", IconName::RefreshCw, "Actualizar", false, p).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.load_devices(cx);
                        this.load_agenda_groups(cx);
                    },
                )),
            )
            .child(
                icon_btn_sm("grp-tb-tree", IconName::FolderTree, "Vista árbol", false, p).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.cfg.devices_tree = true;
                        this.devices_filter = DevFilter::All;
                        let _ = this.cfg.save(&this.config_path);
                        this.go(Page::Devices, cx);
                    },
                )),
            );

        let mut col = div()
            .id("groups-col")
            .flex()
            .flex_col()
            .flex_none()
            .w(px(self.groups_col_w()))
            .h_full()
            .px(px(10.))
            .py(px(6.))
            .border_r_1()
            .border_color(rgb(p.border))
            .overflow_y_scrollbar()
            .child(toolbar)
            .child(
                row("grp-all".into(), IconName::Layers, "Todos".into(), self.devices.len().to_string(), !on_agenda && filter == DevFilter::All)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.devices_filter = DevFilter::All;
                        this.go(Page::Devices, cx);
                    })),
            )
            .child(
                row("grp-fav".into(), IconName::Star, "Favoritos".into(), fav_count.to_string(), !on_agenda && filter == DevFilter::Favorites)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.devices_filter = DevFilter::Favorites;
                        this.go(Page::Devices, cx);
                    })),
            )
            .child(
                row(
                    "grp-recent".into(),
                    IconName::RotateCcwClock,
                    "Recientes".into(),
                    self.recent_items().len().to_string(),
                    !on_agenda && filter == DevFilter::Recent,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.devices_filter = DevFilter::Recent;
                    this.go(Page::Devices, cx);
                })),
            );

        // Grupos: primero «Mis Dispositivos» (los que no tienen grupo), después los míos
        // y al final los compartidos conmigo (arrastrándolos se cambia el orden).
        col = col.child(sec("Grupos", None));
        let ungrouped = self.ungrouped_count();
        let on_mine = !on_agenda && filter == DevFilter::Ungrouped;
        col = col.child(
            my_devices_row("grp-mine", ungrouped, on_mine, p)
                .drag_over::<DevDrag>(move |s, _, _, _| s.bg(rgb(p.active)).border_color(rgb(MY_DEVICES_COLOR)))
                .on_drop(cx.listener(|this, d: &DevDrag, _, cx| {
                    this.move_device_to_group(d.device_id, None, cx);
                }))
                .drag_over::<crate::device_menu::DirectDrag>(move |s, _, _, _| s.bg(rgb(p.active)).border_color(rgb(MY_DEVICES_COLOR)))
                .on_drop(cx.listener(|this, d: &crate::device_menu::DirectDrag, _, cx| {
                    this.move_direct_to_group(d.kind, d.id, Some(crate::device_menu::MY_DEVICES_GROUP), cx);
                }))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.devices_filter = DevFilter::Ungrouped;
                    this.go(Page::Devices, cx);
                })),
        );

        let mut groups = self.groups.clone();
        self.sort_groups(&mut groups);
        let (mine, shared): (Vec<_>, Vec<_>) = groups.into_iter().partition(|g| self.group_is_mine(g));
        let group_row = |this: &mut Self, g: crate::DeviceGroupDto, index: usize, icon: IconName, cx: &mut Context<Self>| {
            let gid = g.id;
            let gname = g.name.clone();
            let perm = g.my_permission.clone();
            let writable = perm != "read_only";
            let on = !on_agenda && filter == DevFilter::Group(gid);
            let color = this.group_color(gid, p);
            let shared = !g.shares.is_empty() || !this.group_is_mine(&g);
            let count = this.devices.iter().filter(|d| d.group_id == Some(gid)).count();
            let base = row(SharedString::from(format!("grp-{gid}")), icon, g.name.clone(), count.to_string(), on);
            this.group_reorderable(base, &g, index, 10., p, cx)
                .relative()
                .child(div().absolute().left(px(10.)).top(px(8.)).size(px(16.)).text_color(rgb(color)).child(Icon::new(icon).size(px(16.))))
                .when(shared, |d| d.child(div().absolute().right(px(28.)).top(px(9.)).text_color(rgb(p.accent)).child(Icon::new(IconName::Cloud).size(px(13.)))))
                .when(writable, |d| {
                    d.drag_over::<DevDrag>(move |s, _, _, _| s.bg(rgb(p.active)).border_color(rgb(p.accent)))
                        .on_drop(cx.listener(move |this, dr: &DevDrag, _, cx| {
                            this.move_device_to_group(dr.device_id, Some(gid), cx);
                        }))
                })
                .drag_over::<crate::device_menu::DirectDrag>(move |s, _, _, _| s.bg(rgb(p.active)).border_color(rgb(p.accent)))
                .on_drop(cx.listener(move |this, dr: &crate::device_menu::DirectDrag, _, cx| {
                    this.move_direct_to_group(dr.kind, dr.id, Some(gid), cx);
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.devices_filter = DevFilter::Group(gid);
                    this.go(Page::Devices, cx);
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        this.dev_ctx_menu = None;
                        this.grp_ctx_menu = Some(crate::GroupContextMenu {
                            pos: ev.position,
                            group_id: gid,
                            group_name: gname.clone(),
                            my_permission: perm.clone(),
                        });
                        cx.notify();
                    }),
                )
        };
        for (i, g) in mine.into_iter().enumerate() {
            let r = group_row(self, g, i, IconName::Folder, cx);
            col = col.child(r);
        }

        col = col.child(sec("Compartidos conmigo", None));
        if shared.is_empty() {
            col = col.child(
                div()
                    .px(px(10.))
                    .py_1()
                    .text_xs()
                    .text_color(rgb(p.faint))
                    .child("Nadie compartió grupos con vos."),
            );
        }
        for (i, g) in shared.into_iter().enumerate() {
            let r = group_row(self, g, i, IconName::Users, cx);
            col = col.child(r);
        }

        // SSH y RDP (sin agente, guardadas en esta PC): carpetas como las demás; la lista
        // de la derecha muestra sus conexiones.
        col = col.child(sec("Conexiones", None));
        for (is_ssh, n) in [(true, self.cfg.direct_ssh.len()), (false, self.cfg.direct_rdp.len())] {
            let (id, icon, text, f, tip_add) = if is_ssh {
                ("grp-ssh", IconName::SquareTerminal, "SSH", DevFilter::Ssh, "Nueva conexión SSH")
            } else {
                ("grp-rdp", IconName::AppWindow, "RDP", DevFilter::Rdp, "Nueva conexión RDP")
            };
            col = col.child(
                row(id.into(), icon, text.into(), n.to_string(), !on_agenda && filter == f)
                    .child(
                        icon_btn_sm(SharedString::from(format!("{id}-add")), IconName::Plus, tip_add, false, p).on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                if is_ssh {
                                    this.open_direct_ssh_dialog(None, window, cx);
                                } else {
                                    this.open_direct_rdp_dialog(None, window, cx);
                                }
                            },
                        )),
                    )
                    .drag_over::<crate::device_menu::DirectDrag>(move |s, _, _, _| s.bg(rgb(p.active)).border_color(rgb(p.accent)))
                    .on_drop(cx.listener(|this, d: &crate::device_menu::DirectDrag, _, cx| {
                        // Soltar acá una conexión la devuelve a su carpeta de tipo.
                        this.move_direct_to_group(d.kind, d.id, None, cx);
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.devices_filter = f;
                        this.go(Page::Devices, cx);
                    })),
            );
        }

        col = col
            .child(sec("Contactos", None))
            .child(
                row(
                    "grp-agenda".into(),
                    IconName::BookUser,
                    "Ordenadores y contactos".into(),
                    self.agenda.len().to_string(),
                    on_agenda,
                )
                .on_click(cx.listener(|this, _, _, cx| this.go(Page::Agenda, cx))),
            );
        for a in self.agenda.iter().filter(|a| !a.contact_name.trim().is_empty()).take(6).cloned().collect::<Vec<_>>() {
            let online = a.device_status.as_deref().is_some_and(|s| s.to_lowercase().contains("online"));
            let did = a.device_id;
            col = col.child(
                div()
                    .id(SharedString::from(format!("grp-contact-{}", a.id)))
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .h(px(32.))
                    .px(px(10.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .text_sm()
                    .text_color(rgb(p.muted))
                    .hover(|s| s.bg(rgb(p.raised)))
                    .child(Icon::new(IconName::UserRound).size(px(16.)))
                    .child(div().flex_1().min_w_0().truncate().child(a.contact_name.clone()))
                    .child(dot(if online { p.success } else { p.faint }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(did) = did {
                            this.selected_device_id = Some(did);
                            this.devices_filter = DevFilter::All;
                            this.go(Page::Devices, cx);
                        } else {
                            this.go(Page::Agenda, cx);
                        }
                    })),
            );
        }
        div().h_full().flex_none().child(col)
    }

    pub fn render_devices_v2(&mut self, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let tree_mode = self.cfg.devices_tree && self.page == Page::Devices && self.auth.is_some();
        let groups_col = (!tree_mode).then(|| self.render_groups_column(cx));

        let content: AnyElement = if tree_mode {
            self.render_device_tree(cx).into_any_element()
        } else if self.page == Page::Agenda {
            div()
                .id("agenda-scroll")
                .flex_1()
                .min_w_0()
                .h_full()
                .px(px(20.))
                .py_2()
                .overflow_y_scrollbar()
                .child(self.render_agenda(cx))
                .into_any_element()
        } else if self.auth.is_none() && self.devices_filter != DevFilter::Recent {
            div()
                .flex_1()
                .min_w_0()
                .px(px(20.))
                .py_2()
                .child(self.auth_required_panel("Dispositivos", p, cx))
                .into_any_element()
        } else {
            self.render_device_list(cx).into_any_element()
        };

        let drawer = if self.page == Page::Devices {
            self.render_device_drawer(cx)
        } else {
            None
        };

        div()
            .flex()
            .size_full()
            .min_h_0()
            .relative()
            .on_drag_move::<crate::group_order::ColResize>(cx.listener(Self::groups_col_dragged))
            .capture_any_mouse_up(cx.listener(Self::groups_col_released))
            .children(groups_col)
            .child(content)
            // Encima de la lista: si no, sus filas se quedan con el arrastre del borde.
            .when(!tree_mode, |d| d.child(self.groups_col_handle(p, cx)))
            .when_some(drawer, |d, dr| d.child(dr))
            // Resultado de «Actualizar» desde la lista de equipos.
            // Queda hasta que cada equipo vuelve con la versión nueva (o se cierra con la X).
            .when(self.page == Page::Devices && (!self.update_notice.is_empty() || !self.upd_watch.is_empty()), |d| {
                let watch = self.render_update_watch(p);
                let notice = (!self.update_notice.is_empty()).then(|| {
                    div().text_xs().text_color(rgb(p.text)).child(self.update_notice.clone())
                });
                d.child(
                    div().absolute().bottom(px(16.)).left_0().right_0().flex().justify_center().child(
                        card(p)
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_3()
                            .py_2()
                            .max_w(px(640.))
                            .child(Icon::new(IconName::ArrowDownToLine).size(px(16.)).text_color(rgb(p.accent)))
                            .child(div().flex_1().min_w_0().flex().flex_col().gap_1().children(watch).children(notice))
                            .child(icon_btn_sm("dev-upd-dismiss", IconName::X, "Cerrar", false, p).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.update_notice.clear();
                                    this.upd_watch.clear();
                                    cx.notify();
                                },
                            ))),
                    ),
                )
            })
    }

    /// Mide el ancho de la lista o del árbol; si cambió, se dibuja de nuevo con las columnas
    /// que entren.
    fn width_probe(&self) -> impl IntoElement {
        let wcell = self.dev_tree_w.clone();
        canvas(
            move |b, window, _| {
                let w = f32::from(b.size.width);
                if (w - wcell.get()).abs() > 1. {
                    wcell.set(w);
                    window.on_next_frame(|w, _| w.refresh());
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    fn render_device_list(&mut self, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let now = now_unix();
        let filter = self.devices_filter;
        // El detalle del equipo flota encima: la tabla conserva todas sus columnas. Solo si la
        // lista quedó angosta (ventana chica o columna izquierda ancha) salen Grupo, Versión y
        // CPU, para que el nombre del equipo se lea.
        let list_w = self.dev_tree_w.get();
        let compact = list_w > 0. && list_w < LIST_FULL_W;

        let mut list = div().flex().flex_col().flex_1().min_w_0().h_full();

        // Barra de herramientas
        list = list.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px(px(20.))
                .pt_1()
                .pb(px(10.))
                .child(div().text_sm().font_semibold().child(match filter {
                    DevFilter::All => "Todos los equipos".to_string(),
                    DevFilter::Favorites => "Favoritos".to_string(),
                    DevFilter::Recent => "Conexiones recientes".to_string(),
                    DevFilter::Ssh => "SSH".to_string(),
                    DevFilter::Rdp => "RDP".to_string(),
                    DevFilter::Ungrouped => MY_DEVICES.to_string(),
                    DevFilter::Group(gid) => self
                        .groups
                        .iter()
                        .find(|g| g.id == gid)
                        .map(|g| g.name.clone())
                        .unwrap_or_else(|| "Grupo".into()),
                }))
                .child(div().flex_1())
                .when(self.auth.is_some(), |d| {
                    d.child(
                        icon_btn_sm("dev-assign", IconName::Hash, "Asignar equipo por ID o email", self.show_add_device_form, p)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_add_device_form = !this.show_add_device_form;
                                cx.notify();
                            })),
                    )
                    .child(
                        icon_btn_sm("dev-enroll", IconName::KeyRound, "Generar token de enrolamiento", false, p)
                            .on_click(cx.listener(|this, _, _, cx| this.create_enrollment(cx))),
                    )
                    .child(
                        icon_btn_sm("dev-refresh", IconName::RefreshCw, "Actualizar", false, p)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.load_devices(cx);
                                this.load_agenda_groups(cx);
                            })),
                    )
                    .child(
                        icon_btn_sm("dev-tree", IconName::FolderTree, "Vista árbol (carpetas y equipos)", false, p)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cfg.devices_tree = true;
                                let _ = this.cfg.save(&this.config_path);
                                cx.notify();
                            })),
                    )
                }),
        );

        if !self.active_tunnels.is_empty() {
            list = list.child(self.render_active_tunnels_bar(p, cx));
        }

        if !self.enroll_cmd_out.is_empty() {
            list = list.child(
                div().px(px(20.)).pb_3().child(
                    card(p)
                        .flex()
                        .items_center()
                        .gap_3()
                        .p_3()
                        .child(Icon::new(IconName::KeyRound).size(px(16.)).text_color(rgb(p.accent)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_family(MONO)
                                .text_xs()
                                .text_color(rgb(p.text))
                                .child(self.enroll_cmd_out.clone()),
                        )
                        .child(
                            icon_btn_sm("copy-enroll-cmd", IconName::Copy, "Copiar comando de enrolamiento", false, p)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(this.enroll_cmd_out.clone()));
                                    this.server_status = "Comando de enrolamiento copiado".into();
                                    cx.notify();
                                })),
                        ),
                ),
            );
        }

        if self.show_add_device_form && self.auth.is_some() {
            let group_idx = self.assign_group_idx;
            let gname = if group_idx == 0 {
                MY_DEVICES.to_string()
            } else {
                self.groups.get(group_idx - 1).map(|g| g.name.clone()).unwrap_or_else(|| "?".into())
            };
            let target = group_idx.checked_sub(1).and_then(|i| self.groups.get(i)).map(|g| g.id);
            let saved = if self.assign_email.read(cx).value().trim().is_empty() {
                self.saved_as(&self.assign_conn_id.read(cx).value())
            } else {
                None
            };
            let notice = saved.map(|s| self.render_saved_notice(s, target, p, cx));
            list = list.child(
                div().px(px(20.)).pb_3().child(
                    card(p)
                        .flex()
                        .flex_col()
                        .gap_2()
                        .p_3()
                        .child(label_row(IconName::Hash, "Registrar o asignar un equipo por ID de conexión o email", p))
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .child(Input::new(&self.assign_conn_id).flex_1())
                                .child(Input::new(&self.assign_email).flex_1())
                                .child(Input::new(&self.assign_alias).flex_1()),
                        )
                        .child(self.render_new_password(p, cx))
                        .children(notice)
                        .children(self.render_add_error(p))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    ghost_btn("cycle-assign-grp", Some(IconName::Folder), format!("Grupo: {gname}"), p)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            let total = this.groups.len() + 1;
                                            this.assign_group_idx = (this.assign_group_idx + 1) % total;
                                            cx.notify();
                                        })),
                                )
                                .child(div().flex_1())
                                .child(
                                    primary_btn("assign-dev-go", Some(IconName::Check), "Asignar", p)
                                        .on_click(cx.listener(|this, _, window, cx| this.assign_device(window, cx))),
                                ),
                        ),
                ),
            );
        }

        // Cabecera de tabla
        let head = |t: &'static str, w: Option<f32>| {
            let d = div().text_xs().font_medium().text_color(rgb(p.faint)).child(t);
            match w {
                Some(w) => d.w(px(w)).flex_none(),
                None => d.flex_1().min_w_0(),
            }
        };
        let mut table = div()
            .id("dev-table")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px(px(20.))
                    .py_2()
                    .border_b_1()
                    .border_color(rgb(p.border))
                    .child(head("Equipo", None))
                    .child(head("ID", Some(104.)))
                    .child(head("Estado", Some(104.)))
                    .when(!compact, |d| d.child(head("Grupo", Some(110.))).child(head("Versión", Some(92.))).child(head("CPU", Some(76.))))
                    .child(head("", Some(122.))),
            );

        if filter == DevFilter::Recent {
            let items = self.recent_items();
            if items.is_empty() {
                table = table.child(
                    div().px(px(20.)).py_4().text_sm().text_color(rgb(p.muted)).child("Sin conexiones recientes."),
                );
            }
            for (idx, r, v) in items {
                table = table.child(self.recent_row(idx, r, v, now, false, 0., p, cx));
            }
            return list.child(table);
        }

        let fav_ids: Vec<Uuid> = self.agenda.iter().filter(|a| a.is_favorite).filter_map(|a| a.device_id).collect();
        let devs: Vec<_> = self
            .devices
            .iter()
            .filter(|d| match filter {
                DevFilter::All | DevFilter::Recent => true,
                DevFilter::Favorites => fav_ids.contains(&d.id),
                DevFilter::Ungrouped => self.is_ungrouped(d),
                DevFilter::Group(gid) => d.group_id == Some(gid),
                DevFilter::Ssh | DevFilter::Rdp => false,
            })
            .cloned()
            .collect();
        // Conexiones directas (SSH / RDP de esta PC) que se pusieron en esta carpeta.
        let mut dirs: Vec<_> = self
            .direct_items()
            .into_iter()
            .filter(|it| match filter {
                DevFilter::All => true,
                DevFilter::Ungrouped => it.group == Some(crate::device_menu::MY_DEVICES_GROUP),
                DevFilter::Group(gid) => it.group == Some(gid),
                DevFilter::Ssh => it.kind == crate::client_type::ClientType::Ssh,
                DevFilter::Rdp => it.kind == crate::client_type::ClientType::Rdp,
                DevFilter::Favorites | DevFilter::Recent => false,
            })
            .collect();
        dirs.sort_by_key(|it| it.title.to_lowercase());
        if devs.is_empty() && dirs.is_empty() {
            table = table.child(
                div()
                    .px(px(20.))
                    .py_4()
                    .text_sm()
                    .text_color(rgb(p.muted))
                    .child(match filter {
                        DevFilter::Favorites => "Marcá equipos como favoritos desde su menú para verlos acá.",
                        DevFilter::Group(_) => "Este grupo todavía no tiene equipos. Arrastrá uno acá.",
                        DevFilter::Ungrouped => "Acá aparecen los equipos que no están en ningún grupo.",
                        DevFilter::Ssh => "Servidores sin agente: usá + para agregar uno con host, usuario y contraseña.",
                        DevFilter::Rdp => "Windows sin agente: usá + para agregar uno con Escritorio remoto.",
                        _ => "Todavía no hay equipos. Usá + para agregar uno o conectate por ID.",
                    }),
            );
        }
        let rmm_dev = self.devices.get(self.rmm_device_idx).map(|d| d.id);
        let cpu_now = self
            .rmm_hw_snapshot
            .as_ref()
            .and_then(|hw| hw.get("cpu"))
            .and_then(|c| c.get("load_pct"))
            .and_then(|v| v.as_f64());
        for d in devs {
            let did = d.id;
            let online = d.status.to_lowercase().contains("online");
            let is_sel = self.selected_device_id == Some(did)
                || self.dev_ctx_menu.as_ref().is_some_and(|m| m.device_id == Some(did));
            let ag = self.agenda.iter().find(|a| a.device_id == Some(did)).cloned();
            let aid = ag.as_ref().map(|a| a.id);
            let label = ag.as_ref().map(|a| a.alias.clone()).filter(|s| !s.is_empty()).unwrap_or_else(|| d.hostname.clone());
            let owner = d
                .owner_email
                .clone()
                .filter(|e| !e.trim().is_empty())
                .or_else(|| ag.as_ref().map(|a| a.contact_name.clone()).filter(|s| !s.is_empty()))
                .unwrap_or_else(|| format!("{} · {}", d.os_name, d.os_arch));
            let gname_tag = d
                .group_id
                .and_then(|g| self.groups.iter().find(|x| x.id == g))
                .map(|g| g.name.clone());
            let (seen_col, seen) = self.device_state(&d, p);
            let cpu = if rmm_dev == Some(did) && online { cpu_now } else { None };
            let is_local = self.is_local_device(&d);
            let rowg = SharedString::from(format!("drow-{did}"));
            let (h1, h2, h3, h4, h5) = (label.clone(), label.clone(), label.clone(), label.clone(), label.clone());
            let code1 = d.public_code.clone();
            let code2 = d.public_code.clone();
            let drag = DevDrag { device_id: did, label: label.clone(), online, p };
            let version = self.render_device_version(&d, "dl", p, cx);
            table = table.child(
                div()
                    .id(SharedString::from(format!("row-dev-{did}")))
                    .on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()))
                    .group(rowg.clone())
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(px(52.))
                    .px(px(20.))
                    .border_b_1()
                    .border_color(rgb(p.border))
                    .cursor_pointer()
                    .when(is_sel, |s| s.bg(rgb(p.active)))
                    .when(!is_sel, |s| s.hover(|s| s.bg(rgb(p.raised))))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected_device_id = Some(did);
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            this.grp_ctx_menu = None;
                            this.dev_ctx_menu = Some(crate::DeviceContextMenu {
                                pos: ev.position,
                                device_id: Some(did),
                                agenda_id: aid,
                                history_idx: None,
                                hostname: h1.clone(),
                                connection_id: code1.clone(),
                                submenu: None,
                                direct: None,
                            });
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(os_tile_c(crate::os_icons::device_os_icon(&d.icon_kind, &d.os_name, &d.kind), 30., false, &d.accent_color, p))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.))
                                            .min_w_0()
                                            .child(div().text_sm().font_semibold().truncate().child(label.clone()))
                                            .when(is_local, |d| d.child(local_badge(p))),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(5.))
                                            .min_w_0()
                                            .child(
                                                Icon::new(crate::client_type::ClientType::of_device(&d).icon())
                                                    .size(px(11.))
                                                    .text_color(rgb(crate::client_type::ClientType::of_device(&d).color(p))),
                                            )
                                            .child(div().text_xs().text_color(rgb(p.muted)).truncate().child(owner)),
                                    ),
                            ),
                    )
                    .child(div().w(px(104.)).flex_none().font_family(MONO).text_sm().child(group_id(&d.public_code)))
                    .child(
                        div()
                            .w(px(104.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_sm()
                            .child(dot(seen_col))
                            .child(div().truncate().child(seen)),
                    )
                    .when(!compact, |r| r.child(
                        div()
                            .w(px(110.))
                            .flex_none()
                            .min_w_0()
                            .when_some(gname_tag, |x, g| x.child(tag(g, p)))
                            .when(d.group_id.is_none(), |x| x.child(div().text_color(rgb(p.faint)).child("—"))),
                    ).child(div().w(px(92.)).flex_none().child(version)).child(
                        div()
                            .w(px(76.))
                            .flex_none()
                            .when_some(cpu, |x, c| x.child(mini_bar(c as f32, p)))
                            .when(cpu.is_none(), |x| x.child(div().text_color(rgb(p.faint)).child("—"))),
                    ))
                    .child(
                        div()
                            .w(px(150.))
                            .flex_none()
                            .flex()
                            .justify_end()
                            .gap(px(2.))
                            .when(!is_sel, |x| x.opacity(0.).group_hover(rowg, |s| s.opacity(1.)))
                            .when(online, |x| {
                                x.child(
                                    icon_btn_sm(SharedString::from(format!("dev-ctrl-{did}")), IconName::MousePointer2, "Controlar", false, p)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.start_managed_session(did, None, true, h2.clone(), cx);
                                        })),
                                )
                                .child(
                                    icon_btn_sm(SharedString::from(format!("dev-view-{did}")), IconName::Eye, "Solo ver", false, p)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.start_managed_session(did, None, false, h3.clone(), cx);
                                        })),
                                )
                                .child(
                                    icon_btn_sm(SharedString::from(format!("dev-files-{did}")), IconName::FolderUp, "Archivos", false, p)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.start_managed_session_with_panel(did, None, true, h4.clone(), Some("files"), cx);
                                        })),
                                )
                                .child(
                                    icon_btn_sm(SharedString::from(format!("dev-svc-{did}")), IconName::Globe, "Servicios web / proxy", false, p)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.open_service_popup_for_device(did, window, cx);
                                        })),
                                )
                            })
                            .when(!online, |x| {
                                x.child(
                                    icon_btn_sm(SharedString::from(format!("dev-wol-{did}")), IconName::Power, "Encender (Wake-on-LAN)", false, p)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.trigger_wol(did, h5.clone(), cx);
                                        })),
                                )
                            })
                            .child(
                                icon_btn_sm(
                                    SharedString::from(format!("dev-menu-{did}")),
                                    IconName::Ellipsis,
                                    "Más: propiedades, mover, compartir, eliminar",
                                    false,
                                    p,
                                )
                                .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.selected_device_id = Some(did);
                                    this.grp_ctx_menu = None;
                                    this.dev_ctx_menu = Some(crate::DeviceContextMenu {
                                        pos: ev.position(),
                                        device_id: Some(did),
                                        agenda_id: aid,
                                        history_idx: None,
                                        hostname: label.clone(),
                                        connection_id: code2.clone(),
                                        submenu: None,
                                        direct: None,
                                    });
                                    cx.notify();
                                })),
                            ),
                    ),
            );
        }
        for it in dirs {
            table = table.child(self.direct_list_row(&it, compact, p, cx));
        }
        list.relative().child(table).child(self.width_probe())
    }

    fn render_device_drawer(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        let p = self.palette();
        let d = self
            .selected_device_id
            .and_then(|sid| self.devices.iter().find(|d| d.id == sid).cloned())?;
        let did = d.id;
        let online = d.status.to_lowercase().contains("online");
        let ag = self.agenda.iter().find(|a| a.device_id == Some(did)).cloned();
        let aid = ag.as_ref().map(|a| a.id);
        let label = ag.as_ref().map(|a| a.alias.clone()).filter(|s| !s.is_empty()).unwrap_or_else(|| d.hostname.clone());
        let tab = self.drawer_tab;
        let rmm_is_this = self.devices.get(self.rmm_device_idx).map(|x| x.id) == Some(did);

        let tabs: [(&'static str, IconName, &'static str); 9] = [
            ("general", IconName::Info, "General"),
            ("hardware", IconName::Cpu, "Hardware"),
            ("metrics", IconName::Activity, "Rendimiento"),
            ("inventory", IconName::Package, "Software"),
            ("services", IconName::Cog, "Servicios"),
            ("terminal", IconName::SquareTerminal, "Terminal"),
            ("history", IconName::RotateCcwClock, "Historial y eventos"),
            ("notes", IconName::StickyNote, "Notas"),
            ("ai", IconName::Sparkles, "Diagnóstico IA"),
        ];

        let mut body = div()
            .id("drawer-body")
            .flex()
            .flex_col()
            .gap(px(14.))
            .flex_1()
            .min_h_0()
            .px(px(18.))
            .py(px(16.))
            .overflow_y_scrollbar();

        let kv = |k: &'static str, v: String| {
            div()
                .flex()
                .gap(px(10.))
                .text_xs()
                .child(div().w(px(100.)).flex_none().text_color(rgb(p.muted)).child(k))
                .child(div().flex_1().min_w_0().text_color(rgb(p.text)).child(v))
        };

        match tab {
            "general" => {
                body = body
                    .child(kv("Sistema", format!("{} ({})", d.os_name, d.os_arch)))
                    .child(kv("Tipo", crate::client_type::ClientType::of_device(&d).label().to_string()))
                    .child(kv(
                        "Propietario",
                        d.owner_email.clone().filter(|e| !e.is_empty()).unwrap_or_else(|| "Sin asignar".into()),
                    ))
                    .child(kv("IP local", if d.lan_ips.is_empty() { "—".into() } else { d.lan_ips.join(", ") }))
                    .child(kv("MAC", if d.mac_addresses.is_empty() { "—".into() } else { d.mac_addresses.join(", ") }))
                    .child(kv(
                        "Grupo",
                        d.group_id
                            .and_then(|g| self.groups.iter().find(|x| x.id == g))
                            .map(|g| g.name.clone())
                            .unwrap_or_else(|| "Sin grupo".into()),
                    ))
                    .child(kv("Pantalla", format!("{}×{}", d.screen_width, d.screen_height)))
                    .child(kv("Agente", d.agent_version.clone()))
                    .child(kv("Acceso fácil", if d.has_personal_password { "Sí".into() } else { "No".into() }))
                    .when_some(ag.clone(), |b, a| {
                        b.when(!a.client_company.is_empty(), |b| b.child(kv("Empresa", a.client_company.clone())))
                            .when(!a.notes.is_empty(), |b| b.child(kv("Notas", a.notes.clone())))
                    });
                if rmm_is_this {
                    if let Some(hw) = self.rmm_hw_snapshot.clone() {
                        let f = |k: &str| hw.get(k).and_then(|x| x.get("load_pct")).and_then(|v| v.as_f64());
                        if let Some(c) = f("cpu") {
                            body = body.child(meter("CPU", c as f32, p));
                        }
                        if let Some(r) = f("ram") {
                            body = body.child(meter("RAM", r as f32, p));
                        }
                    }
                }
            }
            "hardware" | "metrics" | "inventory" | "services" => {
                let kind = match tab {
                    "hardware" => "resources",
                    "inventory" => "software",
                    "services" => "services_full",
                    other => other,
                };
                let has_data = rmm_is_this
                    && self.rmm_diag_device == Some(did)
                    && self.rmm_diag_kind == kind
                    && self.rmm_diag_value.is_some();
                let loading = rmm_is_this
                    && self.rmm_diag_device == Some(did)
                    && self.rmm_diag_kind == kind
                    && self.rmm_diag_value.is_none();
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(rgb(p.muted))
                                .child(if loading {
                                    "Consultando el equipo…"
                                } else if !online {
                                    "Equipo desconectado"
                                } else if has_data {
                                    "Datos en vivo del equipo"
                                } else {
                                    "Consultá el equipo para ver los datos"
                                }),
                        )
                        .child(
                            icon_btn_sm(
                                SharedString::from(format!("drawer-run-{tab}")),
                                IconName::RefreshCw,
                                "Consultar ahora",
                                false,
                                p,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(idx) = this.devices.iter().position(|x| x.id == did) {
                                    this.rmm_device_idx = idx;
                                }
                                this.run_rmm_diagnostic(did, kind, cx);
                            })),
                        ),
                );
                if tab == "hardware" {
                    if rmm_is_this {
                        if let Some(hw) = self.rmm_hw_snapshot.clone() {
                            body = body.child(render_hardware_resources(&hw, p));
                        }
                    }
                } else if has_data {
                    let v = self.rmm_diag_value.clone().unwrap_or_default();
                    let filter = self.rmm_list_filter.read(cx).value().to_string();
                    if tab != "metrics" {
                        body = body.child(Input::new(&self.rmm_list_filter).prefix(Icon::new(IconName::Search).size(px(14.))));
                    }
                    match tab {
                        "metrics" => body = body.child(crate::rmm_views::render_metrics(&v, p)),
                        "inventory" => body = body.child(crate::rmm_views::render_software(&v, &filter, p)),
                        _ => {
                            use crate::rmm_views::SvcFilter;
                            let sf = self.rmm_svc_filter;
                            let (list, counts) = crate::rmm_views::render_services(&v, &filter, sf, p);
                            if !counts.is_empty() {
                                let mut chips = div().flex().flex_wrap().gap(px(6.));
                                for (f, n) in counts {
                                    let (icon, name) = match f {
                                        SvcFilter::All => (IconName::List, "Todos"),
                                        SvcFilter::Running => (IconName::CirclePlay, "En ejecución"),
                                        SvcFilter::Stopped => (IconName::CircleStop, "Detenidos"),
                                        SvcFilter::Issues => (IconName::TriangleAlert, "Con problemas"),
                                    };
                                    let on = f == sf;
                                    chips = chips.child(
                                        div()
                                            .id(SharedString::from(format!("svc-f-{name}")))
                                            .flex()
                                            .items_center()
                                            .gap(px(5.))
                                            .px(px(8.))
                                            .py(px(4.))
                                            .rounded_full()
                                            .cursor_pointer()
                                            .text_xs()
                                            .border_1()
                                            .border_color(rgb(if on { p.accent } else { p.border }))
                                            .bg(rgb(if on { p.active } else { p.raised }))
                                            .text_color(rgb(if on { p.text } else { p.muted }))
                                            .tooltip(tip(name))
                                            .child(Icon::new(icon).size(px(13.)))
                                            .child(n.to_string())
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.rmm_svc_filter = f;
                                                cx.notify();
                                            })),
                                    );
                                }
                                body = body.child(chips);
                            }
                            body = body.child(list);
                        }
                    }
                }
            }
            "terminal" => {
                let target_linux = crate::uses_bash_shell(&d.os_name, &d.kind);
                let active_shell = if target_linux {
                    "bash"
                } else if self.rmm_shell == "bash" {
                    "powershell"
                } else {
                    self.rmm_shell.as_str()
                };
                body = body
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(if target_linux {
                                seg(p).child(seg_btn(
                                    "drawer-shell-bash",
                                    IconName::SquareTerminal,
                                    "Bash",
                                    true,
                                    p,
                                ))
                            } else {
                                seg(p)
                                    .child(
                                        seg_btn("drawer-shell-ps", IconName::SquareTerminal, "PowerShell", active_shell == "powershell", p)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.rmm_shell = "powershell".into();
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        seg_btn("drawer-shell-cmd", IconName::Hash, "CMD", active_shell == "cmd", p)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.rmm_shell = "cmd".into();
                                                cx.notify();
                                            })),
                                    )
                            })
                            .child(div().flex_1().text_xs().text_color(rgb(p.muted)).child("Comandos auditados"))
                            .child(
                                icon_btn_sm("drawer-term-pop", IconName::Maximize2, "Abrir terminal en ventana", false, p)
                                    .on_click(cx.listener(move |this, _, _, cx| this.open_terminal_popup(did, cx))),
                            ),
                    )
                    .children(self.render_term_unlock(did, p, cx))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(Input::new(&self.rmm_command_in).flex_1().font_family(MONO))
                            .child(
                                icon_btn("drawer-run-cmd", IconName::CornerDownLeft, "Ejecutar", false, p).on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        if let Some(idx) = this.devices.iter().position(|x| x.id == did) {
                                            this.rmm_device_idx = idx;
                                        }
                                        this.run_rmm_command(did, cx);
                                    },
                                )),
                            ),
                    )
                    .when(rmm_is_this && !self.rmm_cmd_output.is_empty(), |b| {
                        b.child(
                            div()
                                .p_2()
                                .rounded(px(8.))
                                .bg(rgb(0x0E1117))
                                .text_color(rgb(0xD4D4D4))
                                .font_family(MONO)
                                .text_xs()
                                .child(self.rmm_cmd_output.clone()),
                        )
                    });
            }
            "notes" => {
                body = body.child(self.render_device_notes(did, cx));
            }
            "history" => {
                let norm = normalize_conn_code(&d.public_code);
                let now = now_unix();
                let hist: Vec<_> = self
                    .cfg
                    .connection_history
                    .iter()
                    .filter(|h| normalize_conn_code(&h.connection_id) == norm)
                    .cloned()
                    .collect();
                if hist.is_empty() {
                    body = body.child(div().text_xs().text_color(rgb(p.muted)).child("Sin conexiones desde este equipo."));
                }
                for h in hist {
                    body = body.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .child(Icon::new(IconName::MousePointer2).size(px(14.)).text_color(rgb(p.accent)))
                            .child(div().flex_1().child("Sesión de control"))
                            .child(div().text_color(rgb(p.faint)).child(fmt_elapsed(now - h.last_connected_unix))),
                    );
                }
                body = body.child(
                    ghost_btn("drawer-events", Some(IconName::FileText), "Eventos del sistema", p).on_click(cx.listener(
                        move |this, _, _, cx| {
                            if let Some(idx) = this.devices.iter().position(|x| x.id == did) {
                                this.rmm_device_idx = idx;
                            }
                            this.run_rmm_diagnostic(did, "events", cx);
                        },
                    )),
                );
                body = body.child(
                    ghost_btn("drawer-ai-logs", Some(IconName::Sparkles), "Analizar logs con IA", p)
                        .tooltip(tip("La IA lee errores, servicios caídos y eventos críticos y propone soluciones"))
                        .on_click(cx.listener(move |this, _, _, cx| this.analyze_logs_with_ai(did, cx))),
                );
                if rmm_is_this && !self.rmm_diag_output.is_empty() {
                    body = body.child(
                        div()
                            .p_2()
                            .rounded(px(8.))
                            .bg(rgb(p.raised))
                            .font_family(MONO)
                            .text_xs()
                            .child(self.rmm_diag_output.clone()),
                    );
                }
            }
            _ => {
                body = body
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(p.muted))
                            .child("Abrí el copiloto con este equipo seleccionado para diagnosticar problemas con datos redactados."),
                    )
                    .child(
                        primary_btn("drawer-ai", Some(IconName::Sparkles), "Diagnosticar con IA", p).on_click(cx.listener(
                            move |this, _, _, cx| {
                                if let Some(idx) = this.devices.iter().position(|x| x.id == did) {
                                    this.ai_device_idx = idx + 1;
                                }
                                this.show_ai = true;
                                this.show_notifications = false;
                                if this.auth.is_some() {
                                    this.load_ai_settings(cx);
                                    this.load_ai_chat_sessions(cx);
                                }
                                cx.notify();
                            },
                        )),
                    );
            }
        }

        let (l1, l2, l3, l4, l5) = (label.clone(), label.clone(), label.clone(), label.clone(), label.clone());
        // Flota sobre la lista (no la achica ni corta los nombres).
        Some(
            side_float(p)
                .w(px(350.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .px(px(18.))
                        .pt(px(16.))
                        .pb(px(12.))
                        .child(os_tile_c(crate::os_icons::device_os_icon(&d.icon_kind, &d.os_name, &d.kind), 42., true, &d.accent_color, p))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().text_sm().font_semibold().truncate().child(label.clone()))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .text_xs()
                                        .text_color(rgb(p.muted))
                                        .child(dot(if online { p.success } else { p.faint }))
                                        .child(div().font_family(MONO).child(group_id(&d.public_code))),
                                ),
                        )
                        .child(
                            icon_btn_sm("drawer-script", IconName::FileCode, "Ejecutar un script", false, p)
                                .on_click(cx.listener(move |this, _, _, cx| this.open_scripts_for_device(did, cx))),
                        )
                        .when(online, |row| {
                            row.child(
                                icon_btn_sm("drawer-services", IconName::Globe, "Servicios web / proxy", false, p).on_click(
                                    cx.listener(move |this, _, window, cx| {
                                        this.open_service_popup_for_device(did, window, cx);
                                    }),
                                ),
                            )
                        })
                        .when(d.kind == "server", |row| {
                            row.child(
                                icon_btn_sm("drawer-ssh", IconName::SquareTerminal, "Abrir SSH", false, p).on_click(
                                    cx.listener(move |this, _, _, cx| this.ssh_connect(did, cx)),
                                ),
                            )
                        })
                        .child(
                            icon_btn_sm("drawer-edit", IconName::Pencil, "Editar propiedades", false, p).on_click(cx.listener(
                                move |this, _, window, cx| {
                                    this.start_edit_device(Some(did), aid, l1.clone(), window, cx);
                                },
                            )),
                        )
                        .child(
                            icon_btn_sm("drawer-close", IconName::X, "Cerrar panel", false, p).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.selected_device_id = None;
                                    cx.notify();
                                },
                            )),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(2.))
                        .px(px(12.))
                        .pb(px(10.))
                        .border_b_1()
                        .border_color(rgb(p.border))
                        .children(tabs.into_iter().map(|(key, icon, text)| {
                            icon_btn(SharedString::from(format!("dtab-{key}")), icon, text, tab == key, p)
                                .size(px(32.))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.drawer_tab = key;
                                    cx.notify();
                                }))
                        })),
                )
                .child(body)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px(px(18.))
                        .py(px(14.))
                        .border_t_1()
                        .border_color(rgb(p.border))
                        .when(online, |b| {
                            b.child(
                                primary_btn("drawer-conn", Some(IconName::MousePointer2), "Conectar", p)
                                    .flex_1()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.start_managed_session(did, None, true, l2.clone(), cx);
                                    })),
                            )
                            .child(
                                icon_btn("drawer-view", IconName::Eye, "Solo ver", false, p).on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.start_managed_session(did, None, false, l3.clone(), cx);
                                    },
                                )),
                            )
                            .child(
                                icon_btn("drawer-files", IconName::FolderUp, "Archivos", false, p).on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.start_managed_session_with_panel(did, None, true, l4.clone(), Some("files"), cx);
                                    },
                                )),
                            )
                            .child(
                                icon_btn("drawer-term", IconName::SquareTerminal, "Terminal", tab == "terminal", p).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.drawer_tab = "terminal";
                                        cx.notify();
                                    }),
                                ),
                            )
                        })
                        .when(!online, |b| {
                            b.child(
                                primary_btn("drawer-wol", Some(IconName::Power), "Encender", p)
                                    .flex_1()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.trigger_wol(did, l5.clone(), cx);
                                    })),
                            )
                        }),
                ),
        )
    }
}

// ---------------------------------------------------------------------------
// Vista árbol de la libreta: carpetas (grupos) con sus equipos adentro.
// ---------------------------------------------------------------------------

/// Colores para las carpetas (se eligen con clic derecho → color).
pub const FOLDER_COLORS: [u32; 9] = [
    0x8C95A8, 0x3B7BFF, 0x2BC46A, 0xF5A524, 0xF05252, 0xA855F7, 0x14B8A6, 0xEC4899, 0xF97316,
];

impl Client {
    /// El grupo es mío (lo creé yo). Los compartidos conmigo llevan la nube.
    pub fn group_is_mine(&self, g: &crate::DeviceGroupDto) -> bool {
        match (&self.auth, g.owner_user_id) {
            (Some(a), Some(owner)) => a.user.id == owner,
            _ => true,
        }
    }

    pub fn group_color(&self, gid: Uuid, p: Palette) -> u32 {
        self.cfg
            .group_colors
            .get(&gid.to_string())
            .and_then(|h| u32::from_str_radix(h.trim_start_matches('#'), 16).ok())
            .unwrap_or(p.accent)
    }

    pub fn set_group_color(&mut self, gid: Uuid, color: u32) {
        self.cfg.group_colors.insert(gid.to_string(), format!("#{color:06X}"));
        let _ = self.cfg.save(&self.config_path);
    }

    /// Estado del equipo para mostrar: (color del punto, texto). «Inactivo» = en línea pero
    /// sin teclado ni mouse hace 10 min o más (lo informa el propio equipo).
    pub fn device_state(&self, d: &agentdesk_protocol::DeviceDto, p: Palette) -> (u32, String) {
        if !d.status.to_lowercase().contains("online") {
            let secs = (chrono::Utc::now() - d.last_heartbeat_at).num_seconds();
            return (p.faint, fmt_elapsed(secs).replacen("hace", "Hace", 1));
        }
        match d.idle_secs {
            Some(s) if s >= IDLE_AFTER_SECS => (p.warning, format!("Inactivo · {}", fmt_idle(s))),
            _ => (p.success, "En línea".to_string()),
        }
    }

    /// Refresca el estado de los equipos: al instante cuando el servidor avisa que uno se
    /// conectó o se desconectó, y además cada 20 s (cada 3 s mientras se espera que vuelva
    /// uno para reconectar o que encienda por Wake-on-LAN).
    pub fn tick_device_status(&mut self, cx: &mut Context<Self>) {
        let creds = self
            .auth
            .as_ref()
            .filter(|a| a.token != "demo")
            .map(|a| (self.base_url(cx), a.token.clone()));
        self.dev_events.set_creds(creds);
        for (kind, res, summary) in self.dev_events.take_calendar() {
            self.on_calendar_event(&kind, &res, &summary, cx);
        }
        if self.dev_refresh_inflight || self.auth.as_ref().is_none_or(|a| a.token == "demo") {
            return;
        }
        let pushed = self.dev_events.take_dirty();
        if self.prune_update_watch() {
            cx.notify();
        }
        let every = if self.wol_watch.is_some() || self.auto_reconnect.is_some() || self.update_watch_pending() { 3 } else { 20 };
        if !pushed && self.last_dev_refresh.elapsed() < std::time::Duration::from_secs(every) {
            return;
        }
        self.refresh_device_status(cx);
    }

    /// Pide la lista de equipos al servidor (sin alertas ni grupos) y actualiza estados.
    pub fn refresh_device_status(&mut self, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        self.dev_refresh_inflight = true;
        self.last_dev_refresh = std::time::Instant::now();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { fetch_devices(&base, &tok) })
                .await;
            this.update(cx, |this, cx| {
                this.dev_refresh_inflight = false;
                if let Ok(list) = res {
                    this.apply_device_list(list, cx);
                }
                // Las sesiones que se muestran abiertas pueden haber terminado (se cerró la ventana).
                if this.sessions.iter().any(|s| session_is_live(&s.status)) {
                    this.load_sessions(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Sube contraseñas de equipos a la cuenta (`PUT /devices/{id}/saved-password`), en
    /// segundo plano. El servidor guarda la fija; si el equipo de la agenda solo tiene la
    /// aleatoria (vigente, o probada con el token de reconexión de la sesión recién abierta), le
    /// pone una fija y guarda esa (0.4.7). Los errores se ignoran.
    pub fn save_passwords_to_account(&self, list: Vec<(Uuid, String, Option<String>)>, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        if list.is_empty() {
            return;
        }
        let base = self.base_url(cx);
        let token = auth.token.clone();
        std::thread::spawn(move || {
            let Ok(c) = reqwest::blocking::Client::builder().timeout(std::time::Duration::from_secs(20)).build() else { return };
            for (did, pw, reconnect) in list {
                let _ = c
                    .put(format!("{base}/api/v1/devices/{did}/saved-password"))
                    .bearer_auth(&token)
                    .json(&serde_json::json!({ "password": pw, "reconnect_token": reconnect }))
                    .send();
            }
        });
    }

    /// Reemplaza la lista y resuelve la espera de Wake-on-LAN si la hay.
    pub fn apply_device_list(&mut self, list: Vec<agentdesk_protocol::DeviceDto>, cx: &mut Context<Self>) {
        self.devices = list;
        self.check_update_watch();
        if let Some((did, name, since)) = self.wol_watch.clone() {
            let on = self.devices.iter().any(|d| d.id == did && d.status.to_lowercase().contains("online"));
            if on {
                self.connect_status = format!("{name} encendió y está en línea.");
                self.wol_watch = None;
            } else if since.elapsed() > std::time::Duration::from_secs(180) {
                self.connect_status = format!("{name} no respondió al Wake-on-LAN en 3 minutos.");
                self.wol_watch = None;
            }
        }
        // Contraseñas guardadas de equipos que ya no existen (borrados o vencidos): se olvidan.
        // Solo las de equipos (clave = id del equipo): las de las conexiones directas
        // («rdp:<id>», «ssh:<id>») no son de la lista del servidor y se borran con su ficha.
        if !self.devices.is_empty() {
            let alive: std::collections::HashSet<String> = self.devices.iter().map(|d| d.id.to_string()).collect();
            let before = self.cfg.device_passwords.len();
            self.cfg.device_passwords.retain(|k, _| crate::config::keep_saved_secret(k, &alive));
            if self.cfg.device_passwords.len() != before {
                let _ = self.cfg.save(&self.config_path);
            }
            // 0.4.1: una vez por ejecución, las contraseñas guardadas en esta PC pasan también a
            // la cuenta, para que las tenga el celular y cualquier otro equipo donde inicie sesión.
            static SYNCED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if self.auth.is_some() && !SYNCED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                let list: Vec<(Uuid, String, Option<String>)> = self
                    .devices
                    .iter()
                    .filter_map(|d| self.cfg.device_password(d.id).map(|pw| (d.id, pw, None)))
                    .collect();
                self.save_passwords_to_account(list, cx);
            }
        }
        cx.notify();
    }

    /// «Eliminar» de un equipo: los desconectados se borran (con confirmación); los que
    /// están en línea no, porque se volverían a registrar al instante.
    pub fn ask_delete_device(&mut self, did: Uuid, cx: &mut Context<Self>) {
        let Some(d) = self.devices.iter().find(|d| d.id == did) else { return };
        if d.status.to_lowercase().contains("online") {
            self.connect_status = format!("{} está en línea: solo se pueden eliminar equipos desconectados.", d.hostname);
        } else {
            self.delete_confirm = Some((did, d.hostname.clone()));
        }
        cx.notify();
    }

    pub fn delete_device(&mut self, did: Uuid, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        let name = self.devices.iter().find(|d| d.id == did).map(|d| d.hostname.clone()).unwrap_or_default();
        cx.spawn(async move |this, cx| {
            let res: Result<(), String> = cx
                .background_executor()
                .spawn(async move {
                    let r = reqwest::blocking::Client::new()
                        .delete(format!("{base}/api/v1/devices/{did}"))
                        .bearer_auth(tok)
                        .send()
                        .map_err(|e| e.to_string())?;
                    if r.status().is_success() {
                        Ok(())
                    } else {
                        let txt = r.text().unwrap_or_default();
                        Err(serde_json::from_str::<serde_json::Value>(&txt)
                            .ok()
                            .and_then(|v| v.get("error")?.as_str().map(str::to_string))
                            .unwrap_or(txt))
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                match res {
                    Ok(()) => {
                        this.devices.retain(|d| d.id != did);
                        this.cfg.device_passwords.remove(&did.to_string());
                        let _ = this.cfg.save(&this.config_path);
                        if this.selected_device_id == Some(did) {
                            this.selected_device_id = None;
                        }
                        this.connect_status = format!("{name} eliminado.");
                        this.load_agenda_groups(cx);
                    }
                    Err(e) => this.connect_status = format!("No se pudo eliminar {name}: {e}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn render_delete_confirm(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let (did, name) = self.delete_confirm.clone()?;
        Some(
            div()
                .id("del-dev-backdrop")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x00000088))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.delete_confirm = None;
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
                                .child(div().text_base().font_semibold().child(format!("Eliminar {name}"))),
                        )
                        .child(div().text_sm().text_color(rgb(p.muted)).child(
                            "Se borra de la libreta para todos, con su historial y alertas. Si ese equipo vuelve a abrir AgentDesk, se registra de nuevo con otro ID.",
                        ))
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap_2()
                                .child(ghost_btn("del-dev-cancel", None, "Cancelar", p).on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.delete_confirm = None;
                                        cx.notify();
                                    },
                                )))
                                .child(
                                    primary_btn("del-dev-go", Some(IconName::Trash), "Eliminar", p)
                                        .bg(rgb(p.danger))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.delete_confirm = None;
                                            this.delete_device(did, cx);
                                        })),
                                ),
                        ),
                ),
        )
    }

    /// Es el equipo donde corre este cliente.
    pub fn is_local_device(&self, d: &agentdesk_protocol::DeviceDto) -> bool {
        Some(d.id) == self.local_device_id
            || (!self.local_connection_id.is_empty()
                && normalize_conn_code(&d.public_code) == normalize_conn_code(&self.local_connection_id))
    }

    /// Este equipo ya está registrado (tiene ID) pero no figura en la cuenta: se ofrece guardarlo.
    fn local_unsaved(&self) -> bool {
        self.auth.is_some()
            && self.local_device_id.is_some()
            && self.local_connection_id.chars().any(|c| c.is_ascii_digit())
            && !self.devices.iter().any(|d| self.is_local_device(d))
    }

    /// Abre «Agregar dispositivo» con el ID y el nombre de este equipo ya cargados.
    pub fn save_local_device(&mut self, group: Option<Uuid>, window: &mut Window, cx: &mut Context<Self>) {
        self.open_add_computer_modal(group, window, cx);
        let (cid, host) = (self.local_connection_id.clone(), local_hostname());
        self.assign_conn_id.update(cx, |st, cx| st.set_value(cid, window, cx));
        self.assign_alias.update(cx, |st, cx| st.set_value(host, window, cx));
    }

    /// Diálogo «Contraseña fija de este equipo» (usa la contraseña personal del host).
    pub fn render_local_pw_dialog(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if !self.local_pw_dialog {
            return None;
        }
        let has_pw = self.cfg.personal_password_set;
        Some(
            div()
                .id("local-pw-backdrop")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x00000088))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.local_pw_dialog = false;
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
                                .child(Icon::new(IconName::KeyRound).size(px(18.)).text_color(rgb(p.accent)))
                                .child(div().text_base().font_semibold().child("Contraseña fija de este equipo"))
                                .child(div().flex_1())
                                .child(icon_btn_sm("local-pw-close", IconName::X, "Cerrar", false, p).on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.local_pw_dialog = false;
                                        cx.notify();
                                    },
                                ))),
                        )
                        .child(div().text_xs().text_color(rgb(p.muted)).child(if has_pw {
                            "Ya tiene una contraseña fija. Escribí otra para cambiarla o quitala."
                        } else {
                            "Con una contraseña fija podés conectarte a este equipo más tarde sin que alguien acepte."
                        }))
                        .child(Input::new(&self.personal_pw_input).mask_toggle())
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap_2()
                                .when(has_pw, |d| {
                                    d.child(ghost_btn("local-pw-clear", Some(IconName::Trash), "Quitar", p).on_click(cx.listener(
                                        |this, _, window, cx| {
                                            this.local_pw_dialog = false;
                                            this.set_personal_password(false, Some(window), cx);
                                        },
                                    )))
                                })
                                .child(primary_btn("local-pw-save", Some(IconName::Check), "Guardar", p).on_click(cx.listener(
                                    |this, _, window, cx| {
                                        if this.personal_pw_input.read(cx).value().trim().chars().count() < 8 {
                                            this.connect_status = "La contraseña fija debe tener al menos 8 caracteres".into();
                                            cx.notify();
                                            return;
                                        }
                                        this.local_pw_dialog = false;
                                        this.set_personal_password(true, Some(window), cx);
                                    },
                                ))),
                        ),
                ),
        )
    }

    /// Fila de «Este equipo» cuando todavía no está guardado en la cuenta.
    fn render_local_unsaved_row(&mut self, indent: f32, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let host = local_hostname();
        div()
            .id("tree-local-unsaved")
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(36.))
            .pl(px(indent))
            .pr(px(8.))
            .rounded(px(8.))
            .bg(rgba((p.accent << 8) | 0x10))
            .child(dot(p.success))
            .child(Icon::new(IconName::MonitorSmartphone).size(px(16.)).text_color(rgb(p.accent)))
            .child(div().text_sm().truncate().child(host))
            .child(local_badge(p))
            .child(div().flex_1())
            .child(
                div()
                    .font_family(MONO)
                    .text_xs()
                    .text_color(rgb(p.faint))
                    .child(group_id(&self.local_connection_id)),
            )
            .child(
                icon_btn_sm("tree-local-save", IconName::BookmarkPlus, "Guardar en mi cuenta (elegís grupo y nombre)", false, p)
                    .text_color(rgb(p.accent))
                    .on_click(cx.listener(|this, _, window, cx| this.save_local_device(None, window, cx))),
            )
            .child(
                icon_btn_sm("tree-local-pw", IconName::KeyRound, "Fijar contraseña", false, p)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.local_pw_dialog = true;
                        cx.notify();
                    })),
            )
    }

    /// Equipos sin grupo (o con un grupo que ya no veo): van a «Mis Dispositivos».
    pub fn is_ungrouped(&self, d: &agentdesk_protocol::DeviceDto) -> bool {
        d.group_id.is_none_or(|g| !self.groups.iter().any(|x| x.id == g))
    }

    pub fn ungrouped_count(&self) -> usize {
        self.devices.iter().filter(|d| self.is_ungrouped(d)).count()
    }

    /// Abre el diálogo «Agregar» (grupo, dispositivo o usuario).
    pub fn open_add_hub(&mut self, group: Option<Uuid>, cx: &mut Context<Self>) {
        self.dev_ctx_menu = None;
        self.grp_ctx_menu = None;
        self.plus_menu_open = false;
        if self.auth.is_none() {
            self.login_open = true;
        } else {
            self.add_hub = Some(group);
        }
        cx.notify();
    }

    pub fn render_add_hub(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let group = self.add_hub?;
        let gname = group.and_then(|g| self.groups.iter().find(|x| x.id == g)).map(|g| g.name.clone());
        // Filas compactas, como el menú «+»: icono chico en un cuadradito de color.
        let item = |id: &'static str, icon: IconName, color: u32, title: &'static str, hint: &'static str| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(11.))
                .px(px(8.))
                .py(px(7.))
                .rounded(px(9.))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(p.raised)))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(px(30.))
                        .rounded(px(8.))
                        .bg(rgba((color << 8) | 0x24))
                        .text_color(rgb(color))
                        .child(Icon::new(icon).size(px(16.))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().text_sm().font_medium().line_height(px(18.)).child(title))
                        .child(div().text_xs().text_color(rgb(p.muted)).truncate().child(hint)),
                )
        };
        Some(
            div()
                .id("add-hub-backdrop")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x00000066))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.add_hub = None;
                        cx.notify();
                    }),
                )
                .child(
                    floating(p)
                        .id("add-hub")
                        .flex()
                        .flex_col()
                        .w(px(340.))
                        .p(px(6.))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .px(px(10.))
                                .pt(px(6.))
                                .pb(px(4.))
                                .child(div().text_xs().text_color(rgb(p.faint)).child("AGREGAR"))
                                .when_some(gname.clone(), |d, g| {
                                    d.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.))
                                            .min_w_0()
                                            .text_xs()
                                            .text_color(rgb(p.muted))
                                            .child(Icon::new(IconName::Folder).size(px(12.)))
                                            .child(div().truncate().child(g)),
                                    )
                                })
                                .child(div().flex_1())
                                .child(icon_btn_sm("add-hub-close", IconName::X, "Cerrar", false, p).on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.add_hub = None;
                                        cx.notify();
                                    },
                                ))),
                        )
                        .child(
                            item("add-hub-device", IconName::Monitor, p.accent, "Dispositivo", "Registrar un equipo por ID o email")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.add_hub = None;
                                    this.open_add_computer_modal(group, window, cx);
                                })),
                        )
                        .child(
                            item("add-hub-linux", IconName::Server, 0x14B8A6, "Servidor Linux", "Instalar el agente con un comando")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.add_hub = None;
                                    this.open_agent_install(group, window, cx);
                                })),
                        )
                        .child(
                            item("add-hub-ssh", IconName::SquareTerminal, 0xA855F7, "SSH", "Host, usuario y contraseña, sin agente")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.add_hub = None;
                                    this.open_direct_ssh_dialog(None, window, cx);
                                    this.direct_new_group = group;
                                })),
                        )
                        .child(
                            item("add-hub-rdp", IconName::AppWindow, crate::direct_rdp::RDP_COLOR, "RDP", "Escritorio remoto de Windows, sin agente")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.add_hub = None;
                                    this.open_direct_rdp_dialog(None, window, cx);
                                    this.direct_new_group = group;
                                })),
                        )
                        .child(
                            item("add-hub-pve", IconName::Server, crate::proxmox::PVE_COLOR, "Proxmox", "Nodo o cluster: VMs y contenedores")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.add_hub = None;
                                    this.open_pve_dialog(None, window, cx);
                                })),
                        )
                        .child(
                            item("add-hub-group", IconName::FolderPlus, 0xF5A524, "Grupo", "Carpeta para ordenar equipos")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.add_hub = None;
                                    this.open_create_group_modal(window, cx);
                                })),
                        )
                        .child(
                            item("add-hub-user", IconName::UserPlus, 0x2BC46A, "Usuario", "Contacto en la libreta")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.add_hub = None;
                                    this.open_add_contact_modal(group, window, cx);
                                })),
                        )
                        .child(div().h(px(1.)).mx(px(8.)).my(px(4.)).bg(rgb(p.border)))
                        .child(
                            item("add-hub-token", IconName::KeyRound, p.muted, "Token de enrolamiento", "Para instalar varios equipos a la vez")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.add_hub = None;
                                    this.create_enrollment(cx);
                                    this.go(Page::Devices, cx);
                                })),
                        ),
                ),
        )
    }

    /// Acciones del equipo seleccionado, como la barra de TeamViewer (Conectar, Mostrar
    /// detalles, Editar, Mover a, Enviar mensaje, Eliminar). `None` si no hay selección.
    fn render_selected_actions(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let did = self.selected_device_id?;
        let d = self.devices.iter().find(|d| d.id == did)?.clone();
        let online = d.status.to_lowercase().contains("online");
        let aid = self.agenda.iter().find(|a| a.device_id == Some(did)).map(|a| a.id);
        let label = self
            .agenda
            .iter()
            .find(|a| a.device_id == Some(did))
            .map(|a| a.alias.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| d.hostname.clone());
        let code = d.public_code.clone();
        let menu_at = move |pos: Point<Pixels>, sub: Option<&'static str>, label: String, code: String| crate::DeviceContextMenu {
            pos,
            device_id: Some(did),
            agenda_id: aid,
            history_idx: None,
            hostname: label,
            connection_id: code,
            submenu: sub,
            direct: None,
        };
        let (l1, l2, l3, l4, l5) = (label.clone(), label.clone(), label.clone(), label.clone(), label.clone());
        let (c1, c2) = (code.clone(), code.clone());
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(2.))
                .child(
                    icon_btn_sm("sel-connect", IconName::Cable, format!("Conectar a {label}"), false, p).on_click(cx.listener(
                        move |this, ev: &ClickEvent, _, cx| {
                            if online {
                                this.start_managed_session(did, None, true, l1.clone(), cx);
                            } else {
                                this.grp_ctx_menu = None;
                                this.dev_ctx_menu = Some(menu_at(ev.position(), Some("connect"), l2.clone(), c1.clone()));
                                cx.notify();
                            }
                        },
                    )),
                )
                .when(online, |d| {
                    d.child(
                        icon_btn_sm("sel-services", IconName::Globe, "Servicios web / proxy", false, p).on_click(cx.listener(
                            move |this, _, window, cx| this.open_service_popup_for_device(did, window, cx),
                        )),
                    )
                })
                .child(
                    icon_btn_sm("sel-details", IconName::Info, "Mostrar detalles", false, p).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.drawer_tab = "general";
                            this.selected_device_id = Some(did);
                            cx.notify();
                        },
                    )),
                )
                .child(
                    icon_btn_sm("sel-edit", IconName::Pencil, "Editar", false, p).on_click(cx.listener(
                        move |this, _, window, cx| this.start_edit_device(Some(did), aid, l3.clone(), window, cx),
                    )),
                )
                .child(
                    icon_btn_sm("sel-move", IconName::FolderInput, "Mover a", false, p).on_click(cx.listener(
                        move |this, ev: &ClickEvent, _, cx| {
                            this.grp_ctx_menu = None;
                            this.dev_ctx_menu = Some(menu_at(ev.position(), Some("move"), l4.clone(), c2.clone()));
                            cx.notify();
                        },
                    )),
                )
                .child(
                    icon_btn_sm("sel-msg", IconName::MessageSquare, "Enviar mensaje", false, p).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.start_managed_session_with_panel(did, None, true, l5.clone(), Some("chat"), cx);
                        },
                    )),
                )
                .child(
                    icon_btn_sm("sel-delete", IconName::Trash, "Eliminar", false, p).on_click(cx.listener(
                        move |this, _, _, cx| this.ask_delete_device(did, cx),
                    )),
                ),
        )
    }

    /// Carpeta «Recientes» del árbol: las últimas conexiones de cualquier tipo (como mucho
    /// `config::HISTORY_MAX`), la más reciente arriba. Doble clic reconecta.
    fn render_tree_recent(&mut self, q: &str, reserve: f32, p: Palette, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
        let mut tree = Vec::new();
        let now = now_unix();
        let mut items = self.recent_items();
        if items.is_empty() {
            return tree;
        }
        if !q.is_empty() && !"recientes".contains(q) {
            let qn = q.replace(' ', "");
            items.retain(|(_, _, v)| v.label.to_lowercase().contains(q) || v.detail.replace(' ', "").to_lowercase().contains(&qn));
            if items.is_empty() {
                return tree;
            }
        }
        let key = "recent";
        let collapsed = q.is_empty() && self.cfg.tree_collapsed.iter().any(|k| k == key);
        tree.push(
            div()
                .id("tree-g-recent")
                .flex()
                .items_center()
                .gap(px(8.))
                .h(px(36.))
                .px(px(8.))
                .ml(px(18.))
                .mt(px(2.))
                .rounded(px(8.))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(p.raised)))
                .child(
                    Icon::new(if collapsed { IconName::ChevronRight } else { IconName::ChevronDown })
                        .size(px(14.))
                        .text_color(rgb(p.faint)),
                )
                .child(Icon::new(IconName::RotateCcwClock).size(px(18.)).text_color(rgb(p.accent)))
                .child(div().text_sm().font_semibold().child("Recientes"))
                .child(div().flex_1())
                .child(div().text_xs().text_color(rgb(p.faint)).child(items.len().to_string()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(i) = this.cfg.tree_collapsed.iter().position(|k| k == key) {
                        this.cfg.tree_collapsed.remove(i);
                    } else {
                        this.cfg.tree_collapsed.push(key.into());
                    }
                    let _ = this.cfg.save(&this.config_path);
                    cx.notify();
                })),
        );
        if collapsed {
            return tree;
        }
        for (idx, r, v) in items {
            tree.push(self.recent_row(idx, r, v, now, true, reserve, p, cx));
        }
        tree
    }

    /// Una fila de «Recientes» (árbol o lista): ícono del tipo, nombre, ID o dirección,
    /// cuándo, y «Conectar» al pasar el mouse. Doble clic reconecta; clic derecho, el menú.
    #[allow(clippy::too_many_arguments)]
    fn recent_row(
        &mut self,
        idx: usize,
        r: crate::config::RecentConn,
        v: crate::recent::RecentView,
        now: i64,
        tree: bool,
        reserve: f32,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        use crate::config::RecentTarget;
        let rowg = SharedString::from(format!("trec-{idx}-{tree}"));
        let online = v.online.unwrap_or(false);
        let icon: Icon = match (&r.target, &v.device) {
            (_, Some(d)) => crate::os_icons::device_os_icon(&d.icon_kind, &d.os_name, &d.kind)
                .size(px(16.))
                .text_color(rgb(hex_color(&d.accent_color).unwrap_or(p.muted))),
            (RecentTarget::Ssh { .. }, _) => Icon::new(IconName::SquareTerminal).size(px(16.)).text_color(rgb(p.accent)),
            (RecentTarget::Rdp { .. }, _) => crate::os_icons::os_logo("windows").size(px(16.)).text_color(rgb(crate::direct_rdp::RDP_COLOR)),
            _ => Icon::new(IconName::Monitor).size(px(16.)).text_color(rgb(p.muted)),
        };
        let dot_col = match v.online {
            Some(true) => p.success,
            Some(false) => p.faint,
            None => p.border,
        };
        let device_id = match &r.target {
            RecentTarget::Device { device_id } => Some(*device_id),
            _ => None,
        };
        let (t1, t2) = (r.target.clone(), r.target.clone());
        let (l1, l2) = (v.label.clone(), v.label.clone());
        let ctx_label = v.label.clone();
        let ctx_code = v.device.as_ref().map(|d| d.public_code.clone()).unwrap_or_else(|| match &r.target {
            RecentTarget::Code { code } => code.clone(),
            _ => String::new(),
        });
        let aid = device_id.and_then(|did| self.agenda.iter().find(|a| a.device_id == Some(did)).map(|a| a.id));
        let hist_idx = (!ctx_code.is_empty())
            .then(|| {
                let norm = normalize_conn_code(&ctx_code);
                self.cfg.connection_history.iter().position(|h| normalize_conn_code(&h.connection_id) == norm)
            })
            .flatten();
        let direct = match &r.target {
            RecentTarget::Ssh { id } => Some((crate::client_type::ClientType::Ssh, *id)),
            RecentTarget::Rdp { id } => Some((crate::client_type::ClientType::Rdp, *id)),
            _ => None,
        };
        div()
            .id(SharedString::from(format!("rec-{idx}-{tree}")))
            .group(rowg.clone())
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(if tree { 36. } else { 46. }))
            .when(tree, |d| d.pl(px(62.)).rounded(px(8.)))
            .when(!tree, |d| d.px(px(20.)).border_b_1().border_color(rgb(p.border)))
            .pr(px(8. + reserve))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(p.raised)))
            .child(dot(dot_col))
            .child(icon)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .truncate()
                    .text_color(rgb(if online || v.online.is_none() { p.text } else { p.muted }))
                    .child(v.label.clone()),
            )
            .child(div().flex_none().font_family(MONO).text_xs().text_color(rgb(p.muted)).child(v.detail.clone()))
            .child(
                div()
                    .w(px(84.))
                    .flex_none()
                    .text_xs()
                    .text_color(rgb(p.faint))
                    .child(fmt_elapsed(now - v.at)),
            )
            .child(
                div()
                    .flex()
                    .w(px(30.))
                    .justify_end()
                    .opacity(0.)
                    .group_hover(rowg, |s| s.opacity(1.))
                    .child(
                        icon_btn_sm(SharedString::from(format!("rec-ctl-{idx}-{tree}")), IconName::MousePointer2, "Conectar", false, p)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.open_recent(t1.clone(), l1.clone(), window, cx);
                            })),
                    ),
            )
            .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                if device_id.is_some() {
                    this.selected_device_id = device_id;
                    this.selected_direct = None;
                }
                if ev.click_count() >= 2 {
                    this.open_recent(t2.clone(), l2.clone(), window, cx);
                }
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    this.grp_ctx_menu = None;
                    this.dev_ctx_menu = Some(crate::DeviceContextMenu {
                        pos: ev.position,
                        device_id,
                        agenda_id: aid,
                        history_idx: hist_idx,
                        hostname: ctx_label.clone(),
                        connection_id: ctx_code.clone(),
                        submenu: None,
                        direct,
                    });
                    cx.notify();
                }),
            )
    }

    fn render_device_tree(&mut self, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let q = self.tree_filter_in.read(cx).value().trim().to_lowercase();
        let sel_actions = self.render_selected_actions(p, cx);

        // Barra de herramientas arriba de todos los grupos.
        let toolbar = div()
            .flex()
            .items_center()
            .gap(px(2.))
            .px(px(20.))
            .pt_1()
            .pb(px(10.))
            .child(add_btn("tree-add", p).on_click(cx.listener(|this, _, _, cx| this.open_add_hub(None, cx))))
            .child(
                icon_btn_sm("tree-new-group", IconName::FolderPlus, "Nuevo grupo", false, p).on_click(cx.listener(
                    |this, _, window, cx| this.open_create_group_modal(window, cx),
                )),
            )
            .child(
                icon_btn_sm("tree-add-user", IconName::UserPlus, "Agregar usuario", false, p).on_click(cx.listener(
                    |this, _, window, cx| this.open_add_contact_modal(None, window, cx),
                )),
            )
            .child(vsep(p))
            .child(
                icon_btn_sm("tree-expand-all", IconName::ChevronsUpDown, "Expandir todo", false, p).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.cfg.tree_collapsed.clear();
                        let _ = this.cfg.save(&this.config_path);
                        cx.notify();
                    },
                )),
            )
            .child(
                icon_btn_sm("tree-collapse-all", IconName::ChevronsDownUp, "Contraer todo", false, p).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.cfg.tree_collapsed = this.groups.iter().map(|g| g.id.to_string()).collect();
                        this.cfg.tree_collapsed.push("none".into());
                        let _ = this.cfg.save(&this.config_path);
                        cx.notify();
                    }),
                ),
            )
            .child(
                icon_btn_sm("tree-refresh", IconName::RefreshCw, "Actualizar", false, p).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.load_devices(cx);
                        this.load_agenda_groups(cx);
                    },
                )),
            )
            .when_some(sel_actions, |d, a| d.child(vsep(p)).child(a))
            .child(div().flex_1())
            .child(div().text_xs().text_color(rgb(p.faint)).child(format!(
                "{} grupos · {} equipos",
                self.groups.len() + 1,
                self.devices.len()
            )))
            .child(
                icon_btn_sm("tree-off", IconName::LayoutList, "Vista de lista", false, p).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.cfg.devices_tree = false;
                        let _ = this.cfg.save(&this.config_path);
                        cx.notify();
                    },
                )),
            );

        let mut tree = div()
            .id("dev-tree")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .px(px(12.))
            .pb_4()
            .overflow_y_scrollbar();

        // «Todos los grupos» encabeza el árbol, con su + (como en TeamViewer).
        let all_collapsed = !self.cfg.tree_collapsed.is_empty();
        tree = tree.child(
            div()
                .id("tree-all-groups")
                .flex()
                .items_center()
                .gap(px(8.))
                .h(px(36.))
                .px(px(8.))
                .rounded(px(8.))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(p.raised)))
                .child(
                    Icon::new(if all_collapsed { IconName::ChevronRight } else { IconName::ChevronDown })
                        .size(px(14.))
                        .text_color(rgb(p.faint)),
                )
                .child(Icon::new(IconName::Folders).size(px(18.)).text_color(rgb(0xF5A524)))
                .child(div().text_sm().font_semibold().child("Todos los grupos"))
                // El + va pegado al nombre, a su derecha (no al borde de la lista).
                .child(
                    icon_btn_sm("tree-all-add", IconName::Plus, "Agregar grupo, dispositivo o usuario", false, p)
                        .text_color(rgb(p.success))
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.open_add_hub(None, cx);
                        })),
                )
                .child(div().flex_1())
                .child(div().text_xs().text_color(rgb(p.faint)).child(format!(
                    "{}/{}",
                    self.devices.iter().filter(|d| d.status.to_lowercase().contains("online")).count(),
                    self.devices.len()
                )))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if all_collapsed {
                        this.cfg.tree_collapsed.clear();
                    } else {
                        this.cfg.tree_collapsed = this.groups.iter().map(|g| g.id.to_string()).collect();
                        this.cfg.tree_collapsed.push("none".into());
                    }
                    let _ = this.cfg.save(&this.config_path);
                    cx.notify();
                })),
        );

        // Orden: «Mis Dispositivos» (sin grupo) siempre primero, después mis grupos y al
        // final los compartidos conmigo (arrastrándolos se cambia el orden).
        let mut groups = self.groups.clone();
        self.sort_groups(&mut groups);
        let loose: Vec<_> = self.devices.iter().filter(|d| self.is_ungrouped(d)).cloned().collect();
        let mut sections: Vec<(Option<crate::DeviceGroupDto>, Vec<agentdesk_protocol::DeviceDto>)> = vec![(None, loose)];
        sections.extend(groups.into_iter().map(|g| {
            let devs = self.devices.iter().filter(|d| d.group_id == Some(g.id)).cloned().collect();
            (Some(g), devs)
        }));

        // Columnas según el ancho medido (menos el panel de detalle, que flota a la derecha):
        // Nombre · ID · Estado, y la versión solo si sobra lugar.
        let drawer_open = self.page == Page::Devices
            && self.selected_device_id.is_some_and(|sid| self.devices.iter().any(|d| d.id == sid));
        let reserve = if drawer_open { DRAWER_RESERVE } else { 0. };
        let cols = TreeCols::for_width(self.dev_tree_w.get(), reserve);

        let local_unsaved = self.local_unsaved();
        let mut local_row = local_unsaved.then(|| self.render_local_unsaved_row(62., p, cx));
        // Conexiones directas (SSH / RDP de esta PC): van en la carpeta que se eligió.
        let mut directs = self.direct_items();
        directs.sort_by_key(|it| it.title.to_lowercase());
        let direct_match = |it: &crate::device_menu::DirectItem, q: &str| {
            it.title.to_lowercase().contains(q) || it.target.to_lowercase().contains(q)
        };
        // «Recientes» arriba de «Mis Dispositivos»: las últimas conexiones, la más nueva arriba.
        tree = tree.children(self.render_tree_recent(&q, reserve, p, cx));
        // «Favoritos»: VMs y contenedores de Proxmox marcados con la estrella.
        tree = tree.children(self.render_pve_favorites(&q, reserve, p, cx));
        for (index, (g, mut devs)) in sections.into_iter().enumerate() {
            let key = g.as_ref().map(|g| g.id.to_string()).unwrap_or_else(|| "none".into());
            let gkey = Some(g.as_ref().map(|g| g.id).unwrap_or(crate::device_menu::MY_DEVICES_GROUP));
            let mut dirs: Vec<crate::device_menu::DirectItem> =
                directs.iter().filter(|it| it.group == gkey && !self.direct_in_type_folder(it.group)).cloned().collect();
            // VMs y contenedores de Proxmox que se arrastraron a esta carpeta.
            let gid_key = gkey.unwrap_or(crate::device_menu::MY_DEVICES_GROUP);
            let mut pins = self.pve_pins_in_group(gid_key, "");
            devs.sort_by_key(|d| (!self.is_local_device(d), !d.status.to_lowercase().contains("online"), d.hostname.to_lowercase()));
            let label_of = |d: &agentdesk_protocol::DeviceDto| {
                self.agenda
                    .iter()
                    .find(|a| a.device_id == Some(d.id))
                    .map(|a| a.alias.clone())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| d.hostname.clone())
            };
            if !q.is_empty() {
                let gname = g.as_ref().map(|g| g.name.clone()).unwrap_or_else(|| MY_DEVICES.to_string());
                if !gname.to_lowercase().contains(&q) {
                    devs.retain(|d| {
                        label_of(d).to_lowercase().contains(&q) || d.public_code.replace(' ', "").contains(&q.replace(' ', ""))
                    });
                    dirs.retain(|it| direct_match(it, &q));
                    pins = self.pve_pins_in_group(gid_key, &q);
                    if devs.is_empty() && dirs.is_empty() && pins.is_empty() {
                        continue;
                    }
                }
            }
            let collapsed = q.is_empty() && self.cfg.tree_collapsed.contains(&key);
            let online_n =
                devs.iter().filter(|d| d.status.to_lowercase().contains("online")).count() + self.pve_pins_running(&pins);
            let is_mine_default = g.is_none();
            let (name, color, shared, owned_share) = match &g {
                Some(g) => {
                    let mine = self.group_is_mine(g);
                    (g.name.clone(), self.group_color(g.id, p), !mine || !g.shares.is_empty(), mine && !g.shares.is_empty())
                }
                None => (MY_DEVICES.to_string(), MY_DEVICES_COLOR, false, false),
            };
            let writable = g.as_ref().is_none_or(|g| g.my_permission != "read_only");
            let share_tip: SharedString = match &g {
                Some(g) if owned_share => format!("Compartido con {} persona(s)", g.shares.len()).into(),
                Some(g) if shared => format!("Compartido por {}", g.owner_email).into(),
                _ => "".into(),
            };
            let gid_opt = g.as_ref().map(|g| g.id);
            let key2 = key.clone();
            let folder_icon = match (is_mine_default, collapsed) {
                (true, _) => IconName::House,
                (false, true) => IconName::Folder,
                (false, false) => IconName::FolderOpen,
            };
            let mut row = div()
                .id(SharedString::from(format!("tree-g-{key}")))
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
                .when(is_mine_default, |d| d.bg(rgba((MY_DEVICES_COLOR << 8) | 0x1A)))
                .hover(move |s| {
                    if is_mine_default {
                        s.bg(rgba((MY_DEVICES_COLOR << 8) | 0x30))
                    } else {
                        s.bg(rgb(p.raised))
                    }
                })
                .child(
                    Icon::new(if collapsed { IconName::ChevronRight } else { IconName::ChevronDown })
                        .size(px(14.))
                        .text_color(rgb(p.faint)),
                )
                .child(Icon::new(folder_icon).size(px(18.)).text_color(rgb(color)))
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .truncate()
                        .when(is_mine_default, |d| d.text_color(rgb(MY_DEVICES_COLOR)))
                        .child(name.clone()),
                )
                .when(shared, |d| {
                    d.child(
                        div()
                            .id(SharedString::from(format!("tree-cloud-{key}")))
                            .text_color(rgb(p.accent))
                            .child(Icon::new(IconName::Cloud).size(px(14.)))
                            .tooltip(tip(share_tip.clone())),
                    )
                })
                .when(writable, |d| {
                    d.child(
                        icon_btn_sm(SharedString::from(format!("tree-add-{key}")), IconName::Plus, "Agregar aquí", false, p)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.open_add_hub(gid_opt, cx);
                            })),
                    )
                })
                .child(div().flex_1())
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(p.faint))
                        .child(format!("{online_n}/{}", devs.len() + dirs.len() + pins.len())),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(i) = this.cfg.tree_collapsed.iter().position(|k| *k == key2) {
                        this.cfg.tree_collapsed.remove(i);
                    } else {
                        this.cfg.tree_collapsed.push(key2.clone());
                    }
                    let _ = this.cfg.save(&this.config_path);
                    cx.notify();
                }));
            // Soltar un equipo arrastrado sobre la carpeta lo mueve a ese grupo.
            if writable {
                let accent = if is_mine_default { MY_DEVICES_COLOR } else { p.accent };
                row = row
                    .drag_over::<DevDrag>(move |s, _, _, _| s.bg(rgb(p.active)).border_color(rgb(accent)))
                    .on_drop(cx.listener(move |this, d: &DevDrag, _, cx| {
                        this.move_device_to_group(d.device_id, gid_opt, cx);
                    }));
            }
            // Las conexiones directas se pueden poner en cualquier carpeta (es solo de esta PC).
            {
                let accent = if is_mine_default { MY_DEVICES_COLOR } else { p.accent };
                row = row
                    .drag_over::<crate::device_menu::DirectDrag>(move |s, _, _, _| s.bg(rgb(p.active)).border_color(rgb(accent)))
                    .on_drop(cx.listener(move |this, d: &crate::device_menu::DirectDrag, _, cx| {
                        this.move_direct_to_group(d.kind, d.id, gkey, cx);
                    }))
                    .drag_over::<crate::proxmox_pins::PveDrag>(move |s, _, _, _| s.bg(rgb(p.active)).border_color(rgb(accent)))
                    .on_drop(cx.listener(move |this, d: &crate::proxmox_pins::PveDrag, _, cx| {
                        this.move_pve_to_group(d.entry, d.vmid, gkey, cx);
                    }));
            }
            if let Some(g) = &g {
                row = self.group_reorderable(row, g, index, 8., p, cx);
                let (gid, gname, perm) = (g.id, g.name.clone(), g.my_permission.clone());
                row = row.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        this.dev_ctx_menu = None;
                        this.grp_ctx_menu = Some(crate::GroupContextMenu {
                            pos: ev.position,
                            group_id: gid,
                            group_name: gname.clone(),
                            my_permission: perm.clone(),
                        });
                        cx.notify();
                    }),
                );
            }
            tree = tree.child(row);
            if collapsed {
                continue;
            }
            if is_mine_default {
                if let Some(r) = local_row.take() {
                    tree = tree.child(r);
                }
            }
            if devs.is_empty() && dirs.is_empty() && pins.is_empty() && !(is_mine_default && local_unsaved) {
                tree = tree.child(
                    div().pl(px(70.)).py(px(6.)).text_xs().text_color(rgb(p.faint)).child(if is_mine_default {
                        "Arrastrá equipos acá para sacarlos de su grupo"
                    } else {
                        "Sin equipos · arrastrá uno acá"
                    }),
                );
            }
            for d in devs {
                let did = d.id;
                let online = d.status.to_lowercase().contains("online");
                let is_sel = self.selected_device_id == Some(did)
                || self.dev_ctx_menu.as_ref().is_some_and(|m| m.device_id == Some(did));
                let label = label_of(&d);
                let aid = self.agenda.iter().find(|a| a.device_id == Some(did)).map(|a| a.id);
                let (l1, l2, l3, l4) = (label.clone(), label.clone(), label.clone(), label.clone());
                let code = d.public_code.clone();
                let rowg = SharedString::from(format!("trow-{did}"));
                let is_local = self.is_local_device(&d);
                let (state_col, state_txt) = self.device_state(&d, p);
                let drag = DevDrag { device_id: did, label: label.clone(), online, p };
                let version = cols.version.then(|| self.render_device_version(&d, "dt", p, cx));
                let id_cell = tree_id_cell(did, &d.public_code, !cols.id_below, rowg.clone(), p, cx);
                let ctype = crate::client_type::ClientType::of_device(&d);
                // Nombre (+ «este equipo» e inactividad cuando no hay columna de estado).
                let name_line = div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .w_full()
                    .min_w_0()
                    .child(div().flex_1().min_w_0().text_sm().truncate().text_color(rgb(if online { p.text } else { p.muted })).child(label))
                    .when(is_local, |d| d.child(local_badge(p)))
                    .when(!cols.kind, |x| {
                        x.child(crate::client_type::type_chip(SharedString::from(format!("tree-ty-{did}")), ctype, false, p))
                    })
                    .when(!cols.status && !cols.id_below && state_col == p.warning, |d| {
                        d.child(div().flex_none().text_xs().text_color(rgb(p.warning)).child(state_txt.clone()))
                    });
                let (name_col, id_col) = if cols.id_below {
                    // Angosto: el ID (y la inactividad) en una segunda línea.
                    let second = div().flex().items_center().gap(px(6.)).child(id_cell).when(state_col == p.warning, |d| {
                        d.child(div().text_xs().truncate().text_color(rgb(p.warning)).child(state_txt.clone()))
                    });
                    (div().flex().flex_col().flex_1().min_w_0().child(name_line).child(second), None)
                } else {
                    (div().flex().flex_none().w(px(cols.name_w)).min_w_0().child(name_line), Some(id_cell))
                };
                let status_cell = cols.status.then(|| {
                    let (fg, bg) = if state_col == p.success {
                        (p.badge_ok_fg, p.badge_ok_bg)
                    } else if state_col == p.warning {
                        (p.warning, p.warn_soft)
                    } else {
                        (p.badge_off_fg, p.badge_off_bg)
                    };
                    let txt = if online { state_txt.clone() } else { fmt_seen(&d) };
                    div()
                        .id(SharedString::from(format!("tree-pill-{did}")))
                        .flex()
                        .w(px(TREE_STATUS_W))
                        .flex_none()
                        .min_w_0()
                        .overflow_hidden()
                        .child(status_pill(txt, fg, bg))
                        .tooltip(tip(state_txt.clone()))
                });
                tree = tree.child(
                    div()
                        .id(SharedString::from(format!("tree-d-{did}")))
                        .group(rowg.clone())
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .h(px(if cols.id_below { 46. } else { 36. }))
                        .pl(px(62.))
                        .pr(px(8. + reserve))
                        .rounded(px(8.))
                        .cursor_pointer()
                        .when(is_sel, |s| s.bg(rgb(p.active)))
                        .when(!is_sel, |s| s.hover(|s| s.bg(rgb(p.raised))))
                        .child(
                            div()
                                .id(SharedString::from(format!("tree-st-{did}")))
                                .child(dot(state_col))
                                .tooltip(tip(state_txt.clone())),
                        )
                        .child(
                            crate::os_icons::device_os_icon(&d.icon_kind, &d.os_name, &d.kind)
                                .size(px(16.))
                                .text_color(rgb(hex_color(&d.accent_color).unwrap_or(p.muted))),
                        )
                        .child(name_col)
                        .children(id_col)
                        .when(cols.kind, |r| {
                            r.child(
                                div().w(px(TREE_TYPE_W)).flex_none().flex().child(crate::client_type::type_chip(
                                    SharedString::from(format!("tree-ty-{did}")),
                                    ctype,
                                    true,
                                    p,
                                )),
                            )
                        })
                        .children(status_cell)
                        .when(!cols.id_below, |r| r.child(div().flex_1()))
                        .children(version)
                        .child(
                            div()
                                .flex()
                                .gap(px(2.))
                                .w(px(68.))
                                .justify_end()
                                .when(!is_sel, |x| x.opacity(0.).group_hover(rowg, |s| s.opacity(1.)))
                                .when(online, |x| {
                                    x.child(
                                        icon_btn_sm(SharedString::from(format!("tree-svc-{did}")), IconName::Globe, "Servicios web / proxy", false, p)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                cx.stop_propagation();
                                                this.open_service_popup_for_device(did, window, cx);
                                            })),
                                    )
                                    .child(
                                        icon_btn_sm(SharedString::from(format!("tree-ctrl-{did}")), IconName::MousePointer2, "Controlar", false, p)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.start_managed_session(did, None, true, l1.clone(), cx);
                                            })),
                                    )
                                })
                                .when(!online, |x| {
                                    x.child(
                                        icon_btn_sm(SharedString::from(format!("tree-wol-{did}")), IconName::Power, "Encender (Wake-on-LAN)", false, p)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.trigger_wol(did, l2.clone(), cx);
                                            })),
                                    )
                                }),
                        )
                        .on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()))
                        .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                            this.selected_device_id = Some(did);
                            this.selected_direct = None;
                            // Doble clic conecta, como en la lista.
                            if ev.click_count() >= 2 && online {
                                this.start_managed_session(did, None, true, l3.clone(), cx);
                            }
                            cx.notify();
                        }))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                this.grp_ctx_menu = None;
                                this.dev_ctx_menu = Some(crate::DeviceContextMenu {
                                    pos: ev.position,
                                    device_id: Some(did),
                                    agenda_id: aid,
                                    history_idx: None,
                                    hostname: l4.clone(),
                                    connection_id: code.clone(),
                                    submenu: None,
                                    direct: None,
                                });
                                cx.notify();
                            }),
                        ),
                );
            }
            for it in dirs {
                tree = tree.child(self.direct_tree_row(&it, cols, reserve, p, cx));
            }
            let place = format!("-g{key}");
            tree = tree.children(self.pve_pin_rows(pins, &place, 62., reserve, p, cx));
        }

        // Carpetas «SSH directo» y «RDP directo»: lo que no se movió a otra carpeta.
        for kind in [crate::client_type::ClientType::Ssh, crate::client_type::ClientType::Rdp] {
            let is_ssh = kind == crate::client_type::ClientType::Ssh;
            let key: &'static str = if is_ssh { "dssh" } else { "drdp" };
            let collapsed = q.is_empty() && self.cfg.tree_collapsed.iter().any(|k| k == key);
            let mut items: Vec<_> =
                directs.iter().filter(|it| it.kind == kind && self.direct_in_type_folder(it.group)).cloned().collect();
            if !q.is_empty() && !kind.label().to_lowercase().contains(&q) {
                items.retain(|it| direct_match(it, &q));
                if items.is_empty() {
                    continue;
                }
            }
            let folder_icon = if is_ssh {
                Icon::new(IconName::SquareTerminal).size(px(18.)).text_color(rgb(p.accent))
            } else {
                crate::os_icons::os_logo("windows").size(px(18.)).text_color(rgb(crate::direct_rdp::RDP_COLOR))
            };
            let kcol = kind.color(p);
            tree = tree.child(
                div()
                    .id(SharedString::from(format!("tree-g-{key}")))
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
                    .child(
                        Icon::new(if collapsed { IconName::ChevronRight } else { IconName::ChevronDown })
                            .size(px(14.))
                            .text_color(rgb(p.faint)),
                    )
                    .child(folder_icon)
                    .child(div().text_sm().font_semibold().child(kind.label()))
                    .child(
                        icon_btn_sm(
                            SharedString::from(format!("tree-{key}-add")),
                            IconName::Plus,
                            if is_ssh { "Nueva conexión SSH directa" } else { "Nueva conexión RDP directa" },
                            false,
                            p,
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            if is_ssh {
                                this.open_direct_ssh_dialog(None, window, cx);
                            } else {
                                this.open_direct_rdp_dialog(None, window, cx);
                            }
                        })),
                    )
                    .child(div().flex_1())
                    .child(div().text_xs().text_color(rgb(p.faint)).child(items.len().to_string()))
                    // Soltar acá una conexión de este tipo la devuelve a su carpeta.
                    .drag_over::<crate::device_menu::DirectDrag>(move |s, d, _, _| {
                        if d.kind == kind {
                            s.bg(rgb(p.active)).border_color(rgb(kcol))
                        } else {
                            s
                        }
                    })
                    .on_drop(cx.listener(move |this, d: &crate::device_menu::DirectDrag, _, cx| {
                        if d.kind == kind {
                            this.move_direct_to_group(d.kind, d.id, None, cx);
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(i) = this.cfg.tree_collapsed.iter().position(|k| k == key) {
                            this.cfg.tree_collapsed.remove(i);
                        } else {
                            this.cfg.tree_collapsed.push(key.into());
                        }
                        let _ = this.cfg.save(&this.config_path);
                        cx.notify();
                    })),
            );
            if collapsed {
                continue;
            }
            if items.is_empty() {
                tree = tree.child(div().pl(px(70.)).py(px(6.)).text_xs().text_color(rgb(p.faint)).child(if is_ssh {
                    "Servidores sin agente: + para agregar host y usuario"
                } else {
                    "Windows sin agente: + para agregar host y usuario"
                }));
            }
            for it in items {
                tree = tree.child(self.direct_tree_row(&it, cols, reserve, p, cx));
            }
        }

        // Carpeta «Proxmox»: nodos/clusters con sus VMs y contenedores.
        tree = tree.children(self.render_pve_tree(&q, reserve, p, cx));

        // Mide el ancho real del árbol; si cambió, se vuelve a dibujar con las columnas que entren.
        let probe = self.width_probe();

        let head = |t: &'static str, w: f32| {
            div().w(px(w)).flex_none().text_xs().font_medium().text_color(rgb(p.faint)).child(t)
        };
        let header = (!cols.id_below).then(|| {
            div()
                .px(px(12.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .pl(px(62.))
                        .pr(px(8. + reserve))
                        .pb(px(4.))
                        .border_b_1()
                        .border_color(rgb(p.border))
                        .child(div().w(px(7.)).flex_none())
                        .child(div().w(px(16.)).flex_none())
                        .child(head("NOMBRE", cols.name_w))
                        .child(head("ID", TREE_ID_W))
                        .when(cols.kind, |d| d.child(head("TIPO", TREE_TYPE_W)))
                        .when(cols.status, |d| d.child(head("ESTADO", TREE_STATUS_W))),
                )
        });

        let mut out = div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(probe)
            .child(toolbar);
        if !self.active_tunnels.is_empty() {
            out = out.child(self.render_active_tunnels_bar(p, cx));
        }
        out
            .child(div().px(px(20.)).pb_2().child(Input::new(&self.tree_filter_in)))
            .children(header)
            .child(tree)
    }

    fn render_active_tunnels_bar(&mut self, p: Palette, cx: &mut Context<Self>) -> Div {
        let mut row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .px(px(20.))
            .pb(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .text_xs()
                    .font_semibold()
                    .text_color(rgb(p.muted))
                    .child(dot(p.success))
                    .child("Túneles activos:"),
            );
        for t in self.active_tunnels.clone() {
            let tid = t.id;
            let url = t.local_url();
            let url_cp = url.clone();
            let scheme = t.scheme.clone();
            row = row.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .pl(px(9.))
                    .pr(px(4.))
                    .h(px(28.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(p.accent))
                    .bg(rgb(p.active))
                    .text_xs()
                    .child(Icon::new(IconName::Globe).size(px(13.)).text_color(rgb(p.accent)))
                    .child(div().font_semibold().child(format!("{} · {}", t.device_name, t.service_name)))
                    .child(div().font_family(MONO).text_color(rgb(p.muted)).child(format!(":{}", t.local_port)))
                    .when(scheme != "tcp", |d| {
                        let u = url.clone();
                        d.child(
                            icon_btn_sm(SharedString::from(format!("bar-tun-open-{tid}")), IconName::ExternalLink, "Abrir popup", false, p)
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    crate::service_proxy::open_web_popup(&u, cx);
                                })),
                        )
                    })
                    .child(
                        icon_btn_sm(SharedString::from(format!("bar-tun-cp-{tid}")), IconName::Copy, "Copiar URL", false, p)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(url_cp.clone()));
                                this.connect_status = format!("URL copiada: {url_cp}");
                                cx.notify();
                            })),
                    )
                    .child(
                        icon_btn_sm(SharedString::from(format!("bar-tun-stop-{tid}")), IconName::X, "Cerrar túnel", false, p)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.close_service_tunnel(tid, cx);
                            })),
                    ),
            );
        }
        row
    }
}

/// Grupo por defecto con los equipos que no están en ningún grupo.
pub const MY_DEVICES: &str = "Mis Dispositivos";
/// Color propio de «Mis Dispositivos», distinto del de las carpetas.
pub const MY_DEVICES_COLOR: u32 = 0x14B8A6;

/// Equipo que se está arrastrando entre grupos. También es la vista que sigue al cursor.
#[derive(Clone)]
pub struct DevDrag {
    pub device_id: Uuid,
    pub label: String,
    pub online: bool,
    pub p: Palette,
}

impl Render for DevDrag {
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
            .child(dot(if self.online { p.success } else { p.faint }))
            .child(Icon::new(IconName::Monitor).size(px(14.)).text_color(rgb(p.accent)))
            .child(self.label.clone())
    }
}

/// Botón «+» destacado de las barras de la libreta.
/// Ancho que tapa el panel de detalle flotante (350 px + 10 de margen) sobre las filas.
const DRAWER_RESERVE: f32 = 360.;
/// Desde este ancho la vista de lista muestra también Grupo, Versión y CPU.
const LIST_FULL_W: f32 = 860.;
const TREE_ID_W: f32 = 118.;
const TREE_STATUS_W: f32 = 120.;
const TREE_TYPE_W: f32 = 118.;
const TREE_VER_W: f32 = 64.;

/// Qué columnas del árbol de la agenda entran en el ancho disponible. El ID va pegado al
/// nombre (nunca a la derecha, donde lo tapan el panel y los menús); lo que sobra se
/// esconde en este orden: versión, estado y, por último, el ID baja debajo del nombre.
#[derive(Clone, Copy, Debug, PartialEq)]
struct TreeCols {
    name_w: f32,
    /// Columna «Tipo» (si no entra, el tipo va como icono al lado del nombre).
    kind: bool,
    status: bool,
    version: bool,
    id_below: bool,
}

impl TreeCols {
    fn for_width(measured: f32, reserve: f32) -> Self {
        // Antes de la primera medición se asume una ventana normal.
        let total = if measured > 0. { measured } else { 1100. };
        // Árbol: 12 px por lado; fila: sangría 62 + punto 7 + icono 16 + 2 huecos de 10,
        // botones 68 + hueco, margen derecho 8 + lo que tapa el panel.
        let rest = total - 24. - (62. + 7. + 16. + 20.) - (68. + 10.) - (8. + reserve);
        const NAME_MIN: f32 = 150.;
        const NAME_MAX: f32 = 340.;
        let id_below = rest < NAME_MIN + TREE_ID_W + 10.;
        let status = !id_below && rest >= NAME_MIN + TREE_ID_W + TREE_STATUS_W + 20.;
        let kind = status && rest >= NAME_MIN + TREE_ID_W + TREE_STATUS_W + TREE_TYPE_W + 30.;
        let version = kind && rest >= NAME_MIN + TREE_ID_W + TREE_STATUS_W + TREE_TYPE_W + TREE_VER_W + 40.;
        let used = if id_below { 0. } else { TREE_ID_W + 10. }
            + if kind { TREE_TYPE_W + 10. } else { 0. }
            + if status { TREE_STATUS_W + 10. } else { 0. }
            + if version { TREE_VER_W + 10. } else { 0. };
        let name_w = (rest - used).clamp(NAME_MIN.min(rest.max(0.)), NAME_MAX);
        Self { name_w, kind, status, version, id_below }
    }
}

/// «Visto hace…» corto para equipos apagados.
fn fmt_seen(d: &agentdesk_protocol::DeviceDto) -> String {
    let secs = (chrono::Utc::now() - d.last_heartbeat_at).num_seconds().max(0);
    let m = secs / 60;
    match m {
        0 => "Recién".into(),
        1..=59 => format!("Hace {m} min"),
        60..=2879 => format!("Hace {} h", m / 60),
        2880..=525_599 => format!("Hace {} días", m / 1440),
        _ => "Desconectado".into(),
    }
}

/// ID del equipo con botón de copiar que aparece al pasar el mouse por la fila.
fn tree_id_cell(did: Uuid, code: &str, column: bool, rowg: SharedString, p: Palette, cx: &mut Context<Client>) -> Div {
    let shown = group_id(code);
    let raw: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(2.))
        .when(column, |d| d.w(px(TREE_ID_W)))
        .child(div().font_family(MONO).text_xs().text_color(rgb(p.muted)).child(shown))
        .child(
            div().opacity(0.).group_hover(rowg, |s| s.opacity(1.)).child(
                icon_btn_sm(SharedString::from(format!("tree-copy-{did}")), IconName::Copy, "Copiar ID", false, p)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        cx.write_to_clipboard(ClipboardItem::new_string(raw.clone()));
                        this.server_status = "ID copiado al portapapeles".into();
                        cx.notify();
                    })),
            ),
        )
}

#[cfg(test)]
mod tree_cols_tests {
    use super::TreeCols;

    #[test]
    fn wide_window_shows_everything() {
        let c = TreeCols::for_width(1600., 0.);
        assert!(c.kind && c.status && c.version && !c.id_below);
        assert_eq!(c.name_w, 340.);
    }

    #[test]
    fn drawer_hides_version_first() {
        let c = TreeCols::for_width(1060., super::DRAWER_RESERVE);
        assert!(!c.id_below);
        assert!(c.status && !c.version);
    }

    #[test]
    fn type_column_goes_before_status() {
        let c = TreeCols::for_width(1180., super::DRAWER_RESERVE);
        assert!(c.status && c.kind && !c.version, "{c:?}");
        let c = TreeCols::for_width(1060., super::DRAWER_RESERVE);
        assert!(c.status && !c.kind, "{c:?}");
    }

    #[test]
    fn narrow_moves_id_below_name() {
        let c = TreeCols::for_width(520., super::DRAWER_RESERVE);
        assert!(c.id_below && !c.status && !c.version);
    }

    #[test]
    fn columns_never_exceed_the_row() {
        for w in (200..2000).step_by(10) {
            for r in [0., super::DRAWER_RESERVE] {
                let c = TreeCols::for_width(w as f32, r);
                assert!(c.name_w >= 0.);
                // Si hay columnas a la derecha del nombre, entran en el ancho.
                if !c.id_below {
                    let rest = w as f32 - 24. - 105. - 78. - (8. + r);
                    let used = c.name_w
                        + 128.
                        + if c.kind { 128. } else { 0. }
                        + if c.status { 130. } else { 0. }
                        + if c.version { 74. } else { 0. };
                    assert!(used <= rest + 0.5, "w={w} r={r} {c:?}");
                }
            }
        }
    }
}

impl Client {
    /// Fila de la vista de lista para una conexión directa (mismas columnas que un equipo).
    fn direct_list_row(&mut self, it: &crate::device_menu::DirectItem, compact: bool, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        use crate::client_type::ClientType;
        let (kind, id) = (it.kind, it.id);
        let rowg = SharedString::from(format!("dlx-{id}"));
        let is_sel = self.selected_direct == Some(id);
        let is_ssh = kind == ClientType::Ssh;
        let gname_tag = it.group.and_then(|g| self.groups.iter().find(|x| x.id == g)).map(|g| g.name.clone());
        let tile_icon: Icon = if is_ssh { Icon::new(IconName::SquareTerminal) } else { crate::os_icons::os_logo("windows") };
        let col = kind.color(p);
        let drag = crate::device_menu::DirectDrag { kind, id, label: it.title.clone(), p };
        div()
            .id(SharedString::from(format!("row-dx-{id}")))
            .on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()))
            .group(rowg.clone())
            .flex()
            .items_center()
            .gap_2()
            .h(px(52.))
            .px(px(20.))
            .border_b_1()
            .border_color(rgb(p.border))
            .cursor_pointer()
            .when(is_sel, |s| s.bg(rgb(p.active)))
            .when(!is_sel, |s| s.hover(|s| s.bg(rgb(p.raised))))
            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                this.selected_direct = Some(id);
                this.selected_device_id = None;
                if ev.click_count() >= 2 {
                    this.open_direct(kind, id, cx);
                }
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    this.open_direct_menu(kind, id, ev.position, cx);
                }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .size(px(30.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.))
                            .bg(rgba((col << 8) | 0x1F))
                            .text_color(rgb(col))
                            .child(tile_icon.size(px(16.))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .min_w_0()
                                    .child(div().text_sm().font_semibold().truncate().child(it.title.clone())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.))
                                    .min_w_0()
                                    .child(Icon::new(kind.icon()).size(px(11.)).text_color(rgb(col)))
                                    .child(div().text_xs().text_color(rgb(col)).child(kind.label()))
                                    .child(div().text_xs().font_family(MONO).text_color(rgb(p.muted)).truncate().child(it.target.clone())),
                            ),
                    ),
            )
            .child(div().w(px(104.)).flex_none().text_sm().text_color(rgb(p.faint)).child("—"))
            .child(div().w(px(104.)).flex_none().text_sm().text_color(rgb(p.faint)).child("Sin agente"))
            .when(!compact, |r| {
                r.child(
                    div()
                        .w(px(110.))
                        .flex_none()
                        .min_w_0()
                        .when_some(gname_tag, |x, g| x.child(tag(g, p)))
                        .when(it.group.is_none_or(|g| g == crate::device_menu::MY_DEVICES_GROUP), |x| {
                            x.child(div().text_color(rgb(p.faint)).child("—"))
                        }),
                )
                .child(div().w(px(92.)).flex_none())
                .child(div().w(px(76.)).flex_none().text_color(rgb(p.faint)).child("—"))
            })
            .child(
                div()
                    .w(px(150.))
                    .flex_none()
                    .flex()
                    .justify_end()
                    .gap(px(2.))
                    .when(!is_sel, |x| x.opacity(0.).group_hover(rowg, |s| s.opacity(1.)))
                    .when(is_ssh, |x| {
                        x.child(
                            icon_btn_sm(SharedString::from(format!("dlx-files-{id}")), IconName::FolderUp, "Archivos (SFTP)", false, p)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.open_direct_ssh_files(id, cx);
                                })),
                        )
                    })
                    .child(
                        icon_btn_sm(
                            SharedString::from(format!("dlx-go-{id}")),
                            if is_ssh { IconName::SquareTerminal } else { IconName::MousePointer2 },
                            "Conectar",
                            false,
                            p,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.open_direct(kind, id, cx);
                        })),
                    )
                    .child(
                        icon_btn_sm(SharedString::from(format!("dlx-more-{id}")), IconName::Ellipsis, "Más opciones", false, p).on_click(
                            cx.listener(move |this, ev: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.open_direct_menu(kind, id, ev.position(), cx);
                            }),
                        ),
                    ),
            )
    }

    /// Fila del árbol para una conexión directa (SSH / RDP de esta PC), con las mismas
    /// columnas que los equipos: nombre, dirección (en lugar del ID), tipo y estado.
    fn direct_tree_row(
        &mut self,
        it: &crate::device_menu::DirectItem,
        cols: TreeCols,
        reserve: f32,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        use crate::client_type::{type_chip, ClientType};
        let (kind, id) = (it.kind, it.id);
        let rowg = SharedString::from(format!("trow-{id}"));
        let is_sel = self.selected_direct == Some(id);
        let is_ssh = kind == ClientType::Ssh;
        let icon = if is_ssh {
            Icon::new(IconName::SquareTerminal).size(px(16.)).text_color(rgb(kind.color(p)))
        } else {
            crate::os_icons::os_logo("windows").size(px(16.)).text_color(rgb(kind.color(p)))
        };
        let target = div()
            .id(SharedString::from(format!("tree-x-addr-{id}")))
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .truncate()
            .font_family(MONO)
            .text_xs()
            .text_color(rgb(p.muted))
            .child(it.target.clone())
            .tooltip(tip(it.target.clone()));
        let name_line = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .w_full()
            .min_w_0()
            .child(div().flex_1().min_w_0().text_sm().truncate().child(it.title.clone()))
            .when(it.has_pw, |d| {
                d.child(
                    div()
                        .id(SharedString::from(format!("tree-x-pw-{id}")))
                        .child(Icon::new(IconName::KeyRound).size(px(12.)).text_color(rgb(p.faint)))
                        .tooltip(tip("Contraseña guardada en esta PC")),
                )
            })
            .when(!cols.kind, |d| d.child(type_chip(SharedString::from(format!("tree-x-ty-{id}")), kind, false, p)));
        let (name_col, id_col) = if cols.id_below {
            (div().flex().flex_col().flex_1().min_w_0().child(name_line).child(target), None)
        } else {
            (
                div().flex().flex_none().w(px(cols.name_w)).min_w_0().child(name_line),
                Some(div().flex().flex_none().w(px(TREE_ID_W)).min_w_0().overflow_hidden().child(target)),
            )
        };
        let drag = crate::device_menu::DirectDrag { kind, id, label: it.title.clone(), p };
        let has_services = it.has_services;
        div()
            .id(SharedString::from(format!("tree-x-{id}")))
            .group(rowg.clone())
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(if cols.id_below { 46. } else { 36. }))
            .pl(px(62.))
            .pr(px(8. + reserve))
            .rounded(px(8.))
            .cursor_pointer()
            .when(is_sel, |s| s.bg(rgb(p.active)))
            .when(!is_sel, |s| s.hover(|s| s.bg(rgb(p.raised))))
            // Sin agente no hay estado en línea: el lugar del punto queda vacío.
            .child(div().w(px(7.)).flex_none())
            .child(icon)
            .child(name_col)
            .children(id_col)
            .when(cols.kind, |r| r.child(div().w(px(TREE_TYPE_W)).flex_none().flex().child(type_chip(
                SharedString::from(format!("tree-x-ty-{id}")),
                kind,
                true,
                p,
            ))))
            .when(cols.status, |r| {
                r.child(
                    div()
                        .w(px(TREE_STATUS_W))
                        .flex_none()
                        .text_xs()
                        .text_color(rgb(p.faint))
                        .child("Sin agente"),
                )
            })
            .when(!cols.id_below, |r| r.child(div().flex_1()))
            .when(cols.version, |r| r.child(div().w(px(TREE_VER_W)).flex_none()))
            .child(
                div()
                    .flex()
                    .gap(px(2.))
                    .w(px(68.))
                    .justify_end()
                    .when(!is_sel, |x| x.opacity(0.).group_hover(rowg, |s| s.opacity(1.)))
                    .when(is_ssh, |x| {
                        x.child(
                            icon_btn_sm(SharedString::from(format!("tree-x-files-{id}")), IconName::FolderUp, "Archivos (SFTP)", false, p)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.open_direct_ssh_files(id, cx);
                                })),
                        )
                        .when(has_services, |x| {
                            x.child(
                                icon_btn_sm(SharedString::from(format!("tree-x-svc-{id}")), IconName::Globe, "Servicios web / proxy", true, p)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.open_service_popup_for_direct_ssh(id, window, cx);
                                    })),
                            )
                        })
                    })
                    .child(
                        icon_btn_sm(
                            SharedString::from(format!("tree-x-go-{id}")),
                            if is_ssh { IconName::SquareTerminal } else { IconName::MousePointer2 },
                            "Conectar",
                            false,
                            p,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.open_direct(kind, id, cx);
                        })),
                    ),
            )
            .on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()))
            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                this.selected_direct = Some(id);
                this.selected_device_id = None;
                // Doble clic conecta, igual que con los equipos.
                if ev.click_count() >= 2 {
                    this.open_direct(kind, id, cx);
                }
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    this.open_direct_menu(kind, id, ev.position, cx);
                }),
            )
    }
}

fn add_btn(id: &'static str, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(28.))
        .mr(px(4.))
        .rounded(px(8.))
        .bg(rgb(p.accent))
        .text_color(rgb(0xFFFFFF))
        .cursor_pointer()
        .hover(|s| s.opacity(0.85))
        .child(Icon::new(IconName::Plus).size(px(16.)))
        .tooltip(tip("Agregar: grupo, dispositivo o usuario"))
}

/// Fila de «Mis Dispositivos» en la columna de grupos, con su color propio.
fn my_devices_row(id: &'static str, count: usize, on: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(9.))
        .h(px(34.))
        .px(px(10.))
        .rounded(px(8.))
        .border_1()
        .border_color(transparent_black())
        .cursor_pointer()
        .text_sm()
        .font_semibold()
        .text_color(rgb(MY_DEVICES_COLOR))
        .bg(rgba((MY_DEVICES_COLOR << 8) | if on { 0x38 } else { 0x1A }))
        .hover(|s| s.bg(rgba((MY_DEVICES_COLOR << 8) | 0x30)))
        .child(Icon::new(IconName::House).size(px(16.)))
        .child(div().flex_1().min_w_0().truncate().child(MY_DEVICES))
        .child(div().text_xs().font_normal().text_color(rgb(p.faint)).child(count.to_string()))
}

/// Nombre de este equipo (el mismo que muestra la tarjeta del inicio).
pub fn local_hostname() -> String {
    hostname::get().ok().and_then(|h| h.into_string().ok()).unwrap_or_else(|| "Este equipo".into())
}

/// Marca «Este equipo» junto al nombre del equipo local.
fn local_badge(p: Palette) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .px(px(6.))
        .py(px(1.))
        .rounded(px(5.))
        .bg(rgba((p.accent << 8) | 0x22))
        .text_color(rgb(p.accent))
        .text_xs()
        .font_medium()
        .child(Icon::new(IconName::MonitorSmartphone).size(px(11.)))
        .child("Este equipo")
}

/// Desde cuántos segundos sin teclado ni mouse un equipo en línea se ve «Inactivo».
pub const IDLE_AFTER_SECS: u64 = 600;

/// "12 min", "3 h", "2 d".
pub fn fmt_idle(secs: u64) -> String {
    match secs {
        s if s < 3600 => format!("{} min", s / 60),
        s if s < 86_400 => format!("{} h", s / 3600),
        s => format!("{} d", s / 86_400),
    }
}

/// Lista de equipos del servidor (bloqueante; llamar desde el executor de fondo).
/// Una sesión del servidor sigue abierta (o esperando que el equipo la acepte). Las
/// rechazadas (`rejected`) nunca se abrieron: no cuentan.
pub fn session_is_live(status: &str) -> bool {
    matches!(status, "active" | "pending")
}

/// Hora local de inicio; con la fecha si no es de hoy.
fn session_start_label<T: chrono::TimeZone>(start: chrono::DateTime<T>, now: chrono::DateTime<T>) -> String
where
    T::Offset: std::fmt::Display,
{
    let fmt = if start.date_naive() == now.date_naive() { "%H:%M" } else { "%d/%m %H:%M" };
    start.format(fmt).to_string()
}

#[cfg(test)]
mod session_list_tests {
    // Sin `super::*`: gpui también exporta una macro `test`.
    use super::{session_is_live, session_start_label};
    use chrono::TimeZone;

    #[test]
    fn rejected_and_ended_sessions_are_not_live() {
        for s in ["active", "pending"] {
            assert!(session_is_live(s), "{s}");
        }
        for s in ["rejected", "ended", "closed"] {
            assert!(!session_is_live(s), "{s}");
        }
    }

    #[test]
    fn start_label_is_local_and_dated_when_not_today() {
        let tz = chrono::FixedOffset::west_opt(3 * 3600).unwrap();
        let start = chrono::Utc.with_ymd_and_hms(2026, 12, 17, 22, 42, 18).unwrap().with_timezone(&tz);
        assert_eq!(session_start_label(start, start + chrono::Duration::hours(1)), "19:42");
        assert_eq!(session_start_label(start, start + chrono::Duration::days(2)), "17/12 19:42");
    }
}

/// Escucha `/api/v1/events` (SSE) del servidor en un hilo aparte y marca `dirty` cuando un
/// equipo se conecta, se desconecta o se da de alta. Antes el estado tardaba hasta 20 s en
/// cambiar y la reconexión automática esperaba a ese refresco.
#[derive(Default)]
pub struct DeviceEvents {
    creds: std::sync::Arc<std::sync::Mutex<Option<(String, String)>>>,
    dirty: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Eventos del calendario (tipo, recurso, resumen) para la interfaz.
    calendar: std::sync::Arc<std::sync::Mutex<Vec<(String, String, String)>>>,
    started: bool,
}

impl DeviceEvents {
    pub fn set_creds(&mut self, creds: Option<(String, String)>) {
        if let Ok(mut c) = self.creds.lock() {
            if *c != creds {
                *c = creds;
            }
        }
        if !self.started {
            self.started = true;
            let creds = self.creds.clone();
            let dirty = self.dirty.clone();
            let calendar = self.calendar.clone();
            std::thread::Builder::new()
                .name("agentdesk-events".into())
                .spawn(move || device_events_loop(creds, dirty, calendar))
                .ok();
        }
    }

    pub fn take_dirty(&self) -> bool {
        self.dirty.swap(false, std::sync::atomic::Ordering::AcqRel)
    }

    pub fn take_calendar(&self) -> Vec<(String, String, String)> {
        self.calendar.lock().map(|mut v| std::mem::take(&mut *v)).unwrap_or_default()
    }
}

fn device_events_loop(
    creds: std::sync::Arc<std::sync::Mutex<Option<(String, String)>>>,
    dirty: std::sync::Arc<std::sync::atomic::AtomicBool>,
    calendar: std::sync::Arc<std::sync::Mutex<Vec<(String, String, String)>>>,
) {
    use std::io::BufRead;
    loop {
        let cur = creds.lock().ok().and_then(|c| c.clone());
        let Some((base, tok)) = cur else {
            std::thread::sleep(std::time::Duration::from_secs(2));
            continue;
        };
        let resp = reqwest::blocking::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(10))
            // Sin timeout total: la conexión queda abierta; el servidor manda keep-alive.
            .timeout(None)
            .build()
            .ok()
            .and_then(|c| c.get(format!("{base}/api/v1/events")).bearer_auth(&tok).send().ok())
            .filter(|r| r.status().is_success());
        if let Some(resp) = resp {
            // Al (re)conectar puede haberse perdido algo: refrescar una vez.
            dirty.store(true, std::sync::atomic::Ordering::Release);
            let mut cur_event = String::new();
            for line in std::io::BufReader::new(resp).lines() {
                let Ok(line) = line else { break };
                if let Some(ev) = line.strip_prefix("event:") {
                    cur_event = ev.trim().to_string();
                    if matches!(ev.trim(), "device.online" | "device.offline" | "device.enrolled") {
                        dirty.store(true, std::sync::atomic::Ordering::Release);
                    }
                } else if let Some(data) = line.strip_prefix("data:") {
                    if cur_event.starts_with("calendar.") {
                        if let Ok(v) = serde_json::from_str::<serde_json::Value>(data.trim()) {
                            let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
                            if let Ok(mut q) = calendar.lock() {
                                if q.len() < 50 {
                                    q.push((cur_event.clone(), s("resource_id"), s("summary")));
                                }
                            }
                        }
                    }
                } else if line.is_empty() {
                    cur_event.clear();
                }
                // Cambió la cuenta o el servidor: volver a conectar con lo nuevo.
                if creds.lock().ok().and_then(|c| c.clone()) != Some((base.clone(), tok.clone())) {
                    break;
                }
            }
        }
        std::thread::sleep(std::time::Duration::from_secs(5));
    }
}

pub fn fetch_devices(base: &str, tok: &str) -> Result<Vec<agentdesk_protocol::DeviceDto>, String> {
    reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?
        .get(format!("{base}/api/v1/devices"))
        .bearer_auth(tok)
        .send()
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?
        .json::<Vec<serde_json::Value>>()
        .map_err(|e| e.to_string())
        .map(crate::client_type::parse_device_list)
}
