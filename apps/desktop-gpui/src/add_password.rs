//! Contraseña al agregar un equipo (0.4.31): se escribe en el mismo formulario y queda guardada
//! en la cuenta, así la primera conexión ya no la pide.
//!
//! - La fija del equipo (o la de acceso de un servidor Linux) se verifica y se guarda.
//! - La aleatoria vigente de un equipo sin fija: el servidor le pone una fija y guarda esa.
//! - «Este equipo»: la que se escribe pasa a ser su contraseña fija.
//!
//! Si el equipo se agregó pero la contraseña no sirvió, el diálogo queda abierto para corregirla.

use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::*;
use uuid::Uuid;

use crate::add_form::{field, form_card, hint, LookupState};
use crate::config::normalize_conn_code;
use crate::theme::Palette;
use crate::ui::ghost_btn;
use crate::Client;

/// Mínimo de la contraseña fija (el mismo que exige el servidor).
const MIN_FIXED: usize = 8;

/// Equipo ya agregado al que le falta la contraseña porque la escrita no se pudo guardar.
#[derive(Debug, Clone)]
pub(crate) struct PendingPassword {
    pub device_id: Uuid,
    local: Option<LocalDevice>,
}

impl PendingPassword {
    pub fn demo(device_id: Uuid) -> Self {
        Self { device_id, local: None }
    }
}

/// Datos para fijar la contraseña de esta misma PC.
#[derive(Debug, Clone)]
pub(crate) struct LocalDevice {
    pub via_service: bool,
    pub device_id: Uuid,
    pub token: String,
}

/// Qué quedó guardado en la cuenta.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Saved {
    /// La contraseña escrita, tal cual.
    Typed(String),
    /// Era la aleatoria: el servidor le puso una fija al equipo y guardó esa.
    Generated,
}

/// Equipo agregado y, si se escribió una contraseña, cómo salió guardarla.
#[derive(Debug)]
pub(crate) struct Added {
    pub device_id: Uuid,
    /// El equipo recién agregado (`None` cuando solo se reintenta la contraseña).
    pub device: Option<Box<agentdesk_protocol::DeviceDto>>,
    pub password: Option<Result<Saved, String>>,
}

pub(crate) fn error_text(r: reqwest::blocking::Response) -> String {
    let body = r.text().unwrap_or_default();
    serde_json::from_str::<serde_json::Value>(&body)
        .ok()
        .and_then(|v| v.get("error")?.as_str().map(str::to_owned))
        .unwrap_or(body)
}

pub(crate) fn http() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder().timeout(std::time::Duration::from_secs(20)).build().map_err(|e| e.to_string())
}

/// Fija (`Some`) o borra la contraseña personal de esta PC, por el servicio si está instalado.
pub(crate) fn set_local_password(base: &str, local: &LocalDevice, pw: Option<String>) -> Result<(), String> {
    if local.via_service {
        let st = crate::winsvc::pipe_call(&crate::winsvc::PipeRequest::PersonalPassword { password: pw })?;
        return st.error.map_or(Ok(()), Err);
    }
    let r = http()?
        .post(format!("{base}/api/v1/clients/personal-password"))
        .header("x-device-token", &local.token)
        .json(&agentdesk_protocol::SetPersonalPasswordRequest { device_id: local.device_id, personal_password: pw })
        .send()
        .map_err(|e| e.to_string())?;
    if r.status().is_success() { Ok(()) } else { Err(error_text(r)) }
}

/// Guarda la contraseña en la cuenta; en «Este equipo» primero la fija.
pub(crate) fn save_password(base: &str, token: &str, device_id: Uuid, local: Option<&LocalDevice>, pw: &str) -> Result<Saved, String> {
    if let Some(l) = local {
        set_local_password(base, l, Some(pw.to_string()))?;
    }
    let r = http()?
        .put(format!("{base}/api/v1/devices/{device_id}/saved-password"))
        .bearer_auth(token)
        .json(&serde_json::json!({ "password": pw, "fix": true }))
        .send()
        .map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(error_text(r));
    }
    let fixed = r.json::<serde_json::Value>().ok().and_then(|v| v.get("fixed")?.as_bool()).unwrap_or(false);
    Ok(if fixed { Saved::Generated } else { Saved::Typed(pw.to_string()) })
}

