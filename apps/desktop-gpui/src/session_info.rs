//! Piezas compartidas de la barra de las sesiones (escritorio remoto, QuickSupport, SSH y
//! RDP directo): misma forma, mismos íconos y mismo orden en todas, el chip del servicio
//! con su nombre, el alta rápida de un servicio y el popup de Info de la conexión.

use std::rc::Rc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use uuid::Uuid;

use crate::service_proxy::{ServiceItem, ServicePopupTarget};
use crate::theme::Palette;
use crate::ui::{floating, ghost_btn, icon_btn_sm, primary_btn, tip, MONO};

type ClickFn = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// «1,2 GB», «412 MB», «830 KB».
pub fn fmt_bytes(n: u64) -> String {
    const K: f64 = 1024.0;
    let f = n as f64;
    if f >= K * K * K {
        format!("{:.1} GB", f / (K * K * K))
    } else if f >= K * K {
        format!("{:.0} MB", f / (K * K))
    } else if f >= K {
        format!("{:.0} KB", f / K)
    } else {
        format!("{n} B")
    }
}

/// «1:04:09» o «4:09».
pub fn fmt_elapsed(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// Color y nombre de la calidad según la latencia (0 = todavía midiendo).
pub fn quality(rtt_ms: u64, p: Palette) -> (u32, &'static str) {
    if rtt_ms == 0 {
        (p.accent, "Midiendo")
    } else if rtt_ms < 45 {
        (p.success, "Excelente")
    } else if rtt_ms < 110 {
        (p.success, "Buena")
    } else if rtt_ms < 200 {
        (p.warning, "Regular")
    } else {
        (p.danger, "Lenta")
    }
}

/// La barra flotante (pegada arriba, bordes de abajo redondeados) que usan todas las sesiones.
pub fn bar_shell(id: &'static str, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .occlude()
        .flex()
        .items_center()
        .gap_1()
        .p(px(5.))
        .rounded_b(px(14.))
        .border_1()
        .border_t_0()
        .border_color(rgb(p.border))
        .bg(rgba((p.panel << 8) | 0xF2))
        .shadow_lg()
        .text_color(rgb(p.text))
        .aria_label("Herramientas de sesión")
}

/// Ícono del tipo + nombre del equipo + punto de calidad (el detalle va en el tooltip y en Info).
pub fn ident(icon: AnyElement, name: SharedString, dot: u32, dot_tip: String, rec: bool, p: Palette) -> Stateful<Div> {
    div()
        .id("sess-ident")
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .pl(px(6.))
        .pr(px(8.))
        .h(px(34.))
        .text_sm()
        .font_semibold()
        .child(icon)
        .child(div().max_w(px(200.)).truncate().child(name))
        .child(div().flex_none().size(px(8.)).rounded_full().bg(rgb(dot)))
        .when(rec, |d| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .px(px(6.))
                    .h(px(20.))
                    .rounded_full()
                    .bg(rgba((p.danger << 8) | 0x2A))
                    .text_size(px(10.))
                    .text_color(rgb(p.danger))
                    .child(div().size(px(6.)).rounded_full().bg(rgb(p.danger)))
                    .child("REC"),
            )
        })
        .tooltip(tip(dot_tip))
}

/// Botón rojo de cortar la sesión.
pub fn end_btn(id: &'static str, label: &'static str, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(40.))
        .h(px(34.))
        .rounded(px(10.))
        .cursor_pointer()
        .bg(rgb(p.danger))
        .text_color(rgb(0xFFFFFF))
        .hover(|s| s.opacity(0.9))
        .child(Icon::new(IconName::PhoneOff).size(px(18.)))
        .aria_label(label)
        .tooltip(tip(label))
}

