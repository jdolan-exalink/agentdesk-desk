//! Informes › Proxmox: clusters y nodos que informa el agente de AgentDesk instalado en
//! uno o más nodos (el servidor junta el informe cada 5 minutos). Vista de cluster
//! (quórum, nodos, capacidad si se cae un nodo, invitados sin backup, tareas fallidas)
//! y de nodo (versión, kernel, almacenamiento, discos, ZFS, certificados, actualizaciones).

use crate::proxmox::human_bytes;
use crate::reports_ui::{get_json, http};
use crate::theme::Palette;
use crate::ui::*;
use crate::{Client, Page};
use chrono::{Local, TimeZone};
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::Value;
use uuid::Uuid;

/// Un invitado sin backup en este tiempo se marca.
const BACKUP_MAX_AGE: i64 = 48 * 3600;

#[derive(Default)]
pub struct PveReports {
    /// Lo que devuelve `GET /api/v1/proxmox/clusters`.
    pub list: Vec<Value>,
    pub loading: bool,
    pub error: String,
    /// Cluster elegido (clave) y nodo, si se mira un nodo.
    pub sel: Option<(String, Option<String>)>,
    /// Entrada de la libreta que pidió «Ver informe»: se elige su cluster al cargar.
    pub want_entry: Option<Uuid>,
    pub refreshing: bool,
    pub collapsed: bool,
    /// Informes leídos por SSH desde esta PC, para los Proxmox de la libreta que
    /// todavía no tienen el agente (entrada → informe y cuándo se leyó).
    pub local: std::collections::HashMap<Uuid, (Value, std::time::Instant)>,
    pub local_busy: std::collections::HashSet<Uuid>,
    pub local_err: std::collections::HashMap<Uuid, String>,
}

/// Clave de un informe leído por SSH desde esta PC.
fn local_key(id: Uuid) -> String {
    format!("local:{id}")
}
fn local_id(key: &str) -> Option<Uuid> {
    key.strip_prefix("local:").and_then(|x| Uuid::parse_str(x).ok())
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}
fn f(v: &Value, k: &str) -> f64 {
    v.get(k).and_then(Value::as_f64).unwrap_or(0.0)
}
fn b(v: &Value, k: &str) -> bool {
    v.get(k).and_then(Value::as_bool).unwrap_or(false)
}
fn arr<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v.get(k).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}
fn pct(used: f64, total: f64) -> f32 {
    if total > 0.0 {
        (used / total * 100.0) as f32
    } else {
        0.0
    }
}
fn when_local(ts: i64) -> String {
    Local.timestamp_opt(ts, 0).single().map(|t| t.format("%d/%m %H:%M").to_string()).unwrap_or_default()
}
fn ago(ts: i64) -> String {
    let d = chrono::Utc::now().timestamp() - ts;
    if d < 90 {
        "recién".into()
    } else if d < 3600 {
        format!("hace {} min", d / 60)
    } else if d < 86400 {
        format!("hace {} h", d / 3600)
    } else {
        format!("hace {} días", d / 86400)
    }
}
fn days_left(notafter: f64) -> i64 {
    ((notafter as i64) - chrono::Utc::now().timestamp()).div_euclid(86400)
}

/// Resumen del cluster que muestra el árbol y la cabecera.
pub struct ClusterSum {
    pub nodes: usize,
    pub online: usize,
    pub critical: usize,
    pub warnings: usize,
}

/// Cuenta problemas de un informe con las mismas reglas que las alertas del servidor
/// (para el punto rojo/amarillo del árbol).
pub fn summarize(rep: &Value) -> ClusterSum {
    let nodes = arr(rep, "nodes");
    let online = nodes.iter().filter(|n| b(n, "online")).count();
    let mut critical = 0;
    let mut warnings = 0;
    let standalone = rep.pointer("/cluster/standalone").and_then(Value::as_bool).unwrap_or(nodes.len() <= 1);
    if !standalone && rep.pointer("/cluster/quorate").and_then(Value::as_bool) == Some(false) {
        critical += 1;
    }
    critical += nodes.len() - online;
    for n in nodes {
        for st in arr(n, "storages") {
            let p = pct(f(st, "used"), f(st, "total"));
            if p >= 95.0 {
                critical += 1;
            } else if p >= 85.0 {
                warnings += 1;
            }
        }
        for d in arr(n, "disks") {
            let h = s(d, "health").to_uppercase();
            if !h.is_empty() && h != "PASSED" && h != "OK" && h != "UNKNOWN" {
                critical += 1;
            }
        }
        for z in arr(n, "zfs") {
            if s(z, "health") != "ONLINE" {
                critical += 1;
            }
        }
        for c in arr(n, "certs") {
            let dl = days_left(f(c, "notafter"));
            if dl < 3 {
                critical += 1;
            } else if dl < 14 {
                warnings += 1;
            }
        }
        let crit_upd = n.pointer("/updates/critical").and_then(Value::as_array).map(|a| !a.is_empty()).unwrap_or(false);
        if crit_upd {
            critical += 1;
        } else if n.pointer("/updates/security").and_then(Value::as_u64).unwrap_or(0) > 0 {
            warnings += 1;
        }
        if b(n, "reboot_required") {
            warnings += 1;
        }
    }
    warnings += arr(rep, "failed_tasks").len().min(1);
    ClusterSum { nodes: nodes.len(), online, critical, warnings }
}

/// RAM usada / RAM que queda si se cae el nodo más grande (N-1), en %.
pub fn n1_ram_pct(rep: &Value) -> Option<f32> {
    let on: Vec<&Value> = arr(rep, "nodes").iter().filter(|n| b(n, "online")).collect();
    if on.len() < 2 {
        return None;
    }
    let used: f64 = on.iter().map(|n| f(n, "mem")).sum();
    let total: f64 = on.iter().map(|n| f(n, "maxmem")).sum();
    let big = on.iter().map(|n| f(n, "maxmem")).fold(0.0, f64::max);
    Some(pct(used, total - big))
}

