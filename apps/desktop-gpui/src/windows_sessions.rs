use crate::{subtle_button, Client, ManagedConnect, Palette, WindowsSessionPicker};
use agentdesk_protocol::WindowsSession;
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::time::Duration;
use uuid::Uuid;

impl Client {
    pub(super) fn choose_windows_session(
        &mut self,
        request: ManagedConnect,
        allow_control: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(auth) = &self.auth else { return };
        let token = auth.token.clone();
        let device_id = request.device_id;
        let base = self.base_url(cx);
        let id = Uuid::new_v4();
        self.windows_session_picker = Some(WindowsSessionPicker {
            id,
            request,
            allow_control,
            sessions: None,
            error: None,
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let response = reqwest::blocking::Client::builder()
                        .timeout(Duration::from_secs(8))
                        .build()
                        .map_err(|e| e.to_string())?
                        .get(format!(
                            "{base}/api/v1/devices/{device_id}/windows-sessions"
                        ))
                        .bearer_auth(token)
                        .send()
                        .map_err(|e| e.to_string())?;
                    if response.status() == reqwest::StatusCode::NOT_FOUND {
                        return Ok(Vec::new());
                    }
                    response
                        .error_for_status()
                        .map_err(|e| e.to_string())?
                        .json::<Vec<WindowsSession>>()
                        .map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(picker) = this.windows_session_picker.as_mut().filter(|p| p.id == id)
                else {
                    return;
                };
                match result {
                    // Juan (2026-12-08): siempre preguntar consola o sesión antes de conectar,
                    // aunque no haya sesiones RDP abiertas.
                    Ok(sessions) => {
                        if sessions.is_empty()
                            && this.cfg.windows_session_users.contains_key(&device_id.to_string())
                        {
                            picker.error = Some("La sesión recordada ya no está disponible.".into());
                        }
                        picker.sessions = Some(sessions);
                    }
                    Err(_) => {
                        picker.error = Some("No se pudieron consultar las sesiones RDP.".into())
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn connect_windows_destination(
        &mut self,
        session: Option<WindowsSession>,
        cx: &mut Context<Self>,
    ) {
        let Some(picker) = self.windows_session_picker.take() else {
            return;
        };
        let mut request = picker.request;
        let device = request.device_id.to_string();
        if let Some(session) = session {
            self.cfg
                .windows_session_users
                .insert(device, session.username.clone());
            request.label = format!(
                "{} · {} (RDP {})",
                request.label, session.username, session.key.id
            );
            request.windows_session = Some(session.key);
            request.consent = true;
        } else {
            self.cfg.windows_session_users.remove(&device);
        }
        let _ = self.cfg.save(&self.config_path);
        self.begin_managed_connection(request, picker.allow_control, false, cx);
        cx.notify();
    }

    pub(super) fn render_windows_session_picker(
        &self,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let picker = self.windows_session_picker.as_ref()?;
        let preferred = self
            .cfg
            .windows_session_users
            .get(&picker.request.device_id.to_string());
        let mut sessions = picker.sessions.clone().unwrap_or_default();
        let unique_preference =
            preferred.filter(|user| sessions.iter().filter(|s| &s.username == *user).count() == 1);
        sessions.sort_by_key(|s| (unique_preference != Some(&s.username), s.key.id));
        let row = |id, icon, label: String| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap_3()
                .px_3()
                .py_2()
                .rounded_md()
                .cursor_pointer()
                .hover(|d| d.bg(rgb(p.raised)))
                .child(Icon::new(icon).size(px(18.)))
                .child(div().text_sm().child(label))
        };
        let mut targets = div()
            .id("windows-session-targets")
            .max_h(px(320.))
            .overflow_y_scroll()
            .child(
                row(
                    SharedString::from("windows-console"),
                    IconName::Monitor,
                    "Consola local".into(),
                )
                .on_click(cx.listener(|this, _, _, cx| this.connect_windows_destination(None, cx))),
            );
        for session in sessions {
            let label = format!("{} · RDP {}", session.username, session.key.id);
            let preferred = unique_preference == Some(&session.username);
            targets = targets.child(
                row(
                    SharedString::from(format!("windows-session-{}", session.key.id)),
                    IconName::User,
                    label,
                )
                .when(preferred, |d| d.bg(rgb(p.raised)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.connect_windows_destination(Some(session.clone()), cx)
                })),
            );
        }
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x00000088))
                .child(
                    div()
                        .w(px(410.))
                        .flex()
                        .flex_col()
                        .gap_3()
                        .p_5()
                        .rounded_xl()
                        .bg(rgb(p.panel))
                        .shadow_2xl()
                        .child(
                            div()
                                .font_bold()
                                .child(format!("Conectar a {}", picker.request.label)),
                        )
                        .when(picker.sessions.is_none() && picker.error.is_none(), |d| {
                            d.child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .items_center()
                                    .child(gpui_kit::component::spinner::Spinner::new())
                                    .child("Buscando sesiones de Windows…"),
                            )
                        })
                        .when_some(picker.error.clone(), |d, err| {
                            d.child(div().text_sm().text_color(rgb(p.danger)).child(err))
                        })
                        .when(picker.sessions.is_some() || picker.error.is_some(), |d| {
                            d.child(targets)
                        })
                        .when(
                            picker.error.is_none()
                                && picker.sessions.as_ref().is_some_and(|s| s.is_empty()),
                            |d| {
                                d.child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(p.muted))
                                        .child("No hay sesiones RDP abiertas en este equipo."),
                                )
                            },
                        )
                        .child(
                            div().flex().justify_end().child(
                                subtle_button("Cancelar", "windows-session-cancel", p)
                                    .id("windows-session-cancel")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.windows_session_picker = None;
                                        cx.notify();
                                    })),
                            ),
                        ),
                ),
        )
    }
}