/// Chip del servicio: nombre del primer servicio (clic = abrirlo) y flecha con los demás.
/// Sin servicios queda un «+» punteado que abre el alta.
pub fn service_chip(
    first: Option<(String, bool)>,
    open: bool,
    count: usize,
    p: Palette,
    on_open: ClickFn,
    on_list: ClickFn,
) -> AnyElement {
    match first {
        None => div()
            .id("svc-chip-add")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(3.))
            .h(px(30.))
            .px(px(8.))
            .rounded(px(8.))
            .border_1()
            .border_dashed()
            .border_color(rgb(if open { p.accent } else { p.line2 }))
            .text_color(rgb(if open { p.accent } else { p.muted }))
            .cursor_pointer()
            .hover(|s| s.text_color(rgb(p.text)))
            .child(Icon::new(IconName::Globe).size(px(15.)))
            .child(Icon::new(IconName::Plus).size(px(12.)))
            .tooltip(tip("Agregar un servicio web o puerto de este equipo"))
            .on_click(on_list)
            .into_any_element(),
        Some((name, active)) => div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(30.))
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(if active || open { p.accent } else { p.line2 }))
            .overflow_hidden()
            .child(
                div()
                    .id("svc-chip-open")
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h_full()
                    .pl(px(8.))
                    .pr(px(7.))
                    .cursor_pointer()
                    .text_xs()
                    .font_semibold()
                    .hover(|s| s.bg(rgb(p.raised)))
                    .child(Icon::new(IconName::Globe).size(px(14.)).text_color(rgb(if active { p.success } else { p.accent })))
                    .child(div().max_w(px(120.)).truncate().child(name.clone()))
                    .when(active, |d| d.child(div().size(px(7.)).rounded_full().bg(rgb(p.success))))
                    .tooltip(tip(format!("Abrir {name}")))
                    .on_click(on_open),
            )
            .child(
                div()
                    .id("svc-chip-list")
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .h_full()
                    .px(px(5.))
                    .border_l_1()
                    .border_color(rgb(p.line2))
                    .cursor_pointer()
                    .text_color(rgb(p.muted))
                    .hover(|s| s.bg(rgb(p.raised)).text_color(rgb(p.text)))
                    .when(count > 1, |d| d.child(div().text_size(px(10.)).font_family(MONO).child(count.min(99).to_string())))
                    .child(Icon::new(if open { IconName::ChevronUp } else { IconName::ChevronDown }).size(px(12.)))
                    .tooltip(tip("Servicios de este equipo"))
                    .on_click(on_list),
            )
            .into_any_element(),
    }
}

/// El servicio que muestra el chip: el que tiene un túnel abierto, si no el primero.
pub fn chip_service(services: &[ServiceItem], active: &[(Uuid, String, u16, String)]) -> Option<(ServiceItem, bool)> {
    services
        .iter()
        .find(|s| active.iter().any(|(_, h, port, _)| *h == s.remote_host && *port == s.remote_port))
        .map(|s| (s.clone(), true))
        .or_else(|| services.first().map(|s| (s.clone(), false)))
}

// ---------------------------------------------------------------------------
// Alta rápida de un servicio (popup desde la barra)
// ---------------------------------------------------------------------------

pub struct AddServiceForm {
    pub name_in: Entity<InputState>,
    pub host_in: Entity<InputState>,
    pub port_in: Entity<InputState>,
    pub path_in: Entity<InputState>,
    pub scheme: Rc<std::cell::RefCell<String>>,
    pub status: String,
    pub busy: bool,
}

impl AddServiceForm {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        let mk = |ph: &'static str, val: &'static str, window: &mut Window, cx: &mut App| {
            cx.new(|cx| {
                let mut st = InputState::new(window, cx).placeholder(ph);
                if !val.is_empty() {
                    st.set_value(val, window, cx);
                }
                st
            })
        };
        Self {
            name_in: mk("Nombre (ej. Panel web)", "", window, cx),
            host_in: mk("localhost", "localhost", window, cx),
            port_in: mk("Puerto", "", window, cx),
            path_in: mk("/", "", window, cx),
            scheme: Rc::new(std::cell::RefCell::new("https".into())),
            status: String::new(),
            busy: false,
        }
    }

    pub fn values(&self, cx: &App) -> (String, String, String, String, String) {
        (
            self.name_in.read(cx).value().to_string(),
            self.scheme.borrow().clone(),
            self.host_in.read(cx).value().to_string(),
            self.port_in.read(cx).value().to_string(),
            self.path_in.read(cx).value().to_string(),
        )
    }
}

