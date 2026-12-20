//! Notificaciones (alertas del último día de todos los equipos visibles por
//! grupos, con reconocer, ignorar y borrar) e Informes: árbol de equipos,
//! informe detallado por equipo y panel de salud que se refresca cada segundo.

use crate::os_icons::device_os_icon;
use crate::theme::{bar_color, Palette};
use crate::ui::*;
use crate::{Client, Page};
use chrono::{DateTime, Local, Utc};
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::input::Input;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde::Deserialize;
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// Segundos de historia del panel en vivo.
const LIVE_WINDOW: usize = 90;

#[derive(Debug, Clone, Deserialize)]
pub struct FeedAlert {
    pub id: Uuid,
    pub device_id: Uuid,
    #[serde(default)]
    pub hostname: String,
    /// ID de AgentDesk del equipo (servidor ≥ 0.3.11; antes viene vacío).
    #[serde(default)]
    pub public_code: String,
    /// Nombre con que está agendado (servidor ≥ 0.3.11).
    #[serde(default)]
    pub alias: String,
    #[serde(default)]
    pub fingerprint: String,
    #[serde(default)]
    pub rule: Option<String>,
    pub severity: String,
    pub status: String,
    pub summary: String,
    #[serde(default)]
    pub occurrence_count: i32,
    pub last_seen_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default)]
pub struct LiveSample {
    pub cpu: f32,
    pub ram: f32,
    pub gpu: Option<f32>,
    /// % usado del disco más lleno.
    pub disk: f32,
    pub disk_active: Option<f32>,
    pub rx: f64,
    pub tx: f64,
    pub ram_used_mb: f64,
    pub ram_total_mb: f64,
    pub cores: u64,
    pub uptime_h: f64,
    pub disks: Vec<(String, f32, f64, f64)>,
}

impl LiveSample {
    fn from_json(v: &Value) -> Self {
        let f = |k: &str| v.get(k).and_then(Value::as_f64);
        let disks: Vec<(String, f32, f64, f64)> = v
            .get("disks")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .map(|d| {
                        (
                            d.get("mount").and_then(Value::as_str).unwrap_or("").to_string(),
                            d.get("used_pct").and_then(Value::as_f64).unwrap_or(0.) as f32,
                            d.get("free_gb").and_then(Value::as_f64).unwrap_or(0.),
                            d.get("total_gb").and_then(Value::as_f64).unwrap_or(0.),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        LiveSample {
            cpu: f("cpu_pct").unwrap_or(0.) as f32,
            ram: f("ram_pct").unwrap_or(0.) as f32,
            gpu: f("gpu_pct").map(|g| g as f32),
            disk: disks.iter().map(|d| d.1).fold(0., f32::max),
            disk_active: f("disk_active_pct").map(|g| g as f32),
            rx: f("net_rx_bps").unwrap_or(0.),
            tx: f("net_tx_bps").unwrap_or(0.),
            ram_used_mb: f("ram_used_mb").unwrap_or(0.),
            ram_total_mb: f("ram_total_mb").unwrap_or(0.),
            cores: v.get("cores").and_then(Value::as_u64).unwrap_or(0),
            uptime_h: f("uptime_hours").unwrap_or(0.),
            disks,
        }
    }
}

pub(crate) fn http() -> &'static reqwest::blocking::Client {
    static C: OnceLock<reqwest::blocking::Client> = OnceLock::new();
    C.get_or_init(|| {
        reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .unwrap_or_else(|_| reqwest::blocking::Client::new())
    })
}

/// GET que devuelve el JSON o el mensaje de error del servidor.
pub(crate) fn get_json(url: String, tok: String) -> Result<Value, String> {
    let r = http().get(url).bearer_auth(tok).send().map_err(|e| e.to_string())?;
    let ok = r.status().is_success();
    let v: Value = r.json().map_err(|e| e.to_string())?;
    if ok {
        Ok(v)
    } else {
        Err(v.get("error").and_then(Value::as_str).unwrap_or("error del servidor").to_string())
    }
}

/// 0.3.3: el servidor responde esto cuando un equipo no administrado pide su contraseña.
pub const DEVICE_LOCKED: &str = "device_locked";

fn device_get(url: &str, tok: &str, access: Option<String>) -> Result<(u16, Value), String> {
    let mut rq = http().get(url).bearer_auth(tok);
    if let Some(a) = access {
        rq = rq.header("X-Device-Access", a);
    }
    let r = rq.send().map_err(|e| e.to_string())?;
    let st = r.status().as_u16();
    Ok((st, r.json().unwrap_or(Value::Null)))
}

/// GET de datos de un equipo: manda el permiso vigente (el mismo token de la terminal) y, si
/// el equipo no está administrado y hay contraseña guardada, lo desbloquea solo y reintenta.
/// Sin contraseña devuelve `Err(DEVICE_LOCKED)`.
pub(crate) fn get_device_json(base: &str, url: String, tok: String, did: Uuid, saved_pw: Option<String>) -> Result<Value, String> {
    let (st, v) = device_get(&url, &tok, crate::term_auth::token(did))?;
    if (200..300).contains(&st) {
        return Ok(v);
    }
    let err = v.get("error").and_then(Value::as_str).unwrap_or("error del servidor").to_string();
    if st != 403 || !err.starts_with(DEVICE_LOCKED) {
        return Err(err);
    }
    crate::term_auth::forget(did);
    let Some(pw) = saved_pw.filter(|p| !p.trim().is_empty()) else { return Err(DEVICE_LOCKED.into()) };
    let t = unlock_device(base, &tok, did, &pw).map_err(|_| DEVICE_LOCKED.to_string())?;
    let (st, v) = device_get(&url, &tok, Some(t))?;
    if (200..300).contains(&st) {
        Ok(v)
    } else {
        Err(v.get("error").and_then(Value::as_str).unwrap_or("error del servidor").to_string())
    }
}

fn post_device_password(url: String, tok: &str, pw: &str) -> Result<Value, String> {
    let r = http()
        .post(url)
        .bearer_auth(tok)
        .json(&serde_json::json!({ "device_password": pw }))
        .send()
        .map_err(|e| e.to_string())?;
    let ok = r.status().is_success();
    let v: Value = r.json().unwrap_or(Value::Null);
    if ok {
        Ok(v)
    } else {
        Err(v.get("error").and_then(Value::as_str).unwrap_or("contraseña incorrecta").to_string())
    }
}

/// Da la contraseña del equipo: permiso de 30 min para ver sus datos (y usar la terminal).
pub(crate) fn unlock_device(base: &str, tok: &str, did: Uuid, pw: &str) -> Result<String, String> {
    let v = post_device_password(format!("{base}/api/v1/devices/{did}/unlock"), tok, pw)?;
    let t = v.get("token").and_then(Value::as_str).ok_or("respuesta sin token")?.to_string();
    crate::term_auth::remember(did, Some(t.clone()));
    Ok(t)
}

/// Admin: toma el equipo como administrado (desde ahí entrega datos sin pedir contraseña).
pub(crate) fn manage_device(base: &str, tok: &str, did: Uuid, pw: &str) -> Result<(), String> {
    post_device_password(format!("{base}/api/v1/devices/{did}/manage"), tok, pw).map(|_| ())
}

/// Estado del modal para pedir contraseña (o mostrar comando manual) al actualizar un equipo no administrado.
#[derive(Debug, Clone)]
pub struct ForceUpdatePopupState {
    pub device_id: Uuid,
    pub hostname: String,
    pub kind: String,
    pub os_name: String,
    pub current_version: String,
    pub target_version: String,
    pub save_pw: bool,
    pub also_manage: bool,
    pub busy: bool,
    pub error: Option<String>,
    pub copied_cmd: bool,
}

enum ForceUpdateErr {
    Locked,
    InvalidPassword(String),
    Other(String),
}

/// POST `/api/v1/devices/{did}/force-update` con espera larga y soporte opcional de
/// `X-Device-Access` o `device_password`.
fn post_force_update(
    base: &str,
    did: Uuid,
    tok: &str,
    access: Option<&str>,
    pw: Option<&str>,
) -> Result<(String, Option<String>), ForceUpdateErr> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(90))
        .build()
        .map_err(|e| ForceUpdateErr::Other(e.to_string()))?;
    let mut rq = client
        .post(format!("{base}/api/v1/devices/{did}/force-update"))
        .bearer_auth(tok);
    if let Some(a) = access {
        rq = rq.header("X-Device-Access", a);
    }
    if let Some(p) = pw.map(str::trim).filter(|s| !s.is_empty()) {
        rq = rq.json(&serde_json::json!({ "device_password": p }));
    }
    let r = rq.send().map_err(|e| ForceUpdateErr::Other(e.to_string()))?;
    let st = r.status().as_u16();
    let v: Value = r.json().unwrap_or(Value::Null);
    if (200..300).contains(&st) {
        let msg = v
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("actualizando")
            .to_string();
        let issued = v
            .get("access_token")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        Ok((msg, issued))
    } else {
        let err = v
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("error del servidor")
            .to_string();
        if st == 403 && err.starts_with(DEVICE_LOCKED) {
            Err(ForceUpdateErr::Locked)
        } else if st == 401 {
            Err(ForceUpdateErr::InvalidPassword(err))
        } else {
            Err(ForceUpdateErr::Other(err))
        }
    }
}

/// `a` es más vieja que `b` ("0.2.5" < "0.2.8").
pub(crate) fn version_older(a: &str, b: &str) -> bool {
    let parse = |v: &str| -> (u64, u64, u64) {
        let n: Vec<u64> = v.trim().trim_start_matches('v').split(['.', '-', '+']).take(3).map(|x| x.parse().unwrap_or(0)).collect();
        (n.first().copied().unwrap_or(0), n.get(1).copied().unwrap_or(0), n.get(2).copied().unwrap_or(0))
    };
    !a.trim().is_empty() && !b.trim().is_empty() && parse(a) < parse(b)
}

fn ago(t: DateTime<Utc>) -> String {
    let s = (Utc::now() - t).num_seconds().max(0);
    match s {
        0..=59 => "ahora".into(),
        60..=3599 => format!("hace {} min", s / 60),
        3600..=86_399 => format!("hace {} h", s / 3600),
        _ => format!("hace {} d", s / 86_400),
    }
}

fn local(t: &str) -> String {
    DateTime::parse_from_rfc3339(t)
        .map(|d| d.with_timezone(&Local).format("%d/%m %H:%M").to_string())
        .unwrap_or_default()
}

fn sev_color(sev: &str, status: &str, p: Palette) -> u32 {
    if status == "resolved" {
        p.success
    } else if sev == "critical" {
        p.danger
    } else {
        p.warning
    }
}

/// Icono según la regla (o la huella para alertas viejas).
pub fn rule_icon(rule: Option<&str>, fingerprint: &str) -> IconName {
    let r = rule.unwrap_or_else(|| fingerprint.split(':').next().unwrap_or(""));
    match r {
        "cpu_sustained" | "cpu_high" => IconName::Cpu,
        "ram_sustained" | "ram_high" | "out_of_memory" => IconName::MemoryStick,
        "disk_low" | "disk_c_low" | "disk_trend" | "disk_errors" => IconName::HardDrive,
        "smart" => IconName::HeartPulse,
        "crash" => IconName::Skull,
        "unexpected_shutdown" => IconName::PowerOff,
        "hardware_errors" => IconName::Microchip,
        "pending_reboot" => IconName::RotateCcw,
        _ if fingerprint.starts_with("check") => IconName::ListChecks,
        _ => IconName::TriangleAlert,
    }
}

