//! Configuración de AgentDesk AI como ventana emergente (proveedor, modelo y
//! esfuerzo de razonamiento con desplegables) y selectores compactos del panel
//! de chat. Nada se sale de su caja: todo apila en columnas de ancho fijo.

use crate::theme::Palette;
use crate::ui::*;
use crate::Client;
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::input::Input;
use gpui_kit::component::scroll::{Scrollable, ScrollableElement};
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

pub const DEFAULT_EFFORTS: [&str; 4] = ["low", "medium", "high", "xhigh"];

/// Nombre corto en castellano del esfuerzo de razonamiento.
pub fn effort_label(e: &str) -> &'static str {
    match e.trim().to_ascii_lowercase().as_str() {
        "minimal" => "Mínimo",
        "low" => "Bajo",
        "medium" => "Medio",
        "high" => "Alto",
        "xhigh" => "Máximo",
        _ => "Alto",
    }
}

pub fn provider_label(p: &str) -> &'static str {
    match p {
        "chat_gpt_o_auth" => "ChatGPT",
        "openai_api" => "OpenAI API",
        "ollama_local" => "Ollama local",
        _ => "Deshabilitada",
    }
}

pub fn provider_icon(p: &str) -> IconName {
    match p {
        "chat_gpt_o_auth" => IconName::BotMessageSquare,
        "openai_api" => IconName::KeyRound,
        "ollama_local" => IconName::HardDrive,
        _ => IconName::BotOff,
    }
}

/// Botón que abre un desplegable: icono, texto truncado y chevron.
pub(crate) fn drop_btn(
    id: impl Into<ElementId>,
    icon: IconName,
    text: impl Into<SharedString>,
    open: bool,
    p: Palette,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(34.))
        .px(px(10.))
        .min_w_0()
        .rounded(px(9.))
        .border_1()
        .border_color(rgb(if open { p.accent } else { p.border }))
        .bg(rgb(p.canvas))
        .cursor_pointer()
        .text_sm()
        .text_color(rgb(p.text))
        .hover(|s| s.border_color(rgb(p.line2)))
        .child(Icon::new(icon).size(px(15.)).text_color(rgb(p.muted)))
        .child(div().flex_1().min_w_0().truncate().child(text.into()))
        .child(
            Icon::new(if open { IconName::ChevronUp } else { IconName::ChevronDown })
                .size(px(14.))
                .text_color(rgb(p.muted)),
        )
}

/// Lista desplegada (con scroll propio) debajo de un `drop_btn`.
pub(crate) fn drop_list(id: impl Into<ElementId>, max_h: f32, p: Palette) -> Scrollable<Stateful<Div>> {
    div()
        .id(id)
        .flex()
        .flex_col()
        .gap(px(2.))
        .p(px(4.))
        .max_h(px(max_h))
        .overflow_y_scrollbar()
        .rounded(px(10.))
        .border_1()
        .border_color(rgb(p.border))
        .bg(rgb(p.panel))
        .shadow_sm()
}

/// Lista que flota debajo de su botón, sin empujar ni agrandar el formulario. Va dentro de un
/// contenedor `relative()` junto a un `drop_btn`.
pub(crate) fn drop_float(list: impl IntoElement) -> Deferred {
    deferred(
        div()
            .absolute()
            .top(px(38.))
            .left_0()
            .right_0()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(list),
    )
    .with_priority(1)
}

pub(crate) fn drop_item(id: impl Into<ElementId>, text: impl Into<SharedString>, on: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(30.))
        .px(px(8.))
        .rounded(px(7.))
        .cursor_pointer()
        .text_sm()
        .text_color(rgb(if on { p.accent } else { p.text }))
        .when(on, |d| d.bg(rgb(p.active)))
        .hover(|s| s.bg(rgb(p.raised)))
        .child(div().flex_1().min_w_0().truncate().child(text.into()))
        .when(on, |d| d.child(Icon::new(IconName::Check).size(px(14.))))
}