/// Contenido del popup «Nuevo servicio».
pub fn add_service_card(form: &AddServiceForm, p: Palette, on_save: ClickFn, on_cancel: ClickFn) -> Div {
    let scheme = form.scheme.borrow().clone();
    let mut chips = div().flex().items_center().gap(px(6.));
    for (key, label) in [("https", "HTTPS"), ("http", "HTTP"), ("tcp", "TCP (RDP, SSH, VNC…)")] {
        let on = scheme == key;
        let cell = form.scheme.clone();
        chips = chips.child(
            div()
                .id(SharedString::from(format!("svc-add-sc-{key}")))
                .h(px(28.))
                .px(px(10.))
                .flex()
                .items_center()
                .rounded(px(7.))
                .border_1()
                .border_color(rgb(if on { p.accent } else { p.border }))
                .when(on, |d| d.bg(rgb(p.active)))
                .text_xs()
                .cursor_pointer()
                .text_color(rgb(p.text))
                .child(label)
                .on_click(move |_, window, _| {
                    *cell.borrow_mut() = key.to_string();
                    window.refresh();
                }),
        );
    }
    let label = |t: &'static str| div().text_xs().text_color(rgb(p.muted)).child(t);
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(Icon::new(IconName::Globe).size(px(15.)).text_color(rgb(p.accent)))
                .child(div().flex_1().text_sm().font_semibold().child("Nuevo servicio"))
                .child(icon_btn_sm("svc-add-x", IconName::X, "Cancelar", false, p).on_click(on_cancel)),
        )
        .child(div().flex().flex_col().gap(px(4.)).child(label("Nombre")).child(Input::new(&form.name_in)))
        .child(chips)
        .child(
            div()
                .flex()
                .gap(px(8.))
                .child(div().flex_1().flex().flex_col().gap(px(4.)).child(label("Host visto desde el equipo")).child(Input::new(&form.host_in)))
                .child(div().w(px(84.)).flex().flex_col().gap(px(4.)).child(label("Puerto")).child(Input::new(&form.port_in)))
                .when(scheme != "tcp", |d| {
                    d.child(div().w(px(84.)).flex().flex_col().gap(px(4.)).child(label("Ruta")).child(Input::new(&form.path_in)))
                }),
        )
        .when(!form.status.is_empty(), |d| d.child(div().text_xs().text_color(rgb(p.warning)).child(form.status.clone())))
        .child(
            div().flex().justify_end().child(
                primary_btn("svc-add-save", Some(IconName::ExternalLink), if form.busy { "Guardando…" } else { "Guardar y abrir" }, p)
                    .when(form.busy, |d| d.opacity(0.6))
                    .on_click(on_save),
            ),
        )
}

/// Guarda el servicio nuevo: en el servidor (equipos con agente) o en la configuración local
/// (SSH directo). Devuelve el servicio listo para abrir.
pub fn save_new_service(
    target: &ServicePopupTarget,
    client: Option<WeakEntity<crate::Client>>,
    server_url: String,
    token: String,
    form: &AddServiceForm,
    cx: &mut App,
) -> Task<Result<ServiceItem, String>> {
    let (name, scheme, host, port, path) = form.values(cx);
    let (name, scheme, remote_host, remote_port, path) =
        match crate::service_proxy::normalize_service_inputs(&name, &scheme, &host, &port, &path) {
            Ok(v) => v,
            Err(e) => return Task::ready(Err(e)),
        };
    match target.clone() {
        ServicePopupTarget::DirectSsh { id, .. } => {
            let entry = crate::config::LocalServiceEntry {
                id: Uuid::new_v4(),
                name,
                scheme,
                remote_host,
                remote_port,
                path,
            };
            let item = ServiceItem::from(&entry);
            let Some(c) = client.and_then(|w| w.upgrade()) else {
                return Task::ready(Err("No se encontró la ventana principal de AgentDesk.".into()));
            };
            let ok = c.update(cx, |c, cx| {
                let Some(e) = c.cfg.direct_ssh.iter_mut().find(|e| e.id == id) else { return false };
                e.services.push(entry);
                let _ = c.cfg.save(&c.config_path);
                cx.notify();
                true
            });
            Task::ready(if ok { Ok(item) } else { Err("Esta conexión SSH ya no está guardada.".into()) })
        }
        ServicePopupTarget::Device { device_id, .. } => {
            if token.is_empty() || !server_url.starts_with("http") {
                return Task::ready(Err("Iniciá sesión en el servidor para guardar servicios.".into()));
            }
            let req = agentdesk_protocol::UpsertDeviceServiceRequest { name, scheme, remote_host, remote_port, path };
            cx.background_executor().spawn(async move {
                let r = reqwest::blocking::Client::builder()
                    .timeout(Duration::from_secs(15))
                    .build()
                    .map_err(|e| e.to_string())?
                    .post(format!("{server_url}/api/v1/devices/{device_id}/services"))
                    .bearer_auth(token)
                    .json(&req)
                    .send()
                    .map_err(|e| e.to_string())?;
                if !r.status().is_success() {
                    let t = r.text().unwrap_or_default();
                    let msg = serde_json::from_str::<serde_json::Value>(&t)
                        .ok()
                        .and_then(|v| v.get("error").and_then(|s| s.as_str()).map(str::to_string))
                        .unwrap_or(t);
                    return Err(if msg.is_empty() { "No se pudo guardar el servicio.".into() } else { msg });
                }
                r.json::<agentdesk_protocol::DeviceServiceDto>()
                    .map(ServiceItem::from)
                    .map_err(|e| e.to_string())
            })
        }
    }
}