/// Invitados (no plantillas) sin backup en las últimas 48 h.
pub fn guests_without_backup(rep: &Value) -> Vec<&Value> {
    let now = chrono::Utc::now().timestamp();
    arr(rep, "guests")
        .iter()
        .filter(|g| !b(g, "template"))
        .filter(|g| match g.get("last_backup").and_then(Value::as_i64) {
            Some(t) => now - t > BACKUP_MAX_AGE,
            None => true,
        })
        .collect()
}

impl Client {
    pub fn load_pve_reports(&mut self, cx: &mut Context<Self>) {
        let Some(auth) = &self.auth else { return };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        self.pve.rep.loading = true;
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { get_json(format!("{base}/api/v1/proxmox/clusters"), tok) }).await;
            this.update(cx, |this, cx| {
                let r = &mut this.pve.rep;
                r.loading = false;
                match res {
                    Ok(Value::Array(list)) => {
                        r.list = list;
                        r.error.clear();
                    }
                    Ok(_) => r.list.clear(),
                    Err(e) => r.error = format!("No se pudieron leer los informes de Proxmox: {e}"),
                }
                if let Some(id) = this.pve.rep.want_entry.take() {
                    let key = this.pve_report_key_for_entry(id).unwrap_or_else(|| local_key(id));
                    this.pve.rep.sel = Some((key, None));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// «Ver informe» desde la libreta.
    pub fn open_pve_report(&mut self, id: Uuid, cx: &mut Context<Self>) {
        self.report_device = None;
        self.pve.rep.want_entry = Some(id);
        self.pve.rep.sel = Some((self.pve_report_key_for_entry(id).unwrap_or_else(|| local_key(id)), None));
        self.go(Page::Reports, cx);
        self.load_pve_reports(cx);
        cx.notify();
    }

    /// Clave del informe que corresponde a una entrada de la libreta: por el agente del
    /// camino, por el nombre del cluster o por los nombres de sus nodos.
    fn pve_report_key_for_entry(&self, id: Uuid) -> Option<String> {
        let e = self.cfg.proxmox.iter().find(|e| e.id == id)?;
        let agents = e.agent_devices();
        let inv = self.pve.state.get(&id).and_then(|s| s.inv.as_ref());
        self.pve.rep.list.iter().find_map(|c| {
            let rep = c.get("report")?;
            let by_agent = arr(c, "reporters").iter().any(|r| {
                r.get("device_id").and_then(Value::as_str).and_then(|x| Uuid::parse_str(x).ok()).map(|d| agents.contains(&d)).unwrap_or(false)
            });
            let by_inv = inv.map(|inv| {
                let cname = rep.pointer("/cluster/name").and_then(Value::as_str).unwrap_or("");
                (!inv.cluster.is_empty() && inv.cluster == cname) || arr(rep, "nodes").iter().any(|n| inv.nodes.iter().any(|x| x.name == s(n, "name")))
            });
            (by_agent || by_inv == Some(true)).then(|| s(c, "key").to_string())
        })
    }

    /// Entrada de la libreta de este PC para un informe (para abrir consola o actualizar).
    fn pve_entry_for_report(&self, c: &Value) -> Option<Uuid> {
        if let Some(id) = local_id(s(c, "key")) {
            return Some(id);
        }
        self.cfg.proxmox.iter().map(|e| e.id).find(|id| self.pve_report_key_for_entry(*id).as_deref() == Some(s(c, "key")))
    }

    /// Lo que se lista en Informes › Proxmox: los informes del servidor (por el agente) y,
    /// para los Proxmox de la libreta sin agente, el informe leído por SSH desde esta PC.
    pub fn pve_report_items(&self) -> Vec<Value> {
        let mut items = self.pve.rep.list.clone();
        for e in &self.cfg.proxmox {
            if self.pve_report_key_for_entry(e.id).is_some() {
                continue;
            }
            let rep = self.pve.rep.local.get(&e.id).map(|x| x.0.clone()).unwrap_or(Value::Null);
            items.push(serde_json::json!({
                "key": local_key(e.id), "name": e.title(), "reporters": [], "report": rep, "local": true,
            }));
        }
        items
    }

    pub fn select_pve_report(&mut self, key: String, node: Option<String>, cx: &mut Context<Self>) {
        self.report_device = None;
        self.live_running = None;
        if let Some(id) = local_id(&key) {
            let stale = self.pve.rep.local.get(&id).is_none_or(|x| x.1.elapsed() > std::time::Duration::from_secs(300));
            if stale {
                self.load_pve_local_report(id, cx);
            }
        }
        self.pve.rep.sel = Some((key, node));
        cx.notify();
    }

    /// Lee el informe por SSH (las mismas consultas que hace el agente) desde esta PC.
    pub fn load_pve_local_report(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if !self.pve.rep.local_busy.insert(id) {
            return;
        }
        self.pve.rep.local_err.remove(&id);
        cx.notify();
        self.pve_job(
            id,
            |sess| async move {
                use agentdesk_rmm::proxmox as pve;
                let run = |cmd: String| {
                    let sess = sess.clone();
                    async move {
                        let (out, err, code) = sess.exec(&sess.wrap(&cmd), std::time::Duration::from_secs(300)).await?;
                        if code != 0 && out.trim().is_empty() {
                            return Err(if err.trim().is_empty() { format!("el nodo respondió con error {code}") } else { err.trim().to_string() });
                        }
                        Ok::<String, String>(out)
                    }
                };
                let mut raw = pve::split_script(&run(pve::script_cmd(&pve::base_cmds())).await?);
                if raw.get("status").is_none_or(|x| x.trim().is_empty()) && raw.get("resources").is_none_or(|x| x.trim().is_empty()) {
                    return Err("El nodo no respondió a pvesh (¿es un nodo de Proxmox y el usuario es root o tiene sudo?).".into());
                }
                let plan = pve::node_cmds(&raw);
                if !plan.is_empty() {
                    raw.extend(pve::split_script(&run(pve::script_cmd(&plan)).await?));
                }
                Ok(pve::build(&raw))
            },
            cx,
            move |this, res, cx| {
                this.pve.rep.local_busy.remove(&id);
                match res {
                    Ok(v) => {
                        this.pve.rep.local.insert(id, (v, std::time::Instant::now()));
                    }
                    Err(e) => {
                        this.pve.rep.local_err.insert(id, e);
                    }
                }
                cx.notify();
            },
        );
    }

    fn refresh_pve_report(&mut self, c: &Value, cx: &mut Context<Self>) {
        if let Some(id) = local_id(s(c, "key")) {
            self.load_pve_local_report(id, cx);
            return;
        }
        let Some(auth) = &self.auth else { return };
        let Some(did) = arr(c, "reporters")
            .iter()
            .find(|r| b(r, "online"))
            .and_then(|r| r.get("device_id").and_then(Value::as_str))
            .map(str::to_string)
        else {
            self.pve.rep.error = "Ningún nodo con el agente está en línea ahora.".into();
            cx.notify();
            return;
        };
        let base = self.base_url(cx);
        let tok = auth.token.clone();
        let access = Uuid::parse_str(&did).ok().and_then(|d| self.cfg.device_password(d));
        self.pve.rep.refreshing = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let mut rq = http().post(format!("{base}/api/v1/proxmox/refresh/{did}")).bearer_auth(tok);
                    if let Some(a) = access {
                        rq = rq.header("X-Device-Access", a);
                    }
                    let r = rq.send().map_err(|e| e.to_string())?;
                    if r.status().is_success() {
                        Ok(())
                    } else {
                        let v: Value = r.json().unwrap_or(Value::Null);
                        Err(v.get("error").and_then(Value::as_str).unwrap_or("error del servidor").to_string())
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                this.pve.rep.refreshing = false;
                match res {
                    Ok(()) => this.load_pve_reports(cx),
                    Err(e) => this.pve.rep.error = format!("No se pudo actualizar: {e}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ------------------------------------------------------------------ árbol

    pub fn render_pve_report_tree(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        let items = self.pve_report_items();
        if items.is_empty() {
            return None;
        }
        let p = self.palette();
        let collapsed = self.pve.rep.collapsed;
        let sel = self.pve.rep.sel.clone();
        let mut out = div().flex().flex_col().gap(px(2.)).child(
            div()
                .id("rt-pve")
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
                .child(Icon::new(IconName::Server).size(px(15.)))
                .child(div().flex_1().text_xs().font_semibold().child("Proxmox"))
                .child(div().text_xs().text_color(rgb(p.faint)).child(items.len().to_string()))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.pve.rep.collapsed = !this.pve.rep.collapsed;
                    cx.notify();
                })),
        );
        if collapsed {
            return Some(out);
        }
        for c in items {
            let key = s(&c, "key").to_string();
            let rep = c.get("report").cloned().unwrap_or(Value::Null);
            let sum = summarize(&rep);
            let name = match s(&c, "name") {
                "" => arr(&rep, "nodes").first().map(|n| s(n, "name").to_string()).unwrap_or_else(|| "Proxmox".into()),
                n => n.to_string(),
            };
            let on = sel.as_ref().map(|x| x.0 == key && x.1.is_none()).unwrap_or(false);
            let k2 = key.clone();
            out = out.child(
                tree_row(SharedString::from(format!("rt-pc-{key}")), 26., on, p)
                    .child(Icon::new(IconName::Network).size(px(15.)).text_color(rgb(if on { p.accent } else { p.muted })))
                    .child(div().flex_1().min_w_0().truncate().text_sm().text_color(rgb(if on { p.accent } else { p.text })).child(name))
                    .when(sum.nodes > 0, |d| d.child(div().text_xs().text_color(rgb(p.faint)).child(format!("{}/{}", sum.online, sum.nodes))))
                    .when(sum.critical + sum.warnings > 0, |d| d.child(dot(if sum.critical > 0 { p.danger } else { p.warning })))
                    .on_click(cx.listener(move |this, _, _, cx| this.select_pve_report(k2.clone(), None, cx))),
            );
            if sum.nodes > 1 {
                for n in arr(&rep, "nodes") {
                    let nn = s(n, "name").to_string();
                    let on = sel.as_ref().map(|x| x.0 == key && x.1.as_deref() == Some(nn.as_str())).unwrap_or(false);
                    let (k3, n3) = (key.clone(), nn.clone());
                    out = out.child(
                        tree_row(SharedString::from(format!("rt-pn-{key}-{nn}")), 46., on, p)
                            .child(Icon::new(IconName::Server).size(px(14.)).text_color(rgb(if on { p.accent } else { p.muted })))
                            .child(div().flex_1().min_w_0().truncate().text_sm().text_color(rgb(if on { p.accent } else { p.text })).child(nn))
                            .child(dot(if b(n, "online") { p.success } else { p.danger }))
                            .on_click(cx.listener(move |this, _, _, cx| this.select_pve_report(k3.clone(), Some(n3.clone()), cx))),
                    );
                }
            }
        }
        Some(out)
    }

    // ------------------------------------------------------------------ detalle

    pub fn render_pve_report(&mut self, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let Some((key, node)) = self.pve.rep.sel.clone() else { return div() };
        let found = self.pve_report_items().into_iter().find(|c| s(c, "key") == key);
        if let Some(id) = local_id(&key) {
            let busy = self.pve.rep.local_busy.contains(&id);
            let err = self.pve.rep.local_err.get(&id).cloned();
            let has = self.pve.rep.local.contains_key(&id);
            if !has && !busy && err.is_none() {
                self.load_pve_local_report(id, cx);
            }
            if !has || err.is_some() {
                let (msg, color) = match err {
                    Some(e) => (format!("No se pudo leer el Proxmox por SSH: {e}"), p.danger),
                    None => ("Leyendo el Proxmox por SSH desde esta PC… (puede tardar unos segundos por nodo)".to_string(), p.muted),
                };
                return div().flex().flex_col().gap(px(16.)).child(
                    card(p)
                        .p(px(20.))
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(Icon::new(IconName::Server).size(px(22.)).text_color(rgb(p.muted)))
                        .child(div().flex_1().text_sm().text_color(rgb(color)).child(msg))
                        .child(icon_btn("pr-local-retry", IconName::RefreshCw, "Volver a leer", busy, p).on_click(cx.listener(move |this, _, _, cx| this.load_pve_local_report(id, cx)))),
                );
            }
        }
        let mut root = div().flex().flex_col().gap(px(16.));
        if !self.pve.rep.error.is_empty() {
            root = root.child(div().text_sm().text_color(rgb(p.danger)).child(self.pve.rep.error.clone()));
        }
        let Some(c) = found else {
            let msg = if self.pve.rep.loading {
                "Leyendo los informes de Proxmox…".to_string()
            } else {
                "Este Proxmox todavía no manda informes. Instalá el agente de AgentDesk en uno o dos de sus nodos (menú del Proxmox en Dispositivos › «Instalar el agente en nodos…») y en unos minutos aparece acá, con alertas en Notificaciones.".to_string()
            };
            return root.child(
                card(p)
                    .p(px(20.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(Icon::new(IconName::Server).size(px(22.)).text_color(rgb(p.muted)))
                    .child(div().flex_1().text_sm().text_color(rgb(p.muted)).child(msg)),
            );
        };
        let entry = self.pve_entry_for_report(&c);
        let body = match node {
            Some(n) => self.render_pve_node_report(&c, &n, entry, p, cx),
            None => self.render_pve_cluster_report(&c, entry, p, cx),
        };
        root.child(body)
    }

    fn pve_report_header(&mut self, c: &Value, title: String, subtitle: String, icon: IconName, back: Option<String>, p: Palette, cx: &mut Context<Self>) -> Div {
        let reporters = arr(c, "reporters").to_vec();
        let is_local = b(c, "local");
        let at = c
            .get("collected_at")
            .and_then(Value::as_str)
            .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
            .map(|t| t.timestamp())
            .or_else(|| c.pointer("/report/collected_at").and_then(Value::as_i64))
            .unwrap_or(0);
        let busy = match local_id(s(c, "key")) {
            Some(id) => self.pve.rep.local_busy.contains(&id),
            None => self.pve.rep.refreshing,
        };
        let c2 = c.clone();
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .when_some(back, |d, key| {
                d.child(icon_btn("pr-back", IconName::ArrowLeft, "Volver al cluster", false, p).on_click(cx.listener(move |this, _, _, cx| this.select_pve_report(key.clone(), None, cx))))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(44.))
                    .rounded(px(12.))
                    .bg(rgb(p.raised))
                    .text_color(rgb(p.accent))
                    .child(Icon::new(icon).size(px(22.))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().text_size(px(18.)).font_semibold().child(title))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .text_xs()
                            .text_color(rgb(p.muted))
                            .child(subtitle)
                            .when(at > 0, |d| d.child(format!("informe {}", ago(at))))
                            .when(is_local, |d| d.child("leído por SSH desde esta PC"))
                            .children(reporters.iter().map(|r| {
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .child(dot(if b(r, "online") { p.success } else { p.faint }))
                                    .child(format!("agente en {}", s(r, "node")))
                            })),
                    ),
            )
            .child(
                icon_btn("pr-refresh", IconName::RefreshCw, if busy { "Pidiendo el informe al nodo…" } else { "Pedir el informe ahora" }, busy, p)
                    .on_click(cx.listener(move |this, _, _, cx| this.refresh_pve_report(&c2, cx))),
            )
    }

    fn render_pve_cluster_report(&mut self, c: &Value, entry: Option<Uuid>, p: Palette, cx: &mut Context<Self>) -> Div {
        let rep = c.get("report").cloned().unwrap_or(Value::Null);
        let key = s(c, "key").to_string();
        let nodes = arr(&rep, "nodes").to_vec();
        let guests = arr(&rep, "guests").to_vec();
        let sum = summarize(&rep);
        let standalone = rep.pointer("/cluster/standalone").and_then(Value::as_bool).unwrap_or(nodes.len() <= 1);
        let quorate = rep.pointer("/cluster/quorate").and_then(Value::as_bool).unwrap_or(true);
        let title = match s(c, "name") {
            "" => nodes.first().map(|n| s(n, "name").to_string()).unwrap_or_default(),
            n => n.to_string(),
        };
        let subtitle = if standalone { "Nodo Proxmox".to_string() } else { format!("Cluster de {} nodos", nodes.len()) };
        let header = self.pve_report_header(c, title.clone(), subtitle, IconName::Network, None, p, cx);
        // Cluster que otro técnico registró (o que se ve solo por el agente): se agrega a la
        // libreta de este PC por el agente, con el usuario del nodo que ponga cada uno.
        // Leído por SSH: sin el agente no hay avisos ni historia; se ofrece instalarlo.
        let agent_hint = local_id(s(c, "key")).map(|id| {
            card(p)
                .p(px(14.))
                .flex()
                .items_center()
                .gap(px(12.))
                .child(Icon::new(IconName::Info).size(px(18.)).text_color(rgb(p.accent)))
                .child(div().flex_1().min_w_0().text_sm().text_color(rgb(p.muted)).child("Estos datos se leen ahora por SSH desde esta PC. Con el agente de AgentDesk en uno o dos nodos se juntan solos cada 5 minutos, llegan los avisos a Notificaciones y lo ve todo el equipo."))
                .child(primary_btn("pr-install", Some(IconName::Download), "Instalar el agente…", p).on_click(cx.listener(move |this, _, _, cx| this.open_pve_install(id, cx))))
        });
        let add = (entry.is_none() && !b(c, "local")).then(|| {
            let did = arr(c, "reporters").iter().find_map(|r| r.get("device_id").and_then(Value::as_str).and_then(|x| Uuid::parse_str(x).ok()));
            let name = title.clone();
            card(p)
                .p(px(14.))
                .flex()
                .items_center()
                .gap(px(12.))
                .child(Icon::new(IconName::Info).size(px(18.)).text_color(rgb(p.accent)))
                .child(div().flex_1().text_sm().text_color(rgb(p.muted)).child("Este Proxmox no está en tu libreta. Agregalo para abrir consolas, VMs y archivos desde este PC (entra por el agente del nodo)."))
                .child(primary_btn("pr-add", Some(IconName::Plus), "Agregar a mi libreta", p).on_click(cx.listener(move |this, _, window, cx| {
                    this.open_pve_dialog(None, window, cx);
                    this.pve.via_agent = true;
                    if did.is_some() {
                        this.pve.agent_device = did;
                    }
                    crate::proxmox_ui::set(&this.pve.name_in.clone(), name.clone(), window, cx);
                    cx.notify();
                })))
        });

        let on: Vec<&Value> = nodes.iter().filter(|n| b(n, "online")).collect();
        let cpu = {
            let used: f64 = on.iter().map(|n| f(n, "cpu") * f(n, "maxcpu").max(1.0)).sum();
            let tot: f64 = on.iter().map(|n| f(n, "maxcpu").max(1.0)).sum();
            pct(used, tot)
        };
        let ram = pct(on.iter().map(|n| f(n, "mem")).sum(), on.iter().map(|n| f(n, "maxmem")).sum());
        let running = guests.iter().filter(|g| s(g, "status") == "running" && !b(g, "template")).count();
        let real_guests = guests.iter().filter(|g| !b(g, "template")).count();
        let stat = |icon: IconName, label: &'static str, value: String, color: u32| {
            card(p)
                .flex_1()
                .min_w(px(140.))
                .flex()
                .items_center()
                .gap(px(12.))
                .p(px(14.))
                .child(div().flex().items_center().justify_center().size(px(36.)).rounded(px(10.)).bg(rgb(p.raised)).text_color(rgb(color)).child(Icon::new(icon).size(px(18.))))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(div().text_size(px(20.)).font_semibold().font_family(MONO).child(value))
                        .child(div().text_xs().text_color(rgb(p.muted)).child(label)),
                )
        };
        let stats = div()
            .flex()
            .flex_wrap()
            .gap(px(12.))
            .child(stat(IconName::Server, "nodos en línea", format!("{}/{}", sum.online, sum.nodes), if sum.online < sum.nodes { p.danger } else { p.success }))
            .when(!standalone, |d| {
                d.child(stat(IconName::ShieldCheck, if quorate { "quórum OK" } else { "SIN QUÓRUM" }, if quorate { "Sí".into() } else { "No".into() }, if quorate { p.success } else { p.danger }))
            })
            .child(stat(IconName::Monitor, "VMs/CT encendidos", format!("{running}/{real_guests}"), p.accent))
            .child(stat(IconName::TriangleAlert, "problemas", format!("{}", sum.critical + sum.warnings), if sum.critical > 0 { p.danger } else if sum.warnings > 0 { p.warning } else { p.success }));

        let mut cap = card(p).p(px(16.)).flex().flex_col().gap(px(10.)).child(section_head(IconName::Gauge, "Capacidad", p)).child(meter("CPU del cluster", cpu, p)).child(meter("RAM del cluster", ram, p));
        if let Some(n1) = n1_ram_pct(&rep) {
            cap = cap.child(meter("RAM si se cae el nodo más grande", n1, p)).when(n1 >= 100.0, |d| {
                d.child(div().text_xs().text_color(rgb(p.danger)).child("Si se cae un nodo no entran todas las VMs encendidas en los que quedan."))
            });
        }

        // Nodos
        let mut ntable = card(p).p(px(16.)).flex().flex_col().gap(px(6.)).child(section_head(IconName::Server, "Nodos", p));
        for n in &nodes {
            let nn = s(n, "name").to_string();
            let online = b(n, "online");
            let upd = n.get("updates").cloned().unwrap_or(Value::Null);
            let crit = upd.get("critical").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0);
            let sec = upd.get("security").and_then(Value::as_u64).unwrap_or(0);
            let tot = upd.get("total").and_then(Value::as_u64).unwrap_or(0);
            let min_cert = arr(n, "certs").iter().map(|x| days_left(f(x, "notafter"))).min();
            let (k2, n2) = (key.clone(), nn.clone());
            ntable = ntable.child(
                div()
                    .id(SharedString::from(format!("pr-node-{nn}")))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(38.))
                    .px(px(8.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(p.raised)))
                    .child(dot(if online { p.success } else { p.danger }))
                    .child(div().w(px(120.)).truncate().text_sm().font_semibold().child(nn.clone()))
                    .child(div().w(px(70.)).text_xs().text_color(rgb(p.muted)).child(s(n, "version").to_string()))
                    .child(div().flex().items_center().gap(px(4.)).text_xs().text_color(rgb(p.muted)).child("CPU").child(mini_bar(f(n, "cpu") as f32 * 100.0, p)))
                    .child(div().flex().items_center().gap(px(4.)).text_xs().text_color(rgb(p.muted)).child("RAM").child(mini_bar(pct(f(n, "mem"), f(n, "maxmem")), p)))
                    .child(div().flex_1())
                    .when(crit > 0, |d| d.child(status_pill(format!("{crit} crítica{}", if crit == 1 { "" } else { "s" }), p.danger, p.bad_soft)))
                    .when(crit == 0 && sec > 0, |d| d.child(status_pill(format!("{sec} de seguridad"), p.warning, p.warn_soft)))
                    .when(crit == 0 && sec == 0 && tot > 0, |d| d.child(tag(format!("{tot} actualizaciones"), p)))
                    .when(b(n, "reboot_required"), |d| d.child(Icon::new(IconName::RotateCcw).size(px(15.)).text_color(rgb(p.warning))))
                    .when_some(min_cert.filter(|d| *d < 14), |d, dl| d.child(status_pill(format!("cert. {dl} días"), if dl < 3 { p.danger } else { p.warning }, if dl < 3 { p.bad_soft } else { p.warn_soft })))
                    .child(Icon::new(IconName::ChevronRight).size(px(14.)).text_color(rgb(p.faint)))
                    .on_click(cx.listener(move |this, _, _, cx| this.select_pve_report(k2.clone(), Some(n2.clone()), cx))),
            );
        }
        if let Some(id) = entry.filter(|_| nodes.len() > 1) {
            ntable = ntable.child(
                div().flex().justify_end().child(
                    ghost_btn("pr-roll", Some(IconName::ArrowDownToLine), "Actualizar el cluster de a un nodo…", p).on_click(cx.listener(move |this, _, _, cx| {
                        this.pve.update_confirm = Some((id, None));
                        cx.notify();
                    })),
                ),
            );
        }

        // Invitados sin backup y los que más consumen
        let nobk: Vec<Value> = guests_without_backup(&rep).into_iter().cloned().collect();
        let mut top: Vec<&Value> = guests.iter().filter(|g| s(g, "status") == "running").collect();
        top.sort_by(|a, b| f(b, "mem").partial_cmp(&f(a, "mem")).unwrap_or(std::cmp::Ordering::Equal));
        let guest_row = |g: &Value, right: String, color: u32| {
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .h(px(28.))
                .text_sm()
                .child(Icon::new(if s(g, "type") == "lxc" { IconName::Box } else { IconName::Monitor }).size(px(14.)).text_color(rgb(p.muted)))
                .child(div().w(px(46.)).font_family(MONO).text_xs().text_color(rgb(p.muted)).child(g.get("vmid").map(|v| v.to_string()).unwrap_or_default()))
                .child(div().flex_1().min_w_0().truncate().child(s(g, "name").to_string()))
                .child(div().text_xs().text_color(rgb(p.faint)).child(s(g, "node").to_string()))
                .child(div().w(px(150.)).text_xs().text_color(rgb(color)).text_right().child(right))
        };
        let mut bk = card(p).p(px(16.)).flex().flex_col().gap(px(4.)).child(section_head(IconName::Archive, format!("Sin backup en 48 h ({})", nobk.len()), p));
        if nobk.is_empty() {
            bk = bk.child(div().text_sm().text_color(rgb(p.success)).child("Todos tienen un backup reciente."));
        }
        for g in nobk.iter().take(15) {
            let right = match g.get("last_backup").and_then(Value::as_i64) {
                Some(t) => format!("último {}", when_local(t)),
                None => "nunca".into(),
            };
            bk = bk.child(guest_row(g, right, p.warning));
        }
        let mut tp = card(p).p(px(16.)).flex().flex_col().gap(px(4.)).child(section_head(IconName::Activity, "Los que más consumen", p));
        for g in top.iter().take(6) {
            let right = format!("{} RAM · {:.0}% CPU", human_bytes(f(g, "mem") as u64), f(g, "cpu") * 100.0);
            tp = tp.child(guest_row(g, right, p.muted));
        }

        // Tareas fallidas, HA y Ceph
        let failed = arr(&rep, "failed_tasks").to_vec();
        let mut ft = card(p).p(px(16.)).flex().flex_col().gap(px(4.)).child(section_head(IconName::CircleX, format!("Tareas fallidas ({})", failed.len()), p));
        if failed.is_empty() {
            ft = ft.child(div().text_sm().text_color(rgb(p.success)).child("Sin tareas fallidas en el último día."));
        }
        for t in failed.iter().take(10) {
            let label = crate::proxmox::task_kind_label(s(t, "type"));
            ft = ft.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(26.))
                    .text_sm()
                    .child(div().w(px(90.)).text_xs().text_color(rgb(p.muted)).child(when_local(f(t, "starttime") as i64)))
                    .child(div().w(px(150.)).truncate().child(format!("{label} {}", s(t, "id"))))
                    .child(div().text_xs().text_color(rgb(p.faint)).child(s(t, "node").to_string()))
                    .child(div().flex_1().min_w_0().truncate().text_xs().text_color(rgb(p.danger)).child(s(t, "status").to_string())),
            );
        }
        if let Some(id) = entry {
            ft = ft.child(div().flex().justify_end().child(ghost_btn("pr-tasks", Some(IconName::ListChecks), "Ver tareas", p).on_click(cx.listener(move |this, _, _, cx| this.open_pve_tasks(id, cx)))));
        }
        let ha = arr(&rep, "ha").to_vec();
        let ceph = rep.get("ceph").cloned().unwrap_or(Value::Null);
        let extra = (!ha.is_empty() || !ceph.is_null()).then(|| {
            let mut d = card(p).p(px(16.)).flex().flex_col().gap(px(6.)).child(section_head(IconName::ShieldCheck, "Alta disponibilidad y Ceph", p));
            if !ceph.is_null() {
                let h = ceph.pointer("/health/status").and_then(Value::as_str).unwrap_or("?").to_string();
                let col = if h == "HEALTH_OK" { p.success } else if h == "HEALTH_WARN" { p.warning } else { p.danger };
                d = d.child(div().flex().gap(px(8.)).text_sm().child("Ceph").child(div().text_color(rgb(col)).child(h)));
            }
            for h in ha.iter().take(10) {
                d = d.child(div().flex().gap(px(8.)).text_sm().child(div().w(px(160.)).truncate().child(s(h, "id").to_string())).child(div().text_color(rgb(p.muted)).child(format!("{} {}", s(h, "type"), s(h, "status")))));
            }
            d
        });

        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(header)
            .children(agent_hint)
            .children(add)
            .child(stats)
            .child(cap)
            .child(ntable)
            .child(div().flex().gap(px(16.)).child(bk.flex_1().min_w_0()).child(tp.flex_1().min_w_0()))
            .child(ft)
            .children(extra)
    }

    fn render_pve_node_report(&mut self, c: &Value, node: &str, entry: Option<Uuid>, p: Palette, cx: &mut Context<Self>) -> Div {
        let rep = c.get("report").cloned().unwrap_or(Value::Null);
        let key = s(c, "key").to_string();
        let multi = arr(&rep, "nodes").len() > 1;
        let Some(n) = arr(&rep, "nodes").iter().find(|n| s(n, "name") == node).cloned() else {
            return div().text_sm().text_color(rgb(p.muted)).child("Ese nodo ya no está en el informe.");
        };
        let online = b(&n, "online");
        let subtitle = if online { format!("Proxmox VE {}", s(&n, "version")) } else { "Nodo caído".to_string() };
        let header = self.pve_report_header(c, node.to_string(), subtitle, IconName::Server, multi.then(|| key.clone()), p, cx);

        let actions = entry.map(|id| {
            let (n1, n2, n3) = (node.to_string(), node.to_string(), node.to_string());
            div()
                .flex()
                .gap(px(8.))
                .child(ghost_btn("pr-n-term", Some(IconName::SquareTerminal), "Consola", p).on_click(cx.listener(move |this, _, _, cx| this.open_pve_node_terminal(id, n1.clone(), false, cx))))
                .child(ghost_btn("pr-n-files", Some(IconName::FolderOpen), "Archivos", p).on_click(cx.listener(move |this, _, _, cx| this.open_pve_node_terminal(id, n2.clone(), true, cx))))
                .child(ghost_btn("pr-n-upd", Some(IconName::ArrowDownToLine), "Actualizar nodo…", p).on_click(cx.listener(move |this, _, _, cx| {
                    this.pve.update_confirm = Some((id, Some(n3.clone())));
                    cx.notify();
                })))
        });

        let kv = |k: &'static str, v: String, color: u32| div().flex().gap(px(8.)).text_sm().child(div().w(px(150.)).text_color(rgb(p.muted)).child(k)).child(div().flex_1().min_w_0().truncate().text_color(rgb(color)).child(v));
        let kernel = s(&n, "kernel").to_string();
        let newest = s(&n, "newest_kernel").to_string();
        let uptime = f(&n, "uptime") as u64;
        let load = arr(&n, "loadavg").iter().filter_map(|v| v.as_str().map(str::to_string).or_else(|| v.as_f64().map(|x| format!("{x:.2}")))).collect::<Vec<_>>().join(" ");
        let mut info = card(p)
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(section_head(IconName::Info, "Sistema", p))
            .child(kv("Versión", format!("{} ({})", s(&n, "version"), s(&n, "release")), p.text))
            .child(kv("Kernel", kernel.clone(), p.text))
            .when(!newest.is_empty() && newest != kernel, |d| d.child(kv("Kernel instalado", newest.clone(), p.warning)))
            .child(kv("Reinicio pendiente", if b(&n, "reboot_required") { "Sí".into() } else { "No".into() }, if b(&n, "reboot_required") { p.warning } else { p.text }))
            .when(!s(&n, "cpu_model").is_empty(), |d| d.child(kv("CPU", if f(&n, "maxcpu") >= 1.0 { format!("{} × {}", s(&n, "cpu_model"), f(&n, "maxcpu") as u32) } else { s(&n, "cpu_model").to_string() }, p.text)))
            .when(uptime > 0, |d| d.child(kv("Encendido hace", format!("{} días {} h", uptime / 86400, uptime % 86400 / 3600), p.text)))
            .when(!load.is_empty(), |d| d.child(kv("Carga", load.clone(), p.text)))
            .when_some(n.get("temp_c").and_then(Value::as_f64), |d, t| d.child(kv("Temperatura", format!("{t:.0} °C"), if t >= 80.0 { p.danger } else if t >= 70.0 { p.warning } else { p.text })));
        if online {
            info = info.child(meter("CPU", f(&n, "cpu") as f32 * 100.0, p)).child(meter(format!("RAM {} de {}", human_bytes(f(&n, "mem") as u64), human_bytes(f(&n, "maxmem") as u64)), pct(f(&n, "mem"), f(&n, "maxmem")), p));
            let swap_t = n.pointer("/swap/total").and_then(Value::as_f64).unwrap_or(0.0);
            if swap_t > 0.0 {
                info = info.child(meter("Swap", pct(n.pointer("/swap/used").and_then(Value::as_f64).unwrap_or(0.0), swap_t), p));
            }
        }

        let mut st = card(p).p(px(16.)).flex().flex_col().gap(px(10.)).child(section_head(IconName::HardDrive, "Almacenamiento", p));
        for x in arr(&n, "storages") {
            if !b(x, "active") && f(x, "total") == 0.0 {
                st = st.child(div().text_sm().text_color(rgb(p.faint)).child(format!("{} ({}) inactivo", s(x, "storage"), s(x, "type"))));
                continue;
            }
            let used = pct(f(x, "used"), f(x, "total"));
            st = st.child(meter(
                format!("{} · {}{} · {} libres de {}", s(x, "storage"), s(x, "type"), if b(x, "shared") { " compartido" } else { "" }, human_bytes(f(x, "avail") as u64), human_bytes(f(x, "total") as u64)),
                used,
                p,
            ));
        }
        for z in arr(&n, "zfs") {
            let ok = s(z, "health") == "ONLINE";
            st = st.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_sm()
                    .child(Icon::new(IconName::Database).size(px(14.)).text_color(rgb(p.muted)))
                    .child(format!("ZFS {}", s(z, "name")))
                    .child(div().text_color(rgb(if ok { p.success } else { p.danger })).child(s(z, "health").to_string()))
                    .child(div().text_xs().text_color(rgb(p.muted)).child(format!("{} de {} ({:.0}%)", s(z, "alloc"), s(z, "size"), f(z, "cap_pct")))),
            );
        }

        let mut dk = card(p).p(px(16.)).flex().flex_col().gap(px(4.)).child(section_head(IconName::HardDrive, "Discos", p));
        for d in arr(&n, "disks") {
            let h = s(d, "health").to_string();
            let ok = matches!(h.to_uppercase().as_str(), "PASSED" | "OK");
            let wear = d.get("wearout").and_then(Value::as_i64);
            dk = dk.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(26.))
                    .text_sm()
                    .child(div().w(px(90.)).font_family(MONO).text_xs().child(s(d, "dev").to_string()))
                    .child(div().flex_1().min_w_0().truncate().child(format!("{} · {} · {}", s(d, "model"), s(d, "type"), human_bytes(f(d, "size") as u64))))
                    .when_some(wear, |r, w| r.child(div().text_xs().text_color(rgb(if w < 20 { p.warning } else { p.muted })).child(format!("vida {w}%"))))
                    .child(div().w(px(70.)).text_xs().text_right().text_color(rgb(if ok { p.success } else if h.is_empty() || h.eq_ignore_ascii_case("unknown") { p.muted } else { p.danger })).child(if h.is_empty() { "?".into() } else { h })),
            );
        }
        for x in arr(&n, "certs") {
            let dl = days_left(f(x, "notafter"));
            dk = dk.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(26.))
                    .text_sm()
                    .child(Icon::new(IconName::Lock).size(px(14.)).text_color(rgb(p.muted)))
                    .child(div().flex_1().min_w_0().truncate().child(format!("Certificado {}", s(x, "file"))))
                    .child(div().text_xs().text_color(rgb(if dl < 3 { p.danger } else if dl < 14 { p.warning } else { p.muted })).child(if dl < 0 { "vencido".to_string() } else { format!("vence en {dl} días") })),
            );
        }

        let upd = n.get("updates").cloned().unwrap_or(Value::Null);
        let list = arr(&upd, "list").to_vec();
        let mut up = card(p).p(px(16.)).flex().flex_col().gap(px(4.)).child(section_head(IconName::ArrowDownToLine, format!("Actualizaciones pendientes ({})", list.len()), p));
        if list.is_empty() {
            up = up.child(div().text_sm().text_color(rgb(p.success)).child(if b(&n, "probe") { "Al día." } else { "Sin datos (el agente no pudo entrar a este nodo)." }));
        }
        let mut sorted = list.clone();
        sorted.sort_by_key(|u| (!b(u, "critical"), !b(u, "security"), s(u, "pkg").to_string()));
        for u in sorted.iter().take(60) {
            up = up.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(24.))
                    .text_sm()
                    .child(div().w(px(200.)).truncate().font_family(MONO).text_xs().child(s(u, "pkg").to_string()))
                    .child(div().flex_1().min_w_0().truncate().text_xs().text_color(rgb(p.muted)).child(format!("{} → {}", s(u, "old"), s(u, "new"))))
                    .when(b(u, "critical"), |d| d.child(status_pill("crítica", p.danger, p.bad_soft)))
                    .when(!b(u, "critical") && b(u, "security"), |d| d.child(status_pill("seguridad", p.warning, p.warn_soft))),
            );
        }
        if list.len() > 60 {
            up = up.child(div().text_xs().text_color(rgb(p.faint)).child(format!("y {} más", list.len() - 60)));
        }

        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(header)
            .children(actions)
            .child(div().flex().gap(px(16.)).child(info.flex_1().min_w_0()).child(st.flex_1().min_w_0()))
            .child(dk)
            .child(up)
    }
}

