//! Entrar a Windows con el usuario y la contraseña guardados en la cuenta para este equipo.
//!
//! El equipo avisa cuando está en la pantalla de bloqueo o de inicio de sesión y es él quien
//! escribe (`agentdesk_capture::winlogon`). Un toque es un intento: nunca se reintenta solo,
//! porque una contraseña vieja repetida puede bloquear la cuenta de Windows. «Entrar solo al
//! conectar» hace ese único intento al llegar, y el servidor lo pausa hasta saber que salió bien.

use super::*;
use crate::ui::{check_row, ghost_btn, primary_btn};
use agentdesk_protocol::winlogon::{
    LogonCredentials, LogonOutcome, LogonResult, LogonScreen, LogonState, WINLOGON_RESULT_ACTION, WINLOGON_SIGNIN_ACTION,
    WINLOGON_STATE_ACTION,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputState};
use reqwest::Method;

/// El equipo espera hasta 25 s a que Windows abra la sesión; pasado esto, la respuesta se perdió.
const WAIT: Duration = Duration::from_secs(40);

enum Dialog {
    /// Agregar, cambiar o borrar lo guardado.
    Edit { user: Entity<InputState>, pass: Entity<InputState>, auto: bool },
    /// La pantalla muestra a otro usuario: ¿escribir igual?
    OtherUser(String),
    /// Windows no aceptó la contraseña: ofrece cambiarla.
    Rejected,
}

/// Lo guardado en la cuenta, sin la contraseña.
#[derive(Clone)]
struct Saved {
    user: String,
    /// Entrar solo al conectar. `None`: el servidor es anterior y no conoce la opción.
    auto: Option<bool>,
    /// El último intento automático no terminó bien.
    paused: bool,
}

impl Saved {
    fn from_json(v: &serde_json::Value) -> Option<Self> {
        Some(Self { user: v["username"].as_str()?.into(), auto: v["auto_sign_in"].as_bool(), paused: v["auto_paused"] == true })
    }
}

#[derive(Default)]
pub(super) struct Logon {
    /// `None` hasta que el equipo cuenta qué pantalla tiene.
    state: Option<LogonState>,
    /// Ya se decidió si esta conexión entra sola: después, bloquear la sesión no la vuelve a abrir.
    arrived: bool,
    /// El intento en curso lo hizo solo.
    auto: bool,
    /// El servidor los guarda y tenemos permiso (uno viejo no conoce la ruta).
    available: bool,
    saved: Option<Saved>,
    busy: Option<Instant>,
    /// Se cambió lo guardado mientras se esperaba el resultado del intento anterior.
    changed: bool,
    dialog: Option<Dialog>,
}

impl Logon {
    pub(super) fn available(&self) -> bool {
        self.available
    }

    fn waiting(&self) -> bool {
        self.state.as_ref().is_some_and(|s| s.screen != LogonScreen::Desktop && s.can_type)
    }

    /// Con algo guardado, un servidor anterior se nota porque no informa la opción.
    fn knows_auto(&self) -> bool {
        self.saved.as_ref().is_none_or(|s| s.auto.is_some())
    }

    fn trying(&self) -> bool {
        self.busy.is_some_and(|t| t.elapsed() < WAIT)
    }
}

fn request(base: &str, tok: &str, did: Uuid, method: Method, suffix: &str, body: Option<serde_json::Value>) -> Result<serde_json::Value, String> {
    let mut req = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())?
        .request(method, format!("{base}/api/v1/devices/{did}/windows-credential{suffix}"))
        .bearer_auth(tok);
    if let Some(b) = body {
        req = req.json(&b);
    }
    let res = req.send().map_err(|_| "no hay conexión con el servidor".to_string())?;
    let status = res.status();
    let v = res.json::<serde_json::Value>().unwrap_or_default();
    if status.is_success() {
        return Ok(v);
    }
    Err(v.get("error").and_then(|e| e.as_str()).map(str::to_string).unwrap_or_else(|| format!("error {}", status.as_u16())))
}

