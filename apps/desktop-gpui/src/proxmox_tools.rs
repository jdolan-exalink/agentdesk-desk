//! Proxmox: lo que se hace con los nodos y los invitados además de encender y apagar.
//! Terminal y archivos de cada nodo, archivos de los contenedores, tareas recientes con su
//! registro, migrar y clonar, entrar al invitado por RDP o SSH con su IP, panel web por el
//! agente, actualizar un nodo o todo el cluster de a uno, e instalar el agente de
//! AgentDesk en los nodos elegidos (para entrar desde afuera de la red y tener informes).

use crate::proxmox::{self, GuestKind, PveGuest, PveRoute, PveTask, PVE_COLOR};
use crate::proxmox_ui::{header_row, set};
use crate::theme::Palette;
use crate::ui::*;
use crate::Client;
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::input::Input;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

/// Ventana de tareas recientes.
pub struct TasksView {
    pub entry: Uuid,
    pub loading: bool,
    pub error: Option<String>,
    pub list: Vec<PveTask>,
    /// Tarea abierta y su registro (`None` mientras carga).
    pub open: Option<(PveTask, Option<String>)>,
}

/// Estado de cada nodo en «Instalar el agente».
#[derive(Clone, PartialEq)]
pub enum InstallState {
    Pending,
    Running,
    Done(String),
    Failed(String),
}

pub struct InstallView {
    pub entry: Uuid,
    pub checking: bool,
    pub selected: BTreeSet<String>,
    pub progress: BTreeMap<String, InstallState>,
    pub note: String,
}

impl Client {
    fn pve_inv(&self, id: Uuid) -> Option<proxmox::PveInventory> {
        self.pve.state.get(&id)?.inv.clone()
    }

    // ---------------------------------------------------------------- nodo

    /// Terminal (o archivos, con `files`) de un nodo del cluster.
    pub fn open_pve_node_terminal(&mut self, id: Uuid, node: String, files: bool, cx: &mut Context<Self>) {
        let Some(e) = self.cfg.proxmox.iter().find(|e| e.id == id).cloned() else { return };
        let Some(inv) = self.pve_inv(id) else {
            self.connect_status = "Esperá a que se lea el cluster.".into();
            cx.notify();
            return;
        };
        let Some(cmd) = proxmox::node_shell_cmd(&inv, &e.user, &node) else { return };
        let sftp = proxmox::node_sftp_cmd(&inv, &e.user, &node).flatten();
        let label = format!("{node} · {}", e.title());
        self.open_pve_shell(id, node.clone(), label, cmd, sftp, files, None, cx);
    }

    /// Archivos de un contenedor (sftp-server adentro, por `pct exec`).
    pub fn open_pve_guest_files(&mut self, id: Uuid, vmid: u32, cx: &mut Context<Self>) {
        let Some(e) = self.cfg.proxmox.iter().find(|e| e.id == id).cloned() else { return };
        let Some(inv) = self.pve_inv(id) else { return };
        let Some(g) = inv.guests.iter().find(|g| g.vmid == vmid).cloned() else { return };
        let (Some(term), Some(sftp)) = (proxmox::terminal_cmd(&inv, &e.user, &g), proxmox::lxc_sftp_cmd(&inv, &e.user, &g)) else { return };
        let title = if g.name.is_empty() { format!("LXC {vmid}") } else { g.name.clone() };
        self.open_pve_shell(id, title.clone(), format!("{title} · {vmid}"), Some(term), Some(sftp), true, Some(vmid), cx);
    }

    fn pve_node_power(&mut self, id: Uuid, node: String, what: &'static str, cx: &mut Context<Self>) {
        let Some(cmd) = proxmox::node_power_cmd(&node, what) else { return };
        let verb = if what == "reboot" { "reinicio" } else { "apagado" };
        self.pve_job(
            id,
            move |s| async move { s.run(&cmd).await },
            cx,
            move |this, r, _| {
                this.connect_status = match r {
                    Ok(_) => format!("Proxmox: {verb} de {node} pedido"),
                    Err(e) => format!("Proxmox: no se pudo pedir el {verb} de {node}: {e}"),
                };
            },
        );
    }

    fn pve_update(&mut self, id: Uuid, node: Option<String>, cx: &mut Context<Self>) {
        let Some(e) = self.cfg.proxmox.iter().find(|e| e.id == id).cloned() else { return };
        let Some(inv) = self.pve_inv(id) else { return };
        let (cmd, title) = match &node {
            Some(n) => (crate::proxmox_scripts::node_update_cmd(&inv, &e.user, n), format!("Actualizar {n}")),
            None => (crate::proxmox_scripts::cluster_update_cmd(&inv, &e.user), format!("Actualizar cluster {}", e.title())),
        };
        let Some(cmd) = cmd else {
            self.connect_status = "No se pudo armar la actualización: todos los nodos tienen que estar en línea y con IP en el cluster.".into();
            cx.notify();
            return;
        };
        self.open_pve_shell(id, title.clone(), title, Some(cmd), None, false, None, cx);
    }