pub(crate) fn field_label(text: impl Into<SharedString>, p: Palette) -> Div {
    div().text_xs().font_medium().text_color(rgb(p.muted)).child(text.into())
}

impl Client {
    /// Modelo por defecto guardado (o el elegido sin guardar todavía).
    pub fn ai_default_model(&self) -> String {
        if !self.ai_selected_model.trim().is_empty() {
            return self.ai_selected_model.clone();
        }
        self.ai_settings
            .as_ref()
            .map(|s| s.model.clone())
            .filter(|m| !m.trim().is_empty())
            .unwrap_or_else(|| "gpt-6-luna".into())
    }

    pub fn ai_default_effort(&self) -> String {
        if self.ai_reasoning_effort.trim().is_empty() {
            "high".into()
        } else {
            self.ai_reasoning_effort.clone()
        }
    }

    /// Modelo/esfuerzo que usa el chat (puede diferir del valor por defecto).
    pub fn ai_chat_effective(&self) -> (String, String) {
        let m = if self.ai_chat_model.trim().is_empty() { self.ai_default_model() } else { self.ai_chat_model.clone() };
        let e = if self.ai_chat_effort.trim().is_empty() { self.ai_default_effort() } else { self.ai_chat_effort.clone() };
        (m, e)
    }

    pub fn ai_efforts_for(&self, model: &str) -> Vec<String> {
        self.ai_models_info
            .iter()
            .find(|(id, _, _)| id == model)
            .map(|(_, _, e)| e.clone())
            .filter(|e| !e.is_empty())
            .unwrap_or_else(|| DEFAULT_EFFORTS.iter().map(|s| s.to_string()).collect())
    }

    pub fn ai_model_label(&self, model: &str) -> String {
        self.ai_models_info
            .iter()
            .find(|(id, _, _)| id == model)
            .map(|(_, l, _)| l.clone())
            .unwrap_or_else(|| model.to_string())
    }

    pub fn open_ai_config(&mut self, cx: &mut Context<Self>) {
        self.ai_cfg_open = true;
        self.ai_cfg_drop = None;
        self.load_ai_usage(cx);
        if self.ai_models_info.is_empty() && self.is_ai_connected() {
            self.load_ai_models(cx);
        }
        cx.notify();
    }

    /// Tarjeta resumen de Ajustes › AgentDesk AI; la edición vive en el popup.
    pub fn render_ai_summary_card(&mut self, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let prov = self.ai_provider.clone();
        let connected = self.is_ai_connected();
        let model = self.ai_default_model();
        let effort = self.ai_default_effort();
        card(p)
            .flex()
            .flex_col()
            .gap_3()
            .px(px(20.))
            .py(px(18.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(44.))
                            .rounded(px(11.))
                            .bg(rgb(p.active))
                            .text_color(rgb(p.accent))
                            .child(Icon::new(provider_icon(&prov)).size(px(22.))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(div().text_base().font_semibold().child(provider_label(&prov)))
                                    .child(if connected {
                                        status_pill("Conectada", p.success, p.badge_ok_bg)
                                    } else if prov == "disabled" {
                                        status_pill("Apagada", p.muted, p.raised)
                                    } else {
                                        status_pill("Sin vincular", p.warning, p.warn_soft)
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .text_sm()
                                    .text_color(rgb(p.muted))
                                    .child(Icon::new(IconName::Cpu).size(px(14.)))
                                    .child(div().min_w_0().truncate().child(self.ai_model_label(&model)))
                                    .child(div().text_color(rgb(p.faint)).child("·"))
                                    .child(Icon::new(IconName::Brain).size(px(14.)))
                                    .child(effort_label(&effort)),
                            ),
                    )
                    .child(
                        primary_btn("ai-open-cfg", Some(IconName::Settings2), "Configurar", p)
                            .on_click(cx.listener(|this, _, _, cx| this.open_ai_config(cx))),
                    ),
            )
            .when(!self.ai_status.is_empty(), |d| {
                d.child(div().text_xs().text_color(rgb(p.faint)).child(self.ai_status.clone()))
            })
    }

    /// Ventana emergente de configuración IA.
    pub fn render_ai_config_popup(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        if !self.ai_cfg_open {
            return None;
        }
        let prov = self.ai_provider.clone();
        let oauth = prov == "chat_gpt_o_auth";
        let oauth_connected = self.ai_settings.as_ref().is_some_and(|s| s.oauth_connected);
        let model = self.ai_default_model();
        let effort = self.ai_default_effort();
        let efforts = self.ai_efforts_for(&model);
        let drop = self.ai_cfg_drop;
        let models = self.ai_models_info.clone();
        let device_code = self.ai_device_code_view();

        let provider_seg = div()
            .flex()
            .gap(px(4.))
            .p(px(3.))
            .rounded(px(10.))
            .bg(rgb(p.raised))
            .children(
                [
                    ("chat_gpt_o_auth", "ChatGPT"),
                    ("openai_api", "API"),
                    ("ollama_local", "Ollama"),
                    ("disabled", "Apagada"),
                ]
                .into_iter()
                .map(|(v, l)| {
                    let on = prov == v;
                    let vs = v.to_string();
                    div()
                        .id(SharedString::from(format!("aicfg-prov-{v}")))
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(6.))
                        .h(px(32.))
                        .rounded(px(8.))
                        .cursor_pointer()
                        .text_xs()
                        .font_medium()
                        .text_color(rgb(if on { p.text } else { p.muted }))
                        .when(on, |d| d.bg(rgb(p.canvas)).shadow_sm())
                        .hover(|s| s.text_color(rgb(p.text)))
                        .child(Icon::new(provider_icon(v)).size(px(15.)))
                        .child(div().truncate().child(l))
                        .tooltip(tip(provider_label(v)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.ai_provider = vs.clone();
                            this.ai_cfg_drop = None;
                            cx.notify();
                        }))
                }),
            );