fn fmt_rate(bps: f64) -> String {
    crate::health_view::fmt_rate(bps)
}

/// Gráfico de línea con área (valores 0-100).
fn area_chart(values: Vec<f32>, color: u32, h: f32) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            let n = values.len();
            if n < 2 {
                return;
            }
            let bx: f32 = bounds.origin.x.into();
            let by: f32 = bounds.origin.y.into();
            let bw: f32 = bounds.size.width.into();
            let bh: f32 = bounds.size.height.into();
            if bw < 2. || bh < 2. {
                return;
            }
            let pt = |i: usize, v: f32| point(px(bx + bw * i as f32 / (n - 1) as f32), px(by + bh - bh * v.clamp(0., 100.) / 100. * 0.96));
            let mut fill = PathBuilder::fill();
            fill.move_to(point(px(bx), px(by + bh)));
            for (i, v) in values.iter().enumerate() {
                fill.line_to(pt(i, *v));
            }
            fill.line_to(point(px(bx + bw), px(by + bh)));
            fill.close();
            if let Ok(path) = fill.build() {
                window.paint_path(path, rgba((color << 8) | 0x2E));
            }
            let mut line = PathBuilder::stroke(px(1.8));
            for (i, v) in values.iter().enumerate() {
                if i == 0 {
                    line.move_to(pt(i, *v));
                } else {
                    line.line_to(pt(i, *v));
                }
            }
            if let Ok(path) = line.build() {
                window.paint_path(path, rgb(color));
            }
        },
    )
    .w_full()
    .h(px(h))
}

/// Anillo de porcentaje.
fn ring(pct: Option<f32>, color: u32, track: u32, size: f32) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            let bx: f32 = bounds.origin.x.into();
            let by: f32 = bounds.origin.y.into();
            let bw: f32 = bounds.size.width.into();
            let bh: f32 = bounds.size.height.into();
            let r = bw.min(bh) / 2. - 6.;
            let (cx0, cy0) = (bx + bw / 2., by + bh / 2.);
            let arc = |from: f32, to: f32| {
                let mut pb = PathBuilder::stroke(px(8.));
                let steps = ((to - from) * 64.).ceil().max(2.) as usize;
                for s in 0..=steps {
                    let a = (from + (to - from) * s as f32 / steps as f32) * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
                    let p0 = point(px(cx0 + r * a.cos()), px(cy0 + r * a.sin()));
                    if s == 0 {
                        pb.move_to(p0);
                    } else {
                        pb.line_to(p0);
                    }
                }
                pb.build()
            };
            if let Ok(path) = arc(0., 1.) {
                window.paint_path(path, rgb(track));
            }
            if let Some(v) = pct {
                let frac = (v / 100.).clamp(0., 1.);
                if frac > 0.004 {
                    if let Ok(path) = arc(0., frac) {
                        window.paint_path(path, rgb(color));
                    }
                }
            }
        },
    )
    .size(px(size))
}

impl Client {
    /// Nombre con el que el usuario ve el equipo: alias de su agenda; si no está agendado, el
    /// alias que manda el servidor; y si tampoco, el hostname que reporta el agente.
    pub(crate) fn device_display_name(&self, did: Uuid, server_alias: &str, hostname: &str) -> String {
        self.agenda
            .iter()
            .find(|a| a.device_id == Some(did))
            .map(|a| a.alias.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| Some(server_alias.trim().to_string()).filter(|s| !s.is_empty()))
            .or_else(|| self.devices.iter().find(|d| d.id == did).map(|d| d.hostname.clone()).filter(|s| !s.is_empty()))
            .unwrap_or_else(|| hostname.to_string())
    }

    /// Alias de la agenda del usuario para este equipo, si lo agendó.
    pub(crate) fn agenda_alias(&self, did: Uuid) -> Option<String> {
        self.agenda
            .iter()
            .find(|a| a.device_id == Some(did))
            .map(|a| a.alias.trim().to_string())
            .filter(|s| !s.is_empty())
    }

    /// Nombre de la pestaña de una conexión de pantalla: alias de la agenda; si no está
    /// agendado, el ID del equipo («322 263 248»); `fallback` si tampoco se conoce.
    pub(crate) fn screen_tab_name(&self, did: Uuid, fallback: &str) -> String {
        self.agenda_alias(did)
            .or_else(|| Some(self.device_code(did, "")).filter(|s| !s.is_empty()))
            .unwrap_or_else(|| fallback.to_string())
    }

    /// Nombre de la pestaña SSH por el agente: alias de la agenda; si no está agendado, el
    /// hostname y la IP de la red local («cctv · 10.1.1.20»).
    pub(crate) fn ssh_tab_name(&self, did: Uuid, hostname: &str) -> String {
        if let Some(a) = self.agenda_alias(did) {
            return a;
        }
        let d = self.devices.iter().find(|d| d.id == did);
        let host = d.map(|d| d.hostname.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| hostname.trim().to_string());
        let ip = d.and_then(|d| {
            let ips: Vec<&str> = d.lan_ips.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
            ips.iter().find(|s| s.parse::<std::net::Ipv4Addr>().is_ok()).or(ips.first()).map(|s| s.to_string())
        });
        match ip {
            Some(ip) if !host.is_empty() => format!("{host} · {ip}"),
            Some(ip) => ip,
            None if !host.is_empty() => host,
            None => self.device_code(did, ""),
        }
    }

    /// ID del equipo agrupado («322 263 248»), o vacío si no se conoce.
    pub(crate) fn device_code(&self, did: Uuid, fallback: &str) -> String {
        let raw = self
            .devices
            .iter()
            .find(|d| d.id == did)
            .map(|d| d.public_code.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| fallback.to_string());
        if raw.trim().is_empty() { String::new() } else { group_id(&raw) }
    }

    // ------------------------------------------------------------------
    // Datos
    // ------------------------------------------------------------------

