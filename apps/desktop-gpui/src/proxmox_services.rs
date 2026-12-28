//! Servicios web/TCP de una VM o contenedor de Proxmox (botón 🌐 de su terminal).
//!
//! Se guardan en esta PC, en la marca de la VM (`PveGuestPin::services`). Para abrir uno
//! se conecta al nodo (por el agente o por SSH, como el resto de Proxmox) y se reenvía un
//! puerto local hacia la IP de la VM: «localhost» es la VM misma, no el nodo. En un
//! contenedor, «localhost» se abre desde adentro (`pct exec` + socat/python3/bash/nc), así
//! sirve aunque el programa escuche solo en 127.0.0.1.

use crate::config::LocalServiceEntry;
use crate::proxmox;
use crate::service_proxy::{open_tunnel_target, ActiveServiceTunnel, PendingLaunch, ServiceItem};
use crate::Client;
use gpui_kit::*;
use std::sync::{Arc, Mutex};
use tokio::sync::{oneshot, watch};
use uuid::Uuid;

/// Clave de los túneles de una VM (para no abrir dos veces el mismo servicio).
pub fn tunnel_key(entry: Uuid, vmid: u32) -> String {
    format!("pve:{entry}:{vmid}")
}

/// «localhost» visto desde la VM: hay que ir a la IP de la VM.
fn is_local(host: &str) -> bool {
    matches!(host.trim().to_ascii_lowercase().as_str(), "localhost" | "127.0.0.1" | "::1" | "[::1]" | "0.0.0.0" | "")
}

type Done = Box<dyn FnOnce(Result<String, (bool, String)>, &mut App)>;
type Ready = Arc<Mutex<Option<oneshot::Sender<Result<(u16, String), String>>>>>;

impl Client {
    pub(crate) fn pve_guest_services(&self, entry: Uuid, vmid: u32) -> Vec<ServiceItem> {
        self.cfg
            .pve_pins
            .iter()
            .find(|x| x.entry == entry && x.vmid == vmid)
            .map(|x| x.services.iter().map(ServiceItem::from).collect())
            .unwrap_or_default()
    }

    /// Agrega un servicio a la VM. Falla si la VM no está en el inventario leído.
    pub(crate) fn save_pve_service(&mut self, entry: Uuid, vmid: u32, svc: LocalServiceEntry, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(pin) = self.pve_pin_mut(entry, vmid) else {
            return Err("No encuentro esta VM en el Proxmox: actualizá la lista y probá de nuevo.".into());
        };
        pin.services.push(svc);
        self.save_pve_pins(cx);
        Ok(())
    }