        let model_text = if models.is_empty() && model.trim().is_empty() {
            "Elegí un modelo".to_string()
        } else {
            self.ai_model_label(&model)
        };
        let pickers = div()
            .flex()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(field_label("Modelo", p))
                    .child(
                        drop_btn("aicfg-model", IconName::Cpu, model_text, drop == Some("model"), p).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.ai_cfg_drop = if this.ai_cfg_drop == Some("model") { None } else { Some("model") };
                                if this.ai_models_info.is_empty() {
                                    this.load_ai_models(cx);
                                }
                                cx.notify();
                            }),
                        ),
                    ),
            )
            .child(
                div()
                    .w(px(150.))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(field_label("Razonamiento", p))
                    .child(
                        drop_btn("aicfg-effort", IconName::Brain, effort_label(&effort), drop == Some("effort"), p)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.ai_cfg_drop =
                                    if this.ai_cfg_drop == Some("effort") { None } else { Some("effort") };
                                cx.notify();
                            })),
                    ),
            );

        let list = match drop {
            Some("model") => Some(
                drop_list("aicfg-model-list", 200., p)
                    .when(models.is_empty(), |d| {
                        d.child(div().p_2().text_xs().text_color(rgb(p.muted)).child(
                            if self.is_ai_connected() {
                                "Cargando modelos…"
                            } else {
                                "Conectá el proveedor para ver sus modelos."
                            },
                        ))
                    })
                    .children(models.into_iter().map(|(id, label, _)| {
                        let on = id == model;
                        let idc = id.clone();
                        drop_item(SharedString::from(format!("aicfg-m-{id}")), label, on, p).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.ai_selected_model = idc.clone();
                                this.ai_chat_model = idc.clone();
                                let effs = this.ai_efforts_for(&idc);
                                if !effs.contains(&this.ai_reasoning_effort) {
                                    if let Some(e) = effs.iter().find(|e| *e == "high").or(effs.first()) {
                                        this.ai_reasoning_effort = e.clone();
                                        this.ai_chat_effort = e.clone();
                                    }
                                }
                                this.ai_cfg_drop = None;
                                cx.notify();
                            },
                        ))
                    })),
            ),
            Some("effort") => Some(drop_list("aicfg-effort-list", 200., p).children(efforts.into_iter().map(|e| {
                let on = e == effort;
                let ec = e.clone();
                drop_item(SharedString::from(format!("aicfg-e-{e}")), effort_label(&e), on, p).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.ai_reasoning_effort = ec.clone();
                        this.ai_chat_effort = ec.clone();
                        this.ai_cfg_drop = None;
                        cx.notify();
                    },
                ))
            }))),
            _ => None,
        };

        let ctx_editor = self.render_ai_context_editor(p, cx);
        let body = div()
            .id("aicfg-body")
            .flex()
            .flex_col()
            .gap_4()
            .px(px(20.))
            .py(px(16.))
            .max_h(px(520.))
            .overflow_y_scrollbar()
            .child(div().flex().flex_col().gap(px(5.)).child(field_label("Proveedor", p)).child(provider_seg))
            .when(oauth, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(if oauth_connected {
                            status_pill("Cuenta ChatGPT vinculada", p.success, p.badge_ok_bg)
                        } else {
                            status_pill("Sin vincular", p.warning, p.warn_soft)
                        })
                        .child(div().flex_1())
                        .when(!oauth_connected, |d| {
                            d.child(
                                primary_btn("aicfg-link", Some(IconName::Link), "Vincular", p)
                                    .on_click(cx.listener(|this, _, _, cx| this.connect_chatgpt(cx))),
                            )
                        })
                        .when(oauth_connected, |d| {
                            d.child(
                                icon_btn_sm("aicfg-unlink", IconName::Unlink, "Desvincular ChatGPT", false, p)
                                    .on_click(cx.listener(|this, _, _, cx| this.disconnect_chatgpt(cx))),
                            )
                        }),
                )
            })
            .when_some(device_code.filter(|_| oauth), |d, el| d.child(el))
            .when(oauth && !oauth_connected, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(Input::new(&self.ai_callback_paste_in).flex_1().min_w_0())
                        .child(
                            icon_btn_sm("aicfg-manual", IconName::Check, "Completar con la URL pegada", false, p)
                                .on_click(cx.listener(|this, _, window, cx| this.complete_oauth_manual(window, cx))),
                        ),
                )
            })
            .when(prov == "openai_api" || prov == "ollama_local", |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(5.))
                        .child(field_label("Servidor", p))
                        .child(Input::new(&self.ai_base_url_in).w_full()),
                )
                .when(prov == "openai_api", |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(5.))
                            .child(field_label("Clave API", p))
                            .child(Input::new(&self.ai_api_key_in).w_full().mask_toggle()),
                    )
                })
                .when(self.ai_models_info.is_empty(), |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(5.))
                            .child(field_label("Modelo (manual)", p))
                            .child(Input::new(&self.ai_model_in).w_full()),
                    )
                })
            })
            .when(prov != "disabled", |d| d.child(pickers))
            .when_some(self.render_ai_usage_row(p).filter(|_| oauth), |d, u| {
                d.child(div().flex().flex_col().gap(px(5.)).child(field_label("Uso de la cuenta ChatGPT", p)).child(u))
            })
            .when_some(list, |d, l| d.child(l))
            .when(prov != "disabled", |d| d.child(div().h(px(1.)).bg(rgb(p.border))).child(ctx_editor))
            .when(!self.ai_status.is_empty(), |d| {
                d.child(div().text_xs().text_color(rgb(p.faint)).child(self.ai_status.clone()))
            });

        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x0000_0066))
                .child(
                    div()
                        .id("aicfg-popup")
                        .flex()
                        .flex_col()
                        .w(px(480.))
                        .rounded(px(14.))
                        .border_1()
                        .border_color(rgb(p.border))
                        .bg(rgb(p.panel))
                        .shadow_lg()
                        .overflow_hidden()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .px(px(20.))
                                .pt(px(16.))
                                .child(Icon::new(IconName::Sparkles).size(px(18.)).text_color(rgb(p.accent)))
                                .child(div().flex_1().text_base().font_semibold().child("AgentDesk AI"))
                                .child(
                                    icon_btn_sm("aicfg-refresh", IconName::RefreshCw, "Recargar modelos", false, p)
                                        .on_click(cx.listener(|this, _, _, cx| this.load_ai_models(cx))),
                                )
                                .child(icon_btn_sm("aicfg-close", IconName::X, "Cerrar", false, p).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.ai_cfg_open = false;
                                        cx.notify();
                                    }),
                                )),
                        )
                        .child(body)
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap_2()
                                .px(px(20.))
                                .py(px(14.))
                                .border_t_1()
                                .border_color(rgb(p.border))
                                .child(ghost_btn("aicfg-cancel", None, "Cancelar", p).on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.ai_cfg_open = false;
                                        cx.notify();
                                    },
                                )))
                                .child(primary_btn("aicfg-save", Some(IconName::Save), "Guardar", p).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.save_ai_settings(cx);
                                        this.ai_cfg_open = false;
                                        cx.notify();
                                    }),
                                )),
                        ),
                ),
        )
    }

    /// Caja con el código de vinculación OAuth (Device Code), si hay uno activo.
    fn ai_device_code_view(&mut self) -> Option<Div> {
        let (code, _url) = self.oauth_device_code.clone()?;
        let p = self.palette();
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .p_3()
                .rounded(px(10.))
                .border_1()
                .border_color(rgb(p.accent))
                .bg(rgb(p.active))
                .child(div().text_xs().text_color(rgb(p.muted)).child("Código de vinculación (ya copiado):"))
                .child(div().font_family(MONO).text_2xl().font_bold().text_color(rgb(p.accent)).child(code))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(p.muted))
                        .child("Pegalo en auth.openai.com/codex/device, que se abrió en el navegador."),
                ),
        )
    }

    /// Fila compacta del chat IA: equipo de contexto, RMM y modelo·esfuerzo en
    /// un único desplegable (sin repetir chips).
    pub fn render_ai_chat_controls(&mut self, p: Palette, cx: &mut Context<Self>) -> Div {
        let drop = self.ai_chat_drop;
        let (model, effort) = self.ai_chat_effective();
        let efforts = self.ai_efforts_for(&model);
        let dev_name = self
            .ai_device_idx
            .checked_sub(1)
            .and_then(|i| self.devices.get(i))
            .map(|d| d.hostname.clone())
            .unwrap_or_else(|| "General".into());
        let row = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                drop_btn("chat-dev-drop", IconName::Monitor, dev_name, drop == Some("device"), p)
                    .flex_1()
                    .tooltip(tip("Equipo de contexto"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.ai_chat_drop = if this.ai_chat_drop == Some("device") { None } else { Some("device") };
                        cx.notify();
                    })),
            )
            .child(
                icon_btn_sm(
                    "chat-tog-rmm",
                    IconName::Activity,
                    if self.ai_include_diag {
                        "Diagnóstico RMM incluido (clic para quitar)"
                    } else {
                        "Sin diagnóstico RMM (clic para incluir)"
                    },
                    self.ai_include_diag,
                    p,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.ai_include_diag = !this.ai_include_diag;
                    cx.notify();
                })),
            )
            .when_some(
                self.ai_device_idx.checked_sub(1).and_then(|i| self.devices.get(i)).map(|d| d.id),
                |d, did| {
                    d.child(
                        icon_btn_sm("chat-ai-logs", IconName::ScrollText, "Analizar logs del equipo con IA", false, p)
                            .on_click(cx.listener(move |this, _, _, cx| this.analyze_logs_with_ai(did, cx))),
                    )
                },
            )
            .child(
                icon_btn_sm("chat-open-cfg", IconName::Settings2, "Configuración IA", false, p)
                    .on_click(cx.listener(|this, _, _, cx| this.open_ai_config(cx))),
            );
        let model_row = drop_btn(
            "chat-model-drop",
            IconName::Cpu,
            format!("{} · {}", self.ai_model_label(&model), effort_label(&effort)),
            drop == Some("model"),
            p,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.ai_chat_drop = if this.ai_chat_drop == Some("model") { None } else { Some("model") };
            if this.ai_chat_drop.is_some() && this.ai_models_info.is_empty() {
                this.load_ai_models(cx);
            }
            cx.notify();
        }));

        let list = match drop {
            Some("device") => {
                let mut l = drop_list("chat-dev-list", 200., p).child(
                    drop_item("chat-dev-none", "General (sin equipo)", self.ai_device_idx == 0, p).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.ai_device_idx = 0;
                            this.ai_chat_drop = None;
                            this.start_new_ai_session(cx);
                            this.load_ai_chat_sessions(cx);
                        }),
                    ),
                );
                for (i, d) in self.devices.iter().enumerate() {
                    let idx = i + 1;
                    l = l.child(
                        drop_item(
                            SharedString::from(format!("chat-dev-{i}")),
                            d.hostname.clone(),
                            self.ai_device_idx == idx,
                            p,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.ai_device_idx = idx;
                            this.ai_chat_drop = None;
                            this.start_new_ai_session(cx);
                            this.load_ai_chat_sessions(cx);
                        })),
                    );
                }
                Some(l)
            }
            Some("model") => {
                let models = self.ai_models_info.clone();
                Some(
                    drop_list("chat-model-list", 240., p)
                        .when(models.is_empty(), |d| {
                            d.child(div().p_2().text_xs().text_color(rgb(p.muted)).child("Cargando modelos…"))
                        })
                        .children(models.into_iter().map(|(id, label, _)| {
                            let on = id == model;
                            let idc = id.clone();
                            drop_item(SharedString::from(format!("chat-m-{id}")), label, on, p).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.ai_chat_model = idc.clone();
                                    cx.notify();
                                }),
                            )
                        }))
                        .child(div().h(px(1.)).my(px(4.)).bg(rgb(p.border)))
                        .child(
                            div().flex().gap(px(4.)).children(efforts.into_iter().map(|e| {
                                let on = e == effort;
                                let ec = e.clone();
                                div()
                                    .id(SharedString::from(format!("chat-e-{e}")))
                                    .flex_1()
                                    .flex()
                                    .justify_center()
                                    .py(px(5.))
                                    .rounded(px(7.))
                                    .cursor_pointer()
                                    .text_xs()
                                    .font_medium()
                                    .text_color(rgb(if on { p.accent } else { p.muted }))
                                    .when(on, |d| d.bg(rgb(p.active)))
                                    .hover(|s| s.bg(rgb(p.raised)))
                                    .child(effort_label(&e))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.ai_chat_effort = ec.clone();
                                        this.ai_chat_drop = None;
                                        cx.notify();
                                    }))
                            })),
                        ),
                )
            }
            _ => None,
        };

        // La lista va pegada debajo del botón que la abrió.
        let (dev_list, model_list) = if drop == Some("device") { (list, None) } else { (None, list) };
        let usage = self.render_ai_usage_row(p);
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .when_some(usage, |d, u| d.child(u))
            .child(row)
            .when_some(dev_list, |d, l| d.child(l))
            .child(model_row)
            .when_some(model_list, |d, l| d.child(l))
    }
}

