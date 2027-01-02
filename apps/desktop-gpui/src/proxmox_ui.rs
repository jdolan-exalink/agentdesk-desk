//! Proxmox en la libreta: carpeta «Proxmox» con cada nodo/cluster registrado y, adentro,
//! Nodo › VM / LXC con su estado. Doble clic abre la consola (VM, por VNC) o la terminal
//! (LXC, `pct enter`); el botón derecho enciende, apaga, reinicia o saca un snapshot.

use crate::proxmox::{self, GuestKind, PowerAction, ProxmoxEntry, PveConn, PveGuest, PveInventory, PveRoute, PVE_COLOR};
use crate::add_form::{field, form_card, hint};
use crate::theme::Palette;
use crate::ui::*;
use crate::Client;
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::HashMap;
use std::time::Instant;
use uuid::Uuid;

/// Clave de la carpeta «Proxmox» en `tree_collapsed`.
const FOLDER_KEY: &str = "pve";

/// Estado de un nodo/cluster en pantalla (no se guarda).
#[derive(Default)]
pub struct PveState {
    pub inv: Option<PveInventory>,
    pub loading: bool,
    pub error: Option<String>,
    /// Acción en curso por VMID («Apagando…»).
    pub busy: HashMap<u32, String>,
    pub at: Option<Instant>,
    /// Camino que respondió la última vez (índice en `ProxmoxEntry::routes`).
    pub route_ix: usize,
    /// Nodo → tiene el agente de AgentDesk (se pregunta al abrir «Instalar agente»).
    pub agents: Option<HashMap<String, bool>>,
    /// IPs de las VMs y contenedores encendidos (se leen después de cada actualización).
    pub ips: HashMap<u32, Vec<String>>,
}

#[derive(Clone)]
pub struct PveMenu {
    pub entry: Uuid,
    /// `None`: menú del nodo/cluster.
    pub guest: Option<PveGuest>,
    /// Menú de un nodo del cluster.
    pub node: Option<String>,
    pub pos: Point<Pixels>,
}

/// Formulario, menús y estado de Proxmox dentro de la ventana principal.
pub struct PveUi {
    /// Diálogo: `Some(None)` nuevo, `Some(Some(id))` editar.
    pub edit: Option<Option<Uuid>>,
    pub name_in: Entity<InputState>,
    pub host_in: Entity<InputState>,
    pub port_in: Entity<InputState>,
    pub user_in: Entity<InputState>,
    pub pw_in: Entity<InputState>,
    pub devpw_in: Entity<InputState>,
    pub snap_in: Entity<InputState>,
    pub via_agent: bool,
    pub agent_device: Option<Uuid>,
    pub status: String,
    pub state: HashMap<Uuid, PveState>,
    pub menu: Option<PveMenu>,
    /// Pedir nombre de snapshot.
    pub snap: Option<(Uuid, PveGuest)>,
    /// Confirmar una acción que corta (apagar, detener, reiniciar).
    pub confirm: Option<(Uuid, PveGuest, PowerAction)>,
    pub selected: Option<(Uuid, u32)>,
    /// VM a abrir cuando termine de leerse su cluster (desde «Recientes»).
    pub pending_open: Option<(Uuid, u32)>,
    /// Elegir a qué nodo migrar.
    pub migrate: Option<(Uuid, PveGuest)>,
    /// Clonar o crear desde plantilla.
    pub clone: Option<(Uuid, PveGuest)>,
    pub clone_name_in: Entity<InputState>,
    pub clone_id_in: Entity<InputState>,
    /// ID libre que sugiere Proxmox para el clon.
    pub clone_nextid: Option<String>,
    /// Confirmar «Actualizar»: `None` = todo el cluster de a un nodo; `Some(nodo)` = un nodo.
    pub update_confirm: Option<(Uuid, Option<String>)>,
    /// Confirmar reiniciar/apagar un nodo.
    pub node_confirm: Option<(Uuid, String, &'static str)>,
    /// Tareas recientes del cluster (y el registro de la elegida).
    pub tasks: Option<crate::proxmox_tools::TasksView>,
    /// Instalar el agente en nodos.
    pub install: Option<crate::proxmox_tools::InstallView>,
    /// Informes › Proxmox.
    pub rep: crate::proxmox_reports::PveReports,
}

impl PveUi {
    pub fn new(window: &mut Window, cx: &mut Context<Client>) -> Self {
        let mk = |window: &mut Window, cx: &mut Context<Client>, ph: &'static str, mask: bool| {
            cx.new(|cx| {
                let st = InputState::new(window, cx).placeholder(ph);
                if mask { st.masked(true) } else { st }
            })
        };
        Self {
            edit: None,
            name_in: mk(window, cx, "Ej.: Proxmox oficina", false),
            host_in: mk(window, cx, "", false),
            port_in: mk(window, cx, "22", false),
            user_in: mk(window, cx, "root", false),
            pw_in: mk(window, cx, "", true),
            devpw_in: mk(window, cx, "", true),
            snap_in: mk(window, cx, "Nombre del snapshot", false),
            via_agent: true,
            agent_device: None,
            status: String::new(),
            state: HashMap::new(),
            menu: None,
            snap: None,
            confirm: None,
            selected: None,
            pending_open: None,
            migrate: None,
            clone: None,
            clone_name_in: mk(window, cx, "Nombre (letras, números y -)", false),
            clone_id_in: mk(window, cx, "ID nuevo", false),
            clone_nextid: None,
            update_confirm: None,
            node_confirm: None,
            tasks: None,
            install: None,
            rep: Default::default(),
        }
    }
}

pub(crate) fn set(input: &Entity<InputState>, v: String, window: &mut Window, cx: &mut Context<Client>) {
    input.update(cx, |st, cx| st.set_value(v, window, cx));
}

impl Client {
    // ---------------------------------------------------------------- registro

    pub fn open_pve_dialog(&mut self, id: Option<Uuid>, window: &mut Window, cx: &mut Context<Self>) {
        self.add_hub = None;
        self.plus_menu_open = false;
        self.pve.menu = None;
        let e = id.and_then(|id| self.cfg.proxmox.iter().find(|e| e.id == id).cloned());
        let has_pw = e.as_ref().is_some_and(|e| self.cfg.device_passwords.contains_key(&e.secret_key()));
        let (host, port, agent) = match e.as_ref().map(|e| e.route.clone()) {
            Some(PveRoute::Direct { host, port }) => (host, port.to_string(), None),
            Some(PveRoute::Agent { device_id }) => (String::new(), "22".into(), Some(device_id)),
            None => (String::new(), "22".into(), None),
        };
        // Sin agentes Linux en la libreta, por defecto SSH directo.
        let any_agent = self.pve_agent_devices().next().is_some();
        self.pve.via_agent = agent.is_some() || (e.is_none() && any_agent);
        self.pve.agent_device = agent.or_else(|| self.pve_agent_devices().next().map(|d| d.id));
        set(&self.pve.name_in.clone(), e.as_ref().map(|e| e.name.clone()).unwrap_or_default(), window, cx);
        set(&self.pve.host_in.clone(), host, window, cx);
        set(&self.pve.port_in.clone(), port, window, cx);
        set(&self.pve.user_in.clone(), e.as_ref().map(|e| e.user.clone()).unwrap_or_else(|| "root".into()), window, cx);
        set(&self.pve.pw_in.clone(), String::new(), window, cx);
        set(&self.pve.devpw_in.clone(), String::new(), window, cx);
        self.pve.pw_in.update(cx, |st, cx| {
            st.set_placeholder(
                if has_pw { "●●●●●●●●  guardada · escribí otra para cambiarla" } else { "" },
                window,
                cx,
            )
        });
        self.pve.status.clear();
        self.pve.edit = Some(id);
        cx.notify();
    }

