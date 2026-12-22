//! Invertir la conexión (como «Cambiar de lado» de TeamViewer): quien está controlando le
//! muestra su propia PC al equipo remoto, que pasa a verla y controlarla, sin cortar la
//! conexión original.
//!
//! 1. El visor pide «Invertir». Esta PC (con la cuenta iniciada) crea en el servidor una
//!    conexión hacia sí misma, con su ID y su contraseña, igual que cualquier otra.
//! 2. Los datos de esa conexión (`SwitchOffer`) viajan al otro equipo por el túnel cifrado que
//!    ya está abierto. Allá no hace falta cuenta ni contraseña: lo autorizó quien invirtió.
//! 3. La app del otro equipo abre el visor. Mientras tanto la conexión original queda en pausa
//!    (sin imagen, audio, portapapeles ni entrada, para que no se crucen las dos).
//! 4. Cuando termina la invertida, la original sigue donde estaba. Y si se cierra la original,
//!    se corta también la invertida: nadie queda mirando esta PC.

use crate::session_tabs::SessionTabs;
use crate::viewer::{RemoteSession, SwitchRequest};
use crate::winsvc;
use agentdesk_protocol::{DirectConnectRequest, DirectConnectResponse, SwitchOffer};
use gpui_kit::*;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// La conexión invertida no llegó a empezar en este tiempo: se vuelve al sentido original.
const START_TIMEOUT: Duration = Duration::from_secs(25);
/// Cada cuánto se insiste en cortar la invertida (el servicio informa su estado cada 2 s).
const STOP_EVERY: Duration = Duration::from_secs(2);
/// Si en este tiempo no aparece nadie conectado, la invertida ya no va a empezar.
const NO_SHOW: Duration = Duration::from_secs(10);
/// Tope para dejar de insistir en cortarla.
const STOP_GIVE_UP: Duration = Duration::from_secs(40);

/// Conexión invertida en curso, del lado de quien la pidió.
pub struct SideSwitch {
    /// Sesión original (la pestaña de este visor), en pausa.
    viewer: Uuid,
    /// Sesión hacia esta PC (`None` mientras el servidor no contestó).
    reverse: Option<Uuid>,
    started: Instant,
    /// Ya se vio a alguien conectado a esta PC.
    seen: bool,
    /// Se pidió volver (o se cerró la original): hay que cortar la invertida.
    closing: Option<Instant>,
    last_stop: Option<Instant>,
}

#[derive(Debug, PartialEq, Eq)]
enum Step {
    Wait,
    /// Terminó la invertida: sigue la original.
    Resume,
    /// Nunca empezó.
    Failed,
    /// Cortar la conexión hacia esta PC.
    Stop,
    Done,
}

impl SideSwitch {
    fn new(viewer: Uuid, now: Instant) -> Self {
        Self { viewer, reverse: None, started: now, seen: false, closing: None, last_stop: None }
    }

    /// Qué hacer ahora. `hosting`: hay alguien conectado a esta PC. `viewer_open`: la conexión
    /// original sigue abierta.
    fn step(&mut self, hosting: bool, viewer_open: bool, now: Instant) -> Step {
        self.seen |= hosting && self.reverse.is_some();
        if !viewer_open && self.closing.is_none() {
            self.closing = Some(now);
        }
        let Some(since) = self.closing else {
            return if self.seen && !hosting {
                Step::Resume
            } else if !self.seen && now.duration_since(self.started) >= START_TIMEOUT {
                Step::Failed
            } else {
                Step::Wait
            };
        };
        let waited = now.duration_since(since);
        // Sin haberla visto empezar puede estar por entrar: se espera un poco antes de olvidarla.
        let never_came = !hosting && self.reverse.is_some() && waited >= NO_SHOW;
        if waited >= STOP_GIVE_UP || never_came || (!hosting && self.seen) {
            return Step::Done;
        }
        if self.reverse.is_some() && self.last_stop.is_none_or(|t| now.duration_since(t) >= STOP_EVERY) {
            self.last_stop = Some(now);
            return Step::Stop;
        }
        Step::Wait
    }
}