    pub fn load_alert_feed(&mut self, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { get_json(format!("{base}/api/v1/alerts/feed?hours=24"), tok) })
                .await;
            this.update(cx, |this, cx| {
                if let Ok(v) = res {
                    if let Ok(list) = serde_json::from_value::<Vec<FeedAlert>>(v) {
                        this.alert_feed = list;
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn load_device_report(&mut self, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let Some(did) = self.report_device else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        let saved = self.cfg.device_password(did);
        self.report_loading = true;
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { get_device_json(&base, format!("{base}/api/v1/devices/{did}/report"), tok, did, saved) })
                .await;
            this.update(cx, |this, cx| {
                this.report_loading = false;
                if this.report_device == Some(did) {
                    match res {
                        Ok(v) => {
                            if let Some(lv) = v.pointer("/device/latest_version").and_then(Value::as_str) {
                                this.latest_client_version = lv.to_string();
                            }
                            this.report_data = Some(v);
                            this.report_status.clear();
                            this.report_locked = None;
                        }
                        Err(e) if e == DEVICE_LOCKED => {
                            this.report_data = None;
                            this.report_locked = Some(did);
                            this.report_status.clear();
                        }
                        Err(e) => this.report_status = format!("No se pudo cargar el informe: {e}"),
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Empieza a seguir la actualización pedida a `did`: el aviso «actualizando…» queda
    /// visible hasta que el equipo vuelve a estar en línea con otra versión.
    pub fn watch_update(&mut self, did: Uuid) {
        let d = self.devices.iter().find(|x| x.id == did);
        let name = d.map(|x| self.device_display_name(did, "", &x.hostname)).unwrap_or_else(|| did.to_string());
        let from = d.map(|x| norm_version(&x.agent_version)).unwrap_or_default();
        let to = self.target_client_version();
        self.upd_watch.retain(|w| w.device_id != did);
        self.upd_watch.push(UpdWatch { device_id: did, name, from, to, since: Instant::now(), state: UpdState::Waiting });
    }

    /// ¿Hay alguna actualización esperando que el equipo vuelva? (se refresca más seguido).
    pub fn update_watch_pending(&self) -> bool {
        self.upd_watch.iter().any(|w| w.state == UpdState::Waiting)
    }

    /// Con la lista de equipos nueva: marca los que ya volvieron con otra versión y los que
    /// no volvieron a tiempo.
    pub fn check_update_watch(&mut self) {
        for w in self.upd_watch.iter_mut().filter(|w| w.state == UpdState::Waiting) {
            let back = self.devices.iter().find(|d| d.id == w.device_id).and_then(|d| {
                let v = norm_version(&d.agent_version);
                (d.status.to_lowercase().contains("online") && !v.is_empty() && v != w.from).then_some(v)
            });
            if let Some(v) = back {
                w.state = UpdState::Done(v, Instant::now());
            } else if w.since.elapsed() >= UPD_WATCH_TIMEOUT {
                w.state = UpdState::TimedOut;
            }
        }
    }

    /// Saca del aviso los que ya volvieron hace unos segundos. Devuelve si cambió algo.
    pub fn prune_update_watch(&mut self) -> bool {
        let before = self.upd_watch.len();
        self.upd_watch.retain(|w| !matches!(&w.state, UpdState::Done(_, at) if at.elapsed() >= UPD_DONE_LINGER));
        before != self.upd_watch.len()
    }

    /// Una línea por equipo que se está actualizando: ícono + texto.
    pub fn render_update_watch(&self, p: Palette) -> Vec<Div> {
        self.upd_watch
            .iter()
            .map(|w| {
                let (icon, color, text) = match &w.state {
                    UpdState::Waiting => (
                        IconName::LoaderCircle,
                        p.accent,
                        format!("{}: actualizando de {} a {}…", w.name, show_version(&w.from), w.to),
                    ),
                    UpdState::Done(v, _) => (IconName::CircleCheck, p.success, format!("{}: en línea con la {v}", w.name)),
                    UpdState::TimedOut => (
                        IconName::TriangleAlert,
                        p.warning,
                        format!("{}: no volvió en 5 min (sigue en {})", w.name, show_version(&w.from)),
                    ),
                };
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Icon::new(icon).size(px(14.)).text_color(rgb(color)))
                    .child(div().flex_1().min_w_0().text_xs().text_color(rgb(p.text)).child(text))
            })
            .collect()
    }

    /// Versión que deberían tener los equipos: la que publica el servidor o, si todavía no se
    /// sabe, la de este cliente.
    pub fn target_client_version(&self) -> String {
        let mine = crate::updater::CURRENT_VERSION;
        if self.latest_client_version.is_empty() || version_older(&self.latest_client_version, mine) {
            mine.to_string()
        } else {
            self.latest_client_version.clone()
        }
    }

    /// Equipos en línea con una versión más vieja que la publicada.
    pub fn outdated_online_devices(&self) -> Vec<Uuid> {
        let target = self.target_client_version();
        self.devices
            .iter()
            .filter(|d| d.status == "online" && version_older(&d.agent_version, &target))
            .map(|d| d.id)
            .collect()
    }

    /// Versión del agente para mostrar en la lista de equipos y si está atrasada.
    pub fn device_version(&self, d: &agentdesk_protocol::DeviceDto) -> (String, bool) {
        let v = d.agent_version.trim().trim_start_matches('v').to_string();
        let old = version_older(&v, &self.target_client_version());
        (v, old)
    }

    /// Se puede actualizar a distancia desde la lista: cualquier equipo en línea con versión vieja.
    /// Si no está administrado ni tiene contraseña guardada, al tocar Actualizar se pide o se muestra
    /// el comando manual para correr en el cliente.
    pub fn can_remote_update(&self, d: &agentdesk_protocol::DeviceDto) -> bool {
        let online = d.status.to_lowercase().contains("online");
        online && self.device_version(d).1
    }

    /// Versión del equipo con el botón de actualizar (lista y árbol de equipos).
    pub fn render_device_version(&self, d: &agentdesk_protocol::DeviceDto, id_prefix: &str, p: Palette, cx: &mut Context<Self>) -> Div {
        let (v, old) = self.device_version(d);
        let target = self.target_client_version();
        let did = d.id;
        let can = self.can_remote_update(d);
        div()
            .flex()
            .items_center()
            .gap(px(2.))
            .min_w_0()
            .child(
                div()
                    .id(SharedString::from(format!("{id_prefix}-ver-{did}")))
                    .font_family(MONO)
                    .text_xs()
                    .truncate()
                    .text_color(rgb(if v.is_empty() {
                        p.faint
                    } else if old {
                        p.warning
                    } else {
                        p.muted
                    }))
                    .child(if v.is_empty() { "—".to_string() } else { v.clone() })
                    .when(old, |x| {
                        x.tooltip(tip(if can {
                            format!("Tiene la {v}; hay {target}. Tocá el botón para actualizar ahora.")
                        } else {
                            format!("Tiene la {v}; hay {target}. Se puede actualizar cuando esté en línea.")
                        }))
                    }),
            )
            .when(can, |x| {
                x.child(
                    icon_btn_sm(
                        SharedString::from(format!("{id_prefix}-upd-{did}")),
                        IconName::ArrowDownToLine,
                        format!("Actualizar a la {target} ahora"),
                        false,
                        p,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.force_update_devices(vec![did], cx);
                    })),
                )
            })
    }

    /// Pide al servidor que actualice estos equipos ya, sin abrir sesión.
    /// Si falta contraseña o el equipo no está administrado, abre el modal para pedirla o
    /// mostrar el comando manual en el cliente.
    pub fn force_update_devices(&mut self, ids: Vec<Uuid>, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        if ids.is_empty() {
            self.update_notice = "Todos los equipos en línea ya tienen la última versión.".into();
            cx.notify();
            return;
        }
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        let jobs: Vec<(Uuid, String, Option<String>, Option<String>)> = ids
            .into_iter()
            .map(|did| {
                let host = self
                    .devices
                    .iter()
                    .find(|d| d.id == did)
                    .map(|d| d.hostname.clone())
                    .unwrap_or_else(|| did.to_string());
                (did, host, self.cfg.device_password(did), crate::term_auth::token(did))
            })
            .collect();
        let n = jobs.len();
        self.update_notice = if n == 1 {
            "Pidiendo la actualización…".into()
        } else {
            format!("Pidiendo la actualización de {n} equipos…")
        };
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res: Vec<(Uuid, String, Result<String, ForceUpdateErr>)> = cx
                .background_executor()
                .spawn(async move {
                    jobs.into_iter()
                        .map(|(did, host, saved_pw, access_tok)| {
                            let r = match post_force_update(&base, did, &tok, access_tok.as_deref(), None) {
                                Ok((msg, issued)) => {
                                    if issued.is_some() {
                                        crate::term_auth::remember(did, issued);
                                    }
                                    Ok(msg)
                                }
                                Err(ForceUpdateErr::Locked) => {
                                    crate::term_auth::forget(did);
                                    if let Some(pw) = saved_pw.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                                        match post_force_update(&base, did, &tok, None, Some(pw)) {
                                            Ok((msg, issued)) => {
                                                if issued.is_some() {
                                                    crate::term_auth::remember(did, issued);
                                                }
                                                Ok(msg)
                                            }
                                            Err(ForceUpdateErr::InvalidPassword(_)) => Err(ForceUpdateErr::InvalidPassword(
                                                "La contraseña guardada en Propiedades no funcionó. Ingresá la contraseña actual del equipo o ejecutá el comando manual.".into(),
                                            )),
                                            Err(e) => Err(e),
                                        }
                                    } else {
                                        Err(ForceUpdateErr::Locked)
                                    }
                                }
                                Err(e) => Err(e),
                            };
                            (did, host, r)
                        })
                        .collect()
                })
                .await;
            let mut should_refresh = false;
            this.update(cx, |this, cx| {
                if res.len() == 1 {
                    match &res[0].2 {
                        Err(ForceUpdateErr::Locked) => {
                            this.update_notice.clear();
                            this.open_force_update_popup(res[0].0, None, cx);
                            return;
                        }
                        Err(ForceUpdateErr::InvalidPassword(msg)) => {
                            this.update_notice.clear();
                            this.open_force_update_popup(res[0].0, Some(msg.clone()), cx);
                            return;
                        }
                        _ => {}
                    }
                }
                should_refresh = res.iter().any(|(_, _, r)| r.is_ok());
                // Los que arrancaron quedan en el aviso hasta que vuelven con la versión nueva.
                for (did, _, r) in &res {
                    if r.is_ok() {
                        this.watch_update(*did);
                    }
                }
                let lines: Vec<String> = res
                    .into_iter()
                    .filter(|(_, _, r)| r.is_err())
                    .map(|(_, host, r)| match r {
                        Ok(m) => m,
                        Err(ForceUpdateErr::Locked) => format!(
                            "{host}: requiere contraseña (tocá Actualizar en ese equipo para ingresarla o actualizalo directo en el cliente)"
                        ),
                        Err(ForceUpdateErr::InvalidPassword(e)) | Err(ForceUpdateErr::Other(e)) => e,
                    })
                    .collect();
                this.update_notice = lines.join("\n");
                cx.notify();
            })
            .ok();
            if !should_refresh {
                return;
            }
            // El equipo vuelve con la versión nueva en menos de un minuto: refrescar la lista.
            cx.background_executor().timer(Duration::from_secs(45)).await;
            this.update(cx, |this, cx| {
                this.load_devices(cx);
                this.load_device_report(cx);
            })
            .ok();
        })
        .detach();
    }

    pub fn open_force_update_popup(&mut self, did: Uuid, error: Option<String>, cx: &mut Context<Self>) {
        let d = self.devices.iter().find(|x| x.id == did);
        let hostname = d.map(|x| self.device_display_name(did, "", &x.hostname)).unwrap_or_else(|| did.to_string());
        let kind = d.map(|x| x.kind.clone()).unwrap_or_default();
        let os_name = d.map(|x| x.os_name.clone()).unwrap_or_default();
        let current_version = d
            .map(|x| x.agent_version.trim().trim_start_matches('v').to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "—".into());
        let target_version = self.target_client_version();
        self.force_update_popup = Some(ForceUpdatePopupState {
            device_id: did,
            hostname,
            kind,
            os_name,
            current_version,
            target_version,
            save_pw: true,
            also_manage: false,
            busy: false,
            error,
            copied_cmd: false,
        });
        cx.notify();
    }

    pub fn close_force_update_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.force_update_pw_in.update(cx, |st, cx| st.set_value("", window, cx));
        self.force_update_popup = None;
        cx.notify();
    }

    pub fn submit_force_update_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let Some(pop) = &mut self.force_update_popup else { return };
        if pop.busy {
            return;
        }
        let pw = self.force_update_pw_in.read(cx).value().trim().to_string();
        if pw.is_empty() {
            pop.error = Some("Escribí la contraseña de acceso del equipo.".into());
            cx.notify();
            return;
        }
        let did = pop.device_id;
        let save_pw = pop.save_pw;
        let also_manage = pop.also_manage;
        pop.busy = true;
        pop.error = None;
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        self.force_update_pw_in.update(cx, |st, cx| st.set_value("", window, cx));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let pw_bg = pw.clone();
            let res: Result<(String, Option<String>), String> = cx
                .background_executor()
                .spawn(async move {
                    if also_manage {
                        manage_device(&base, &tok, did, &pw_bg)?;
                    }
                    post_force_update(&base, did, &tok, None, Some(&pw_bg)).map_err(|e| match e {
                        ForceUpdateErr::Locked => "El equipo sigue bloqueado; verificá la contraseña.".into(),
                        ForceUpdateErr::InvalidPassword(m) | ForceUpdateErr::Other(m) => m,
                    })
                })
                .await;
            let mut ok_started = false;
            this.update(cx, |this, cx| match res {
                Ok((msg, issued)) => {
                    ok_started = true;
                    if issued.is_some() {
                        crate::term_auth::remember(did, issued);
                    }
                    if save_pw {
                        this.cfg.set_device_password(did, Some(&pw));
                        let _ = this.cfg.save(&this.config_path);
                    }
                    this.force_update_popup = None;
                    let _ = msg;
                    this.update_notice.clear();
                    this.watch_update(did);
                    if also_manage {
                        this.load_devices(cx);
                    }
                    cx.notify();
                }
                Err(e) => {
                    if let Some(pop) = &mut this.force_update_popup {
                        if pop.device_id == did {
                            pop.busy = false;
                            pop.error = Some(e);
                        }
                    }
                    cx.notify();
                }
            })
            .ok();
            if !ok_started {
                return;
            }
            cx.background_executor().timer(Duration::from_secs(45)).await;
            this.update(cx, |this, cx| {
                this.load_devices(cx);
                this.load_device_report(cx);
            })
            .ok();
        })
        .detach();
    }

    pub fn render_force_update_popup(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let pop = self.force_update_popup.as_ref()?.clone();
        let can_manage = self.is_admin()
            || self.auth.as_ref().is_some_and(|a| matches!(a.user.role.as_str(), "supervisor" | "technician"));
        let busy = pop.busy;
        let is_server = pop.kind == "server";
        let manual_cmd = "sudo agentdesk-agent update";

        let header = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .flex_none()
                    .size(px(34.))
                    .rounded(px(9.))
                    .bg(rgb(p.active))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(p.accent))
                    .child(Icon::new(IconName::ArrowDownToLine).size(px(18.))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().text_base().font_semibold().truncate().child(format!("Actualizar · {}", pop.hostname)))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(p.muted))
                            .child(format!("v{} → v{} · {}", pop.current_version, pop.target_version, pop.os_name)),
                    ),
            )
            .child(
                icon_btn_sm("fupd-close", IconName::X, "Cerrar", false, p).on_click(cx.listener(|this, _, window, cx| {
                    this.close_force_update_popup(window, cx);
                })),
            );

        let manual_section = if is_server {
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(div().text_xs().font_semibold().text_color(rgb(p.muted)).child("O actualizalo directo en el equipo"))
                .child(div().text_xs().text_color(rgb(p.muted)).child("Si ya estás por SSH o consola en el servidor, ejecutá:"))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(10.))
                        .py(px(7.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(p.border))
                        .bg(rgb(p.canvas))
                        .child(div().flex_1().min_w_0().font_family(MONO).text_xs().text_color(rgb(p.text)).child(manual_cmd))
                        .child(
                            icon_btn_sm(
                                "fupd-copy-cmd",
                                if pop.copied_cmd { IconName::Check } else { IconName::Copy },
                                if pop.copied_cmd { "Copiado" } else { "Copiar comando" },
                                pop.copied_cmd,
                                p,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(manual_cmd.to_string()));
                                if let Some(pop) = &mut this.force_update_popup {
                                    pop.copied_cmd = true;
                                }
                                cx.notify();
                            })),
                        ),
                )
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(div().text_xs().font_semibold().text_color(rgb(p.muted)).child("O actualizalo directo en el equipo"))
                .child(div().text_xs().text_color(rgb(p.muted)).child(format!(
                    "Si no tenés la contraseña a mano, abrí AgentDesk en el equipo cliente y aceptá la actualización a la v{} desde la ventana principal.",
                    pop.target_version
                )))
        };

        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x0000_0088))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.close_force_update_popup(window, cx);
                    }),
                )
                .child(
                    floating(p)
                        .id("force-update-popup-modal")
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .w(px(470.))
                        .max_h(relative(0.88))
                        .p(px(20.))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                            if ev.keystroke.key == "enter" {
                                this.submit_force_update_popup(window, cx);
                            }
                        }))
                        .child(header)
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(p.muted))
                                .child("Este equipo no está administrado. Ingresá su contraseña de acceso para iniciar la actualización remota:"),
                        )
                        .child(Input::new(&self.force_update_pw_in).mask_toggle().prefix(Icon::new(IconName::Lock).size(px(15.))))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .child(
                                    check_row("fupd-save-pw", "Guardar contraseña cifrada en esta PC", pop.save_pw, p).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            if let Some(pop) = &mut this.force_update_popup {
                                                pop.save_pw = !pop.save_pw;
                                            }
                                            cx.notify();
                                        }),
                                    ),
                                )
                                .when(can_manage, |d| {
                                    d.child(
                                        check_row(
                                            "fupd-manage",
                                            "Marcar como administrado (próximas actualizaciones sin contraseña)",
                                            pop.also_manage,
                                            p,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(pop) = &mut this.force_update_popup {
                                                pop.also_manage = !pop.also_manage;
                                            }
                                            cx.notify();
                                        })),
                                    )
                                }),
                        )
                        .when_some(pop.error, |d, err| {
                            d.child(div().text_xs().text_color(rgb(p.danger)).child(err))
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap(px(8.))
                                .child(
                                    ghost_btn("fupd-cancel", None, "Cancelar", p).on_click(cx.listener(|this, _, window, cx| {
                                        this.close_force_update_popup(window, cx);
                                    })),
                                )
                                .child(
                                    primary_btn(
                                        "fupd-submit",
                                        Some(IconName::ArrowDownToLine),
                                        if busy { "Actualizando…" } else { "Actualizar ahora" },
                                        p,
                                    )
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.submit_force_update_popup(window, cx);
                                    })),
                                ),
                        )
                        .child(div().h(px(1.)).bg(rgb(p.border)))
                        .child(manual_section),
                ),
        )
    }

    pub fn select_report_device(&mut self, did: Option<Uuid>, cx: &mut Context<Self>) {
        if self.pve.rep.sel.take().is_some() {
            cx.notify();
        }
        if self.report_device == did {
            return;
        }
        self.report_device = did;
        self.report_data = None;
        self.live.clear();
        self.live_error.clear();
        self.live_running = None;
        self.alert_ignore_menu = None;
        if did.is_some() {
            self.load_device_report(cx);
            self.start_live(cx);
        } else {
            self.load_audit(cx);
        }
        cx.notify();
    }

    /// Bucle de 1 s del panel en vivo; se corta solo al salir de Informes o
    /// cambiar de equipo.
    pub fn start_live(&mut self, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let Some(did) = self.report_device else { return };
        if self.live_running == Some(did) {
            return;
        }
        self.live_running = Some(did);
        self.live_gen = self.live_gen.wrapping_add(1);
        let gen = self.live_gen;
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        let saved = self.cfg.device_password(did);
        cx.spawn(async move |this, cx| loop {
            let (b, t, sp) = (base.clone(), tok.clone(), saved.clone());
            let res = cx
                .background_executor()
                .spawn(async move { get_device_json(&b, format!("{b}/api/v1/devices/{did}/live"), t, did, sp) })
                .await;
            let mut failed = false;
            let keep = this
                .update(cx, |this, cx| {
                    if this.live_gen != gen || this.report_device != Some(did) || this.page != Page::Reports {
                        if this.live_gen == gen {
                            this.live_running = None;
                        }
                        return false;
                    }
                    match res {
                        Ok(v) => {
                            this.live_error.clear();
                            this.live.push_back(LiveSample::from_json(&v));
                            while this.live.len() > LIVE_WINDOW {
                                this.live.pop_front();
                            }
                        }
                        Err(e) if e == DEVICE_LOCKED => {
                            // Sin contraseña no hay datos en vivo: se corta hasta desbloquear.
                            this.report_locked = Some(did);
                            this.live_running = None;
                            cx.notify();
                            return false;
                        }
                        Err(e) => {
                            failed = true;
                            this.live_error = e;
                        }
                    }
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if !keep {
                break;
            }
            cx.background_executor().timer(Duration::from_millis(if failed { 5000 } else { 1000 })).await;
        })
        .detach();
    }

    /// Botones del aviso «equipo no administrado»: ver datos 30 min o (admin) administrarlo.
    pub fn unlock_report(&mut self, manage: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let Some(did) = self.report_locked else { return };
        let pw = self.report_unlock_pw.read(cx).value().trim().to_string();
        if pw.is_empty() {
            self.report_status = "Escribí la contraseña del equipo".into();
            cx.notify();
            return;
        }
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        self.report_unlock_pw.update(cx, |st, cx| st.set_value("", window, cx));
        self.report_status = if manage { "Administrando el equipo…".into() } else { "Verificando…".into() };
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    if manage {
                        manage_device(&base, &tok, did, &pw)?;
                    }
                    unlock_device(&base, &tok, did, &pw).map(|_| ())
                })
                .await;
            this.update(cx, |this, cx| {
                match res {
                    Ok(()) => {
                        this.report_locked = None;
                        this.report_status.clear();
                        this.load_device_report(cx);
                        this.live_error.clear();
                        this.start_live(cx);
                    }
                    Err(e) => this.report_status = e,
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn render_locked_panel(&mut self, did: Uuid, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let can_manage = self.is_admin()
            || self.auth.as_ref().is_some_and(|a| matches!(a.user.role.as_str(), "supervisor" | "technician"));
        let mut row = div()
            .flex()
            .items_center()
            .gap_2()
            .child(div().w(px(260.)).child(Input::new(&self.report_unlock_pw).mask_toggle()))
            .child(primary_btn(("rp-unlock", did.as_u128() as u64), Some(IconName::KeyRound), "Ver datos (30 min)", p).on_click(cx.listener(
                |this, _, window, cx| this.unlock_report(false, window, cx),
            )));
        if can_manage {
            row = row.child(
                icon_btn(("rp-manage", did.as_u128() as u64), IconName::ShieldCheck, "Administrar este equipo: desde ahora entrega informes sin pedir contraseña", false, p)
                    .on_click(cx.listener(|this, _, window, cx| this.unlock_report(true, window, cx))),
            );
        }
        div()
            .w_full()
            .p_4()
            .gap_3()
            .flex()
            .flex_col()
            .rounded_md()
            .border_1()
            .border_color(rgb(p.border))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Icon::new(IconName::Lock).text_color(rgb(p.accent)))
                    .child(div().text_sm().font_semibold().child("Equipo no administrado")),
            )
            .child(div().text_xs().text_color(rgb(p.muted)).child(
                "Sin su contraseña solo se ven el ID, el nombre y el estado. Con la contraseña ves sus datos por 30 minutos; un administrador puede tomarlo como administrado.",
            ))
            .child(row)
    }

    fn post_and_refresh(&mut self, path: String, body: Option<Value>, delete: bool, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let url = format!("{base}{path}");
                    let req = if delete { http().delete(url) } else { http().post(url) };
                    let req = match body {
                        Some(b) => req.json(&b),
                        None => req,
                    };
                    let r = req.bearer_auth(tok).send().map_err(|e| e.to_string())?;
                    if r.status().is_success() {
                        Ok(())
                    } else {
                        let v: Value = r.json().unwrap_or(Value::Null);
                        Err(v.get("error").and_then(Value::as_str).unwrap_or("error del servidor").to_string())
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                if let Err(e) = res {
                    this.report_status = e;
                }
                this.load_alert_feed(cx);
                if this.report_device.is_some() {
                    this.load_device_report(cx);
                }
                this.load_device_alerts(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn delete_alerts(&mut self, ids: Vec<Uuid>, cx: &mut Context<Self>) {
        if ids.is_empty() {
            return;
        }
        // Se quitan ya de la vista; el servidor confirma al recargar.
        self.alert_feed.retain(|a| !ids.contains(&a.id));
        self.post_and_refresh("/api/v1/alerts/delete".into(), Some(serde_json::json!({ "ids": ids })), false, cx);
    }

    pub fn ignore_alert(&mut self, id: Uuid, duration: &str, cx: &mut Context<Self>) {
        self.alert_ignore_menu = None;
        self.alert_feed.retain(|a| a.id != id);
        self.post_and_refresh(format!("/api/v1/alerts/{id}/ignore"), Some(serde_json::json!({ "duration": duration })), false, cx);
    }

    pub fn ack_feed_alert(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if let Some(a) = self.alert_feed.iter_mut().find(|a| a.id == id) {
            a.status = "acknowledged".into();
        }
        self.post_and_refresh(format!("/api/v1/alerts/{id}/acknowledge"), None, false, cx);
    }

    pub fn clear_ignores(&mut self, did: Uuid, cx: &mut Context<Self>) {
        self.post_and_refresh(format!("/api/v1/devices/{did}/alert-ignores"), None, true, cx);
    }

    /// Alertas activas por equipo: (cantidad, ¿alguna crítica?).
    fn active_by_device(&self) -> HashMap<Uuid, (usize, bool)> {
        let mut m: HashMap<Uuid, (usize, bool)> = HashMap::new();
        for a in self.alert_feed.iter().filter(|a| a.status != "resolved") {
            let e = m.entry(a.device_id).or_default();
            e.0 += 1;
            e.1 |= a.severity == "critical";
        }
        m
    }

    pub fn has_active_alerts(&self) -> bool {
        self.alert_feed.iter().any(|a| a.status == "open")
    }

    // ------------------------------------------------------------------
    // Fila de alerta (bandeja e informe)
    // ------------------------------------------------------------------

    fn alert_row(&self, a: &FeedAlert, show_host: bool, scope: &'static str, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let id = a.id;
        let did = a.device_id;
        let col = sev_color(&a.severity, &a.status, p);
        let menu_open = self.alert_ignore_menu == Some(id);
        let open = a.status == "open";
        let resolved = a.status == "resolved";
        let icon = rule_icon(a.rule.as_deref(), &a.fingerprint);
        let title = if show_host { self.device_display_name(did, &a.alias, &a.hostname) } else { String::new() };
        let code = if show_host { self.device_code(did, &a.public_code) } else { String::new() };
        let os_name = self.devices.iter().find(|d| d.id == did).map(|d| d.os_name.clone()).filter(|o| !o.is_empty());
        let meta = format!(
            "{}{}{}",
            ago(a.last_seen_at),
            if a.occurrence_count > 1 { format!(" · ×{}", a.occurrence_count) } else { String::new() },
            match a.status.as_str() {
                "acknowledged" => " · visto",
                "resolved" => " · resuelta",
                _ => "",
            }
        );
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(10.))
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(p.border))
            .bg(rgb(p.canvas))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(30.))
                            .rounded(px(8.))
                            .bg(rgb(if resolved { p.badge_ok_bg } else if a.severity == "critical" { p.bad_soft } else { p.warn_soft }))
                            .text_color(rgb(col))
                            .child(Icon::new(icon).size(px(16.))),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("{scope}-al-{id}")))
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .when(show_host, |d| d.cursor_pointer())
                            .when(show_host && !title.is_empty(), |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(div().min_w_0().text_xs().font_semibold().text_color(rgb(p.text)).truncate().child(title))
                                        .when(!code.is_empty(), |d| {
                                            d.child(div().flex_none().text_xs().font_family(MONO).text_color(rgb(p.muted)).child(code.clone()))
                                        })
                                        .child(div().flex_1())
                                        .when_some(os_name.clone(), |d, os| {
                                            d.child(
                                                crate::os_icons::os_logo(&os)
                                                    .flex_none()
                                                    .size(px(13.))
                                                    .text_color(rgb(p.muted)),
                                            )
                                        }),
                                )
                            })
                            .child(div().text_xs().text_color(rgb(if resolved { p.muted } else { p.text })).child(a.summary.clone()))
                            .child(div().text_xs().text_color(rgb(p.faint)).child(meta))
                            .when(show_host, |d| {
                                d.on_click(cx.listener(move |this, _, _, cx| {
                                    this.show_notifications = false;
                                    this.page = Page::Reports;
                                    this.select_report_device(Some(did), cx);
                                }))
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .when(open, |d| {
                                d.child(icon_btn_sm(SharedString::from(format!("{scope}-ack-{id}")), IconName::Check, "Marcar como vista", false, p).on_click(
                                    cx.listener(move |this, _, _, cx| this.ack_feed_alert(id, cx)),
                                ))
                            })
                            .when(!resolved, |d| {
                                d.child(
                                    icon_btn_sm(SharedString::from(format!("{scope}-ign-{id}")), IconName::BellOff, "Ignorar…", menu_open, p).on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            this.alert_ignore_menu = if this.alert_ignore_menu == Some(id) { None } else { Some(id) };
                                            cx.notify();
                                        }),
                                    ),
                                )
                            })
                            .child(icon_btn_sm(SharedString::from(format!("{scope}-del-{id}")), IconName::Trash, "Borrar", false, p).on_click(
                                cx.listener(move |this, _, _, cx| this.delete_alerts(vec![id], cx)),
                            )),
                    ),
            )
            .when(menu_open, |d| {
                let chip = |key: &'static str, label: &'static str, cx: &mut Context<Self>| {
                    div()
                        .id(SharedString::from(format!("{scope}-ign-{key}-{id}")))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .px(px(8.))
                        .h(px(26.))
                        .rounded(px(7.))
                        .border_1()
                        .border_color(rgb(p.line2))
                        .cursor_pointer()
                        .text_xs()
                        .text_color(rgb(p.text))
                        .hover(|s| s.bg(rgb(p.raised)))
                        .child(Icon::new(if key == "forever" { IconName::EyeOff } else { IconName::Clock }).size(px(13.)))
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| this.ignore_alert(id, key, cx)))
                };
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.))
                        .pl(px(40.))
                        .child(div().text_xs().text_color(rgb(p.muted)).child("Ignorar"))
                        .child(chip("day", "1 día", cx))
                        .child(chip("week", "1 semana", cx))
                        .child(chip("month", "1 mes", cx))
                        .child(chip("forever", "Siempre", cx)),
                )
            })
    }

    // ------------------------------------------------------------------
    // Bandeja de notificaciones
    // ------------------------------------------------------------------

    pub fn render_notifications_panel(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette();
        let open_tickets: Vec<_> = self
            .tickets
            .iter()
            .filter(|t| t.status != "resolved" && t.status != "closed")
            .take(8)
            .cloned()
            .collect();
        let alerts = self.alert_feed.clone();
        let has_items = !alerts.is_empty() || !open_tickets.is_empty();
        let all_ids: Vec<Uuid> = alerts.iter().map(|a| a.id).collect();
        let resolved_ids: Vec<Uuid> = alerts.iter().filter(|a| a.status == "resolved").map(|a| a.id).collect();
        let crit = alerts.iter().filter(|a| a.status != "resolved" && a.severity == "critical").count();
        let warn = alerts.iter().filter(|a| a.status != "resolved" && a.severity != "critical").count();
        let rows: Vec<Div> = alerts.iter().map(|a| self.alert_row(a, true, "nf", cx)).collect();

        crate::ui::side_float(p)
            .id("notif-panel")
            .p_4()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(Icon::new(IconName::Bell).size(px(16.)).text_color(rgb(p.muted)))
                    .child(div().flex_1().text_sm().font_semibold().child("Último día"))
                    .when(crit > 0, |d| d.child(status_pill(crit.to_string(), p.danger, p.bad_soft)))
                    .when(warn > 0, |d| d.child(status_pill(warn.to_string(), p.warning, p.warn_soft)))
                    .child(icon_btn_sm("nf-refresh", IconName::RefreshCw, "Actualizar", false, p).on_click(cx.listener(|this, _, _, cx| {
                        this.load_alert_feed(cx);
                    })))
                    .when(!resolved_ids.is_empty(), |d| {
                        d.child(icon_btn_sm("nf-clear-resolved", IconName::CheckCheck, "Borrar las resueltas", false, p).on_click(
                            cx.listener(move |this, _, _, cx| this.delete_alerts(resolved_ids.clone(), cx)),
                        ))
                    })
                    .when(!all_ids.is_empty(), |d| {
                        d.child(icon_btn_sm("nf-clear-all", IconName::Trash, "Borrar todas", false, p).on_click(
                            cx.listener(move |this, _, _, cx| this.delete_alerts(all_ids.clone(), cx)),
                        ))
                    })
                    .child(icon_btn_sm("close-notif-panel", IconName::X, "Cerrar", false, p).on_click(cx.listener(|this, _, _, cx| {
                        this.show_notifications = false;
                        this.alert_ignore_menu = None;
                        cx.notify();
                    }))),
            )
            .when(!has_items, |d| {
                d.child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap_3()
                        .p_4()
                        .rounded_xl()
                        .bg(rgb(p.canvas))
                        .border_1()
                        .border_color(rgb(p.border))
                        .child(Icon::new(IconName::BellCheck).size(px(34.)).text_color(rgb(p.success)))
                        .child(div().text_sm().font_semibold().child("Todo en orden"))
                        .child(div().text_xs().text_color(rgb(p.muted)).child("Sin alertas en las últimas 24 h en los equipos de tus grupos.")),
                )
            })
            .when(has_items, |d| {
                d.child(
                    div()
                        .id("notif-scroll")
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .gap_2()
                        .overflow_y_scrollbar()
                        .children(rows)
                        .children(open_tickets.into_iter().map(|t| {
                            let tid = t.id;
                            div()
                                .id(SharedString::from(format!("nf-tk-{tid}")))
                                .p_3()
                                .rounded_lg()
                                .border_1()
                                .border_color(rgb(p.border))
                                .bg(rgb(p.canvas))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(p.raised)))
                                .flex()
                                .items_start()
                                .gap(px(10.))
                                .child(Icon::new(IconName::LifeBuoy).size(px(16.)).text_color(rgb(p.accent)))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .child(div().text_xs().font_semibold().text_color(rgb(p.accent)).child(format!("Ticket {}", t.public_code)))
                                        .child(div().text_xs().child(format!("{} · {}", t.requester_name, t.description))),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.selected_ticket_id = Some(tid);
                                    this.page = Page::Support;
                                    this.show_notifications = false;
                                    cx.notify();
                                }))
                        })),
                )
            })
    }

    // ------------------------------------------------------------------
    // Informes
    // ------------------------------------------------------------------

    pub fn render_reports(&mut self, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        if self.auth.is_none() {
            return div().p(px(28.)).child(self.auth_required_panel("Informes", p, cx));
        }
        if self.report_device.is_some() && self.live_running.is_none() && self.live_error.is_empty() {
            self.start_live(cx);
        }
        let tree = self.render_report_tree(cx);
        let detail = match self.report_device {
            None if self.pve.rep.sel.is_some() => self.render_pve_report(cx).into_any_element(),
            Some(did) => self.render_device_report(did, cx).into_any_element(),
            None => self.render_org_overview(cx).into_any_element(),
        };
        div()
            .flex()
            .size_full()
            .child(tree)
            .child(div().id("report-detail").flex_1().min_w_0().h_full().overflow_y_scrollbar().child(div().w_full().p(px(24.)).child(detail)))
    }

    fn render_report_tree(&mut self, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let active = self.active_by_device();
        let mut groups: Vec<(Uuid, String)> = self.groups.iter().map(|g| (g.id, g.name.clone())).collect();
        groups.sort_by_key(|g| g.1.to_lowercase());
        let known: std::collections::HashSet<Uuid> = groups.iter().map(|g| g.0).collect();
        groups.push((Uuid::nil(), "Sin grupo".into()));
        let selected = self.report_device;
        let outdated = self.outdated_online_devices();
        let mut list = div().flex().flex_col().gap(px(2.));
        if let Some(pve) = self.render_pve_report_tree(cx) {
            list = list.child(pve);
        }
        for (gid, gname) in groups {
            let mut devs: Vec<_> = self
                .devices
                .iter()
                .filter(|d| match d.group_id {
                    Some(g) if known.contains(&g) => g == gid,
                    _ => gid.is_nil(),
                })
                .cloned()
                .collect();
            if devs.is_empty() {
                continue;
            }
            devs.sort_by_key(|d| self.device_display_name(d.id, "", &d.hostname).to_lowercase());
            let collapsed = self.report_collapsed.contains(&gid);
            let g_alerts: usize = devs.iter().filter_map(|d| active.get(&d.id)).map(|a| a.0).sum();
            let g_crit = devs.iter().filter_map(|d| active.get(&d.id)).any(|a| a.1);
            list = list.child(
                div()
                    .id(SharedString::from(format!("rt-g-{gid}")))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h(px(30.))
                    .px(px(6.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .text_color(rgb(p.muted))
                    .hover(|s| s.bg(rgb(p.raised)))
                    .child(Icon::new(if collapsed { IconName::ChevronRight } else { IconName::ChevronDown }).size(px(14.)))
                    .child(Icon::new(if collapsed { IconName::Folder } else { IconName::FolderOpen }).size(px(15.)))
                    .child(div().flex_1().min_w_0().truncate().text_xs().font_semibold().child(gname))
                    .when(g_alerts > 0, |d| d.child(dot(if g_crit { p.danger } else { p.warning })))
                    .child(div().text_xs().text_color(rgb(p.faint)).child(devs.len().to_string()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.report_collapsed.remove(&gid) {
                            this.report_collapsed.insert(gid);
                        }
                        cx.notify();
                    })),
            );
            if collapsed {
                continue;
            }
            for d in devs {
                let did = d.id;
                let on = selected == Some(did);
                let online = d.status == "online";
                let al = active.get(&did).copied();
                list = list.child(
                    div()
                        .id(SharedString::from(format!("rt-d-{did}")))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .h(px(32.))
                        .pl(px(26.))
                        .pr(px(6.))
                        .rounded(px(7.))
                        .cursor_pointer()
                        .when(on, |s| s.bg(rgb(p.active)))
                        .hover(move |s| if on { s } else { s.bg(rgb(p.raised)) })
                        .child(crate::os_icons::device_kind_icon(&d.icon_kind, &d.os_name, &d.kind).size(px(15.)).text_color(rgb(if on { p.accent } else { p.muted })))
                        .child(div().flex_1().min_w_0().truncate().text_sm().text_color(rgb(if on { p.accent } else { p.text })).child(self.device_display_name(d.id, "", &d.hostname)))
                        .child(
                            crate::os_icons::os_logo(&d.os_name)
                                .flex_none()
                                .size(px(13.))
                                .text_color(rgb(p.faint)),
                        )
                        .when_some(al, |s, (n, crit)| {
                            s.child(
                                div()
                                    .flex_none()
                                    .px(px(6.))
                                    .rounded_full()
                                    .bg(rgb(if crit { p.bad_soft } else { p.warn_soft }))
                                    .text_color(rgb(if crit { p.danger } else { p.warning }))
                                    .text_xs()
                                    .font_semibold()
                                    .child(n.to_string()),
                            )
                        })
                        .child(dot(if online { p.success } else { p.faint }))
                        .on_click(cx.listener(move |this, _, _, cx| this.select_report_device(Some(did), cx))),
                );
            }
        }
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(270.))
            .h_full()
            .border_r_1()
            .border_color(rgb(p.border))
            .bg(rgb(p.panel))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(14.))
                    .h(px(48.))
                    .child(Icon::new(IconName::FolderTree).size(px(16.)).text_color(rgb(p.muted)))
                    .child(div().flex_1().text_sm().font_semibold().child("Equipos"))
                    .child(icon_btn_sm("rt-overview", IconName::ChartNoAxesColumn, "Resumen de la organización", selected.is_none() && self.pve.rep.sel.is_none(), p).on_click(
                        cx.listener(|this, _, _, cx| this.select_report_device(None, cx)),
                    ))
                    .when(!outdated.is_empty(), |d| {
                        let ids = outdated.clone();
                        d.child(
                            icon_btn_sm(
                                "rt-update-all",
                                IconName::ArrowDownToLine,
                                format!("Actualizar ahora los {} equipos con versión vieja", ids.len()),
                                false,
                                p,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| this.force_update_devices(ids.clone(), cx))),
                        )
                    })
                    .child(icon_btn_sm("rt-refresh", IconName::RefreshCw, "Actualizar", false, p).on_click(cx.listener(|this, _, _, cx| {
                        this.load_alert_feed(cx);
                        this.load_device_report(cx);
                        this.load_pve_reports(cx);
                        if this.report_device.is_none() {
                            this.load_audit(cx);
                        }
                    }))),
            )
            .child(div().id("rt-scroll").flex_1().min_h_0().px(px(8.)).pb(px(12.)).overflow_y_scrollbar().child(list))
    }

    fn render_org_overview(&mut self, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let total = self.devices.len();
        let online = self.devices.iter().filter(|d| d.status == "online").count();
        let crit = self.alert_feed.iter().filter(|a| a.status != "resolved" && a.severity == "critical").count();
        let warn = self.alert_feed.iter().filter(|a| a.status != "resolved" && a.severity != "critical").count();
        let stat = |icon: IconName, label: &'static str, value: String, color: u32| {
            card(p)
                .flex_1()
                .min_w(px(150.))
                .flex()
                .items_center()
                .gap(px(12.))
                .p(px(16.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(38.))
                        .rounded(px(10.))
                        .bg(rgb(p.raised))
                        .text_color(rgb(color))
                        .child(Icon::new(icon).size(px(19.))),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(div().text_size(px(22.)).font_semibold().font_family(MONO).child(value))
                        .child(div().text_xs().text_color(rgb(p.muted)).child(label)),
                )
        };
        // Equipos con más alertas en el último día.
        let mut by_dev: HashMap<Uuid, (String, usize, bool)> = HashMap::new();
        for a in self.alert_feed.iter().filter(|a| a.status != "resolved") {
            let e = by_dev.entry(a.device_id).or_insert_with(|| {
                let code = self.device_code(a.device_id, &a.public_code);
                let name = self.device_display_name(a.device_id, &a.alias, &a.hostname);
                (if code.is_empty() { name } else { format!("{name} · {code}") }, 0, false)
            });
            e.1 += 1;
            e.2 |= a.severity == "critical";
        }
        let mut top: Vec<_> = by_dev.into_iter().collect();
        top.sort_by(|a, b| (b.1 .2, b.1 .1).cmp(&(a.1 .2, a.1 .1)));
        let mut top_panel = card(p).flex().flex_col().gap(px(6.)).p(px(16.)).child(section_head(IconName::TriangleAlert, "Equipos con alertas activas", p));
        if top.is_empty() {
            top_panel = top_panel.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .text_color(rgb(p.muted))
                    .child(Icon::new(IconName::BellCheck).size(px(16.)).text_color(rgb(p.success)))
                    .child("Ningún equipo con alertas en las últimas 24 h."),
            );
        }
        for (did, (host, n, c)) in top.into_iter().take(10) {
            top_panel = top_panel.child(
                div()
                    .id(SharedString::from(format!("ov-top-{did}")))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(32.))
                    .px(px(8.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(p.raised)))
                    .child(Icon::new(IconName::Monitor).size(px(15.)).text_color(rgb(p.muted)))
                    .child(div().flex_1().text_sm().child(host))
                    .child(status_pill(n.to_string(), if c { p.danger } else { p.warning }, if c { p.bad_soft } else { p.warn_soft }))
                    .on_click(cx.listener(move |this, _, _, cx| this.select_report_device(Some(did), cx))),
            );
        }
        let mut aud = card(p).flex().flex_col().gap(px(4.)).p(px(16.)).child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().child(section_head(IconName::ScrollText, "Auditoría reciente", p)))
                .child(icon_btn_sm("export-support-pdf", IconName::ScrollText, "Informe de soporte (PDF, últimos 30 días)", false, p).on_click(
                    cx.listener(|this, _, _, cx| this.download_support_pdf(cx)),
                ))
                .child(icon_btn_sm("export-csv", IconName::Download, "Descargar sesiones.csv", false, p).on_click(
                    cx.listener(|this, _, _, cx| this.export_sessions_csv(cx)),
                )),
        );
        if !self.report_status.is_empty() {
            aud = aud.child(div().text_xs().text_color(rgb(p.accent)).child(self.report_status.clone()));
        }
        for e in self.audit.iter().take(40) {
            aud = aud.child(
                div()
                    .flex()
                    .gap(px(10.))
                    .text_xs()
                    .child(div().flex_none().w(px(110.)).font_family(MONO).text_color(rgb(p.faint)).child(e.occurred_at.with_timezone(&Local).format("%d/%m %H:%M:%S").to_string()))
                    .child(div().flex_1().text_color(rgb(p.text)).child(e.action.clone()))
                    .child(div().text_color(rgb(if e.outcome == "success" { p.muted } else { p.danger })).child(e.resource_type.clone())),
            );
        }
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_3()
                    .child(stat(IconName::Monitor, "Equipos", total.to_string(), p.accent))
                    .child(stat(IconName::Wifi, "En línea", online.to_string(), p.success))
                    .child(stat(IconName::OctagonAlert, "Críticas", crit.to_string(), p.danger))
                    .child(stat(IconName::TriangleAlert, "Advertencias", warn.to_string(), p.warning)),
            )
            .child(top_panel)
            .child(aud)
    }

    fn render_device_report(&mut self, did: Uuid, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let dev = self.devices.iter().find(|d| d.id == did).cloned();
        let report = self.report_data.clone().unwrap_or(Value::Null);
        let rd = report.get("device").cloned().unwrap_or(Value::Null);
        let raw_host = dev.as_ref().map(|d| d.hostname.clone()).or_else(|| rd.get("hostname").and_then(Value::as_str).map(str::to_string)).unwrap_or_default();
        let host = self.device_display_name(did, "", &raw_host);
        // Si está agendado con otro nombre, mostramos también el hostname real del agente.
        let show_raw_host = !raw_host.is_empty() && raw_host != host;
        let online = dev.as_ref().map(|d| d.status == "online").unwrap_or(false);
        let ignores = report.get("ignores").and_then(Value::as_array).cloned().unwrap_or_default();
        let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let target = self.target_client_version();

        let header = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(44.))
                    .rounded(px(12.))
                    .bg(rgb(p.raised))
                    .text_color(rgb(p.accent))
                    .child(match &dev {
                        Some(d) => device_os_icon(&d.icon_kind, &d.os_name, &d.kind).size(px(22.)),
                        None => Icon::new(IconName::Monitor).size(px(22.)),
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().text_size(px(18.)).font_semibold().child(host))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .text_xs()
                            .text_color(rgb(p.muted))
                            .child(div().font_family(MONO).child(group_id(&s(&rd, "public_code"))))
                            .when(show_raw_host, |d| d.child(format!("equipo {raw_host}")))
                            .child(s(&rd, "os_name"))
                            .when(!s(&rd, "agent_version").is_empty(), |d| d.child(format!("agente {}", s(&rd, "agent_version")))),
                    ),
            )
            .child(if online { status_pill("En línea", p.success, p.badge_ok_bg) } else { status_pill("Desconectado", p.badge_off_fg, p.badge_off_bg) })
            .when(!ignores.is_empty(), |d| {
                d.child(icon_btn("rp-clear-ign", IconName::BellRing, format!("Volver a avisar todo ({} ignoradas)", ignores.len()), false, p).on_click(
                    cx.listener(move |this, _, _, cx| this.clear_ignores(did, cx)),
                ))
            })
            .when(online && version_older(&s(&rd, "agent_version"), &target), |d| {
                d.child(
                    icon_btn("rp-force-update", IconName::ArrowDownToLine, format!("Actualizar este equipo a la {target} ahora"), false, p)
                        .on_click(cx.listener(move |this, _, _, cx| this.force_update_devices(vec![did], cx))),
                )
            })
            .child({
                let beta = self.device_in_beta(did);
                icon_btn(
                    "rp-beta",
                    IconName::FlaskConical,
                    if beta { "En canal beta: tocá para volver a estable" } else { "Pasar este equipo al canal beta" },
                    beta,
                    p,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.set_update_channel("devices", did, !beta, cx)))
            })
            .child(icon_btn("rp-refresh", IconName::RefreshCw, "Actualizar informe", false, p).on_click(cx.listener(|this, _, _, cx| {
                this.load_device_report(cx);
                this.live_error.clear();
                this.start_live(cx);
            })));

        let mut root = div().w_full().flex().flex_col().gap_4().child(header);
        for line in self.render_update_watch(p) {
            root = root.child(line);
        }
        if !self.update_notice.is_empty() {
            root = root.child(div().text_xs().text_color(rgb(p.accent)).child(self.update_notice.clone()));
        }
        if !self.report_status.is_empty() {
            root = root.child(div().text_xs().text_color(rgb(p.danger)).child(self.report_status.clone()));
        }
        if self.report_locked == Some(did) {
            return root.child(self.render_locked_panel(did, cx));
        }
        root = root.child(self.render_live_panel(online, cx));
        root = root.child(self.render_24h_panel(&report));
        if self.report_loading && self.report_data.is_none() {
            return root.child(div().text_sm().text_color(rgb(p.muted)).child("Cargando informe…"));
        }

        // Pestañas de registros.
        let tab = self.report_tab;
        let alerts: Vec<FeedAlert> = report
            .get("alerts")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        let n_act = report.get("sessions").and_then(Value::as_array).map_or(0, |a| a.len())
            + report.get("commands").and_then(Value::as_array).map_or(0, |a| a.len())
            + report.get("tasks").and_then(Value::as_array).map_or(0, |a| a.len());
        let tab_btn = |key: &'static str, icon: IconName, label: String, cx: &mut Context<Self>| {
            let on = tab == key;
            div()
                .id(SharedString::from(format!("rp-tab-{key}")))
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(32.))
                .px(px(12.))
                .rounded(px(8.))
                .cursor_pointer()
                .text_sm()
                .text_color(rgb(if on { p.accent } else { p.muted }))
                .when(on, |d| d.bg(rgb(p.active)))
                .hover(|s| s.text_color(rgb(p.text)))
                .child(Icon::new(icon).size(px(15.)))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.report_tab = key;
                    cx.notify();
                }))
        };
        root = root.child(
            div()
                .flex()
                .gap(px(4.))
                .child(tab_btn("alerts", IconName::TriangleAlert, format!("Alertas · {}", alerts.len()), cx))
                .child(tab_btn("activity", IconName::Activity, format!("Actividad · {n_act}"), cx))
                .child(tab_btn("audit", IconName::ScrollText, "Auditoría".into(), cx))
                .when(!ignores.is_empty(), |d| d.child(tab_btn("ignored", IconName::BellOff, format!("Ignoradas · {}", ignores.len()), cx))),
        );

        let body = match tab {
            "activity" => self.render_activity(&report),
            "audit" => {
                let mut b = div().flex().flex_col().gap(px(4.));
                for e in report.get("audit").and_then(Value::as_array).cloned().unwrap_or_default() {
                    b = b.child(
                        div()
                            .flex()
                            .gap(px(10.))
                            .text_xs()
                            .child(div().flex_none().w(px(90.)).font_family(MONO).text_color(rgb(p.faint)).child(local(&s(&e, "occurred_at"))))
                            .child(div().flex_1().child(s(&e, "action")))
                            .child(div().text_color(rgb(if s(&e, "outcome") == "success" { p.muted } else { p.danger })).child(s(&e, "actor_type"))),
                    );
                }
                b
            }
            "ignored" => {
                let mut b = div().flex().flex_col().gap(px(6.));
                for i in &ignores {
                    let until = i.get("until_at").and_then(Value::as_str).map(local).unwrap_or_else(|| "siempre".into());
                    b = b.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .p(px(10.))
                            .rounded(px(10.))
                            .border_1()
                            .border_color(rgb(p.border))
                            .child(Icon::new(rule_icon(None, &s(i, "fingerprint"))).size(px(15.)).text_color(rgb(p.muted)))
                            .child(div().flex_1().text_xs().child(s(i, "summary")))
                            .child(tag(if until == "siempre" { until } else { format!("hasta {until}") }, p)),
                    );
                }
                b
            }
            _ => {
                let mut b = div().flex().flex_col().gap(px(6.));
                if alerts.is_empty() {
                    b = b.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_sm()
                            .text_color(rgb(p.muted))
                            .child(Icon::new(IconName::BellCheck).size(px(16.)).text_color(rgb(p.success)))
                            .child("Sin alertas en los últimos 30 días."),
                    );
                }
                for a in &alerts {
                    b = b.child(self.alert_row(a, false, "rp", cx));
                }
                b
            }
        };
        root.child(body)
    }

    fn render_activity(&self, report: &Value) -> Div {
        let p = self.palette();
        let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let row = |icon: IconName, color: u32, when: String, text: String, extra: String| {
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .py(px(6.))
                .border_b_1()
                .border_color(rgb(p.border))
                .child(Icon::new(icon).size(px(15.)).text_color(rgb(color)))
                .child(div().flex_none().w(px(90.)).font_family(MONO).text_xs().text_color(rgb(p.faint)).child(when))
                .child(div().flex_1().min_w_0().truncate().text_xs().child(text))
                .child(div().text_xs().text_color(rgb(p.muted)).child(extra))
        };
        let mut items: Vec<(String, Div)> = Vec::new();
        for x in report.get("sessions").and_then(Value::as_array).cloned().unwrap_or_default() {
            let t = s(&x, "created_at");
            let tech = s(&x, "technician");
            items.push((t.clone(), row(IconName::MonitorSmartphone, p.accent, local(&t), format!("Sesión remota{}", if tech.is_empty() { String::new() } else { format!(" de {tech}") }), s(&x, "status"))));
        }
        for x in report.get("commands").and_then(Value::as_array).cloned().unwrap_or_default() {
            let t = s(&x, "created_at");
            let code = x.get("exit_code").and_then(Value::as_i64).unwrap_or(0);
            items.push((t.clone(), row(IconName::Terminal, if code == 0 { p.success } else { p.danger }, local(&t), s(&x, "command"), format!("{} · {code}", s(&x, "shell")))));
        }
        for x in report.get("tasks").and_then(Value::as_array).cloned().unwrap_or_default() {
            let t = s(&x, "created_at");
            let st = s(&x, "status");
            let ok = st == "success" || st == "ok" || st == "done";
            items.push((t.clone(), row(IconName::ListChecks, if ok { p.success } else { p.warning }, local(&t), s(&x, "name"), st)));
        }
        items.sort_by(|a, b| b.0.cmp(&a.0));
        let mut b = div().flex().flex_col();
        if items.is_empty() {
            b = b.child(div().text_sm().text_color(rgb(p.muted)).child("Sin sesiones, comandos ni tareas registradas."));
        }
        for (_, r) in items {
            b = b.child(r);
        }
        b
    }

    fn render_live_panel(&mut self, online: bool, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let last = self.live.back().cloned();
        let hist = |f: &dyn Fn(&LiveSample) -> f32| -> Vec<f32> {
            let mut v: Vec<f32> = self.live.iter().map(f).collect();
            if v.len() == 1 {
                v.insert(0, v[0]);
            }
            v
        };
        let gauge = |icon: IconName, title: &'static str, val: Option<f32>, sub: String, series: Vec<f32>| {
            let col = val.map(|v| bar_color(p, v)).unwrap_or(p.faint);
            card(p)
                .flex_1()
                .min_w(px(170.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .p(px(14.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_xs()
                        .text_color(rgb(p.muted))
                        .child(Icon::new(icon).size(px(15.)))
                        .child(title),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(
                            div()
                                .relative()
                                .size(px(78.))
                                .child(ring(val, col, p.raised, 78.))
                                .child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .font_family(MONO)
                                        .text_size(px(17.))
                                        .font_semibold()
                                        .child(val.map(|v| format!("{v:.0}%")).unwrap_or_else(|| "—".into())),
                                ),
                        )
                        .child(div().flex_1().min_w_0().text_xs().text_color(rgb(p.muted)).child(sub)),
                )
                .child(area_chart(series, col, 38.))
        };
        let head = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(section_head(IconName::Activity, "Salud en vivo", p))
            .child(div().flex_1())
            .when(self.live_error.is_empty() && last.is_some(), |d| {
                d.child(div().flex().items_center().gap(px(6.)).text_xs().text_color(rgb(p.success)).child(dot(p.success)).child("cada 1 s"))
            });
        if !online && last.is_none() {
            return card(p)
                .flex()
                .flex_col()
                .gap_3()
                .p(px(16.))
                .child(head)
                .child(div().flex().items_center().gap_2().text_sm().text_color(rgb(p.muted)).child(Icon::new(IconName::WifiOff).size(px(16.))).child("El equipo está desconectado: abajo tenés sus últimas 24 h."));
        }
        if !self.live_error.is_empty() {
            let err = self.live_error.clone();
            return card(p)
                .flex()
                .flex_col()
                .gap_3()
                .p(px(16.))
                .child(head)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_sm()
                        .text_color(rgb(p.warning))
                        .child(Icon::new(IconName::TriangleAlert).size(px(16.)))
                        .child(div().flex_1().child(err))
                        .child(icon_btn_sm("live-retry", IconName::RotateCcw, "Reintentar", false, p).on_click(cx.listener(|this, _, _, cx| {
                            this.live_error.clear();
                            this.live_running = None;
                            this.start_live(cx);
                            cx.notify();
                        }))),
                );
        }
        let l = last.clone().unwrap_or_default();
        let has = last.is_some();
        let fullest = l.disks.iter().max_by(|a, b| a.1.total_cmp(&b.1)).cloned();
        let gauges = div()
            .flex()
            .flex_wrap()
            .gap_3()
            .child(gauge(
                IconName::Cpu,
                "CPU",
                has.then_some(l.cpu),
                if l.cores > 0 { format!("{} núcleos", l.cores) } else { String::new() },
                hist(&|s| s.cpu),
            ))
            .child(gauge(
                IconName::MemoryStick,
                "RAM",
                has.then_some(l.ram),
                if l.ram_total_mb > 0. { format!("{:.1} de {:.1} GB", l.ram_used_mb / 1024., l.ram_total_mb / 1024.) } else { String::new() },
                hist(&|s| s.ram),
            ))
            .child(gauge(
                IconName::HardDrive,
                "Disco",
                has.then_some(l.disk),
                fullest.map(|d| format!("{} · {:.0} GB libres{}", d.0, d.2, l.disk_active.map(|a| format!(" · {a:.0}% activo")).unwrap_or_default())).unwrap_or_default(),
                hist(&|s| s.disk_active.unwrap_or(s.disk)),
            ))
            .child(gauge(
                IconName::Gpu,
                "GPU",
                l.gpu.filter(|_| has),
                if has && l.gpu.is_none() { "sin datos de GPU".into() } else { String::new() },
                hist(&|s| s.gpu.unwrap_or(0.)),
            ));
        let mut disks = div().flex().flex_col().gap(px(8.));
        for (m, used, free, total) in &l.disks {
            disks = disks.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(div().flex_none().w(px(70.)).text_xs().font_family(MONO).truncate().child(m.clone()))
                    .child(div().flex_1().child(meter(format!("{free:.0} GB libres de {total:.0} GB"), *used, p))),
            );
        }
        card(p)
            .flex()
            .flex_col()
            .gap_3()
            .p(px(16.))
            .child(head)
            .child(gauges)
            .when(has, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(18.))
                        .text_xs()
                        .text_color(rgb(p.muted))
                        .child(div().flex().items_center().gap(px(6.)).child(Icon::new(IconName::ArrowDown).size(px(14.))).child(fmt_rate(l.rx)))
                        .child(div().flex().items_center().gap(px(6.)).child(Icon::new(IconName::ArrowUp).size(px(14.))).child(fmt_rate(l.tx)))
                        .child(div().flex().items_center().gap(px(6.)).child(Icon::new(IconName::Clock).size(px(14.))).child(format!("encendido hace {:.0} h", l.uptime_h))),
                )
                .when(l.disks.len() > 1, |d| d.child(disks))
            })
            .when(!has, |d| d.child(div().text_xs().text_color(rgb(p.muted)).child("Conectando con el equipo…")))
    }

    fn render_24h_panel(&self, report: &Value) -> Div {
        let p = self.palette();
        let series = report.get("series_24h").and_then(Value::as_array).cloned().unwrap_or_default();
        let st = report.get("stats_24h").cloned().unwrap_or(Value::Null);
        let col = |k: &str| -> Vec<f32> { series.iter().filter_map(|x| x.get(k).and_then(Value::as_f64)).map(|v| v as f32).collect() };
        let num = |k: &str| st.get(k).and_then(Value::as_f64);
        let fmt = |v: Option<f64>| v.map(|x| format!("{x:.0}%")).unwrap_or_else(|| "—".into());
        let chart = |icon: IconName, title: &'static str, vals: Vec<f32>, color: u32, info: String| {
            div()
                .flex_1()
                .min_w(px(200.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .p(px(12.))
                .rounded(px(10.))
                .bg(rgb(p.canvas))
                .border_1()
                .border_color(rgb(p.border))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_xs()
                        .child(Icon::new(icon).size(px(14.)).text_color(rgb(p.muted)))
                        .child(div().flex_1().text_color(rgb(p.muted)).child(title))
                        .child(div().font_family(MONO).text_color(rgb(p.text)).child(info)),
                )
                .child(if vals.len() >= 2 {
                    area_chart(vals, color, 56.).into_any_element()
                } else {
                    div().h(px(56.)).flex().items_center().justify_center().text_xs().text_color(rgb(p.faint)).child("juntando muestras…").into_any_element()
                })
        };
        let disk_used: Vec<f32> = col("disk").into_iter().map(|v| 100. - v).collect();
        let samples = st.get("samples").and_then(Value::as_i64).unwrap_or(0);
        card(p)
            .flex()
            .flex_col()
            .gap_3()
            .p(px(16.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(div().flex_1().child(section_head(IconName::ChartSpline, "Últimas 24 h", p)))
                    .child(div().text_xs().text_color(rgb(p.faint)).child(format!("{samples} muestras de 1 min"))),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_3()
                    .child(chart(IconName::Cpu, "CPU", col("cpu"), p.accent, format!("media {} · máx {}", fmt(num("cpu_avg")), fmt(num("cpu_max")))))
                    .child(chart(IconName::MemoryStick, "RAM", col("ram"), 0x8B5CF6, format!("media {} · máx {}", fmt(num("ram_avg")), fmt(num("ram_max")))))
                    .child(chart(IconName::HardDrive, "Disco usado", disk_used, p.warning, format!("libre mín {}", fmt(num("disk_min_free")))))
                    .child(chart(IconName::Gpu, "GPU", col("gpu"), p.success, format!("media {} · máx {}", fmt(num("gpu_avg")), fmt(num("gpu_max"))))),
            )
    }
}