/// Uso de la cuenta ChatGPT que informa el servidor (`GET /api/v1/ai/usage`).
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct UsageWindow {
    pub used_percent: f64,
    pub window_minutes: Option<i64>,
    pub resets_in_seconds: Option<i64>,
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct UsageSnapshot {
    pub primary: Option<UsageWindow>,
    pub secondary: Option<UsageWindow>,
    #[serde(default)]
    pub plan_type: Option<String>,
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct AiUsageInfo {
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub usage: Option<UsageSnapshot>,
    #[serde(default)]
    pub requests_5h: i64,
    #[serde(default)]
    pub requests_7d: i64,
}

fn fmt_reset(secs: Option<i64>) -> String {
    match secs {
        Some(s) if s >= 3600 * 24 => format!("se renueva en {} d", s / 86400),
        Some(s) if s >= 3600 => format!("se renueva en {} h {} min", s / 3600, (s % 3600) / 60),
        Some(s) => format!("se renueva en {} min", (s / 60).max(1)),
        None => String::new(),
    }
}

fn window_label(w: &UsageWindow, fallback: &str) -> String {
    match w.window_minutes {
        Some(m) if m >= 60 * 24 * 6 => "Semana".into(),
        Some(m) if m >= 60 => format!("{} h", m / 60),
        _ => fallback.into(),
    }
}

/// Barra de uso: rótulo, barra y porcentaje; el tooltip dice cuándo se renueva.
fn usage_bar(id: &'static str, label: String, w: &UsageWindow, p: Palette) -> Stateful<Div> {
    let pct = w.used_percent.clamp(0.0, 100.0) as f32;
    let col = crate::theme::bar_color(p, pct);
    let tip_text = format!("{label}: {:.0}% usado · {}", pct, fmt_reset(w.resets_in_seconds));
    div()
        .id(id)
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_xs()
        .child(div().flex_none().text_color(rgb(p.muted)).child(label))
        .child(
            div()
                .flex_1()
                .h(px(5.))
                .rounded_full()
                .bg(rgb(p.raised))
                .overflow_hidden()
                .child(div().h_full().w(relative(pct / 100.0)).rounded_full().bg(rgb(col))),
        )
        .child(div().flex_none().font_family(MONO).text_color(rgb(p.muted)).child(format!("{pct:.0}%")))
        .tooltip(tip(tip_text))
}

#[cfg(windows)]
pub(crate) fn trigger_voice_typing() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VIRTUAL_KEY, VK_LWIN,
    };
    std::thread::spawn(|| {
        // Dejar que el campo tome el foco antes de abrir el dictado de Windows (Win+H).
        std::thread::sleep(std::time::Duration::from_millis(180));
        let key = |vk: VIRTUAL_KEY, up: bool| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() },
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        let h = VIRTUAL_KEY(b'H' as u16);
        let seq = [key(VK_LWIN, false), key(h, false), key(h, true), key(VK_LWIN, true)];
        unsafe {
            let _ = SendInput(&seq, std::mem::size_of::<INPUT>() as i32);
        }
    });
}

