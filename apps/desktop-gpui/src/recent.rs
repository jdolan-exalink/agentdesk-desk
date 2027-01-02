//! «Recientes»: las últimas conexiones que se hicieron desde esta PC (cualquier tipo: equipo
//! con AgentDesk, ID suelto, SSH o RDP), la más nueva primero. Se guardan en la configuración
//! local; como mucho [`crate::config::HISTORY_MAX`].

use crate::config::{normalize_conn_code, now_unix, RecentConn, RecentTarget, HISTORY_MAX};
use crate::Client;
use gpui_kit::{Context, Window};
use uuid::Uuid;

/// Lo que hace falta para mostrar una reciente: nombre actual, ID o dirección, si está en
/// línea (los equipos del servidor) y el equipo, si es uno.
pub struct RecentView {
    pub label: String,
    pub detail: String,
    pub online: Option<bool>,
    pub device: Option<agentdesk_protocol::DeviceDto>,
    pub at: i64,
}

impl Client {
    /// Anota una conexión en Recientes (la sube arriba si ya estaba).
    pub fn remember_recent(&mut self, target: RecentTarget, label: String) {
        if self.restoring_sessions {
            // Reabrir las pestañas al iniciar no es una conexión nueva.
            return;
        }
        // Un ID que es de un equipo de la lista se guarda como ese equipo.
        let target = match target {
            RecentTarget::Code { code } => {
                let norm = normalize_conn_code(&code);
                match self.devices.iter().find(|d| normalize_conn_code(&d.public_code) == norm) {
                    Some(d) => RecentTarget::Device { device_id: d.id },
                    None => RecentTarget::Code { code },
                }
            }
            t => t,
        };
        self.cfg.recent.retain(|r| r.target != target);
        self.cfg.recent.insert(0, RecentConn { target, label, at: now_unix() });
        self.cfg.recent.truncate(HISTORY_MAX);
        let _ = self.cfg.save(&self.config_path);
    }

    /// Anota un equipo de la lista.
    pub fn remember_recent_device(&mut self, device_id: Uuid, label: &str) {
        self.remember_recent(RecentTarget::Device { device_id }, label.to_string());
    }

    /// Nombre, ID y estado actuales de una reciente (`None` si ya no existe: SSH/RDP borrado).
    pub fn recent_view(&self, r: &RecentConn) -> Option<RecentView> {
        let at = r.at;
        Some(match &r.target {
            RecentTarget::Device { device_id } => {
                let d = self.devices.iter().find(|d| d.id == *device_id).cloned();
                let label = self
                    .agenda
                    .iter()
                    .find(|a| a.device_id == Some(*device_id))
                    .map(|a| a.alias.clone())
                    .filter(|s| !s.is_empty())
                    .or_else(|| d.as_ref().map(|d| d.hostname.clone()))
                    .unwrap_or_else(|| r.label.clone());
                let detail = d.as_ref().map(|d| crate::ui::group_id(&d.public_code)).unwrap_or_default();
                let online = Some(d.as_ref().is_some_and(|d| d.status.to_lowercase().contains("online")));
                RecentView { label, detail, online, device: d, at }
            }
            RecentTarget::Code { code } => {
                RecentView { label: r.label.clone(), detail: crate::ui::group_id(code), online: None, device: None, at }
            }
            RecentTarget::Ssh { id } => {
                let e = self.cfg.direct_ssh.iter().find(|e| e.id == *id)?;
                let label = if e.name.trim().is_empty() { e.host.clone() } else { e.name.clone() };
                RecentView { label, detail: format!("{}:{}", e.host, e.port), online: None, device: None, at }
            }
            RecentTarget::Rdp { id } => {
                let e = self.cfg.direct_rdp.iter().find(|e| e.id == *id)?;
                let label = if e.name.trim().is_empty() { e.host.clone() } else { e.name.clone() };
                RecentView { label, detail: format!("{}:{}", e.host, e.port), online: None, device: None, at }
            }
            RecentTarget::Pve { entry, vmid } => {
                // Si el Proxmox ya no está registrado, no se muestra.
                let e = self.cfg.proxmox.iter().find(|e| e.id == *entry)?;
                let g = self.pve.state.get(entry).and_then(|s| s.inv.as_ref()).and_then(|i| i.guests.iter().find(|g| g.vmid == *vmid));
                let label = g.map(|g| g.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| r.label.clone());
                let kind = g.map(|g| g.kind.label()).unwrap_or("VM");
                let online = g.map(|g| g.running());
                RecentView { label, detail: format!("{kind} {vmid} · {}", e.title()), online, device: None, at }
            }
        })
    }

    /// Las recientes que todavía existen, con su posición en la lista guardada.
    pub fn recent_items(&self) -> Vec<(usize, RecentConn, RecentView)> {
        self.cfg
            .recent
            .iter()
            .enumerate()
            .filter_map(|(i, r)| self.recent_view(r).map(|v| (i, r.clone(), v)))
            .collect()
    }

    /// Vuelve a conectar a una reciente (doble clic o «Controlar»).
    pub fn open_recent(&mut self, target: RecentTarget, label: String, window: &mut Window, cx: &mut Context<Self>) {
        match target {
            RecentTarget::Device { device_id } => self.start_managed_session(device_id, None, true, label, cx),
            RecentTarget::Code { code } => {
                let norm = normalize_conn_code(&code);
                match self.cfg.connection_history.iter().position(|h| normalize_conn_code(&h.connection_id) == norm) {
                    Some(idx) => self.reconnect_from_history(idx, Some(window), cx),
                    None => self.initiate_connect_by_id(code, true, Some(window), cx),
                }
            }
            RecentTarget::Ssh { id } => self.open_direct_ssh(id, cx),
            RecentTarget::Rdp { id } => self.open_direct_rdp(id, cx),
            RecentTarget::Pve { entry, vmid } => self.pve_open(entry, vmid, cx),
        }
    }

    /// «Solo ver» en una reciente. SSH y RDP directos no tienen ese modo: no hace nada.
    pub fn view_recent(&mut self, target: RecentTarget, label: String, window: &mut Window, cx: &mut Context<Self>) {
        match target {
            RecentTarget::Device { device_id } => self.start_managed_session(device_id, None, false, label, cx),
            RecentTarget::Code { code } => self.initiate_connect_by_id(code, false, Some(window), cx),
            RecentTarget::Ssh { .. } | RecentTarget::Rdp { .. } | RecentTarget::Pve { .. } => {}
        }
    }

    /// «Archivos» en una reciente. RDP directo no tiene explorador propio: no hace nada.
    pub fn open_recent_files(&mut self, target: RecentTarget, label: String, window: &mut Window, cx: &mut Context<Self>) {
        match target {
            RecentTarget::Device { device_id } => {
                self.start_managed_session_with_panel(device_id, None, true, label, Some("files"), cx)
            }
            RecentTarget::Code { code } => {
                self.pending_viewer_panel = Some("files");
                self.initiate_connect_by_id(code, true, Some(window), cx);
            }
            RecentTarget::Ssh { id } => self.open_direct_ssh_files(id, cx),
            RecentTarget::Rdp { .. } => {}
            // Archivos: solo los contenedores (sftp adentro con `pct exec`).
            RecentTarget::Pve { entry, vmid } => self.open_pve_guest_files(entry, vmid, cx),
        }
    }
}