/// URL del visor en el servidor de esta PC. El otro equipo solo manda la ruta: no puede hacer
/// que esta app se conecte a otro servidor.
fn reverse_ws_url(base: &str, offer: &SwitchOffer) -> Option<String> {
    let id = offer.relay_ws_path.strip_prefix("/ws/relay/")?;
    if id != offer.session_id.to_string() || !offer.viewer_relay_token.chars().all(|c| c.is_ascii_alphanumeric() || "-_.~=".contains(c)) {
        return None;
    }
    Some(format!("{}{}?role=viewer&token={}", crate::ws_url_base(base), offer.relay_ws_path, offer.viewer_relay_token))
}

/// Pide al servidor una conexión hacia esta misma PC (bloqueante).
fn request_reverse(base: &str, token: &str, req: &DirectConnectRequest) -> Result<DirectConnectResponse, String> {
    let r = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|e| e.to_string())?
        .post(format!("{base}/api/v1/sessions/connect-by-id"))
        .bearer_auth(token)
        .json(req)
        .send()
        .map_err(|e| e.to_string())?;
    if r.status().is_success() {
        return r.json().map_err(|e| e.to_string());
    }
    let body = r.text().unwrap_or_default();
    Err(serde_json::from_str::<serde_json::Value>(&body)
        .ok()
        .and_then(|v| v.get("error")?.as_str().map(str::to_owned))
        .unwrap_or(body))
}

impl crate::Client {
    /// Hay alguien conectado a esta PC (por el host de esta app o por el servicio instalado).
    fn hosting_now(&self) -> bool {
        self.incoming_control.is_some() || winsvc::service_in_session()
    }

    fn remote_sessions(cx: &mut App) -> Vec<Entity<RemoteSession>> {
        cx.windows()
            .into_iter()
            .filter_map(|w| w.downcast::<SessionTabs>())
            .filter_map(|h| h.read(cx).ok().map(|t| t.remotes()))
            .flatten()
            .collect()
    }

    fn remote_session(id: Uuid, cx: &mut App) -> Option<Entity<RemoteSession>> {
        Self::remote_sessions(cx).into_iter().find(|s| {
            let s = s.read(cx);
            s.session_id() == id && s.is_active()
        })
    }

    /// Atiende los pedidos de los visores y sigue las conexiones invertidas en curso.
    pub fn tick_side_switch(&mut self, cx: &mut Context<Self>) -> bool {
        let hosting = self.hosting_now();
        let mut dirty = false;

        // De este lado se abrió la PC de quien nos controlaba: dura lo que dure esa conexión.
        if let Some(id) = self.reverse_view {
            match Self::remote_session(id, cx) {
                Some(s) if !hosting => {
                    s.update(cx, |s, cx| {
                        s.finish_session(false);
                        cx.notify();
                    });
                    self.reverse_view = None;
                }
                Some(_) => {}
                None => self.reverse_view = None,
            }
        }

        for s in Self::remote_sessions(cx) {
            let Some(req) = s.update(cx, |s, _| s.take_switch_request()) else { continue };
            dirty = true;
            match req {
                SwitchRequest::Start { allow_control } => self.start_side_switch(&s, allow_control, cx),
                SwitchRequest::Back => self.leave_side_switch(&s, "", cx),
                SwitchRequest::Failed => self.leave_side_switch(
                    &s,
                    "No se pudo invertir: en el otro equipo no hay nadie con la app de AgentDesk abierta",
                    cx,
                ),
            }
        }

        let Some(viewer) = self.side_switch.as_ref().map(|sw| sw.viewer) else { return dirty };
        let view = Self::remote_session(viewer, cx);
        let Some(sw) = self.side_switch.as_mut() else { return dirty };
        let reverse = sw.reverse;
        match sw.step(hosting, view.is_some(), Instant::now()) {
            Step::Wait => {}
            Step::Resume => {
                self.side_switch = None;
                if let Some(s) = view {
                    s.update(cx, |s, cx| s.resume_after_switch("Terminó la conexión invertida: volvés a controlar el equipo", cx));
                }
                dirty = true;
            }
            Step::Failed => {
                if let Some(s) = view {
                    self.leave_side_switch(&s, "No se pudo invertir la conexión: el otro equipo no llegó a conectarse", cx);
                }
                dirty = true;
            }
            Step::Stop => {
                if let Some(id) = reverse {
                    self.stop_incoming(id, cx);
                }
            }
            Step::Done => self.side_switch = None,
        }
        dirty
    }