// ---------------------------------------------------------------------------
// Popup de Info
// ---------------------------------------------------------------------------

pub struct InfoRow {
    pub icon: IconName,
    pub label: &'static str,
    pub value: String,
    pub copy: bool,
    /// Lo que se copia, si no es lo que se muestra (huellas largas se ven abreviadas).
    pub full: Option<String>,
}

impl InfoRow {
    pub fn new(icon: IconName, label: &'static str, value: impl Into<String>) -> Self {
        Self { icon, label, value: value.into(), copy: false, full: None }
    }
    pub fn copy(icon: IconName, label: &'static str, value: impl Into<String>) -> Self {
        Self { icon, label, value: value.into(), copy: true, full: None }
    }
    /// Huella (SHA-256 en hex con «:»): se ve «5F:63:9D…AE:59» y se copia entera.
    pub fn fingerprint(icon: IconName, label: &'static str, fp: Option<String>) -> Self {
        let fp = fp.unwrap_or_default();
        let short = if fp.chars().count() > 24 {
            let c: Vec<char> = fp.chars().collect();
            format!("{}…{}", c[..8].iter().collect::<String>(), c[c.len() - 5..].iter().collect::<String>())
        } else {
            fp.clone()
        };
        Self { icon, label, value: short, copy: true, full: Some(fp) }
    }
}

pub struct InfoStat {
    pub value: String,
    pub label: &'static str,
    pub color: Option<u32>,
}

/// Tarjeta del popup de Info: título con la calidad, 3 números grandes y la lista de datos
/// (cada uno se copia con un clic). «Copiar todo» deja el resumen en el portapapeles.
pub fn info_card(
    title: SharedString,
    quality: Option<(u32, &'static str)>,
    stats: Vec<InfoStat>,
    rows: Vec<InfoRow>,
    p: Palette,
    on_close: ClickFn,
) -> Stateful<Div> {
    let summary = {
        let mut s = format!("{title}\n");
        for r in rows.iter().filter(|r| !r.value.is_empty()) {
            s.push_str(&format!("{}: {}\n", r.label, r.full.as_deref().unwrap_or(&r.value)));
        }
        for st in &stats {
            s.push_str(&format!("{}: {}\n", st.label, st.value));
        }
        s
    };
    let mut stat_row = div().flex().gap(px(8.));
    for st in stats {
        stat_row = stat_row.child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .px(px(10.))
                .py(px(8.))
                .rounded(px(10.))
                .border_1()
                .border_color(rgb(p.border))
                .bg(rgb(p.canvas))
                .child(div().text_base().font_semibold().truncate().text_color(rgb(st.color.unwrap_or(p.text))).child(st.value))
                .child(div().text_xs().text_color(rgb(p.muted)).child(st.label)),
        );
    }
    let mut list = div().flex().flex_col();
    for (i, r) in rows.into_iter().filter(|r| !r.value.is_empty()).enumerate() {
        let val = r.full.clone().unwrap_or_else(|| r.value.clone());
        list = list.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .min_h(px(28.))
                .child(Icon::new(r.icon).size(px(14.)).text_color(rgb(p.muted)))
                .child(div().w(px(96.)).flex_none().text_xs().text_color(rgb(p.muted)).child(r.label))
                .child(div().flex_1().min_w_0().text_xs().font_family(MONO).text_color(rgb(p.text)).child(r.value))
                .when(r.copy, |d| {
                    d.child(
                        icon_btn_sm(SharedString::from(format!("info-cp-{i}")), IconName::Copy, "Copiar", false, p).on_click(
                            move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(val.clone()));
                            },
                        ),
                    )
                }),
        );
    }
    floating(p)
        .id("sess-info")
        .occlude()
        .w(px(400.))
        .p(px(14.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .text_color(rgb(p.text))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(Icon::new(IconName::Info).size(px(16.)).text_color(rgb(p.accent)))
                .child(div().flex_1().min_w_0().truncate().text_sm().font_semibold().child(title))
                .when_some(quality, |d, (c, name)| {
                    d.child(
                        div()
                            .px(px(8.))
                            .py(px(2.))
                            .rounded_full()
                            .bg(rgba((c << 8) | 0x22))
                            .text_xs()
                            .text_color(rgb(c))
                            .child(name),
                    )
                })
                .child(icon_btn_sm("info-x", IconName::X, "Cerrar", false, p).on_click(on_close)),
        )
        .child(stat_row)
        .child(list)
        .child(
            div().flex().pt(px(8.)).border_t_1().border_color(rgb(p.border)).child(
                ghost_btn("info-copy-all", Some(IconName::Copy), "Copiar todo", p).on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(summary.clone()));
                }),
            ),
        )
}