    pub fn render_pve_node_menu(
        &mut self,
        id: Uuid,
        node: String,
        pos: Point<Pixels>,
        p: Palette,
        viewport: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let item = |key: &'static str, icon: IconName, label: &'static str, danger: bool| {
            div()
                .id(key)
                .flex()
                .items_center()
                .gap(px(10.))
                .h(px(30.))
                .px(px(10.))
                .rounded(px(7.))
                .cursor_pointer()
                .text_sm()
                .text_color(rgb(if danger { p.danger } else { p.text }))
                .hover(|s| s.bg(rgb(p.raised)))
                .child(Icon::new(icon).size(px(16.)).text_color(rgb(if danger { p.danger } else { p.muted })))
                .child(div().flex_1().child(label))
        };
        let close = |this: &mut Client| this.pve.menu = None;
        let n1 = node.clone();
        let n2 = node.clone();
        let n3 = node.clone();
        let n4 = node.clone();
        let n5 = node.clone();
        let n6 = node.clone();
        let n7 = node.clone();
        let list = div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .child(item("pve-n-term", IconName::SquareTerminal, "Terminal", false).on_click(cx.listener(move |this, _, _, cx| {
                close(this);
                this.open_pve_node_terminal(id, n1.clone(), false, cx);
            })))
            .child(item("pve-n-files", IconName::FolderUp, "Archivos", false).on_click(cx.listener(move |this, _, _, cx| {
                close(this);
                this.open_pve_node_terminal(id, n2.clone(), true, cx);
            })))
            .child(item("pve-n-tasks", IconName::ListChecks, "Tareas recientes", false).on_click(cx.listener(move |this, _, _, cx| {
                close(this);
                this.open_pve_tasks(id, cx);
            })))
            .child(item("pve-n-ip", IconName::Network, "Copiar IP", false).on_click(cx.listener(move |this, _, _, cx| {
                close(this);
                let ip = this.pve_inv(id).and_then(|i| i.node_ip(&n3));
                this.connect_status = match ip {
                    Some(ip) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(ip.clone()));
                        format!("IP de {n3} copiada: {ip}")
                    }
                    None => format!("{n3}: el cluster no informa su IP"),
                };
                cx.notify();
            })))
            .child(item("pve-n-upd", IconName::Download, "Actualizar nodo…", false).on_click(cx.listener(move |this, _, _, cx| {
                close(this);
                this.pve.update_confirm = Some((id, Some(n4.clone())));
                cx.notify();
            })))
            .child(item("pve-n-web", IconName::Globe, "Abrir panel web", false).on_click(cx.listener(move |this, _, _, cx| {
                close(this);
                let _ = &n7;
                this.pve_open_web(id, cx);
            })))
            .child(item("pve-n-reboot", IconName::RotateCcw, "Reiniciar nodo…", false).on_click(cx.listener(move |this, _, _, cx| {
                close(this);
                this.pve.node_confirm = Some((id, n5.clone(), "reboot"));
                cx.notify();
            })))
            .child(item("pve-n-off", IconName::Power, "Apagar nodo…", true).on_click(cx.listener(move |this, _, _, cx| {
                close(this);
                this.pve.node_confirm = Some((id, n6.clone(), "shutdown"));
                cx.notify();
            })));
        const W: f32 = 240.;
        let h = 52. + 8. * 31.;
        let (x, y): (f32, f32) = (pos.x.into(), pos.y.into());
        let (vw, vh): (f32, f32) = (viewport.width.into(), viewport.height.into());
        let left = x.min(vw - W - 8.).max(8.);
        let top = y.min(vh - h - 8.).max(8.);
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.pve.menu = None;
                    cx.notify();
                }))
                .on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, cx| {
                    this.pve.menu = None;
                    cx.notify();
                }))
                .child(
                    floating(p)
                        .id("pve-node-menu")
                        .absolute()
                        .left(px(left))
                        .top(px(top))
                        .w(px(W))
                        .p(px(6.))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .px(px(10.))
                                .pb(px(6.))
                                .mb(px(4.))
                                .border_b_1()
                                .border_color(rgb(p.border))
                                .child(Icon::new(IconName::HardDrive).size(px(15.)).text_color(rgb(PVE_COLOR)))
                                .child(div().text_sm().font_semibold().truncate().child(format!("Nodo {node}"))),
                        )
                        .child(list),
                )
                .into_any_element(),
        )
    }

    // ---------------------------------------------------------------- invitados

    /// Lee la IP del invitado y abre RDP (3389) o SSH (22) a esa IP: directo si el cluster
    /// está en la red, o por el túnel del agente si se entra por el agente.
    pub fn pve_connect_guest_ip(&mut self, id: Uuid, vmid: u32, rdp: bool, cx: &mut Context<Self>) {
        let Some(inv) = self.pve_inv(id) else { return };
        let Some(g) = inv.guests.iter().find(|g| g.vmid == vmid).cloned() else { return };
        let Some(cmd) = proxmox::guest_ip_cmd(&g) else { return };
        let is_vm = g.kind == GuestKind::Vm;
        self.connect_status = format!("Buscando la IP de {vmid}…");
        cx.notify();
        self.pve_job(
            id,
            move |s| async move { s.run(&cmd).await },
            cx,
            move |this, r, cx| {
                let ips = r.as_deref().map(proxmox::parse_guest_ips).unwrap_or_default();
                let Some(ip) = ips.first().cloned() else {
                    this.connect_status = if is_vm {
                        format!("{vmid}: no se pudo leer la IP (¿tiene el qemu-guest-agent instalado y prendido?)")
                    } else {
                        format!("{vmid}: el contenedor no informa IP")
                    };
                    return;
                };
                this.pve_open_guest_at(id, g.clone(), ip, rdp, cx);
            },
        );
    }

    fn pve_open_guest_at(&mut self, id: Uuid, g: PveGuest, ip: String, rdp: bool, cx: &mut Context<Self>) {
        let Some(e) = self.pve_entry_now(id) else { return };
        let title = if g.name.is_empty() { format!("{} {}", g.kind.label(), g.vmid) } else { g.name.clone() };
        let port = if rdp { 3389 } else { 22 };
        match e.route {
            PveRoute::Direct { .. } => self.pve_launch_guest(id, title, ip, port, rdp, cx),
            PveRoute::Agent { device_id } => {
                // La IP es de la red del cluster: se llega por el túnel del agente.
                let item = crate::service_proxy::PendingLaunch {
                    service_id: None,
                    name: format!("{title} ({})", if rdp { "RDP" } else { "SSH" }),
                    scheme: "tcp".into(),
                    remote_host: ip.clone(),
                    remote_port: port,
                    path: String::new(),
                };
                let host = self.pve_device_label_pub(device_id);
                let weak = cx.entity().downgrade();
                self.connect_status = format!("Abriendo un túnel a {ip}:{port} por el agente…");
                self.quick_launch_device_service(
                    device_id,
                    host,
                    item,
                    None,
                    Box::new(move |res, cx| {
                        let _ = weak.update(cx, |this, cx| match res {
                            Ok(_) => {
                                let local = this
                                    .active_tunnels
                                    .iter()
                                    .rev()
                                    .find(|t| t.device_id == Some(device_id) && t.remote_host == ip && t.remote_port == port)
                                    .map(|t| t.local_port);
                                match local {
                                    Some(lp) => this.pve_launch_guest(id, title.clone(), "127.0.0.1".into(), lp, rdp, cx),
                                    None => this.connect_status = "El túnel se abrió pero no encuentro su puerto local.".into(),
                                }
                                cx.notify();
                            }
                            Err((_, msg)) => {
                                this.connect_status = format!("No se pudo abrir el túnel: {msg}");
                                cx.notify();
                            }
                        });
                    }),
                    cx,
                );
            }
        }
        cx.notify();
    }

    fn pve_launch_guest(&mut self, id: Uuid, title: String, host: String, port: u16, rdp: bool, cx: &mut Context<Self>) {
        if !self.ensure_logged_in_for_outgoing(cx) {
            return;
        }
        if rdp {
            let launch = crate::rdp_view::RdpLaunch {
                entry_id: Uuid::new_v4(),
                title,
                host,
                port,
                user: String::new(),
                password: None,
                known_fingerprint: None,
                fullscreen: false,
                clipboard: true,
                shared_folder: None,
                dark: self.dark,
                save_tx: self.direct_rdp_save_tx.clone(),
                vnc: None,
            };
            self.open_rdp_tab(launch, cx);
        } else {
            let addr = format!("{host}:{port}");
            let launch = crate::ssh_term::SshLaunch {
                device_id: id,
                hostname: title.clone(),
                tab_label: title,
                public_code: addr.clone(),
                user: String::new(),
                device_password: None,
                save_device_password: false,
                server_url: self.base_url(cx),
                auth_token: self.auth.as_ref().map(|a| a.token.clone()).unwrap_or_default(),
                dark: self.dark,
                known_fingerprint: crate::ssh::known_fingerprint(&addr),
                on_fingerprint: std::sync::Arc::new(|code: String, fp: String| crate::ssh::remember_fingerprint(&code, &fp)),
                remember: false,
                password: None,
                on_password_ok: None,
                direct_addr: Some(addr),
                persist_key: None,
                persist: Default::default(),
                client: Some(cx.entity().downgrade()),
                initial_services: Vec::new(),
                open_files: false,
                command: None,
                sftp_command: None,
                pve_guest: None,
            };
            self.open_ssh_tab(launch, cx);
        }
    }

    pub fn pve_device_label_pub(&self, id: Uuid) -> String {
        self.agenda
            .iter()
            .find(|a| a.device_id == Some(id))
            .map(|a| a.alias.clone())
            .filter(|s| !s.is_empty())
            .or_else(|| self.devices.iter().find(|d| d.id == id).map(|d| d.hostname.clone()))
            .unwrap_or_else(|| "equipo".into())
    }

    /// Panel web de Proxmox (8006): directo, o por el túnel del agente.
    pub fn pve_open_web_via(&mut self, id: Uuid, cx: &mut Context<Self>) -> bool {
        let Some(e) = self.pve_entry_now(id) else { return false };
        let PveRoute::Agent { device_id } = e.route else { return false };
        let item = crate::service_proxy::PendingLaunch {
            service_id: None,
            name: "Proxmox".into(),
            scheme: "https".into(),
            remote_host: "127.0.0.1".into(),
            remote_port: 8006,
            path: "/".into(),
        };
        let host = self.pve_device_label_pub(device_id);
        let weak = cx.entity().downgrade();
        self.connect_status = "Abriendo el panel web de Proxmox por el agente…".into();
        self.quick_launch_device_service(
            device_id,
            host,
            item,
            None,
            Box::new(move |res, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.connect_status = match res {
                        Ok(m) => m,
                        Err((_, m)) => format!("No se pudo abrir el panel web: {m}"),
                    };
                    cx.notify();
                });
            }),
            cx,
        );
        true
    }

    pub fn open_pve_clone(&mut self, id: Uuid, g: PveGuest, window: &mut Window, cx: &mut Context<Self>) {
        let base = if g.name.is_empty() { format!("{}-{}", g.kind.api(), g.vmid) } else { g.name.clone() };
        let name: String = format!("{}-copia", base.trim_end_matches("-template").trim_end_matches("-plantilla"))
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' })
            .collect();
        set(&self.pve.clone_name_in.clone(), name, window, cx);
        set(&self.pve.clone_id_in.clone(), String::new(), window, cx);
        self.pve.clone = Some((id, g));
        self.pve.clone_nextid = None;
        // ID libre que sugiere Proxmox.
        self.pve_job(
            id,
            |s| async move { s.run(proxmox::nextid_cmd()).await },
            cx,
            |this, r, _| {
                if let Ok(v) = r {
                    this.pve.clone_nextid = Some(v.trim().trim_matches('"').to_string());
                }
            },
        );
        cx.notify();
    }

    fn pve_do_clone(&mut self, id: Uuid, g: PveGuest, newid: u32, name: String, cx: &mut Context<Self>) {
        let Some(cmd) = proxmox::clone_cmd(&g, newid, &name) else {
            self.connect_status = "Revisá el nombre (letras, números y -) y el ID (100 o más).".into();
            cx.notify();
            return;
        };
        self.pve.state.entry(id).or_default().busy.insert(g.vmid, "Clonando…".into());
        let vmid = g.vmid;
        self.pve_job(
            id,
            move |s| async move { s.run(&cmd).await },
            cx,
            move |this, r, cx| {
                this.pve.state.entry(id).or_default().busy.remove(&vmid);
                this.connect_status = match r {
                    Ok(_) => format!("Creando {name} ({newid}) desde {vmid}: Proxmox lo hace en segundo plano (Tareas recientes)"),
                    Err(e) => format!("No se pudo clonar {vmid}: {e}"),
                };
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_secs(4)).await;
                    let _ = this.update(cx, |this, cx| this.refresh_pve(id, cx));
                })
                .detach();
            },
        );
    }

    fn pve_migrate(&mut self, id: Uuid, g: PveGuest, target: String, cx: &mut Context<Self>) {
        let Some(cmd) = proxmox::migrate_cmd(&g, &target) else { return };
        self.pve.state.entry(id).or_default().busy.insert(g.vmid, format!("Migrando a {target}…"));
        let vmid = g.vmid;
        self.pve_job(
            id,
            move |s| async move { s.run(&cmd).await },
            cx,
            move |this, r, cx| {
                this.connect_status = match r {
                    Ok(_) => format!("Migración de {vmid} a {target} en curso (Tareas recientes muestra el avance)"),
                    Err(e) => {
                        this.pve.state.entry(id).or_default().busy.remove(&vmid);
                        format!("No se pudo migrar {vmid}: {e}")
                    }
                };
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_secs(8)).await;
                    let _ = this.update(cx, |this, cx| {
                        this.pve.state.entry(id).or_default().busy.remove(&vmid);
                        this.refresh_pve(id, cx)
                    });
                })
                .detach();
            },
        );
    }

    // ---------------------------------------------------------------- tareas

    pub fn open_pve_tasks(&mut self, id: Uuid, cx: &mut Context<Self>) {
        self.pve.tasks = Some(TasksView { entry: id, loading: true, error: None, list: Vec::new(), open: None });
        cx.notify();
        self.pve_job(
            id,
            |s| async move { s.run(proxmox::tasks_cmd()).await },
            cx,
            move |this, r, _| {
                if let Some(t) = this.pve.tasks.as_mut().filter(|t| t.entry == id) {
                    t.loading = false;
                    match r {
                        Ok(raw) => t.list = proxmox::parse_tasks(&raw),
                        Err(e) => t.error = Some(e),
                    }
                }
            },
        );
    }

    fn open_pve_task_log(&mut self, id: Uuid, task: PveTask, cx: &mut Context<Self>) {
        let Some(cmd) = proxmox::task_log_cmd(&task) else { return };
        if let Some(t) = self.pve.tasks.as_mut() {
            t.open = Some((task.clone(), None));
        }
        cx.notify();
        let upid = task.upid.clone();
        self.pve_job(
            id,
            move |s| async move { s.run(&cmd).await },
            cx,
            move |this, r, _| {
                if let Some((t, log)) = this.pve.tasks.as_mut().and_then(|v| v.open.as_mut()) {
                    if t.upid == upid {
                        *log = Some(match r {
                            Ok(raw) => proxmox::parse_task_log(&raw),
                            Err(e) => format!("No se pudo leer el registro: {e}"),
                        });
                    }
                }
            },
        );
    }

    // ---------------------------------------------------------------- agente

    pub fn open_pve_install(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if !self.ensure_logged_in_for_outgoing(cx) {
            return;
        }
        let Some(e) = self.cfg.proxmox.iter().find(|e| e.id == id).cloned() else { return };
        let Some(inv) = self.pve_inv(id) else {
            self.connect_status = "Esperá a que se lea el cluster.".into();
            cx.notify();
            return;
        };
        self.pve.install = Some(InstallView {
            entry: id,
            checking: true,
            selected: BTreeSet::new(),
            progress: BTreeMap::new(),
            note: String::new(),
        });
        cx.notify();
        let cmd = proxmox::agent_check_cmd(&inv, &e.user);
        self.pve_job(
            id,
            move |s| async move { s.exec(&cmd, std::time::Duration::from_secs(60)).await.map(|(o, _, _)| o) },
            cx,
            move |this, r, _| {
                let map = r.as_deref().map(proxmox::parse_agent_check).unwrap_or_default();
                if let Some(v) = this.pve.install.as_mut().filter(|v| v.entry == id) {
                    v.checking = false;
                    // Sugerencia: dos nodos sin agente (o uno si el cluster tiene uno solo).
                    let want = if map.values().filter(|x| **x).count() >= 2 { 0 } else { 2 - map.values().filter(|x| **x).count() };
                    for (n, has) in map.iter() {
                        if !has && v.selected.len() < want {
                            v.selected.insert(n.clone());
                        }
                    }
                }
                this.pve.state.entry(id).or_default().agents = Some(map);
            },
        );
    }

    fn pve_run_install(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let Some(e) = self.cfg.proxmox.iter().find(|e| e.id == id).cloned() else { return };
        let Some(inv) = self.pve_inv(id) else { return };
        let nodes: Vec<String> = self.pve.install.as_ref().map(|v| v.selected.iter().cloned().collect()).unwrap_or_default();
        if nodes.is_empty() {
            return;
        }
        let base = self.base_url(cx);
        let token = self.auth.as_ref().map(|a| a.token.clone()).unwrap_or_default();
        for node in nodes {
            let pw = proxmox::random_password();
            let Some(inner) = proxmox::install_agent_cmd(&base, &pw) else {
                if let Some(v) = self.pve.install.as_mut() {
                    v.progress.insert(node, InstallState::Failed("dirección del servidor inválida".into()));
                }
                continue;
            };
            let Some(cmd) = proxmox::on_node(&inv, &e.user, &node, &inner, false) else { continue };
            if let Some(v) = self.pve.install.as_mut() {
                v.progress.insert(node.clone(), InstallState::Running);
            }
            let (b2, t2, pw2) = (base.clone(), token.clone(), pw.clone());
            let n2 = node.clone();
            self.pve_job(
                id,
                move |s| async move {
                    let (out, err, code) = s.exec(&cmd, std::time::Duration::from_secs(300)).await?;
                    if code != 0 {
                        let msg = err.lines().chain(out.lines()).filter(|l| !l.trim().is_empty()).last().unwrap_or("falló la instalación").to_string();
                        return Err(msg);
                    }
                    let (device_id, device_token, code) = proxmox::parse_agent_json(&out).ok_or("el agente no quedó dado de alta")?;
                    // Que el equipo quede en la lista de este usuario y administrado (informes 24 h).
                    let (b, t) = (b2.clone(), t2.clone());
                    let pw = pw2.clone();
                    tokio::task::spawn_blocking(move || -> Result<(), String> {
                        let c = reqwest::blocking::Client::builder().timeout(std::time::Duration::from_secs(20)).build().map_err(|e| e.to_string())?;
                        let _ = c
                            .post(format!("{b}/api/v1/clients/claim"))
                            .bearer_auth(&t)
                            .header("x-device-token", &device_token)
                            .json(&serde_json::json!({ "device_id": device_id }))
                            .send();
                        crate::reports_ui::manage_device(&b, &t, device_id, &pw)
                    })
                    .await
                    .map_err(|e| e.to_string())??;
                    Ok((device_id, code))
                },
                cx,
                move |this, r, cx| {
                    let ok = match r {
                        Ok((device_id, code)) => {
                            this.cfg.set_device_password(device_id, Some(&pw));
                            if let Some(en) = this.cfg.proxmox.iter_mut().find(|x| x.id == id) {
                                let route = PveRoute::Agent { device_id };
                                if en.route != route && !en.alt.contains(&route) {
                                    en.alt.push(route);
                                }
                            }
                            let _ = this.cfg.save(&this.config_path);
                            InstallState::Done(code)
                        }
                        Err(e) => InstallState::Failed(e),
                    };
                    if let Some(v) = this.pve.install.as_mut().filter(|v| v.entry == id) {
                        v.progress.insert(n2.clone(), ok);
                        if v.progress.values().all(|s| matches!(s, InstallState::Done(_) | InstallState::Failed(_))) {
                            v.note = "Listo. Si la red del cluster no responde, AgentDesk entra por el agente; los informes aparecen en Informes › Proxmox en unos minutos.".into();
                            this.load_devices(cx);
                        }
                    }
                },
            );
        }
        cx.notify();
    }

    // ---------------------------------------------------------------- ventanas

    pub fn render_pve_tool_overlays(&mut self, p: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = Vec::new();
        for d in [
            self.render_pve_migrate(p, cx),
            self.render_pve_clone(p, cx),
            self.render_pve_update_confirm(p, cx),
            self.render_pve_node_confirm(p, cx),
            self.render_pve_tasks(p, cx),
            self.render_pve_install(p, cx),
        ]
        .into_iter()
        .flatten()
        {
            out.push(d.occlude().into_any_element());
        }
        out
    }

    fn buttons(&self, cancel: &'static str, go: &'static str, go_label: String, p: Palette) -> (Stateful<Div>, Stateful<Div>, Div) {
        (ghost_btn(cancel, None, "Cancelar", p), primary_btn(go, None, go_label, p), div().flex().gap_2().child(div().flex_1()))
    }

    fn render_pve_migrate(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let (id, g) = self.pve.migrate.clone()?;
        let inv = self.pve_inv(id)?;
        let (back, card) = self.modal("pve-migrate", 420., p, cx, |this| this.pve.migrate = None);
        let mut list = div().flex().flex_col().gap(px(4.));
        for n in inv.nodes.iter().filter(|n| n.name != g.node) {
            let name = n.name.clone();
            let g2 = g.clone();
            let free = n.maxmem.saturating_sub(n.mem);
            list = list.child(
                div()
                    .id(SharedString::from(format!("pve-mig-{name}")))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .p(px(10.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(p.border))
                    .when(n.online, |d| d.cursor_pointer().hover(|s| s.bg(rgb(p.raised))))
                    .when(!n.online, |d| d.opacity(0.5))
                    .child(dot(if n.online { p.success } else { p.danger }))
                    .child(Icon::new(IconName::HardDrive).size(px(15.)).text_color(rgb(p.muted)))
                    .child(div().flex_1().text_sm().font_medium().child(name.clone()))
                    .child(div().text_xs().text_color(rgb(p.faint)).child(format!("{} libres", proxmox::human_bytes(free))))
                    .when(n.online, |d| {
                        d.on_click(cx.listener(move |this, _, _, cx| {
                            this.pve.migrate = None;
                            this.pve_migrate(id, g2.clone(), name.clone(), cx);
                        }))
                    }),
            );
        }
        let sub = format!("{} {} · {} (hoy en {})", g.kind.label(), g.vmid, g.name, g.node);
        let note = if g.running() {
            match g.kind {
                GuestKind::Vm => "Migración en vivo: la VM sigue andando mientras se mueve (también copia discos locales).",
                GuestKind::Lxc => "El contenedor se reinicia en el nodo nuevo (corte de unos segundos).",
            }
        } else {
            "Está apagada: se mueve tal cual."
        };
        Some(back.child(
            card.child(header_row(IconName::ArrowLeftRight, "Migrar a otro nodo", &sub, p))
                .child(div().text_xs().text_color(rgb(p.faint)).child(note))
                .child(list),
        ))
    }

    fn render_pve_clone(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let (id, g) = self.pve.clone.clone()?;
        let suggested = self.pve.clone_nextid.clone();
        let (back, card) = self.modal("pve-clone", 440., p, cx, |this| this.pve.clone = None);
        let g2 = g.clone();
        let go = cx.listener(move |this, _, _, cx| {
            let name = this.pve.clone_name_in.read(cx).value().trim().to_string();
            let typed = this.pve.clone_id_in.read(cx).value().trim().to_string();
            let raw = if typed.is_empty() { this.pve.clone_nextid.clone().unwrap_or_default() } else { typed };
            let newid: u32 = raw.parse().unwrap_or(0);
            this.pve.clone = None;
            this.pve_do_clone(id, g2.clone(), newid, name, cx);
        });
        let (cancel, gob, row) = self.buttons("pve-clone-cancel", "pve-clone-go", "Crear".into(), p);
        Some(back.child(
            card.child(header_row(
                IconName::Copy,
                if g.template { "Crear desde plantilla" } else { "Clonar" },
                &format!("{} {} · {} (en {})", g.kind.label(), g.vmid, g.name, g.node),
                p,
            ))
            .child(Input::new(&self.pve.clone_name_in).prefix(Icon::new(IconName::Tag).size(px(15.))))
            .child(Input::new(&self.pve.clone_id_in).prefix(Icon::new(IconName::Hash).size(px(15.))))
            .child(div().text_xs().text_color(rgb(p.faint)).child(match suggested {
                Some(n) => format!("ID libre: {n} (dejalo vacío para usarlo)"),
                None => "Buscando un ID libre…".into(),
            }))
            .child(div().text_xs().text_color(rgb(p.faint)).child("Copia completa de los discos, en el mismo nodo. Queda apagada para que la revises."))
            .child(row.child(cancel.on_click(cx.listener(|this, _, _, cx| {
                this.pve.clone = None;
                cx.notify();
            })))
            .child(gob.on_click(go))),
        ))
    }

    fn render_pve_update_confirm(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let (id, node) = self.pve.update_confirm.clone()?;
        let (back, card) = self.modal("pve-upd", 480., p, cx, |this| this.pve.update_confirm = None);
        let (title, sub, lines): (&str, String, Vec<&str>) = match &node {
            Some(n) => (
                "Actualizar nodo",
                n.clone(),
                vec![
                    "Revisa quórum, espacio libre y repositorios antes de empezar.",
                    "Corre apt dist-upgrade (lo que pide Proxmox) y muestra el registro en vivo.",
                    "Sigue aunque cierres la pestaña o se corte la conexión.",
                    "No reinicia: avisa si quedó un kernel nuevo.",
                ],
            ),
            None => (
                "Actualizar el cluster de a un nodo",
                self.cfg.proxmox.iter().find(|e| e.id == id).map(|e| e.title()).unwrap_or_default(),
                vec![
                    "De a un nodo: pone el nodo en mantenimiento de HA y migra en vivo las VMs que se puedan.",
                    "Actualiza, reinicia si hay kernel nuevo y espera que vuelva con quórum.",
                    "Devuelve las VMs y sigue con el próximo. Si algo falla, se detiene.",
                    "El nodo por el que entraste va último. Las versiones mayores (8 → 9) no se hacen acá.",
                ],
            ),
        };
        let (cancel, gob, row) = self.buttons("pve-upd-cancel", "pve-upd-go", "Actualizar".into(), p);
        let n2 = node.clone();
        Some(back.child(
            card.child(header_row(IconName::Download, title, &sub, p))
                .children(lines.into_iter().map(|l| {
                    div()
                        .flex()
                        .gap(px(8.))
                        .text_sm()
                        .text_color(rgb(p.muted))
                        .child(Icon::new(IconName::Check).flex_none().size(px(14.)).text_color(rgb(p.success)))
                        .child(div().flex_1().min_w_0().child(l))
                }))
                .child(row.child(cancel.on_click(cx.listener(|this, _, _, cx| {
                    this.pve.update_confirm = None;
                    cx.notify();
                })))
                .child(gob.on_click(cx.listener(move |this, _, _, cx| {
                    this.pve.update_confirm = None;
                    this.pve_update(id, n2.clone(), cx);
                })))),
        ))
    }

    fn render_pve_node_confirm(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let (id, node, what) = self.pve.node_confirm.clone()?;
        let running = self
            .pve_inv(id)
            .map(|i| i.guests.iter().filter(|g| g.node == node && g.running()).map(|g| format!("{} {}", g.vmid, g.name)).collect::<Vec<_>>())
            .unwrap_or_default();
        let (back, card) = self.modal("pve-nconf", 440., p, cx, |this| this.pve.node_confirm = None);
        let label = if what == "reboot" { "Reiniciar nodo" } else { "Apagar nodo" };
        let detail = if running.is_empty() {
            "No tiene VMs ni contenedores encendidos.".to_string()
        } else {
            format!(
                "Tiene {} VM/contenedor(es) encendidos que se van a {}: {}",
                running.len(),
                if what == "reboot" { "apagar y volver a encender (si arrancan solos)" } else { "apagar" },
                running.iter().take(6).cloned().collect::<Vec<_>>().join(", ")
            )
        };
        let (cancel, gob, row) = self.buttons("pve-nconf-cancel", "pve-nconf-go", label.into(), p);
        Some(back.child(
            card.child(header_row(IconName::Power, &format!("¿{label}?"), &node, p))
                .child(div().text_sm().text_color(rgb(if running.is_empty() { p.muted } else { p.danger })).child(detail))
                .when(what == "shutdown", |c| {
                    c.child(div().text_xs().text_color(rgb(p.faint)).child("Para volver a prenderlo hace falta acceso físico, IPMI o Wake-on-LAN."))
                })
                .child(row.child(cancel.on_click(cx.listener(|this, _, _, cx| {
                    this.pve.node_confirm = None;
                    cx.notify();
                })))
                .child(gob.on_click(cx.listener(move |this, _, _, cx| {
                    this.pve.node_confirm = None;
                    this.pve_node_power(id, node.clone(), what, cx);
                })))),
        ))
    }

    fn render_pve_tasks(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let t = self.pve.tasks.as_ref()?;
        let id = t.entry;
        let (back, card) = self.modal("pve-tasks", 720., p, cx, |this| this.pve.tasks = None);
        let title = self.cfg.proxmox.iter().find(|e| e.id == id).map(|e| e.title()).unwrap_or_default();
        let body: AnyElement = if let Some((task, log)) = t.open.clone() {
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(icon_btn_sm("pve-task-back", IconName::ArrowLeft, "Volver a la lista", false, p).on_click(cx.listener(|this, _, _, cx| {
                            if let Some(t) = this.pve.tasks.as_mut() {
                                t.open = None;
                            }
                            cx.notify();
                        })))
                        .child(div().text_sm().font_semibold().child(format!("{} · {}", task.label(), task.node)))
                        .child(div().text_xs().text_color(rgb(if task.ok() { p.success } else { p.danger })).child(if task.status.is_empty() { "en curso".to_string() } else { task.status.clone() })),
                )
                .child(
                    div()
                        .id("pve-task-log")
                        .h(px(380.))
                        .overflow_y_scrollbar()
                        .p(px(10.))
                        .rounded(px(8.))
                        .bg(rgb(p.raised))
                        .font_family(MONO)
                        .text_xs()
                        .child(log.unwrap_or_else(|| "Leyendo el registro…".into())),
                )
                .into_any_element()
        } else if t.loading {
            div().text_sm().text_color(rgb(p.faint)).child("Leyendo tareas…").into_any_element()
        } else if let Some(e) = &t.error {
            div().text_sm().text_color(rgb(p.danger)).child(e.clone()).into_any_element()
        } else {
            let mut list = div().flex().flex_col();
            for (i, task) in t.list.iter().enumerate() {
                let task2 = task.clone();
                let when = chrono::DateTime::from_timestamp(task.start, 0)
                    .map(|d| d.with_timezone(&chrono::Local).format("%d/%m %H:%M").to_string())
                    .unwrap_or_default();
                let dur = if task.end > task.start { format!("{} s", task.end - task.start) } else { String::new() };
                list = list.child(
                    div()
                        .id(SharedString::from(format!("pve-task-{i}")))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .h(px(30.))
                        .px(px(8.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(p.raised)))
                        .child(Icon::new(if task.status.is_empty() { IconName::Loader } else if task.ok() { IconName::CircleCheck } else { IconName::CircleX })
                            .size(px(14.))
                            .text_color(rgb(if task.status.is_empty() { p.accent } else if task.ok() { p.success } else { p.danger })))
                        .child(div().w(px(90.)).text_xs().text_color(rgb(p.faint)).child(when))
                        .child(div().w(px(80.)).text_xs().text_color(rgb(p.muted)).child(task.node.clone()))
                        .child(div().flex_1().min_w_0().truncate().text_sm().child(task.label()))
                        .child(div().w(px(110.)).truncate().text_xs().text_color(rgb(p.faint)).child(task.user.clone()))
                        .child(div().w(px(50.)).text_xs().text_color(rgb(p.faint)).child(dur))
                        .child(div().w(px(90.)).truncate().text_xs().text_color(rgb(if task.ok() { p.faint } else { p.danger })).child(task.status.clone()))
                        .on_click(cx.listener(move |this, _, _, cx| this.open_pve_task_log(id, task2.clone(), cx))),
                );
            }
            div().id("pve-task-list").h(px(420.)).overflow_y_scrollbar().child(list).into_any_element()
        };
        Some(back.child(
            card.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(header_row(IconName::ListChecks, "Tareas recientes", &title, p))
                    .child(div().flex_1())
                    .child(icon_btn_sm("pve-tasks-ref", IconName::RefreshCw, "Actualizar", false, p).on_click(cx.listener(move |this, _, _, cx| this.open_pve_tasks(id, cx))))
                    .child(icon_btn_sm("pve-tasks-x", IconName::X, "Cerrar", false, p).on_click(cx.listener(|this, _, _, cx| {
                        this.pve.tasks = None;
                        cx.notify();
                    }))),
            )
            .child(body),
        ))
    }

    fn render_pve_install(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let v = self.pve.install.as_ref()?;
        let id = v.entry;
        let inv = self.pve_inv(id)?;
        let agents = self.pve.state.get(&id).and_then(|s| s.agents.clone()).unwrap_or_default();
        let running = v.progress.values().any(|s| *s == InstallState::Running);
        let started = !v.progress.is_empty();
        let (back, card) = self.modal("pve-install", 520., p, cx, |this| {
            if !this.pve.install.as_ref().is_some_and(|v| v.progress.values().any(|s| *s == InstallState::Running)) {
                this.pve.install = None;
            }
        });
        let mut list = div().flex().flex_col().gap(px(4.));
        for n in &inv.nodes {
            let name = n.name.clone();
            let has = agents.get(&name).copied().unwrap_or(false);
            let sel = v.selected.contains(&name);
            let st = v.progress.get(&name).cloned();
            let n2 = name.clone();
            let can = n.online && !started;
            let right: AnyElement = match st {
                Some(InstallState::Running) => div().text_xs().text_color(rgb(p.accent)).child("Instalando…").into_any_element(),
                Some(InstallState::Done(code)) => div().text_xs().text_color(rgb(p.success)).child(format!("Listo · ID {code}")).into_any_element(),
                Some(InstallState::Failed(e)) => div().max_w(px(220.)).truncate().text_xs().text_color(rgb(p.danger)).child(e).into_any_element(),
                Some(InstallState::Pending) | None => div()
                    .text_xs()
                    .text_color(rgb(p.faint))
                    .child(if !n.online { "fuera de línea" } else if has { "ya tiene el agente" } else { "" })
                    .into_any_element(),
            };
            list = list.child(
                div()
                    .id(SharedString::from(format!("pve-inst-{name}")))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .p(px(10.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(if sel { PVE_COLOR } else { p.border }))
                    .when(can, |d| d.cursor_pointer().hover(|s| s.bg(rgb(p.raised))))
                    .when(!n.online, |d| d.opacity(0.5))
                    .child(Icon::new(if sel { IconName::SquareCheck } else { IconName::Square }).size(px(16.)).text_color(rgb(if sel { PVE_COLOR } else { p.faint })))
                    .child(Icon::new(IconName::HardDrive).size(px(15.)).text_color(rgb(p.muted)))
                    .child(div().flex_1().text_sm().font_medium().child(name.clone()))
                    .child(right)
                    .when(can, |d| {
                        d.on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(v) = this.pve.install.as_mut() {
                                if !v.selected.remove(&n2) {
                                    v.selected.insert(n2.clone());
                                }
                            }
                            cx.notify();
                        }))
                    }),
            );
        }
        let n_sel = v.selected.len();
        let note = v.note.clone();
        let checking = v.checking;
        let (cancel, gob, row) = self.buttons(
            "pve-inst-cancel",
            "pve-inst-go",
            if n_sel == 1 { "Instalar en 1 nodo".into() } else { format!("Instalar en {n_sel} nodos") },
            p,
        );
        Some(back.child(
            card.child(header_row(
                IconName::Download,
                "Instalar el agente de AgentDesk",
                &self.cfg.proxmox.iter().find(|e| e.id == id).map(|e| e.title()).unwrap_or_default(),
                p,
            ))
            .child(div().text_sm().text_color(rgb(p.muted)).child(
                "Con el agente en uno o dos nodos entrás al cluster desde afuera de la red (sin VPN) y AgentDesk junta informes y avisos las 24 horas. Dos nodos es mejor, por si uno se cae.",
            ))
            .child(if checking { div().text_xs().text_color(rgb(p.faint)).child("Revisando qué nodos ya lo tienen…") } else { list })
            .when(!note.is_empty(), |c| c.child(div().text_sm().text_color(rgb(p.success)).child(note)))
            .child(div().text_xs().text_color(rgb(p.faint)).child(
                "Se instala con el mismo comando de la página de descargas y una contraseña nueva que queda guardada en esta PC. El equipo queda en tu lista y administrado.",
            ))
            .child(
                row.child((if started { ghost_btn("pve-inst-close", None, "Cerrar", p) } else { cancel }).on_click(cx.listener(|this, _, _, cx| {
                    if !this.pve.install.as_ref().is_some_and(|v| v.progress.values().any(|s| *s == InstallState::Running)) {
                        this.pve.install = None;
                    }
                    cx.notify();
                })))
                .when(!started, |r| {
                    r.child(gob.when(n_sel == 0 || checking || running, |b| b.opacity(0.5)).on_click(cx.listener(move |this, _, _, cx| {
                        if this.pve.install.as_ref().is_some_and(|v| !v.selected.is_empty() && !v.checking) {
                            this.pve_run_install(id, cx);
                        }
                    })))
                }),
            ),
        ))
    }
}