    /// Abre un servicio de la VM: puerto local → nodo → IP de la VM.
    pub(crate) fn quick_launch_pve_service(&mut self, entry: Uuid, vmid: u32, name: String, item: PendingLaunch, on_done: Done, cx: &mut Context<Self>) {
        let key = tunnel_key(entry, vmid);
        if let Some(msg) = self.try_reopen_existing_tunnel(&key, &item.remote_host, item.remote_port, cx) {
            cx.spawn(async move |_, cx| {
                let _ = cx.update(|cx| on_done(Ok(msg), cx));
            })
            .detach();
            return;
        }
        let fail = |msg: String, on_done: Done, cx: &mut Context<Self>| {
            cx.spawn(async move |_, cx| {
                let _ = cx.update(|cx| on_done(Err((false, msg)), cx));
            })
            .detach();
        };
        let Some((e, inv, g)) = self.pve_find(entry, vmid) else {
            return fail("No encuentro esta VM en el Proxmox: actualizá la lista y probá de nuevo.".into(), on_done, cx);
        };
        let ip_cmd = if is_local(&item.remote_host) {
            match proxmox::guest_ip_cmd(&g) {
                Some(c) => Some(c),
                None => return fail("No se pudo averiguar la IP de la VM.".into(), on_done, cx),
            }
        } else {
            None
        };
        let is_vm = g.kind == proxmox::GuestKind::Vm;
        // Contenedor + localhost: se entra al contenedor con `pct exec` y se conecta desde
        // adentro, así anda aunque el programa escuche solo en 127.0.0.1.
        let relay = if !is_vm && is_local(&item.remote_host) {
            let user = if e.user.trim().is_empty() { "root".to_string() } else { e.user.trim().to_string() };
            proxmox::lxc_relay_check_cmd(&inv, &user, &g).zip(proxmox::lxc_relay_cmd(&inv, &user, &g, "127.0.0.1", item.remote_port))
        } else {
            None
        };
        let fixed_host = item.remote_host.trim().to_string();
        let rport = item.remote_port;
        let tunnel_id = Uuid::new_v4();
        let (stop_tx, stop_rx) = watch::channel(false);
        let (ready_tx, ready_rx) = oneshot::channel();
        let ready: Ready = Arc::new(Mutex::new(Some(ready_tx)));
        let ready_job = ready.clone();
        let ended_tx = self.tunnel_ended_tx.clone();
        let send = |r: &Ready, v: Result<(u16, String), String>| {
            if let Some(tx) = r.lock().ok().and_then(|mut g| g.take()) {
                let _ = tx.send(v);
            }
        };
        self.pve_job(
            entry,
            move |s| async move {
                // ¿Se puede entrar al contenedor? Si no hay con qué, se va por la IP.
                let mut relay_cmd = None;
                if let Some((check, cmd)) = relay {
                    if let Ok((out, _, 0)) = s.exec(&check, std::time::Duration::from_secs(20)).await {
                        if !out.trim().is_empty() {
                            relay_cmd = Some(cmd);
                        }
                    }
                }
                // A qué IP ir.
                let host = match ip_cmd.filter(|_| relay_cmd.is_none()) {
                    Some(cmd) => {
                        let ips = s.run(&cmd).await.map(|o| proxmox::parse_guest_ips(&o)).unwrap_or_default();
                        match ips.into_iter().next() {
                            Some(ip) => ip,
                            None => {
                                let e = if is_vm {
                                    "No se pudo leer la IP de la VM (¿tiene el qemu-guest-agent instalado y prendido?).".to_string()
                                } else {
                                    "El contenedor no informa IP (¿está encendido?).".to_string()
                                };
                                send(&ready_job, Err(e.clone()));
                                return Err(e);
                            }
                        }
                    }
                    None if relay_cmd.is_some() => "127.0.0.1 (adentro del contenedor)".to_string(),
                    None => fixed_host,
                };
                let listener = match tokio::net::TcpListener::bind("127.0.0.1:0").await {
                    Ok(l) => l,
                    Err(e) => {
                        let e = format!("No se pudo abrir puerto local: {e}");
                        send(&ready_job, Err(e.clone()));
                        return Err(e);
                    }
                };
                let local_port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
                send(&ready_job, Ok((local_port, host.clone())));
                let mut stop = stop_rx;
                loop {
                    if *stop.borrow() {
                        break;
                    }
                    tokio::select! {
                        _ = stop.changed() => {}
                        accepted = listener.accept() => {
                            let Ok((mut tcp, peer)) = accepted else { break };
                            let _ = tcp.set_nodelay(true);
                            let sess = s.clone();
                            let host = host.clone();
                            let relay_cmd = relay_cmd.clone();
                            let mut conn_stop = stop.clone();
                            tokio::spawn(async move {
                                let ch = match relay_cmd {
                                    Some(cmd) => {
                                        let Ok(ch) = sess.handle.channel_open_session().await else { return };
                                        if ch.exec(true, cmd).await.is_err() {
                                            return;
                                        }
                                        ch
                                    }
                                    None => {
                                        let Ok(ch) = sess.handle.channel_open_direct_tcpip(host, rport as u32, "127.0.0.1", peer.port() as u32).await else {
                                            return;
                                        };
                                        ch
                                    }
                                };
                                let mut stream = ch.into_stream();
                                tokio::select! {
                                    _ = tokio::io::copy_bidirectional(&mut tcp, &mut stream) => {}
                                    _ = conn_stop.changed() => {}
                                }
                            });
                        }
                    }
                }
                Ok(())
            },
            cx,
            move |_, r, _| {
                // Si no se llegó a conectar al nodo, el aviso sale de acá.
                if let Err(e) = r {
                    send(&ready, Err(e));
                }
                let _ = ended_tx.send(tunnel_id);
            },
        );
        cx.spawn(async move |this, cx| {
            let res = ready_rx.await.unwrap_or_else(|_| Err("Se cortó la conexión con el nodo.".into()));
            let mut outcome = None;
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok((local_port, host)) => {
                        let tunnel = ActiveServiceTunnel {
                            id: tunnel_id,
                            target_key: key,
                            device_id: None,
                            device_name: name,
                            service_name: item.name,
                            scheme: item.scheme.clone(),
                            remote_host: item.remote_host,
                            remote_port: item.remote_port,
                            path: item.path,
                            local_port,
                            session_id: None,
                            server_url: String::new(),
                            auth_token: String::new(),
                            stop_tx,
                        };
                        let url = tunnel.local_url();
                        this.active_tunnels.push(tunnel);
                        this.sync_tunnel_snapshot();
                        let note = open_tunnel_target(&item.scheme, &url, cx);
                        outcome = Some(Ok(note.unwrap_or_else(|| format!("Túnel activo en {url} (VM {host})"))));
                    }
                    Err(e) => {
                        let _ = stop_tx.send(true);
                        outcome = Some(Err((false, e)));
                    }
                }
                cx.notify();
            });
            if let Some(o) = outcome {
                let _ = cx.update(|cx| on_done(o, cx));
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::is_local;

    #[test]
    fn localhost_es_la_vm() {
        assert!(is_local("localhost") && is_local(" 127.0.0.1 ") && is_local("::1"));
        assert!(!is_local("10.0.0.5") && !is_local("db.lan"));
    }

    #[test]
    fn puente_del_contenedor() {
        use crate::proxmox::{lxc_relay_cmd, GuestKind, PveGuest, PveInventory};
        let g = PveGuest { kind: GuestKind::Lxc, vmid: 145, name: "oc".into(), node: "pve1".into(), status: "running".into(), cpu: 0., maxcpu: 1., mem: 0, maxmem: 0, uptime: 0, tags: vec![], template: false, lock: None };
        let inv = PveInventory { local_node: "pve1".into(), ..Default::default() };
        let c = lxc_relay_cmd(&inv, "root", &g, "127.0.0.1", 4096).unwrap();
        assert!(c.starts_with("pct exec 145 -- sh -c 'H=127.0.0.1; P=4096"), "{c}");
        assert!(lxc_relay_cmd(&inv, "root", &g, "a;rm -rf /", 80).is_none());
        let vm = PveGuest { kind: GuestKind::Vm, ..g };
        assert!(lxc_relay_cmd(&inv, "root", &vm, "127.0.0.1", 80).is_none());
    }
}