/// ID público y direcciones LAN del equipo, sacados de la lista de equipos de la ventana principal.
pub fn device_details(client: &Option<WeakEntity<crate::Client>>, device_id: Option<Uuid>, cx: &App) -> Option<DeviceDetails> {
    let did = device_id?;
    let c = client.as_ref()?.upgrade()?;
    let c = c.read(cx);
    let d = c.devices.iter().find(|d| d.id == did)?;
    Some(DeviceDetails {
        public_code: d.public_code.clone(),
        lan_ips: d.lan_ips.clone(),
        os: format!("{} {}", d.os_name, d.os_arch).trim().to_string(),
        agent_version: d.agent_version.clone(),
    })
}

pub struct DeviceDetails {
    pub public_code: String,
    pub lan_ips: Vec<String>,
    pub os: String,
    pub agent_version: String,
}

/// «812 455 307» a partir de «812455307».
pub fn spaced_code(code: &str) -> String {
    let digits: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    if digits.len() == 9 && digits.chars().all(|c| c.is_ascii_digit()) {
        format!("{} {} {}", &digits[0..3], &digits[3..6], &digits[6..9])
    } else {
        code.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn bytes_and_elapsed_format() {
        assert_eq!(fmt_bytes(512), "512 B");
        assert_eq!(fmt_bytes(2048), "2 KB");
        assert_eq!(fmt_bytes(412 * 1024 * 1024), "412 MB");
        assert_eq!(fmt_bytes(3 * 1024 * 1024 * 1024 / 2), "1.5 GB");
        assert_eq!(fmt_elapsed(Duration::from_secs(249)), "4:09");
        assert_eq!(fmt_elapsed(Duration::from_secs(3849)), "1:04:09");
        assert_eq!(spaced_code("812455307"), "812 455 307");
        assert_eq!(spaced_code("10.1.1.5:22"), "10.1.1.5:22");
    }

    #[::core::prelude::v1::test]
    fn chip_prefers_active_tunnel() {
        let mk = |n: &str, port| ServiceItem {
            id: None,
            name: n.into(),
            scheme: "https".into(),
            remote_host: "127.0.0.1".into(),
            remote_port: port,
            path: "/".into(),
        };
        let list = vec![mk("A", 80), mk("B", 8006)];
        assert_eq!(chip_service(&list, &[]).map(|(s, a)| (s.name, a)), Some(("A".into(), false)));
        let act = vec![(Uuid::nil(), "127.0.0.1".to_string(), 8006u16, "x".to_string())];
        assert_eq!(chip_service(&list, &act).map(|(s, a)| (s.name, a)), Some(("B".into(), true)));
        assert!(chip_service(&[], &[]).is_none());
    }
}