fn tree_row(id: SharedString, indent: f32, on: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(32.))
        .pl(px(indent))
        .pr(px(6.))
        .rounded(px(7.))
        .cursor_pointer()
        .when(on, |s| s.bg(rgb(p.active)))
        .hover(move |s| if on { s } else { s.bg(rgb(p.raised)) })
}

#[cfg(test)]
mod tests {
    use super::{guests_without_backup, n1_ram_pct, summarize, Value};

    #[test]
    fn n1_and_summary() {
        let now = chrono::Utc::now().timestamp();
        let raw = r#"{
            "cluster": {"name": "casa", "quorate": true, "standalone": false},
            "nodes": [
                {"name": "a", "online": true, "mem": 40.0, "maxmem": 64.0, "storages": [{"used": 96.0, "total": 100.0}], "updates": {"critical": ["openssh-server"], "security": 1}},
                {"name": "b", "online": true, "mem": 20.0, "maxmem": 64.0, "reboot_required": true}
            ],
            "guests": [{"vmid": 100, "last_backup": NOW1}, {"vmid": 101, "last_backup": NOW72}, {"vmid": 102}, {"vmid": 9000, "template": true}],
            "failed_tasks": []
        }"#;
        let raw = raw.replace("NOW1", &(now - 3600).to_string()).replace("NOW72", &(now - 72 * 3600).to_string());
        let rep: Value = serde_json::from_str(&raw).unwrap();
        let n1 = n1_ram_pct(&rep).unwrap();
        assert!((n1 - 93.75).abs() < 0.01, "{n1}");
        let s = summarize(&rep);
        assert_eq!((s.nodes, s.online), (2, 2));
        assert_eq!(s.critical, 2); // almacenamiento 96% + actualización crítica
        assert_eq!(s.warnings, 1); // reinicio pendiente
        let nb: Vec<i64> = guests_without_backup(&rep).iter().map(|g| g["vmid"].as_i64().unwrap()).collect();
        assert_eq!(nb, vec![101, 102]);
    }
}