#[cfg(not(windows))]
pub(crate) fn trigger_voice_typing() {}

impl Client {
    pub fn load_ai_usage(&mut self, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    reqwest::blocking::Client::builder()
                        .timeout(std::time::Duration::from_secs(20))
                        .build()
                        .ok()?
                        .get(format!("{base}/api/v1/ai/usage"))
                        .bearer_auth(tok)
                        .send()
                        .ok()?
                        .json::<AiUsageInfo>()
                        .ok()
                })
                .await;
            this.update(cx, |this, cx| {
                if res.is_some() {
                    this.ai_usage = res;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Fila con el uso de ChatGPT (5 h y semana). Sin datos, muestra las consultas.
    pub fn render_ai_usage_row(&self, p: Palette) -> Option<Div> {
        let info = self.ai_usage.as_ref()?;
        let mut row = div().flex().items_center().gap_3();
        match info.usage.as_ref() {
            Some(u) if u.primary.is_some() || u.secondary.is_some() => {
                if let Some(w) = &u.primary {
                    row = row.child(usage_bar("ai-use-5h", window_label(w, "5 h"), w, p));
                }
                if let Some(w) = &u.secondary {
                    row = row.child(usage_bar("ai-use-wk", window_label(w, "Semana"), w, p));
                }
            }
            _ => {
                row = row.child(div().text_xs().text_color(rgb(p.faint)).child(format!(
                    "{} consultas en 5 h · {} en 7 días",
                    info.requests_5h, info.requests_7d
                )));
            }
        }
        Some(row)
    }

    /// Enfoca la pregunta y abre el dictado por voz de Windows.
    pub fn start_ai_dictation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ai_prompt.update(cx, |st, cx| st.focus(window, cx));
        self.ai_status = "Dictado: hablá y el texto aparece en la pregunta (Win+H)".into();
        trigger_voice_typing();
        cx.notify();
    }
}