impl RemoteSession {
    /// Llama a la ruta del equipo en segundo plano y sigue con `then` en la ventana.
    fn logon_request(
        &self,
        method: Method,
        suffix: &'static str,
        body: Option<serde_json::Value>,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<serde_json::Value, String>, &mut Context<Self>) + 'static,
    ) {
        let (Some(did), Some(tok)) = (self.device_id, self.auth_token.clone().filter(|t| !t.is_empty())) else { return };
        if !self.server_url.starts_with("http") {
            return;
        }
        let base = self.server_url.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { request(&base, &tok, did, method, suffix, body) }).await;
            this.update(cx, |this, cx| {
                then(this, res, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn load_logon(&mut self, cx: &mut Context<Self>) {
        if !self.allow_control {
            return;
        }
        self.logon_request(Method::GET, "", None, cx, |this, res, cx| {
            if let Ok(v) = res {
                this.logon.available = true;
                this.logon.saved = Saved::from_json(&v);
                this.logon_arrive(cx);
            }
        });
    }

    /// Al llegar: entra solo si está elegido y Windows ya estaba pidiendo la contraseña.
    fn logon_arrive(&mut self, cx: &mut Context<Self>) {
        let l = &mut self.logon;
        let Some(state) = l.state.as_ref().filter(|_| !l.arrived) else { return };
        if state.screen == LogonScreen::Desktop {
            l.arrived = true;
            return;
        }
        if !l.available || !l.waiting() {
            return;
        }
        l.arrived = true;
        match &l.saved {
            Some(s) if s.auto == Some(true) && s.paused => self.show_notice(
                "Entrar solo está en pausa: la última vez Windows no abrió la sesión. Entrá con el botón o corregí la contraseña.".into(),
            ),
            Some(s) if s.auto == Some(true) => self.logon_sign_in(false, true, cx),
            _ => {}
        }
    }

    /// Windows abrió la sesión o no se escribió nada: la próxima conexión puede volver a entrar sola.
    fn logon_rearm(&mut self, cx: &mut Context<Self>) {
        self.logon_request(Method::POST, "/rearm", None, cx, |this, res, _| {
            if let (Ok(_), Some(s)) = (res, this.logon.saved.as_mut()) {
                s.paused = false;
            }
        });
    }

    pub(super) fn on_logon_message(&mut self, action: &str, json: &str, cx: &mut Context<Self>) {
        match action {
            WINLOGON_STATE_ACTION => {
                if let Ok(st) = serde_json::from_str(json) {
                    self.logon.state = Some(st);
                    self.logon_arrive(cx);
                }
            }
            WINLOGON_RESULT_ACTION => {
                let Ok(res) = serde_json::from_str::<LogonResult>(json) else { return };
                self.logon.busy = None;
                let auto = std::mem::take(&mut self.logon.auto);
                let paused = self.logon.saved.as_ref().is_some_and(|s| s.paused);
                match res.outcome {
                    LogonOutcome::Ok if auto || paused => self.logon_rearm(cx),
                    LogonOutcome::Ok | LogonOutcome::Rejected => {}
                    _ if auto => self.logon_rearm(cx),
                    _ => {}
                }
                self.show_notice(
                    match res.outcome {
                        LogonOutcome::Ok => "Sesión de Windows iniciada.",
                        LogonOutcome::OtherUser => {
                            self.logon.dialog = Some(Dialog::OtherUser(res.user));
                            return;
                        }
                        LogonOutcome::NotLogon => "El equipo ya no está en la pantalla de inicio de sesión: no se escribió nada.",
                        LogonOutcome::NotAllowed => "En este momento AgentDesk no puede escribir en esa pantalla: no se escribió nada.",
                        LogonOutcome::NoSecureAttention => {
                            "Windows pide Ctrl+Alt+Supr y no lo aceptó por software: no se escribió nada. Puede bloquearlo una directiva del dominio."
                        }
                        LogonOutcome::Busy => "Ya se está intentando entrar.",
                        LogonOutcome::Rejected if self.logon.changed => "Ya podés probar con la nueva contraseña.",
                        // No se pisa lo que se está escribiendo para corregirla.
                        LogonOutcome::Rejected if self.logon.dialog.is_some() => "Windows no abrió la sesión con la contraseña guardada.",
                        LogonOutcome::Rejected => {
                            self.logon.dialog = Some(Dialog::Rejected);
                            return;
                        }
                    }
                    .into(),
                );
            }
            _ => {}
        }
    }

    fn logon_sign_in(&mut self, force: bool, auto: bool, cx: &mut Context<Self>) {
        if self.logon.trying() {
            return;
        }
        self.logon.dialog = None;
        self.logon.busy = Some(Instant::now());
        self.logon.changed = false;
        self.logon.arrived = true;
        self.logon.auto = auto;
        self.logon_request(Method::POST, "/use", Some(serde_json::json!({ "auto": auto })), cx, move |this, res, _| {
            if let (true, Ok(_), Some(s)) = (auto, &res, this.logon.saved.as_mut()) {
                s.paused = true;
            }
            let creds = res.and_then(|v| match (v["username"].as_str(), v["password"].as_str()) {
                (Some(u), Some(p)) => Ok(LogonCredentials { username: u.into(), password: p.into(), force }),
                _ => Err("respuesta inesperada del servidor".into()),
            });
            match creds.and_then(|c| serde_json::to_string(&c).map_err(|e| e.to_string())) {
                Ok(json) => this.send_action(WINLOGON_SIGNIN_ACTION, Some(json)),
                Err(e) => {
                    this.logon.busy = None;
                    this.show_notice(format!("No se pudo leer la contraseña guardada: {e}"));
                }
            }
        });
        // Vuelve a habilitar el botón si el equipo nunca contesta.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(WAIT).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
        cx.notify();
    }

    pub(super) fn open_logon_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let had = self.logon.saved.clone();
        let auto = had.as_ref().and_then(|s| s.auto).unwrap_or(false);
        let user = had.as_ref().map(|s| s.user.clone()).or_else(|| self.logon.state.as_ref().map(|s| s.user.clone())).unwrap_or_default();
        let focus_pass = !user.is_empty();
        let user = cx.new(|cx| InputState::new(window, cx).placeholder(r"Administrador o DOMINIO\usuario").default_value(user));
        let pass = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(if had.is_some() { "●●●●●●●● guardada" } else { "Contraseña de Windows" })
                .masked(true)
        });
        let first = if focus_pass { &pass } else { &user };
        first.update(cx, |i, cx| i.focus(window, cx));
        self.ui.pop = None;
        self.logon.arrived = true;
        self.logon.dialog = Some(Dialog::Edit { user, pass, auto });
        cx.notify();
    }

    fn save_logon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dialog::Edit { user, pass, auto }) = &self.logon.dialog else { return };
        let auto = self.logon.knows_auto().then_some(*auto);
        let (user, pass) = (user.read(cx).value().trim().to_string(), pass.read(cx).value().to_string());
        if user.is_empty() || (pass.is_empty() && self.logon.saved.is_none()) {
            self.show_notice("Completá el usuario y la contraseña de Windows.".into());
            cx.notify();
            return;
        }
        let body = serde_json::json!({ "username": user, "password": (!pass.is_empty()).then_some(pass), "auto_sign_in": auto });
        self.close_logon_dialog(window, cx);
        self.logon_request(Method::PUT, "", Some(body), cx, |this, res, cx| match res {
            Ok(v) => {
                this.logon.saved = Saved::from_json(&v);
                if this.logon.trying() {
                    this.logon.changed = true;
                    this.show_notice("Guardada. Cuando termine el intento anterior, tocá «Entrar».".into());
                } else if this.logon.waiting() {
                    this.logon_sign_in(false, false, cx);
                } else {
                    this.show_notice("Guardados en tu cuenta. El botón aparece cuando Windows pida la contraseña.".into());
                }
            }
            Err(e) => this.show_notice(format!("No se guardó: {e}")),
        });
    }

    fn forget_logon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_logon_dialog(window, cx);
        self.logon_request(Method::DELETE, "", None, cx, |this, res, _| match res {
            Ok(_) => {
                this.logon.saved = None;
                this.show_notice("Usuario y contraseña de Windows borrados.".into());
            }
            Err(e) => this.show_notice(format!("No se borró: {e}")),
        });
    }

    fn close_logon_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.logon.dialog = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    /// Botón sobre la pantalla remota mientras Windows pide la contraseña.
    pub(super) fn render_logon_button(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let l = &self.logon;
        if !l.available || !l.waiting() || l.dialog.is_some() || !self.allow_control || self.current_frame.is_none() {
            return None;
        }
        let trying = l.trying();
        let saved = l.saved.is_some();
        let label = match &l.saved {
            _ if trying => "Entrando…".to_string(),
            Some(s) => format!("Entrar como {}", s.user),
            None => "Guardar usuario de Windows".to_string(),
        };
        Some(
            div().absolute().bottom(px(24.)).left_0().right_0().flex().items_center().justify_center().gap_2().child(
                primary_btn("logon-go", Some(IconName::KeyRound), label, p)
                    .occlude()
                    .shadow_lg()
                    .when(trying, |b| b.opacity(0.6))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if saved {
                            this.logon_sign_in(false, false, cx);
                        } else {
                            this.open_logon_editor(window, cx);
                        }
                    })),
            )
            .when(saved, |d| {
                d.child(
                    ghost_btn("logon-edit", Some(IconName::Pencil), "Cambiar", p)
                        .h(px(38.))
                        .bg(rgb(p.panel))
                        .occlude()
                        .shadow_lg()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _, window, cx| this.open_logon_editor(window, cx))),
                )
            }),
        )
    }

    pub(super) fn render_logon_dialog(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let card = div()
            .flex()
            .flex_col()
            .gap_3()
            .w(px(420.))
            .p_5()
            .rounded_lg()
            .border_1()
            .border_color(rgb(p.border))
            .bg(rgb(p.panel));
        let cancel = ghost_btn("logon-cancel", None, "Cancelar", p).on_click(cx.listener(|this, _, window, cx| this.close_logon_dialog(window, cx)));
        let note = |text: String| div().text_sm().text_color(rgb(p.muted)).child(text);
        let card = match self.logon.dialog.as_ref()? {
            Dialog::Edit { user, pass, auto } => card
                .child(div().font_semibold().child("Usuario de Windows"))
                .child(Input::new(user))
                .child(Input::new(pass))
                .when(self.logon.knows_auto(), |d| {
                    d.child(check_row("logon-auto", "Entrar solo al conectar", *auto, p).on_click(cx.listener(|this, _, _, cx| {
                        if let Some(Dialog::Edit { auto, .. }) = &mut this.logon.dialog {
                            *auto = !*auto;
                            cx.notify();
                        }
                    })))
                })
                .child(note("Se guardan cifrados en tu cuenta, solo para este equipo.".into()))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .when(self.logon.saved.is_some(), |d| {
                            d.child(
                                ghost_btn("logon-forget", Some(IconName::Trash), "Borrar", p)
                                    .on_click(cx.listener(|this, _, window, cx| this.forget_logon(window, cx))),
                            )
                        })
                        .child(div().flex_1())
                        .child(cancel)
                        .child(
                            primary_btn("logon-save", None, if self.logon.waiting() && !self.logon.trying() { "Guardar y entrar" } else { "Guardar" }, p)
                                .on_click(cx.listener(|this, _, window, cx| this.save_logon(window, cx))),
                        ),
                ),
            Dialog::Rejected => card
                .child(div().font_semibold().child("Windows no abrió la sesión"))
                .child(note("Mirá qué dice la pantalla antes de probar de nuevo. Si guardaste mal la contraseña o cambió, corregila.".into()))
                .child(div().flex().justify_end().gap_2().child(cancel).child(
                    primary_btn("logon-fix", Some(IconName::Pencil), "Cambiar contraseña", p)
                        .on_click(cx.listener(|this, _, window, cx| this.open_logon_editor(window, cx))),
                )),
            Dialog::OtherUser(shown) => {
                let shown = if shown.is_empty() { "un usuario que no se pudo leer" } else { shown.as_str() };
                let mine = self.logon.saved.as_ref().map_or("otro usuario", |s| s.user.as_str());
                card.child(div().font_semibold().child("La pantalla muestra a otro usuario"))
                    .child(note(format!(
                        "Windows está pidiendo la contraseña de {shown} y guardaste la de {mine}. Si no son la misma cuenta, cancelá y elegí «Otro usuario» en la pantalla."
                    )))
                    .child(div().flex().justify_end().gap_2().child(cancel).child(
                        primary_btn("logon-force", None, "Escribir igual", p).on_click(cx.listener(|this, _, window, cx| {
                            this.close_logon_dialog(window, cx);
                            this.logon_sign_in(true, false, cx);
                        })),
                    ))
            }
        };
        Some(div().absolute().inset_0().flex().items_center().justify_center().bg(rgba(0x00000088)).child(card))
    }
}