    /// Equipos con el agente Linux (candidatos a nodo de Proxmox).
    fn pve_agent_devices(&self) -> impl Iterator<Item = &agentdesk_protocol::DeviceDto> {
        self.devices
            .iter()
            .filter(|d| crate::client_type::ClientType::of_device(d) == crate::client_type::ClientType::LinuxAgent)
    }

    fn pve_device_label(&self, id: Uuid) -> String {
        self.agenda
            .iter()
            .find(|a| a.device_id == Some(id))
            .map(|a| a.alias.clone())
            .filter(|s| !s.is_empty())
            .or_else(|| self.devices.iter().find(|d| d.id == id).map(|d| d.hostname.clone()))
            .unwrap_or_else(|| "equipo".into())
    }

    pub(crate) fn save_pve(&mut self, connect: bool, cx: &mut Context<Self>) {
        let Some(id) = self.pve.edit else { return };
        let user = self.pve.user_in.read(cx).value().trim().to_string();
        let user = if user.is_empty() { "root".to_string() } else { user };
        if !crate::ssh::valid_ssh_user(&user) {
            self.pve.status = "Usuario inválido.".into();
            cx.notify();
            return;
        }
        let route = if self.pve.via_agent {
            let Some(device_id) = self.pve.agent_device else {
                self.pve.status = "Elegí el nodo que tiene el agente de AgentDesk.".into();
                cx.notify();
                return;
            };
            PveRoute::Agent { device_id }
        } else {
            let host = self.pve.host_in.read(cx).value().trim().trim_start_matches("ssh://").to_string();
            let port_txt = self.pve.port_in.read(cx).value().trim().to_string();
            let port: u16 = if port_txt.is_empty() { 22 } else { port_txt.parse().unwrap_or(0) };
            if host.is_empty() || host.contains(char::is_whitespace) || host.contains('/') || host.contains('@') {
                self.pve.status = "Escribí la IP o el nombre de un nodo.".into();
                cx.notify();
                return;
            }
            if port == 0 {
                self.pve.status = "Puerto inválido.".into();
                cx.notify();
                return;
            }
            PveRoute::Direct { host, port }
        };
        let id = id.unwrap_or_else(Uuid::new_v4);
        let alt = self.cfg.proxmox.iter().find(|e| e.id == id).map(|e| e.alt.clone()).unwrap_or_default();
        let entry = ProxmoxEntry { id, name: self.pve.name_in.read(cx).value().trim().to_string(), route, user, alt };
        if let Some(e) = self.cfg.proxmox.iter_mut().find(|e| e.id == id) {
            if e.route != entry.route {
                self.pve.state.remove(&id);
            }
            *e = entry.clone();
        } else {
            self.cfg.proxmox.push(entry.clone());
        }
        let pw = self.pve.pw_in.read(cx).value().to_string();
        if !pw.is_empty() {
            self.cfg.set_secret(&entry.secret_key(), Some(&pw));
        }
        if let PveRoute::Agent { device_id } = entry.route {
            let dpw = self.pve.devpw_in.read(cx).value().to_string();
            if !dpw.is_empty() {
                self.cfg.set_device_password(device_id, Some(&dpw));
            }
        }
        self.cfg.tree_collapsed.retain(|k| k != FOLDER_KEY && *k != format!("pve-{id}"));
        let _ = self.cfg.save(&self.config_path);
        self.pve.edit = None;
        self.pve.status.clear();
        if connect {
            self.refresh_pve(id, cx);
        }
        cx.notify();
    }

    pub fn delete_pve(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if let Some(e) = self.cfg.proxmox.iter().find(|e| e.id == id).cloned() {
            self.cfg.set_secret(&e.secret_key(), None);
        }
        self.cfg.proxmox.retain(|e| e.id != id);
        self.cfg.pve_pins.retain(|x| x.entry != id);
        self.pve.state.remove(&id);
        let _ = self.cfg.save(&self.config_path);
        self.pve.edit = None;
        self.pve.menu = None;
        cx.notify();
    }

    // ---------------------------------------------------------------- acciones

    /// La entrada yendo por el camino que respondió la última vez.
    pub(crate) fn pve_entry_now(&self, id: Uuid) -> Option<ProxmoxEntry> {
        let e = self.cfg.proxmox.iter().find(|e| e.id == id)?;
        let routes = e.routes();
        let ix = self.pve.state.get(&id).map(|s| s.route_ix).unwrap_or(0).min(routes.len() - 1);
        Some(e.via(&routes[ix]))
    }

    pub(crate) fn pve_conn(&self, e: &ProxmoxEntry, cx: &App) -> PveConn {
        let quick = self.cfg.proxmox.iter().find(|x| x.id == e.id).is_some_and(|x| !x.alt.is_empty());
        PveConn {
            quick,
            entry: e.clone(),
            password: self.cfg.secret(&e.secret_key()),
            known_fingerprint: crate::ssh::known_fingerprint(&e.fingerprint_key()),
            server_url: self.base_url(cx),
            auth_token: self.auth.as_ref().map(|a| a.token.clone()).unwrap_or_default(),
            device_password: match e.route {
                PveRoute::Agent { device_id } => self.cfg.device_password(device_id),
                PveRoute::Direct { .. } => None,
            },
        }
    }