    /// Vuelve al sentido original y corta la conexión hacia esta PC.
    fn leave_side_switch(&mut self, view: &Entity<RemoteSession>, why: &str, cx: &mut Context<Self>) {
        let id = view.read(cx).session_id();
        if let Some(sw) = self.side_switch.as_mut().filter(|sw| sw.viewer == id) {
            sw.closing.get_or_insert_with(Instant::now);
        }
        view.update(cx, |s, cx| s.resume_after_switch(why, cx));
    }

    /// Corta la conexión entrante `session_id`, sea de esta app o del servicio.
    fn stop_incoming(&self, session_id: Uuid, cx: &App) {
        // También en el servidor: si el otro equipo nunca llegó a entrar, quedaba como activa.
        if let Some(tok) = self.auth.as_ref().map(|a| a.token.clone()) {
            let url = format!("{}/api/v1/sessions/{session_id}/terminate", self.base_url(cx));
            crate::host::runtime().spawn(async move {
                let _ = reqwest::Client::new().post(url).bearer_auth(tok).timeout(Duration::from_secs(5)).send().await;
            });
        }
        match &self.incoming_control {
            Some(inc) if inc.session_id == session_id => {
                let _ = inc.stop_tx.send(true);
            }
            _ if winsvc::ui_should_use_service() => {
                std::thread::spawn(move || {
                    let _ = winsvc::pipe_call(&winsvc::PipeRequest::EndIncoming { session_id });
                });
            }
            _ => {}
        }
    }