/// Agrega el equipo y, si hay contraseña, la guarda. `Err` = no se agregó.
pub(crate) fn add_device(base: &str, token: &str, body: &serde_json::Value, local: Option<&LocalDevice>, pw: &str) -> Result<Added, String> {
    let r = http()?
        .post(format!("{base}/api/v1/devices/assign"))
        .bearer_auth(token)
        .json(body)
        .send()
        .map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(error_text(r));
    }
    let device = r.json::<agentdesk_protocol::AssignDeviceResponse>().map_err(|e| e.to_string())?.device;
    let device_id = device.id;
    let password = (!pw.is_empty()).then(|| save_password(base, token, device_id, local, pw));
    Ok(Added { device_id, device: Some(Box::new(device)), password })
}

impl Client {
    /// Esta PC, si `code` es su ID y ya está registrada.
    pub(crate) fn local_target(&self, code: &str) -> Option<LocalDevice> {
        let code = normalize_conn_code(code);
        if code.is_empty() || code != normalize_conn_code(&self.local_connection_id) {
            return None;
        }
        Some(LocalDevice {
            via_service: crate::winsvc::ui_should_use_service(),
            device_id: self.local_device_id?,
            token: self.local_device_token.clone()?,
        })
    }

    /// Motivo por el que no se puede usar esa contraseña, antes de agregar nada.
    pub(crate) fn check_new_password(local: bool, pw: &str) -> Option<String> {
        (local && !pw.is_empty() && pw.chars().count() < MIN_FIXED)
            .then(|| format!("La contraseña fija debe tener al menos {MIN_FIXED} caracteres."))
    }

    /// Refleja el resultado en esta PC. Si no se guardó, deja el diálogo pidiéndola de nuevo.
    pub(crate) fn finish_add_password(
        &mut self,
        added: Added,
        local: Option<LocalDevice>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let did = added.device_id;
        self.add_pw_pending = None;
        // La lista se vuelve a pedir enseguida; mientras tanto ya se puede conectar y nombrarlo.
        if let Some(d) = added.device.filter(|d| !self.devices.iter().any(|x| x.id == d.id)) {
            self.devices.push(*d);
        }
        let mut connect = self.add_then_connect;
        self.connect_status = match added.password {
            None => "Equipo agregado.".into(),
            Some(Ok(saved)) => {
                if local.is_some() {
                    self.cfg.personal_password_set = true;
                }
                // La que generó el servidor no se conoce acá: se usa la de la cuenta.
                let typed = match &saved {
                    Saved::Typed(pw) => Some(pw.as_str()),
                    Saved::Generated => None,
                };
                self.cfg.set_device_password(did, typed);
                let _ = self.cfg.save(&self.config_path);
                match saved {
                    Saved::Typed(_) => "Equipo agregado con su contraseña guardada.".into(),
                    Saved::Generated => {
                        "Equipo agregado. Tenía solo la contraseña aleatoria: le pusimos una fija, guardada en tu cuenta.".into()
                    }
                }
            }
            Some(Err(e)) => {
                // Conectar espera a que se corrija la contraseña.
                connect = false;
                self.add_error = format!("El equipo se agregó. Falta la contraseña: {e}");
                self.add_pw_pending = Some(PendingPassword { device_id: did, local: local.clone() });
                self.agent_install_open = false;
                self.show_add_device_form = false;
                self.add_computer_modal_group = Some(None);
                self.add_error.clone()
            }
        };
        self.assign_pw = Self::form_input(window, cx, "", "", true);
        if self.add_pw_pending.is_none() {
            self.add_then_connect = false;
        }
        if connect && local.is_some() {
            self.connect_status = "Equipo agregado. Es esta misma PC: no hace falta conectarse.".into();
        } else if connect {
            let label = self.devices.iter().find(|d| d.id == did).map(|d| d.hostname.clone()).unwrap_or_default();
            self.start_managed_session(did, None, true, label, cx);
        }
        cx.notify();
    }