    /// Corre `job` con una sesión SSH al nodo (en el runtime de tokio) y vuelve con el
    /// resultado a la ventana.
    pub(crate) fn pve_job<T, F, Fut>(
        &mut self,
        id: Uuid,
        job: F,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Client, Result<T, String>, &mut Context<Client>) + 'static,
    ) where
        T: Send + 'static,
        F: FnOnce(std::sync::Arc<proxmox::PveSession>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<T, String>> + Send + 'static,
    {
        let Some(e) = self.cfg.proxmox.iter().find(|e| e.id == id).cloned() else { return };
        // Se prueba primero el camino que anduvo la última vez y después los otros.
        let routes = e.routes();
        let first = self.pve.state.get(&id).map(|s| s.route_ix).unwrap_or(0).min(routes.len() - 1);
        let order: Vec<usize> = std::iter::once(first).chain((0..routes.len()).filter(|i| *i != first)).collect();
        let conns: Vec<(usize, PveConn, String)> = order
            .into_iter()
            .map(|i| {
                let ei = e.via(&routes[i]);
                (i, self.pve_conn(&ei, cx), ei.fingerprint_key())
            })
            .collect();
        let task = crate::host::runtime().spawn(async move {
            let mut last_err = String::new();
            let mut session = None;
            for (i, conn, fp_key) in conns {
                match proxmox::connect(&conn, |fp| crate::ssh::remember_fingerprint(&fp_key, &fp)).await {
                    Ok(s) => {
                        session = Some((i, s));
                        break;
                    }
                    Err(e) => last_err = e,
                }
            }
            let Some((i, s)) = session else { return (None, Err(last_err)) };
            let s = std::sync::Arc::new(s);
            let r = job(s.clone()).await;
            if let Ok(s) = std::sync::Arc::try_unwrap(s) {
                s.close().await;
            }
            (Some(i), r)
        });
        cx.spawn(async move |this, cx| {
            let (ix, r) = task.await.unwrap_or_else(|e| (None, Err(e.to_string())));
            let _ = this.update(cx, |this, cx| {
                if let Some(i) = ix {
                    this.pve.state.entry(id).or_default().route_ix = i;
                }
                done(this, r, cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn refresh_pve(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let st = self.pve.state.entry(id).or_default();
        if st.loading {
            return;
        }
        st.loading = true;
        st.error = None;
        cx.notify();
        self.pve_job(
            id,
            |s| async move { proxmox::parse_inventory(&s.run(&proxmox::inventory_cmd()).await?) },
            cx,
            move |this, r, cx| {
                let st = this.pve.state.entry(id).or_default();
                st.loading = false;
                st.at = Some(Instant::now());
                match r {
                    Ok(inv) => {
                        st.inv = Some(inv);
                        st.error = None;
                        this.sync_pve_pins(id);
                        this.refresh_pve_ips(id, cx);
                        if let Some((e, v)) = this.pve.pending_open.take_if(|(e, _)| *e == id) {
                            this.pve_open(e, v, cx);
                        }
                    }
                    Err(e) => st.error = Some(e),
                }
            },
        );
    }

    /// Lee las IPs de todas las VMs/LXC encendidas y las muestra en la lista.
    pub(crate) fn refresh_pve_ips(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let Some(cmd) = self.pve.state.get(&id).and_then(|s| s.inv.as_ref()).and_then(proxmox::all_guest_ips_cmd) else { return };
        self.pve_job(
            id,
            move |s| async move {
                let cmd = s.wrap(&format!("sh -c {}", proxmox::shell_quote(&cmd)));
                s.exec(&cmd, std::time::Duration::from_secs(40)).await.map(|(o, _, _)| o)
            },
            cx,
            move |this, r, _| {
                if let Ok(out) = r {
                    this.pve.state.entry(id).or_default().ips = proxmox::parse_all_guest_ips(&out);
                }
            },
        );
    }

    fn pve_power(&mut self, id: Uuid, g: PveGuest, a: PowerAction, cx: &mut Context<Self>) {
        let Some(cmd) = proxmox::power_cmd(&g, a) else { return };
        self.pve.state.entry(id).or_default().busy.insert(g.vmid, format!("{}…", a.doing()));
        let vmid = g.vmid;
        let name = format!("{} {}", g.kind.label(), g.vmid);
        self.pve_job(
            id,
            move |s| async move { s.run(&cmd).await },
            cx,
            move |this, r, cx| {
                this.pve.state.entry(id).or_default().busy.remove(&vmid);
                this.connect_status = match r {
                    Ok(_) => format!("{name}: {} pedido a Proxmox", a.label().to_lowercase()),
                    Err(e) => format!("{name}: no se pudo {} — {e}", a.label().to_lowercase()),
                };
                // Proxmox tarda unos segundos en cambiar el estado: se vuelve a leer.
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_secs(3)).await;
                    let _ = this.update(cx, |this, cx| this.refresh_pve(id, cx));
                })
                .detach();
            },
        );
    }

    fn pve_snapshot(&mut self, id: Uuid, g: PveGuest, snap: String, cx: &mut Context<Self>) {
        let Some(cmd) = proxmox::snapshot_cmd(&g, &snap) else {
            self.connect_status = "Nombre de snapshot inválido: letras, números, - y _, empezando con una letra.".into();
            cx.notify();
            return;
        };
        self.pve.state.entry(id).or_default().busy.insert(g.vmid, "Snapshot…".into());
        let vmid = g.vmid;
        self.pve_job(
            id,
            move |s| async move { s.run(&cmd).await },
            cx,
            move |this, r, _| {
                this.pve.state.entry(id).or_default().busy.remove(&vmid);
                this.connect_status = match r {
                    Ok(_) => format!("Snapshot «{snap}» de {vmid} pedido (Proxmox lo hace en segundo plano)"),
                    Err(e) => format!("No se pudo sacar el snapshot de {vmid}: {e}"),
                };
            },
        );
    }

    fn pve_copy_ip(&mut self, id: Uuid, g: PveGuest, cx: &mut Context<Self>) {
        let Some(cmd) = proxmox::guest_ip_cmd(&g) else { return };
        let vmid = g.vmid;
        let is_vm = g.kind == GuestKind::Vm;
        self.pve_job(
            id,
            move |s| async move { s.run(&cmd).await },
            cx,
            move |this, r, cx| {
                let ips = r.as_deref().map(proxmox::parse_guest_ips).unwrap_or_default();
                this.connect_status = if let Some(ip) = ips.first() {
                    cx.write_to_clipboard(ClipboardItem::new_string(ip.clone()));
                    format!("IP de {vmid} copiada: {}", ips.join(", "))
                } else if is_vm {
                    format!("{vmid}: no se pudo leer la IP (¿tiene el qemu-guest-agent instalado y prendido?)")
                } else {
                    format!("{vmid}: el contenedor no informa IP (¿está encendido?)")
                };
            },
        );
    }

    pub(crate) fn pve_find(&self, id: Uuid, vmid: u32) -> Option<(ProxmoxEntry, PveInventory, PveGuest)> {
        let e = self.cfg.proxmox.iter().find(|e| e.id == id)?.clone();
        let inv = self.pve.state.get(&id)?.inv.clone()?;
        let g = inv.guests.iter().find(|g| g.vmid == vmid)?.clone();
        Some((e, inv, g))
    }

    /// Anota la VM/contenedor en «Recientes».
    fn remember_recent_pve(&mut self, id: Uuid, g: &PveGuest) {
        let label = if g.name.is_empty() { format!("{} {}", g.kind.label(), g.vmid) } else { g.name.clone() };
        self.remember_recent(crate::config::RecentTarget::Pve { entry: id, vmid: g.vmid }, label);
    }

    /// Doble clic: consola de la VM o terminal del contenedor. Si el cluster todavía no se
    /// leyó (desde «Recientes»), se lee y se abre al terminar.
    pub(crate) fn pve_open(&mut self, id: Uuid, vmid: u32, cx: &mut Context<Self>) {
        let Some((_, _, g)) = self.pve_find(id, vmid) else {
            if self.cfg.proxmox.iter().any(|e| e.id == id) && self.pve.state.get(&id).is_none_or(|s| s.inv.is_none()) {
                self.pve.pending_open = Some((id, vmid));
                self.connect_status = "Leyendo el Proxmox…".into();
                self.refresh_pve(id, cx);
                cx.notify();
            }
            return;
        };
        if !g.running() {
            self.connect_status = format!("{} {} está apagada: clic derecho › Encender", g.kind.label(), g.vmid);
            cx.notify();
            return;
        }
        match g.kind {
            GuestKind::Vm => self.open_pve_console(id, vmid, cx),
            GuestKind::Lxc => self.open_pve_terminal(id, vmid, cx),
        }
    }

    pub fn open_pve_console(&mut self, id: Uuid, vmid: u32, cx: &mut Context<Self>) {
        if !self.ensure_logged_in_for_outgoing(cx) {
            return;
        }
        let Some((_, inv, g)) = self.pve_find(id, vmid) else { return };
        let Some(e) = self.pve_entry_now(id) else { return };
        self.remember_recent_pve(id, &g);
        let conn = self.pve_conn(&e, cx);
        let title = if g.name.is_empty() { format!("{} {}", g.kind.label(), g.vmid) } else { format!("{} · {}", g.vmid, g.name) };
        let (host, port) = match &e.route {
            PveRoute::Direct { host, port } => (host.clone(), *port),
            PveRoute::Agent { device_id } => (self.pve_device_label(*device_id), 22),
        };
        let launch = crate::rdp_view::RdpLaunch {
            entry_id: e.id,
            title,
            host,
            port,
            user: e.user.clone(),
            password: None,
            known_fingerprint: None,
            fullscreen: false,
            clipboard: false,
            shared_folder: None,
            dark: self.dark,
            save_tx: self.direct_rdp_save_tx.clone(),
            vnc: Some(crate::vnc_engine::VncParams { conn, inventory: inv, guest: g, traffic: Default::default() }),
        };
        self.open_rdp_tab(launch, cx);
    }

    pub fn open_pve_terminal(&mut self, id: Uuid, vmid: u32, cx: &mut Context<Self>) {
        if !self.ensure_logged_in_for_outgoing(cx) {
            return;
        }
        let Some((e, inv, g)) = self.pve_find(id, vmid) else { return };
        let Some(command) = proxmox::terminal_cmd(&inv, &e.user, &g) else { return };
        let title = if g.name.is_empty() { format!("{} {}", g.kind.label(), g.vmid) } else { g.name.clone() };
        self.remember_recent_pve(id, &g);
        self.open_pve_shell(id, title.clone(), format!("{title} · {}", g.vmid), Some(command), None, false, Some(g.vmid), cx);
    }

    /// Abre una pestaña de terminal en el cluster por el camino que anda: `command` = lo que
    /// corre (None = shell del nodo de entrada); `sftp` = cómo se abren sus archivos.
    pub(crate) fn open_pve_shell(
        &mut self,
        id: Uuid,
        title: String,
        tab_label: String,
        command: Option<String>,
        sftp: Option<String>,
        open_files: bool,
        guest: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        if !self.ensure_logged_in_for_outgoing(cx) {
            return;
        }
        let Some(e) = self.pve_entry_now(id) else { return };
        let conn = self.pve_conn(&e, cx);
        let key = e.fingerprint_key();
        let tx = self.direct_ssh_save_tx.clone();
        let skey = e.secret_key();
        let on_ok: std::sync::Arc<dyn Fn(String, String) + Send + Sync> =
            std::sync::Arc::new(move |u: String, pw: String| {
                let _ = tx.send((skey.clone(), u, pw));
            });
        let (device_id, direct_addr) = match &e.route {
            PveRoute::Agent { device_id } => (*device_id, None),
            PveRoute::Direct { host, port } => (
                e.id,
                Some(if host.contains(':') && !host.starts_with('[') { format!("[{host}]:{port}") } else { format!("{host}:{port}") }),
            ),
        };
        let launch = crate::ssh_term::SshLaunch {
            device_id,
            hostname: title.clone(),
            tab_label,
            public_code: key.clone(),
            user: e.user.clone(),
            device_password: conn.device_password.clone(),
            save_device_password: false,
            server_url: conn.server_url.clone(),
            auth_token: conn.auth_token.clone(),
            dark: self.dark,
            known_fingerprint: conn.known_fingerprint.clone(),
            on_fingerprint: std::sync::Arc::new(|code: String, fp: String| crate::ssh::remember_fingerprint(&code, &fp)),
            remember: conn.password.is_none(),
            password: conn.password.clone(),
            on_password_ok: Some(on_ok),
            direct_addr,
            persist_key: None,
            persist: Default::default(),
            client: Some(cx.entity().downgrade()),
            initial_services: Vec::new(),
            open_files,
            command,
            sftp_command: sftp,
            pve_guest: guest.map(|v| (id, v)),
        };
        self.open_ssh_tab(launch, cx);
    }

    pub(crate) fn pve_open_web(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let Some(e) = self.pve_entry_now(id) else { return };
        match e.route {
            PveRoute::Direct { host, .. } => {
                let h = if host.contains(':') && !host.starts_with('[') { format!("[{host}]") } else { host };
                cx.open_url(&format!("https://{h}:8006/"));
            }
            PveRoute::Agent { .. } => {
                self.pve_open_web_via(id, cx);
            }
        }
    }

    // ---------------------------------------------------------------- árbol

    /// Carpeta «Proxmox» de la libreta (vista árbol).
    pub fn render_pve_tree(&mut self, q: &str, reserve: f32, p: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out: Vec<AnyElement> = Vec::new();
        let entries = self.cfg.proxmox.clone();
        let matches = |g: &PveGuest| {
            q.is_empty()
                || g.name.to_lowercase().contains(q)
                || g.vmid.to_string().contains(q)
                || g.tags.iter().any(|t| t.to_lowercase().contains(q))
        };
        if !q.is_empty() && !"proxmox".contains(q) {
            let any = entries.iter().any(|e| {
                e.title().to_lowercase().contains(q)
                    || self.pve.state.get(&e.id).and_then(|s| s.inv.as_ref()).is_some_and(|i| i.guests.iter().any(matches))
            });
            if !any {
                return out;
            }
        }
        let collapsed = q.is_empty() && self.cfg.tree_collapsed.iter().any(|k| k == FOLDER_KEY);
        out.push(
            div()
                .id("tree-g-pve")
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
                .child(Icon::new(if collapsed { IconName::ChevronRight } else { IconName::ChevronDown }).size(px(14.)).text_color(rgb(p.faint)))
                .child(Icon::new(IconName::Server).size(px(18.)).text_color(rgb(PVE_COLOR)))
                .child(div().text_sm().font_semibold().child("Proxmox"))
                .child(
                    icon_btn_sm("tree-pve-add", IconName::Plus, "Registrar un nodo o cluster de Proxmox", false, p).on_click(cx.listener(
                        |this, _, window, cx| {
                            cx.stop_propagation();
                            this.open_pve_dialog(None, window, cx);
                        },
                    )),
                )
                .child(div().flex_1())
                .child(div().text_xs().text_color(rgb(p.faint)).child(entries.len().to_string()))
                // Soltar acá una VM o contenedor lo saca de la carpeta donde estaba.
                .border_1()
                .border_color(transparent_black())
                .drag_over::<crate::proxmox_pins::PveDrag>(move |s, _, _, _| s.bg(rgb(p.active)).border_color(rgb(PVE_COLOR)))
                .on_drop(cx.listener(|this, d: &crate::proxmox_pins::PveDrag, _, cx| {
                    this.move_pve_to_group(d.entry, d.vmid, None, cx);
                }))
                .on_click(cx.listener(|this, _, _, cx| {
                    toggle_key(this, FOLDER_KEY.to_string());
                    cx.notify();
                }))
                .into_any_element(),
        );
        if collapsed {
            return out;
        }
        if entries.is_empty() {
            out.push(
                div()
                    .pl(px(70.))
                    .py(px(6.))
                    .text_xs()
                    .text_color(rgb(p.faint))
                    .child("Nodos o clusters de Proxmox: + para registrar uno (por el agente o por SSH)")
                    .into_any_element(),
            );
            return out;
        }
        for e in entries {
            let id = e.id;
            let ekey = format!("pve-{id}");
            let open = !q.is_empty() || !self.cfg.tree_collapsed.contains(&ekey);
            let st = self.pve.state.get(&id);
            let loading = st.is_some_and(|s| s.loading);
            let error = st.and_then(|s| s.error.clone());
            let inv = st.and_then(|s| s.inv.clone());
            let sub = match (&inv, &e.route) {
                (Some(i), _) => {
                    let vms = i.guests.iter().filter(|g| g.kind == GuestKind::Vm).count();
                    let cts = i.guests.len() - vms;
                    let on = i.guests.iter().filter(|g| g.running()).count();
                    format!(
                        "{}{} nodo(s) · {vms} VM · {cts} LXC · {on} encendidas",
                        if i.cluster.is_empty() { String::new() } else { format!("cluster {} · ", i.cluster) },
                        i.nodes.len()
                    )
                }
                (None, PveRoute::Direct { host, port }) => format!("{}@{host}:{port} · SSH directo", e.user),
                (None, PveRoute::Agent { device_id }) => format!("{} · por el agente", self.pve_device_label(*device_id)),
            };
            let ek = ekey.clone();
            out.push(
                div()
                    .id(SharedString::from(format!("tree-pve-{id}")))
                    .group(SharedString::from(format!("pve-row-{id}")))
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .h(px(44.))
                    .pl(px(44.))
                    .pr(px(8. + reserve))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(p.raised)))
                    .child(Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight }).size(px(13.)).text_color(rgb(p.faint)))
                    .child(Icon::new(IconName::Server).size(px(16.)).text_color(rgb(PVE_COLOR)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_sm().font_medium().truncate().child(e.title()))
                            .child(div().text_xs().text_color(rgb(if error.is_some() { p.danger } else { p.faint })).truncate().child(
                                if loading {
                                    "Leyendo el cluster…".to_string()
                                } else {
                                    error.clone().unwrap_or(sub)
                                },
                            )),
                    )
                    .child(
                        icon_btn_sm(SharedString::from(format!("tree-pve-ref-{id}")), IconName::RefreshCw, "Actualizar", loading, p)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.refresh_pve(id, cx);
                            })),
                    )
                    .child(
                        icon_btn_sm(SharedString::from(format!("tree-pve-ed-{id}")), IconName::Settings2, "Editar", false, p).on_click(
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.open_pve_dialog(Some(id), window, cx);
                            }),
                        ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let was_closed = this.cfg.tree_collapsed.contains(&ek);
                        toggle_key(this, ek.clone());
                        if was_closed && this.pve.state.get(&id).is_none_or(|s| s.inv.is_none()) {
                            this.refresh_pve(id, cx);
                        }
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            this.pve.menu = Some(PveMenu { entry: id, guest: None, node: None, pos: ev.position });
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
            );
            if !open {
                continue;
            }
            // Primera vez que se ve abierto: se lee.
            if st.is_none() {
                self.refresh_pve(id, cx);
            }
            let Some(inv) = inv else { continue };
            let busy = self.pve.state.get(&id).map(|s| s.busy.clone()).unwrap_or_default();
            for node in &inv.nodes {
                let guests: Vec<PveGuest> = inv.guests.iter().filter(|g| g.node == node.name && matches(g)).cloned().collect();
                if !q.is_empty() && guests.is_empty() {
                    continue;
                }
                let nkey = format!("pve-{id}-{}", node.name);
                let nopen = !q.is_empty() || !self.cfg.tree_collapsed.contains(&nkey);
                let nk = nkey.clone();
                let mem = if node.maxmem > 0 {
                    format!(
                        " · CPU {:.0}% · RAM {} / {}",
                        node.cpu * 100.,
                        proxmox::human_bytes(node.mem),
                        proxmox::human_bytes(node.maxmem)
                    )
                } else {
                    String::new()
                };
                out.push(
                    div()
                        .id(SharedString::from(format!("tree-pve-n-{id}-{}", node.name)))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .h(px(32.))
                        .pl(px(66.))
                        .pr(px(8. + reserve))
                        .rounded(px(8.))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(p.raised)))
                        .child(Icon::new(if nopen { IconName::ChevronDown } else { IconName::ChevronRight }).size(px(12.)).text_color(rgb(p.faint)))
                        .child(dot(if node.online { p.success } else { p.danger }))
                        .child(Icon::new(IconName::HardDrive).size(px(14.)).text_color(rgb(p.muted)))
                        .child(div().text_sm().font_medium().child(node.name.clone()))
                        .when(node.name == inv.local_node, |d| d.child(tag("entrada", p)))
                        .child(div().flex_1().min_w_0().truncate().text_xs().text_color(rgb(p.faint)).child({
                            let vms = guests.iter().filter(|g| g.kind == GuestKind::Vm && !g.template).count();
                            let cts = guests.iter().filter(|g| g.kind == GuestKind::Lxc && !g.template).count();
                            let mut parts = Vec::new();
                            if vms > 0 {
                                parts.push(format!("{vms} VM"));
                            }
                            if cts > 0 {
                                parts.push(format!("{cts} LXC"));
                            }
                            if parts.is_empty() {
                                parts.push("sin VMs ni contenedores".into());
                            }
                            format!("{}{mem}", parts.join(" · "))
                        }))
                        .child(
                            div()
                                .flex()
                                .gap(px(2.))
                                .child(
                                    icon_btn_sm(SharedString::from(format!("pve-nt-{id}-{}", node.name)), IconName::SquareTerminal, "Terminal del nodo", false, p)
                                        .on_click({
                                            let nn = node.name.clone();
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.open_pve_node_terminal(id, nn.clone(), false, cx);
                                            })
                                        }),
                                )
                                .child(
                                    icon_btn_sm(SharedString::from(format!("pve-nf-{id}-{}", node.name)), IconName::FolderUp, "Archivos del nodo", false, p)
                                        .on_click({
                                            let nn = node.name.clone();
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.open_pve_node_terminal(id, nn.clone(), true, cx);
                                            })
                                        }),
                                ),
                        )
                        .on_click({
                            let nn = node.name.clone();
                            cx.listener(move |this, ev: &ClickEvent, _, cx| {
                                if ev.click_count() >= 2 {
                                    this.open_pve_node_terminal(id, nn.clone(), false, cx);
                                } else {
                                    toggle_key(this, nk.clone());
                                }
                                cx.notify();
                            })
                        })
                        .on_mouse_down(MouseButton::Right, {
                            let nn = node.name.clone();
                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                this.pve.menu = Some(PveMenu { entry: id, guest: None, node: Some(nn.clone()), pos: ev.position });
                                cx.notify();
                            })
                        })
                        .into_any_element(),
                );
                if !nopen {
                    continue;
                }
                for g in guests {
                    out.push(self.pve_guest_row(id, &g, busy.get(&g.vmid).cloned(), "", 90., None, reserve, p, cx).into_any_element());
                }
            }
        }
        out
    }

    /// Fila de una VM o contenedor. `place` distingue la misma fila en «Proxmox», en
    /// «Favoritos» y en las carpetas (los ids de los elementos no se pueden repetir);
    /// `where_tag` muestra el nodo cuando la fila está fuera del árbol del cluster.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn pve_guest_row(
        &mut self,
        id: Uuid,
        g: &PveGuest,
        busy: Option<String>,
        place: &str,
        indent: f32,
        where_tag: Option<String>,
        reserve: f32,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let vmid = g.vmid;
        let sel = self.pve.selected == Some((id, vmid));
        let fav = self.pve_is_favorite(id, vmid);
        let rowg = SharedString::from(format!("pve-g{place}-{id}-{vmid}"));
        let label = if g.name.is_empty() { format!("{} {vmid}", g.kind.label()) } else { g.name.clone() };
        let drag = crate::proxmox_pins::PveDrag { entry: id, vmid, kind: g.kind, label: label.clone(), p };
        let (dot_col, state_txt) = match g.status.as_str() {
            "running" => (p.success, "Encendida"),
            "paused" | "suspended" => (p.warning, "En pausa"),
            "stopped" => (p.faint, "Apagada"),
            _ => (p.faint, "—"),
        };
        let icon = match g.kind {
            GuestKind::Vm => IconName::Monitor,
            GuestKind::Lxc => IconName::Box,
        };
        let usage = if g.running() && g.maxmem > 0 {
            format!("CPU {:.0}% · RAM {} / {}", g.cpu * 100., proxmox::human_bytes(g.mem), proxmox::human_bytes(g.maxmem))
        } else {
            String::new()
        };
        let running = g.running();
        let kind = g.kind;
        // IP a la vista (clic: se copia). Si tiene varias, la primera y el resto en el aviso.
        let ips = if running { self.pve.state.get(&id).and_then(|s| s.ips.get(&vmid).cloned()).unwrap_or_default() } else { Vec::new() };
        let ip_cell = div().w(px(122.)).flex_none().min_w_0().when_some(ips.first().cloned(), |d, ip| {
            let all = ips.join(", ");
            d.child(
                div()
                    .id(SharedString::from(format!("pve-ip{place}-{id}-{vmid}")))
                    .font_family(MONO)
                    .text_xs()
                    .truncate()
                    .text_color(rgb(p.muted))
                    .cursor_pointer()
                    .hover(|s| s.text_color(rgb(p.accent)))
                    .child(if ips.len() > 1 { format!("{ip} +{}", ips.len() - 1) } else { ip.clone() })
                    .tooltip(tip(format!("{all} · clic para copiar")))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        cx.write_to_clipboard(ClipboardItem::new_string(ip.clone()));
                        this.connect_status = format!("IP copiada: {ip}");
                        cx.notify();
                    })),
            )
        });
        div()
            .id(SharedString::from(format!("tree-pve-g{place}-{id}-{vmid}")))
            .group(rowg.clone())
            .flex()
            .items_center()
            .gap(px(9.))
            .h(px(36.))
            .pl(px(indent))
            .pr(px(8. + reserve))
            .rounded(px(8.))
            .cursor_pointer()
            .when(sel, |s| s.bg(rgb(p.active)))
            .when(!sel, |s| s.hover(|s| s.bg(rgb(p.raised))))
            .child(dot(dot_col))
            .child(Icon::new(icon).size(px(15.)).text_color(rgb(if running { PVE_COLOR } else { p.faint })))
            .child(div().w(px(42.)).flex_none().font_family(MONO).text_xs().text_color(rgb(p.muted)).child(vmid.to_string()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().text_sm().truncate().child(label))
                    .when_some(where_tag, |d, w| d.child(tag(w, p)))
                    .when(g.template, |d| d.child(tag("plantilla", p)))
                    .when_some(g.lock.clone(), |d, l| d.child(tag(format!("🔒 {l}"), p)))
                    .children(g.tags.iter().take(3).map(|t| tag(t.clone(), p))),
            )
            .child(ip_cell)
            .child(div().w(px(46.)).flex_none().text_xs().text_color(rgb(p.faint)).child(kind.label()))
            .child(
                div()
                    .w(px(220.))
                    .flex_none()
                    .truncate()
                    .text_xs()
                    .text_color(rgb(if busy.is_some() { p.accent } else { p.faint }))
                    .child(busy.unwrap_or_else(|| if usage.is_empty() { state_txt.to_string() } else { usage })),
            )
            // Estrella: siempre visible si es favorita; si no, aparece al pasar el mouse.
            .child({
                let star = icon_btn_sm(
                    SharedString::from(format!("pve-fav{place}-{id}-{vmid}")),
                    if fav { IconName::StarFill } else { IconName::Star },
                    if fav { "Quitar de Favoritos" } else { "Agregar a Favoritos" },
                    false,
                    p,
                )
                .when(fav, |b| b.text_color(rgb(crate::proxmox_pins::FAV_COLOR)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_pve_favorite(id, vmid, cx);
                }));
                div()
                    .flex_none()
                    .when(!fav && !sel, |x| x.opacity(0.).group_hover(rowg.clone(), |s| s.opacity(1.)))
                    .child(star)
            })
            .child(
                div()
                    .flex()
                    .gap(px(2.))
                    .w(px(64.))
                    .justify_end()
                    .when(!sel, |x| x.opacity(0.).group_hover(rowg, |s| s.opacity(1.)))
                    .when(running, |x| {
                        x.child(
                            icon_btn_sm(
                                SharedString::from(format!("pve-go{place}-{id}-{vmid}")),
                                if kind == GuestKind::Vm { IconName::Monitor } else { IconName::SquareTerminal },
                                if kind == GuestKind::Vm { "Consola" } else { "Terminal" },
                                false,
                                p,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.pve_open(id, vmid, cx);
                            })),
                        )
                    })
                    .when(!running && !g.template, |x| {
                        let g2 = g.clone();
                        x.child(icon_btn_sm(SharedString::from(format!("pve-start{place}-{id}-{vmid}")), IconName::Play, "Encender", false, p).on_click(
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.pve_power(id, g2.clone(), PowerAction::Start, cx);
                            }),
                        ))
                    }),
            )
            .on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()))
            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                this.pve.selected = Some((id, vmid));
                if ev.click_count() >= 2 {
                    this.pve_open(id, vmid, cx);
                }
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Right, {
                let g = g.clone();
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    this.pve.selected = Some((id, vmid));
                    this.pve.menu = Some(PveMenu { entry: id, guest: Some(g.clone()), node: None, pos: ev.position });
                    cx.notify();
                })
            })
    }

    // ---------------------------------------------------------------- ventanas

    /// Diálogo, menú del botón derecho, snapshot y confirmaciones.
    pub fn render_pve_overlays(&mut self, p: Palette, viewport: Size<Pixels>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = Vec::new();
        if let Some(d) = self.render_pve_dialog(p, cx) {
            out.push(d.occlude().into_any_element());
        }
        if let Some(m) = self.render_pve_menu(p, viewport, cx) {
            out.push(m);
        }
        if let Some(d) = self.render_pve_snapshot(p, cx) {
            out.push(d.occlude().into_any_element());
        }
        if let Some(d) = self.render_pve_confirm(p, cx) {
            out.push(d.occlude().into_any_element());
        }
        out.extend(self.render_pve_tool_overlays(p, cx));
        out
    }

    fn render_pve_menu(&mut self, p: Palette, viewport: Size<Pixels>, cx: &mut Context<Self>) -> Option<AnyElement> {
        let m = self.pve.menu.clone()?;
        let id = m.entry;
        if let Some(node) = m.node.clone() {
            return self.render_pve_node_menu(id, node, m.pos, p, viewport, cx);
        }
        let multi = self.pve.state.get(&id).and_then(|s| s.inv.as_ref()).is_some_and(|i| i.nodes.len() > 1);
        let item = |key: String, icon: IconName, label: String, danger: bool| {
            div()
                .id(SharedString::from(key))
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
        let mut list = div().flex().flex_col().gap(px(1.));
        let mut rows = 0usize;
        let title;
        match &m.guest {
            Some(g) => {
                title = format!("{} {} · {}", g.kind.label(), g.vmid, if g.name.is_empty() { "sin nombre" } else { &g.name });
                let vmid = g.vmid;
                // Favoritos y carpeta (solo en esta PC).
                let fav = self.pve_is_favorite(id, vmid);
                list = list.child(
                    item(
                        "pve-m-fav".into(),
                        if fav { IconName::StarOff } else { IconName::Star },
                        if fav { "Quitar de Favoritos".into() } else { "Agregar a Favoritos".into() },
                        false,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pve.menu = None;
                        this.toggle_pve_favorite(id, vmid, cx);
                    })),
                );
                rows += 1;
                if let Some(folder) = self.pve_guest_folder_name(id, vmid) {
                    list = list.child(
                        item("pve-m-unpin".into(), IconName::FolderOutput, format!("Sacar de «{folder}»"), false).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.pve.menu = None;
                                this.move_pve_to_group(id, vmid, None, cx);
                            },
                        )),
                    );
                    rows += 1;
                }
                // Si ya no está en el cluster (o todavía no se leyó), solo eso.
                if self.pve_find(id, vmid).is_some() {
                    if g.running() {
                        if g.kind == GuestKind::Vm {
                            list = list.child(item("pve-m-con".into(), IconName::Monitor, "Consola (pantalla)".into(), false).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.pve.menu = None;
                                    this.open_pve_console(id, vmid, cx);
                                }),
                            ));
                            rows += 1;
                        }
                        // La consola serie de las VMs (`qm terminal`) casi nunca está
                        // configurada: solo los contenedores tienen terminal.
                        if g.kind == GuestKind::Lxc {
                            list = list.child(
                                item("pve-m-term".into(), IconName::SquareTerminal, "Terminal (pct enter)".into(), false).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.pve.menu = None;
                                        this.open_pve_terminal(id, vmid, cx);
                                    }),
                                ),
                            );
                            rows += 1;
                        }
                    }
                    let actions: &[PowerAction] = match g.status.as_str() {
                        "running" => &[PowerAction::Shutdown, PowerAction::Reboot, PowerAction::Suspend, PowerAction::Stop],
                        "paused" | "suspended" => &[PowerAction::Resume, PowerAction::Stop],
                        _ if g.template => &[],
                        _ => &[PowerAction::Start],
                    };
                    for a in actions {
                        let a = *a;
                        if g.kind == GuestKind::Lxc && matches!(a, PowerAction::Suspend | PowerAction::Resume) {
                            continue;
                        }
                        let icon = match a {
                            PowerAction::Start | PowerAction::Resume => IconName::Play,
                            PowerAction::Shutdown => IconName::Power,
                            PowerAction::Reboot => IconName::RotateCcw,
                            PowerAction::Suspend => IconName::Pause,
                            PowerAction::Stop => IconName::CircleStop,
                        };
                        let g2 = g.clone();
                        list = list.child(
                            item(format!("pve-m-{}", a.api()), icon, a.label().into(), a == PowerAction::Stop).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.pve.menu = None;
                                    if matches!(a, PowerAction::Start | PowerAction::Resume) {
                                        this.pve_power(id, g2.clone(), a, cx);
                                    } else {
                                        this.pve.confirm = Some((id, g2.clone(), a));
                                    }
                                    cx.notify();
                                },
                            )),
                        );
                        rows += 1;
                    }
                    let g2 = g.clone();
                    list = list.child(item("pve-m-snap".into(), IconName::Camera, "Sacar snapshot…".into(), false).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.pve.menu = None;
                            let name = proxmox::default_snapshot_name();
                            let inp = this.pve.snap_in.clone();
                            set(&inp, name, window, cx);
                            this.pve.snap = Some((id, g2.clone()));
                            inp.update(cx, |st, cx| st.focus(window, cx));
                            cx.notify();
                        },
                    )));
                    let g3 = g.clone();
                    list = list.child(item("pve-m-ip".into(), IconName::Network, "Copiar IP".into(), false).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.pve.menu = None;
                            this.pve_copy_ip(id, g3.clone(), cx);
                            cx.notify();
                        },
                    )));
                    rows += 2;
                    if g.running() && g.kind == GuestKind::Lxc {
                        list = list.child(item("pve-m-files".into(), IconName::FolderUp, "Archivos".into(), false).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.pve.menu = None;
                                this.open_pve_guest_files(id, vmid, cx);
                            },
                        )));
                        rows += 1;
                    }
                    if g.running() {
                        for (key, icon, label, rdp) in [
                            ("pve-m-rdp", IconName::MonitorSmartphone, "Conectar por RDP (IP de la VM)", true),
                            ("pve-m-ssh", IconName::SquareTerminal, "Conectar por SSH (IP de la VM)", false),
                        ] {
                            list = list.child(item(key.into(), icon, label.into(), false).on_click(cx.listener(move |this, _, _, cx| {
                                this.pve.menu = None;
                                this.pve_connect_guest_ip(id, vmid, rdp, cx);
                            })));
                            rows += 1;
                        }
                    }
                    if multi && !g.template {
                        let g4 = g.clone();
                        list = list.child(item("pve-m-mig".into(), IconName::ArrowLeftRight, "Migrar a otro nodo…".into(), false).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.pve.menu = None;
                                this.pve.migrate = Some((id, g4.clone()));
                                cx.notify();
                            }),
                        ));
                        rows += 1;
                    }
                    let g5 = g.clone();
                    list = list.child(
                        item(
                            "pve-m-clone".into(),
                            IconName::Copy,
                            if g.template { "Crear desde esta plantilla…".into() } else { "Clonar…".into() },
                            false,
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.pve.menu = None;
                            this.open_pve_clone(id, g5.clone(), window, cx);
                        })),
                    );
                    rows += 1;
                }
            }
            None => {
                title = self.cfg.proxmox.iter().find(|e| e.id == id).map(|e| e.title()).unwrap_or_default();
                list = list
                    .child(item("pve-m-ref".into(), IconName::RefreshCw, "Actualizar".into(), false).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.pve.menu = None;
                            this.refresh_pve(id, cx);
                        },
                    )))
                    .child(item("pve-m-web".into(), IconName::Globe, "Abrir panel web".into(), false).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.pve.menu = None;
                            this.pve_open_web(id, cx);
                        },
                    )))
                    .child(item("pve-m-tasks".into(), IconName::ListChecks, "Tareas recientes".into(), false).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.pve.menu = None;
                            this.open_pve_tasks(id, cx);
                        },
                    )))
                    .child(item("pve-m-report".into(), IconName::ChartColumn, "Ver informe".into(), false).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.pve.menu = None;
                            this.open_pve_report(id, cx);
                        },
                    )))
                    .child(item("pve-m-agent".into(), IconName::Download, "Instalar el agente en nodos…".into(), false).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.pve.menu = None;
                            this.open_pve_install(id, cx);
                        }),
                    ))
                    .when(multi, |l| {
                        l.child(item("pve-m-roll".into(), IconName::RefreshCcw, "Actualizar el cluster de a un nodo…".into(), false).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.pve.menu = None;
                                this.pve.update_confirm = Some((id, None));
                                cx.notify();
                            }),
                        ))
                    })
                    .child(item("pve-m-edit".into(), IconName::Pencil, "Editar".into(), false).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.pve.menu = None;
                            this.open_pve_dialog(Some(id), window, cx);
                        },
                    )))
                    .child(item("pve-m-del".into(), IconName::Trash, "Quitar de la libreta".into(), true).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.delete_pve(id, cx);
                        },
                    )));
                rows += 7 + usize::from(multi);
            }
        }
        const W: f32 = 270.;
        let h = 52. + rows as f32 * 31.;
        let (x, y): (f32, f32) = (m.pos.x.into(), m.pos.y.into());
        let (vw, vh): (f32, f32) = (viewport.width.into(), viewport.height.into());
        let left = x.min(vw - W - 8.).max(8.);
        let top = y.min(vh - h - 8.).max(8.);
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.pve.menu = None;
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, _, cx| {
                        this.pve.menu = None;
                        cx.notify();
                    }),
                )
                .child(
                    floating(p)
                        .id("pve-menu")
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
                                .child(Icon::new(IconName::Server).size(px(15.)).text_color(rgb(PVE_COLOR)))
                                .child(div().text_sm().font_semibold().truncate().child(title)),
                        )
                        .child(list),
                )
                .into_any_element(),
        )
    }

    pub(crate) fn modal(&self, id: &'static str, w: f32, p: Palette, cx: &mut Context<Self>, close: fn(&mut Client)) -> (Div, Stateful<Div>) {
        let back = div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x0000009A))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    cx.notify();
                }),
            );
        let card = floating(p)
            .id(id)
            .flex()
            .flex_col()
            .gap(px(12.))
            .w(px(w))
            .max_h(relative(0.9))
            .p(px(20.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        (back, card)
    }

    fn render_pve_snapshot(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let (id, g) = self.pve.snap.clone()?;
        let (back, card) = self.modal("pve-snap", 400., p, cx, |this| this.pve.snap = None);
        let g2 = g.clone();
        let go = cx.listener(move |this, _, _, cx| {
            let name = this.pve.snap_in.read(cx).value().trim().to_string();
            this.pve.snap = None;
            this.pve_snapshot(id, g2.clone(), name, cx);
        });
        Some(
            back.child(
                card.child(header_row(IconName::Camera, "Sacar snapshot", &format!("{} {} · {}", g.kind.label(), g.vmid, g.name), p))
                    .child(Input::new(&self.pve.snap_in).prefix(Icon::new(IconName::Tag).size(px(15.))))
                    .child(div().text_xs().text_color(rgb(p.faint)).child(
                        "Proxmox guarda el estado de los discos (sin la RAM). Letras, números, - y _, empezando con una letra.",
                    ))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(div().flex_1())
                            .child(ghost_btn("pve-snap-cancel", None, "Cancelar", p).on_click(cx.listener(|this, _, _, cx| {
                                this.pve.snap = None;
                                cx.notify();
                            })))
                            .child(primary_btn("pve-snap-go", Some(IconName::Camera), "Sacar snapshot", p).on_click(go)),
                    ),
            ),
        )
    }

    fn render_pve_confirm(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let (id, g, a) = self.pve.confirm.clone()?;
        let (back, card) = self.modal("pve-confirm", 420., p, cx, |this| this.pve.confirm = None);
        let what = format!("{} {} · {}", g.kind.label(), g.vmid, if g.name.is_empty() { "sin nombre" } else { &g.name });
        let detail = match a {
            PowerAction::Shutdown => "Le pide al sistema que se apague ordenadamente.",
            PowerAction::Reboot => "Reinicia el sistema: se cortan las conexiones abiertas.",
            PowerAction::Suspend => "Congela la VM tal como está (sigue ocupando RAM).",
            PowerAction::Stop => "Corta la energía de golpe, como desenchufarla: se puede perder lo que no se guardó.",
            _ => "",
        };
        let g2 = g.clone();
        Some(
            back.child(
                card.child(header_row(IconName::Power, &format!("¿{}?", a.label()), &what, p))
                    .child(div().text_sm().text_color(rgb(if a == PowerAction::Stop { p.danger } else { p.muted })).child(detail))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(div().flex_1())
                            .child(ghost_btn("pve-conf-cancel", None, "Cancelar", p).on_click(cx.listener(|this, _, _, cx| {
                                this.pve.confirm = None;
                                cx.notify();
                            })))
                            .child(primary_btn("pve-conf-go", None, a.label(), p).on_click(cx.listener(move |this, _, _, cx| {
                                this.pve.confirm = None;
                                this.pve_power(id, g2.clone(), a, cx);
                            }))),
                    ),
            ),
        )
    }

    fn render_pve_dialog(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let id = self.pve.edit?;
        let via_agent = self.pve.via_agent;
        let seg_btn = |key: &'static str, icon: IconName, label: &'static str, on: bool| {
            div()
                .id(key)
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .h(px(34.))
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(if on { PVE_COLOR } else { p.border }))
                .bg(rgb(if on { p.active } else { p.raised }))
                .text_sm()
                .text_color(rgb(if on { p.text } else { p.muted }))
                .cursor_pointer()
                .child(Icon::new(icon).size(px(15.)).text_color(rgb(if on { PVE_COLOR } else { p.muted })))
                .child(label)
        };
        let route = div()
            .flex()
            .gap(px(8.))
            .child(seg_btn("pve-via-agent", IconName::ShieldCheck, "Por el agente", via_agent).on_click(cx.listener(|this, _, _, cx| {
                this.pve.via_agent = true;
                cx.notify();
            })))
            .child(seg_btn("pve-via-ssh", IconName::SquareTerminal, "SSH directo", !via_agent).on_click(cx.listener(|this, _, _, cx| {
                this.pve.via_agent = false;
                cx.notify();
            })));
        let target: AnyElement = if via_agent {
            let agents: Vec<(Uuid, String, bool)> = self
                .pve_agent_devices()
                .map(|d| (d.id, d.status.to_lowercase().contains("online"), d.id))
                .map(|(id, on, _)| (id, self.pve_device_label(id), on))
                .collect();
            let chosen = self.pve.agent_device;
            let needs_devpw = chosen.is_some_and(|d| !self.cfg.has_device_password(d));
            let mut list = div().id("pve-agents").flex().flex_col().gap(px(4.)).max_h(px(180.)).overflow_y_scroll();
            if agents.is_empty() {
                list = list.child(div().text_xs().text_color(rgb(p.warning)).child(
                    "No hay servidores Linux con el agente. Instalalo en el nodo con el comando de Descargas (curl … | sudo sh) o usá SSH directo.",
                ));
            }
            for (did, label, online) in agents {
                let on = chosen == Some(did);
                list = list.child(
                    div()
                        .id(SharedString::from(format!("pve-ag-{did}")))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .h(px(32.))
                        .px(px(10.))
                        .rounded(px(7.))
                        .border_1()
                        .border_color(rgb(if on { PVE_COLOR } else { p.border }))
                        .bg(rgb(if on { p.active } else { p.canvas }))
                        .cursor_pointer()
                        .child(dot(if online { p.success } else { p.faint }))
                        .child(Icon::new(IconName::Server).size(px(14.)).text_color(rgb(p.muted)))
                        .child(div().flex_1().text_sm().truncate().child(label))
                        .when(on, |d| d.child(Icon::new(IconName::Check).size(px(14.)).text_color(rgb(PVE_COLOR))))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.pve.agent_device = Some(did);
                            cx.notify();
                        })),
                );
            }
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(field("Nodo con el agente de AgentDesk", false, list, p))
                .when(needs_devpw, |d| {
                    d.child(field("Contraseña de acceso del nodo", false, Input::new(&self.pve.devpw_in).mask_toggle(), p))
                })
                .into_any_element()
        } else {
            div()
                .flex()
                .gap(px(10.))
                .child(field("Host o IP de un nodo", false, Input::new(&self.pve.host_in), p).flex_1())
                .child(field("Puerto", false, Input::new(&self.pve.port_in), p).w(px(92.)))
                .into_any_element()
        };
        let delete = id.map(|id| {
            ghost_btn("pve-del", Some(IconName::Trash), "Quitar", p).on_click(cx.listener(move |this, _, _, cx| this.delete_pve(id, cx)))
        });
        let ready = if via_agent { self.pve.agent_device.is_some() } else { !self.pve.host_in.read(cx).value().trim().is_empty() };
        let card = form_card(IconName::Server, "Proxmox", p)
            .child(field("Nombre", true, Input::new(&self.pve.name_in), p))
            .child(field("Cómo llegar", false, route, p))
            .child(target)
            .child(field("Usuario", false, Input::new(&self.pve.user_in), p).child(hint("root, o uno con sudo sin contraseña.", p)))
            .child(
                field("Contraseña", true, Input::new(&self.pve.pw_in).mask_toggle(), p)
                    .child(hint("Queda guardada en esta PC, cifrada. Vacía: se usa tu clave SSH.", p)),
            )
            .when(!self.pve.status.is_empty(), |d| d.child(div().text_xs().text_color(rgb(p.warning)).child(self.pve.status.clone())))
            .child(self.form_footer(delete, ready, p, cx));
        Some(self.form_window(card, cx))
    }
}

pub(crate) fn toggle_key(this: &mut Client, key: String) {
    if let Some(i) = this.cfg.tree_collapsed.iter().position(|k| *k == key) {
        this.cfg.tree_collapsed.remove(i);
    } else {
        this.cfg.tree_collapsed.push(key);
    }
    let _ = this.cfg.save(&this.config_path);
}

pub(crate) fn header_row(icon: IconName, title: &str, sub: &str, p: Palette) -> Div {
    div()
        .flex_1()
        .flex()
        .items_center()
        .gap(px(10.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .flex_none()
                .size(px(34.))
                .rounded(px(9.))
                .bg(rgba((PVE_COLOR << 8) | 0x22))
                .text_color(rgb(PVE_COLOR))
                .child(Icon::new(icon).size(px(18.))),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().text_base().font_semibold().child(title.to_string()))
                .child(div().text_xs().text_color(rgb(p.muted)).truncate().child(sub.to_string())),
        )
}