/// Lista de LiveSample vacía para inicializar el estado.
pub fn new_live() -> VecDeque<LiveSample> {
    VecDeque::with_capacity(LIVE_WINDOW + 1)
}

impl Client {
    /// Datos de ejemplo para las páginas de demostración.
    pub fn demo_reports(&mut self, page: &str, cx: &mut Context<Self>) {
        let devs: Vec<(Uuid, String)> = self.devices.iter().map(|d| (d.id, d.hostname.clone())).collect();
        if devs.len() < 3 {
            return;
        }
        let now = Utc::now();
        let mk = |i: usize, rule: &str, fp: &str, sev: &str, status: &str, summary: &str, mins: i64| {
            serde_json::json!({
                "id": Uuid::new_v4(), "device_id": devs[i].0, "hostname": devs[i].1, "fingerprint": fp, "rule": rule,
                "severity": sev, "status": status, "summary": summary, "occurrence_count": 3,
                "last_seen_at": now - chrono::Duration::minutes(mins),
            })
        };
        let feed = serde_json::json!([
            mk(1, "crash", "crash", "critical", "open", "Pantallazo azul (BSOD) 0x0000009f en las últimas 24 h (1 en total)", 12),
            mk(1, "smart", "smart:Disco 0", "critical", "open", "SMART: Disco 0 (Samsung SSD 870) anuncia una falla, hacé copia y reemplazalo", 30),
            mk(2, "disk_trend", "disk_trend:C:", "warning", "open", "Disco C: se llena rápido: 6.2 GB/día, lleno en ~3.4 días", 45),
            mk(2, "cpu_sustained", "cpu_sustained", "warning", "acknowledged", "Uso de CPU alto sostenido: media 91% en 15 min (umbral 85%)", 80),
            mk(0, "ram_sustained", "ram_sustained", "critical", "open", "Uso de RAM alto sostenido: media 97% en 15 min (umbral 95%)", 5),
            mk(0, "hardware_errors", "hardware_errors", "warning", "resolved", "2 errores de hardware en 24 h (WHEA/MCE)", 300),
        ]);
        self.alert_feed = serde_json::from_value(feed.clone()).unwrap_or_default();
        if page == "notif" {
            self.show_notifications = true;
            if let Some(a) = self.alert_feed.get(2) {
                self.alert_ignore_menu = Some(a.id);
            }
            cx.notify();
            return;
        }
        self.page = Page::Reports;
        // reports-pve / reports-pve-node: Informes › Proxmox con el informe del agente
        // guardado en AGENTDESK_PVE_DEMO (salida de `agentdesk-agent diag proxmox`).
        if page.starts_with("reports-pve") {
            let rep: Value = std::env::var("AGENTDESK_PVE_DEMO")
                .ok()
                .and_then(|f| std::fs::read_to_string(f).ok())
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or(Value::Null);
            let key = "cluster:demo".to_string();
            self.pve.rep.list = vec![serde_json::json!({
                "key": key, "name": rep.pointer("/cluster/name").cloned().unwrap_or(Value::Null), "collected_at": now,
                "reporters": [{ "device_id": devs[0].0, "node": "pve1", "hostname": "pve1", "online": true }],
                "report": rep,
            })];
            let node = (page == "reports-pve-node").then(|| "pve1".to_string());
            self.pve.rep.sel = Some((key, node));
            cx.notify();
            return;
        }
        if page == "reports-org" {
            cx.notify();
            return;
        }
        let did = devs[1].0;
        self.report_device = Some(did);
        self.live_running = Some(did);
        let series: Vec<Value> = (0..144)
            .map(|i| {
                let x = i as f64;
                serde_json::json!({
                    "t": now - chrono::Duration::minutes(10 * (144 - i)),
                    "cpu": 25.0 + 20.0 * (x / 9.0).sin().abs() + if (90..100).contains(&i) { 50.0 } else { 0.0 },
                    "ram": 55.0 + x / 10.0,
                    "gpu": 5.0 + 30.0 * (x / 20.0).sin().max(0.0),
                    "disk": 40.0 - x / 8.0,
                })
            })
            .collect();
        let alerts: Vec<Value> = feed.as_array().unwrap().iter().filter(|a| a["device_id"] == serde_json::json!(did)).cloned().collect();
        self.report_data = Some(serde_json::json!({
            "device": { "public_code": "510007919", "os_name": "Windows 11 Pro", "agent_version": "0.2.6" },
            "stats_24h": { "samples": 1440, "cpu_avg": 34.0, "cpu_max": 98.0, "ram_avg": 61.0, "ram_max": 69.0, "gpu_avg": 14.0, "gpu_max": 35.0, "disk_min_free": 22.0 },
            "series_24h": series,
            "alerts": alerts,
            "ignores": [{ "fingerprint": "pending_reboot", "summary": "Reinicio pendiente por actualizaciones, encendido hace 9 días", "until_at": now + chrono::Duration::days(6) }],
            "sessions": [{ "status": "ended", "technician": "Juan", "created_at": now - chrono::Duration::hours(3) }],
            "commands": [{ "shell": "powershell", "command": "Get-PhysicalDisk | Get-StorageReliabilityCounter", "exit_code": 0, "created_at": now - chrono::Duration::hours(2) }],
            "tasks": [{ "name": "Limpiar temporales", "status": "success", "created_at": now - chrono::Duration::hours(5) }],
            "audit": [{ "action": "rmm.alert_opened", "outcome": "success", "actor_type": "system", "occurred_at": now - chrono::Duration::minutes(12) }],
        }));
        if page == "reports-activity" {
            self.report_tab = "activity";
        }
        cx.spawn(async move |this, cx| loop {
            let v = cx.background_executor().spawn(async { agentdesk_rmm::collect_live() }).await;
            let keep = this
                .update(cx, |this, cx| {
                    this.live.push_back(LiveSample::from_json(&v));
                    while this.live.len() > LIVE_WINDOW {
                        this.live.pop_front();
                    }
                    cx.notify();
                    this.page == Page::Reports
                })
                .unwrap_or(false);
            if !keep {
                break;
            }
            cx.background_executor().timer(Duration::from_millis(1000)).await;
        })
        .detach();
        cx.notify();
    }
}

/// Cuánto se espera a que un equipo vuelva después de pedirle que se actualice.
const UPD_WATCH_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// Cuánto queda a la vista el «en línea con la X» antes de irse solo.
const UPD_DONE_LINGER: Duration = Duration::from_secs(10);

/// Un equipo al que se le pidió actualizar, hasta que vuelve con la versión nueva.
#[derive(Clone, Debug)]
pub struct UpdWatch {
    pub device_id: Uuid,
    pub name: String,
    /// Versión que tenía al pedirlo (sin la «v»).
    pub from: String,
    pub to: String,
    pub since: Instant,
    pub state: UpdState,
}

#[derive(Clone, Debug, PartialEq)]
pub enum UpdState {
    /// Se está actualizando (todavía no volvió con otra versión).
    Waiting,
    /// Volvió en línea con esta versión.
    Done(String, Instant),
    /// No volvió en `UPD_WATCH_TIMEOUT`.
    TimedOut,
}

fn norm_version(v: &str) -> String {
    v.trim().trim_start_matches('v').to_string()
}

fn show_version(v: &str) -> &str {
    if v.is_empty() { "—" } else { v }
}