    /// Deja el equipo agregado sin contraseña guardada.
    pub(crate) fn skip_add_password(&mut self) {
        self.add_pw_pending = None;
        self.add_then_connect = false;
        self.add_computer_modal_group = None;
        self.add_error.clear();
        self.connect_status = "Equipo agregado, sin contraseña guardada.".into();
    }

    pub(crate) fn retry_add_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(auth), Some(pending)) = (&self.auth, self.add_pw_pending.clone()) else { return };
        let pw = self.assign_pw.read(cx).value().trim().to_string();
        if self.assign_busy {
            return;
        }
        let problem = if pw.is_empty() { Some("Escribí la contraseña.".to_string()) } else { Self::check_new_password(pending.local.is_some(), &pw) };
        if let Some(e) = problem {
            self.add_error = e;
            cx.notify();
            return;
        }
        let (base, tok) = (self.base_url(cx), auth.token.clone());
        self.add_error.clear();
        self.assign_busy = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let job = pending.clone();
            let res = cx
                .background_executor()
                .spawn(async move { save_password(&base, &tok, job.device_id, job.local.as_ref(), &pw) })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.assign_busy = false;
                // Se cerró el diálogo mientras tanto: el resultado igual se aplica, sin reabrirlo.
                let closed = this.add_pw_pending.is_none();
                if closed && res.is_err() {
                    cx.notify();
                    return;
                }
                if !closed {
                    this.add_computer_modal_group = None;
                }
                this.finish_add_password(Added { device_id: pending.device_id, device: None, password: Some(res) }, pending.local, window, cx);
                this.load_devices(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Campo de contraseña de los formularios de alta, con la ayuda según el equipo.
    pub(crate) fn render_new_password(&self, label: &'static str, p: Palette, cx: &App) -> Div {
        let local = match &self.add_pw_pending {
            Some(d) => d.local.is_some(),
            None => self.local_target(&self.assign_conn_id.read(cx).value()).is_some(),
        };
        let only_random = matches!(self.lookup.as_ref().map(|l| &l.state), Some(LookupState::Found(d)) if d.only_random);
        field(label, self.add_pw_pending.is_none(), Input::new(&self.assign_pw).mask_toggle(), p).child(hint(
            if local {
                "Va a ser la contraseña fija de este equipo (mínimo 8 caracteres)."
            } else if only_random {
                "Solo tiene la aleatoria: escribila y queda como fija."
            } else {
                "Queda guardada en tu cuenta."
            },
            p,
        ))
    }

    /// «Agregar equipo» después de agregarlo, cuando falta corregir la contraseña.
    pub(crate) fn render_pending_password(&self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let did = self.add_pw_pending.as_ref()?.device_id;
        let name = self.devices.iter().find(|d| d.id == did).map_or("el equipo".to_string(), |d| d.hostname.clone());
        let busy = self.assign_busy;
        let main = match (busy, self.add_then_connect) {
            (true, _) => "Guardando…",
            (_, true) => "Guardar y conectar",
            _ => "Guardar contraseña",
        };
        let card = form_card(IconName::KeyRound, format!("Contraseña de {name}"), p)
            .children(self.render_add_error(p))
            .child(self.render_new_password("Contraseña", p, cx))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .pt(px(14.))
                    .border_t_1()
                    .border_color(rgb(p.border))
                    .child(ghost_btn("addpw-skip", None, "Dejar sin contraseña", p).on_click(cx.listener(|this, _, _, cx| {
                        this.skip_add_password();
                        cx.notify();
                    })))
                    .child(self.main_btn(main, !busy, p, cx)),
            );
        Some(self.form_window(card, cx))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    // Sin `super::*`: gpui trae su propio `#[test]`.
    use super::{add_device, save_password, Client, LocalDevice, Saved, Uuid};
    use serde_json::json;
    use std::io::{Read, Write};
    use std::sync::mpsc::{channel, Receiver};

    const DEV: Uuid = Uuid::from_u128(10);

    /// Servidor mínimo: contesta en orden y devuelve lo que recibió.
    pub(crate) fn server(answers: Vec<(u16, String)>) -> (String, Receiver<String>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            for (code, body) in answers {
                let (mut s, _) = l.accept().unwrap();
                let (mut req, mut buf) = (Vec::new(), [0u8; 4096]);
                loop {
                    let n = s.read(&mut buf).unwrap();
                    req.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&req).to_string();
                    let done = text.split_once("\r\n\r\n").is_some_and(|(h, b)| {
                        let len = h.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap()));
                        b.len() >= len.unwrap_or(0)
                    });
                    if done || n == 0 {
                        tx.send(text).unwrap();
                        break;
                    }
                }
                let _ = write!(s, "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        (base, rx)
    }

    fn assigned() -> (u16, String) {
        let body = json!({ "device": {
            "id": DEV, "organization_id": Uuid::nil(), "public_code": "322 263 248", "ed25519_pubkey": "", "hostname": "PC",
            "os_name": "", "os_arch": "", "agent_version": "", "kind": "desktop", "screen_width": 0, "screen_height": 0,
            "private_mem_mb": 0.0, "status": "offline", "last_heartbeat_at": "2026-12-28T00:00:00Z"
        }, "address_book_entry": null });
        (200, body.to_string())
    }

    #[test]
    fn agrega_y_guarda_la_contrasena() {
        let (base, rx) = server(vec![assigned(), (200, r#"{"ok":true,"fixed":false}"#.into())]);
        let a = add_device(&base, "t", &json!({ "connection_id": "322263248" }), None, "clave-fija-1").unwrap();
        assert_eq!((a.device_id, a.password), (DEV, Some(Ok(Saved::Typed("clave-fija-1".into())))));
        assert!(rx.recv().unwrap().starts_with("POST /api/v1/devices/assign "));
        let put = rx.recv().unwrap();
        assert!(put.starts_with(&format!("PUT /api/v1/devices/{DEV}/saved-password ")));
        assert!(put.contains(r#""password":"clave-fija-1""#) && put.contains(r#""fix":true"#));
    }

    #[test]
    fn sin_contrasena_solo_agrega() {
        let (base, _rx) = server(vec![assigned()]);
        assert!(add_device(&base, "t", &json!({}), None, "").unwrap().password.is_none());
    }

    #[test]
    fn la_aleatoria_queda_reemplazada_por_una_fija() {
        let (base, _rx) = server(vec![(200, r#"{"ok":true,"fixed":true}"#.into())]);
        assert_eq!(save_password(&base, "t", DEV, None, "abc123").unwrap(), Saved::Generated);
    }

    #[test]
    fn contrasena_mala_no_deshace_el_alta() {
        let (base, _rx) = server(vec![assigned(), (400, r#"{"error":"no es la contraseña del equipo; no se guardó"}"#.into())]);
        let a = add_device(&base, "t", &json!({}), None, "mala").unwrap();
        assert_eq!(a.password, Some(Err("no es la contraseña del equipo; no se guardó".into())));
    }

    #[test]
    fn si_no_se_agrega_no_se_manda_la_contrasena() {
        let (base, rx) = server(vec![(404, r#"{"error":"No se encontró"}"#.into())]);
        assert_eq!(add_device(&base, "t", &json!({}), None, "clave").unwrap_err(), "No se encontró");
        assert!(rx.recv().is_ok() && rx.recv().is_err());
    }

    #[test]
    fn en_este_equipo_primero_la_fija() {
        let (base, rx) = server(vec![(200, "{}".into()), (200, r#"{"fixed":false}"#.into())]);
        let local = LocalDevice { via_service: false, device_id: DEV, token: "tok".into() };
        assert_eq!(save_password(&base, "t", DEV, Some(&local), "clave-fija-1").unwrap(), Saved::Typed("clave-fija-1".into()));
        assert!(rx.recv().unwrap().starts_with("POST /api/v1/clients/personal-password "));
        assert!(rx.recv().unwrap().starts_with("PUT "));
    }

    #[test]
    fn minimo_solo_para_este_equipo() {
        assert!(Client::check_new_password(true, "corta").is_some());
        assert!(Client::check_new_password(true, "").is_none());
        assert!(Client::check_new_password(false, "abc123").is_none());
    }
}