    fn start_side_switch(&mut self, view: &Entity<RemoteSession>, allow_control: bool, cx: &mut Context<Self>) {
        let (viewer, partner) = {
            let s = view.read(cx);
            (s.session_id(), s.label().to_string())
        };
        let password = self.local_password.trim().to_string();
        let problem = if self.auth.is_none() {
            Some("Iniciá sesión con tu cuenta de AgentDesk para invertir la conexión")
        } else if self.hosting_now() {
            Some("Ya hay alguien conectado a esta PC: terminá esa conexión antes de invertir")
        } else if self.side_switch.is_some() {
            Some("Ya hay una conexión invertida en curso")
        } else if self.local_device_id.is_none() || password.is_empty() {
            Some("Esta PC todavía no está en línea en AgentDesk: esperá unos segundos y probá de nuevo")
        } else if self.mac_perms_missing() {
            self.show_mac_perms();
            Some("Faltan los permisos de macOS para compartir esta pantalla: activalos en la ventana de AgentDesk")
        } else {
            None
        };
        if let Some(text) = problem {
            view.update(cx, |s, cx| {
                s.show_notice(text.into());
                cx.notify();
            });
            return;
        }
        let base = self.base_url(cx);
        let token = self.auth.as_ref().map(|a| a.token.clone()).unwrap_or_default();
        let req = DirectConnectRequest {
            connection_id: self.local_connection_id.clone(),
            password,
            reconnect_token: None,
            caller_name: Some(format!("{partner} (conexión invertida)")),
            allow_control,
            allow_clipboard: true,
            require_consent: false,
        };
        self.side_switch = Some(SideSwitch::new(viewer, Instant::now()));
        view.update(cx, |s, cx| s.pause_for_switch(cx));
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { request_reverse(&base, &token, &req) }).await;
            let _ = this.update(cx, |this, cx| {
                let view = Self::remote_session(viewer, cx);
                match res {
                    Ok(r) => {
                        let Some(sw) = this.side_switch.as_mut().filter(|sw| sw.viewer == viewer) else {
                            this.stop_incoming(r.session_id, cx);
                            return;
                        };
                        sw.reverse = Some(r.session_id);
                        if sw.closing.is_some() {
                            return; // se arrepintió mientras contestaba el servidor: el tick la corta
                        }
                        sw.started = Instant::now();
                        let offer = SwitchOffer {
                            session_id: r.session_id,
                            relay_ws_path: r.relay_ws_path,
                            viewer_relay_token: r.viewer_relay_token,
                            device_pubkey: r.device_pubkey,
                            hostname: r.target_hostname,
                            os_name: std::env::consts::OS.to_string(),
                            allow_control,
                        };
                        if let Some(s) = view {
                            s.update(cx, |s, _| s.send_switch_offer(&offer));
                        }
                    }
                    Err(e) => {
                        // No llegó a crearse: no hay nada que cortar.
                        this.side_switch = None;
                        if let Some(s) = view {
                            s.update(cx, |s, cx| s.resume_after_switch(&format!("No se pudo invertir la conexión: {e}"), cx));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Quien nos está controlando invirtió la conexión: abrir su pantalla.
    pub fn open_reverse_view(&mut self, offer: SwitchOffer, cx: &mut Context<Self>) {
        if self.reverse_view.is_some() {
            return;
        }
        let Some(ws_url) = reverse_ws_url(&self.base_url(cx), &offer) else { return };
        let id = offer.session_id;
        cx.spawn(async move |this, cx| {
            // Una sola app la abre, y el otro lado se entera de que alguien la tomó.
            if !cx.background_executor().spawn(async move { winsvc::claim_switch(id) }).await {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                crate::peer_trust::expect(id, &offer.device_pubkey);
                this.reverse_view = Some(id);
                this.open_reverse_viewer(id, ws_url, offer.allow_control, offer.hostname, offer.os_name, cx);
                #[cfg(target_os = "macos")]
                cx.activate(true);
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{reverse_ws_url, SideSwitch, Step};
    use agentdesk_protocol::SwitchOffer;
    use std::time::{Duration, Instant};
    use uuid::Uuid;

    fn at(t0: Instant, s: u64) -> Instant {
        t0 + Duration::from_secs(s)
    }

    fn running(t0: Instant) -> SideSwitch {
        let mut sw = SideSwitch::new(Uuid::from_u128(1), t0);
        sw.reverse = Some(Uuid::from_u128(2));
        assert_eq!(sw.step(false, true, at(t0, 1)), Step::Wait);
        assert_eq!(sw.step(true, true, at(t0, 3)), Step::Wait);
        sw
    }

    #[test]
    fn ends_by_itself_and_resumes() {
        let t0 = Instant::now();
        let mut sw = running(t0);
        assert_eq!(sw.step(true, true, at(t0, 3600)), Step::Wait);
        assert_eq!(sw.step(false, true, at(t0, 3601)), Step::Resume);
    }

    #[test]
    fn never_started_fails() {
        let t0 = Instant::now();
        let mut sw = SideSwitch::new(Uuid::from_u128(1), t0);
        assert_eq!(sw.step(false, true, at(t0, 24)), Step::Wait);
        assert_eq!(sw.step(false, true, at(t0, 25)), Step::Failed);
    }

    /// Cerrar la conexión original nunca deja a nadie mirando esta PC.
    #[test]
    fn closing_the_original_stops_the_reverse() {
        let t0 = Instant::now();
        let mut sw = running(t0);
        assert_eq!(sw.step(true, false, at(t0, 10)), Step::Stop);
        assert_eq!(sw.step(true, false, at(t0, 11)), Step::Wait);
        assert_eq!(sw.step(true, false, at(t0, 12)), Step::Stop);
        assert_eq!(sw.step(false, false, at(t0, 13)), Step::Done);
    }

    /// Se cierra antes de que conteste el servidor: cuando la sesión aparece, se corta igual.
    #[test]
    fn closing_before_it_starts_still_stops_it() {
        let t0 = Instant::now();
        let mut sw = SideSwitch::new(Uuid::from_u128(1), t0);
        assert_eq!(sw.step(false, false, at(t0, 1)), Step::Wait);
        sw.reverse = Some(Uuid::from_u128(2));
        assert_eq!(sw.step(false, false, at(t0, 5)), Step::Stop);
        assert_eq!(sw.step(true, false, at(t0, 7)), Step::Stop);
        assert_eq!(sw.step(false, false, at(t0, 8)), Step::Done);
    }

    #[test]
    fn reverse_url_only_goes_to_our_server() {
        let id = Uuid::from_u128(7);
        let mut o = SwitchOffer {
            session_id: id,
            relay_ws_path: format!("/ws/relay/{id}"),
            viewer_relay_token: "abc-123_X".into(),
            device_pubkey: String::new(),
            hostname: "PC".into(),
            os_name: "linux".into(),
            allow_control: true,
        };
        assert_eq!(
            reverse_ws_url("https://srv", &o).as_deref(),
            Some(format!("wss://srv/ws/relay/{id}?role=viewer&token=abc-123_X").as_str())
        );
        o.viewer_relay_token = "a&role=host".into();
        assert!(reverse_ws_url("https://srv", &o).is_none());
        o.viewer_relay_token = "a".into();
        o.relay_ws_path = "@evil.com/ws".into();
        assert!(reverse_ws_url("https://srv", &o).is_none());
    }
}
