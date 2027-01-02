//! Proxmox VE: un nodo o un cluster registrado en esta PC, con sus máquinas virtuales (VM)
//! y contenedores (LXC).
//!
//! Todo pasa por una sesión SSH al nodo, con usuario y contraseña:
//! - **Por el agente**: el nodo tiene el agente Linux de AgentDesk y se usa el mismo túnel
//!   cifrado que la terminal SSH (sin VPN ni puertos abiertos).
//! - **Directo**: `host:puerto` del nodo (misma red o VPN).
//!
//! Sobre esa sesión se usan las herramientas propias de Proxmox: `pvesh` (inventario y
//! encender/apagar, para todo el cluster desde cualquier nodo), `pct enter` (terminal de un
//! contenedor), `qm terminal` (consola serie) y `qm vncproxy` (pantalla de una VM por VNC).
//! Lo que corre en otro nodo del cluster se alcanza con el `ssh` entre nodos que Proxmox ya
//! configura (`root@nodo`). El usuario tiene que ser `root` o tener `sudo` sin contraseña.

use crate::ssh_term::{open_agent_tunnel, ssh_handshake, terminate_session, DirectSshHandler, TunnelErr};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tokio::io::AsyncReadExt;
use uuid::Uuid;

/// Naranja de Proxmox (icono de la carpeta y de las filas).
pub const PVE_COLOR: u32 = 0xE57000;

/// Cómo se llega al nodo.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "via", rename_all = "lowercase")]
pub enum PveRoute {
    /// Por el túnel del agente AgentDesk instalado en el nodo (equipo de la libreta).
    Agent { device_id: Uuid },
    /// SSH directo a `host:puerto`.
    Direct { host: String, port: u16 },
}

/// Nodo o cluster de Proxmox guardado en esta PC. La contraseña va aparte, cifrada
/// (`device_passwords` con la clave `pve:<id>`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProxmoxEntry {
    pub id: Uuid,
    pub name: String,
    pub route: PveRoute,
    /// Usuario SSH del nodo (normalmente `root`).
    #[serde(default = "default_user")]
    pub user: String,
    /// Otros caminos si el principal no responde (p. ej. el agente instalado en uno o dos
    /// nodos, para entrar desde afuera de la red cuando el registro es por SSH directo).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alt: Vec<PveRoute>,
}

fn default_user() -> String {
    "root".into()
}

impl ProxmoxEntry {
    pub fn secret_key(&self) -> String {
        format!("pve:{}", self.id)
    }
    /// Clave con la que se recuerda la huella SSH del nodo (TOFU).
    pub fn fingerprint_key(&self) -> String {
        match &self.route {
            PveRoute::Agent { device_id } => format!("pve-agent:{device_id}"),
            PveRoute::Direct { host, port } => format!("{host}:{port}"),
        }
    }
    /// Caminos en orden: el principal y después los alternativos.
    pub fn routes(&self) -> Vec<PveRoute> {
        let mut v = vec![self.route.clone()];
        for r in &self.alt {
            if !v.contains(r) {
                v.push(r.clone());
            }
        }
        v
    }
    /// La misma entrada, yendo por `r`.
    pub fn via(&self, r: &PveRoute) -> ProxmoxEntry {
        let mut e = self.clone();
        e.route = r.clone();
        e
    }
    /// Equipos con agente que sirven de camino a este cluster.
    pub fn agent_devices(&self) -> Vec<Uuid> {
        self.routes()
            .into_iter()
            .filter_map(|r| match r {
                PveRoute::Agent { device_id } => Some(device_id),
                PveRoute::Direct { .. } => None,
            })
            .collect()
    }
    pub fn title(&self) -> String {
        if !self.name.trim().is_empty() {
            return self.name.clone();
        }
        match &self.route {
            PveRoute::Direct { host, .. } => host.clone(),
            PveRoute::Agent { .. } => "Proxmox".into(),
        }
    }
}

/// Todo lo necesario para abrir una sesión SSH al nodo desde otro hilo.
#[derive(Clone)]
pub struct PveConn {
    pub entry: ProxmoxEntry,
    pub password: Option<String>,
    pub known_fingerprint: Option<String>,
    pub server_url: String,
    pub auth_token: String,
    /// Contraseña de acceso de AgentDesk del nodo (ruta por agente).
    pub device_password: Option<String>,
    /// Hay otros caminos: no esperar mucho al directo.
    pub quick: bool,
}

/// Sesión SSH abierta al nodo. Al soltarla se cierra el túnel del agente.
pub struct PveSession {
    pub handle: russh::client::Handle<DirectSshHandler>,
    pub user: String,
    tunnel: Option<(Uuid, tokio::task::JoinHandle<()>, String, String)>,
}

impl PveSession {
    /// Cierra el túnel por agente (si hay) en el servidor de AgentDesk.
    pub async fn close(mut self) {
        let _ = self.handle.disconnect(russh::Disconnect::ByApplication, "", "es").await;
        if let Some((sid, pump, url, tok)) = self.tunnel.take() {
            pump.abort();
            terminate_session(&url, &tok, sid).await;
        }
    }

    /// Antepone `sudo -n` si no se entró como root.
    pub fn wrap(&self, cmd: &str) -> String {
        wrap_for(&self.user, cmd)
    }

    /// Corre un comando tal cual (ya envuelto con sudo si hace falta) y devuelve (salida,
    /// error, código).
    pub async fn exec(&self, cmd: &str, timeout: Duration) -> Result<(String, String, u32), String> {
        let mut ch = self.handle.channel_open_session().await.map_err(|e| format!("SSH: {e}"))?;
        ch.exec(true, cmd.to_string()).await.map_err(|e| format!("SSH: {e}"))?;
        let (mut out, mut err, mut code) = (Vec::new(), Vec::new(), None);
        let run = async {
            while let Some(m) = ch.wait().await {
                match m {
                    russh::ChannelMsg::Data { data } => out.extend_from_slice(&data),
                    russh::ChannelMsg::ExtendedData { data, .. } => err.extend_from_slice(&data),
                    russh::ChannelMsg::ExitStatus { exit_status } => code = Some(exit_status),
                    russh::ChannelMsg::Close => break,
                    _ => {}
                }
            }
        };
        tokio::time::timeout(timeout, run).await.map_err(|_| "el nodo no respondió a tiempo".to_string())?;
        Ok((
            String::from_utf8_lossy(&out).into_owned(),
            String::from_utf8_lossy(&err).into_owned(),
            code.unwrap_or(255),
        ))
    }

    /// Corre un comando de Proxmox en el nodo al que se entró (con sudo si hace falta) y
    /// falla si no terminó bien.
    pub async fn run(&self, cmd: &str) -> Result<String, String> {
        let (out, err, code) = self.exec(&self.wrap(cmd), Duration::from_secs(60)).await?;
        if code != 0 {
            return Err(explain_failure(err.trim(), out.trim()));
        }
        Ok(out)
    }
}

pub fn wrap_for(user: &str, cmd: &str) -> String {
    if user == "root" {
        cmd.to_string()
    } else {
        format!("sudo -n {cmd}")
    }
}

/// Mensaje claro para los errores típicos.
fn explain_failure(err: &str, out: &str) -> String {
    let t = if err.is_empty() { out } else { err };
    if t.contains("command not found") && t.contains("pvesh") {
        "Este equipo no es un nodo de Proxmox VE (no tiene pvesh).".into()
    } else if t.contains("a password is required") || t.contains("sudo:") {
        "El usuario no es root y no tiene sudo sin contraseña: entrá como root.".into()
    } else if t.is_empty() {
        "El comando falló sin mensaje.".into()
    } else {
        t.lines().last().unwrap_or(t).to_string()
    }
}

/// Abre la sesión SSH al nodo (por agente o directa) y la autentica.
pub async fn connect(c: &PveConn, on_fingerprint: impl FnOnce(String)) -> Result<PveSession, String> {
    let user = if c.entry.user.trim().is_empty() { "root".to_string() } else { c.entry.user.trim().to_string() };
    let pw = c.password.as_deref().filter(|p| !p.is_empty());
    match &c.entry.route {
        PveRoute::Direct { host, port } => {
            let addr = if host.contains(':') && !host.starts_with('[') { format!("[{host}]:{port}") } else { format!("{host}:{port}") };
            let wait = Duration::from_secs(if c.quick { 5 } else { 15 });
            let tcp = tokio::time::timeout(wait, tokio::net::TcpStream::connect(addr.as_str()))
                .await
                .map_err(|_| format!("{addr} no responde (¿host y puerto correctos?)"))?
                .map_err(|e| format!("No se pudo conectar a {addr}: {e}"))?;
            let _ = tcp.set_nodelay(true);
            let handle = ssh_handshake(tcp, &user, pw, c.known_fingerprint.clone(), on_fingerprint)
                .await
                .map_err(auth_msg)?;
            Ok(PveSession { handle, user, tunnel: None })
        }
        PveRoute::Agent { device_id } => {
            if c.auth_token.is_empty() {
                return Err("Iniciá sesión en AgentDesk para entrar por el agente.".into());
            }
            let (io, sid, pump) = open_agent_tunnel(&c.server_url, &c.auth_token, *device_id, c.device_password.clone())
                .await
                .map_err(|e| match e {
                    TunnelErr::NeedDevicePassword(m) | TunnelErr::Other(m) => m,
                })?;
            match ssh_handshake(io, &user, pw, c.known_fingerprint.clone(), on_fingerprint).await {
                Ok(handle) => Ok(PveSession {
                    handle,
                    user,
                    tunnel: Some((sid, pump, c.server_url.clone(), c.auth_token.clone())),
                }),
                Err(e) => {
                    pump.abort();
                    terminate_session(&c.server_url, &c.auth_token, sid).await;
                    Err(auth_msg(e))
                }
            }
        }
    }
}

fn auth_msg(e: String) -> String {
    if e == "auth_failed" {
        "Usuario o contraseña del nodo incorrectos.".into()
    } else {
        e
    }
}

/// VM o contenedor marcado en esta PC: favorito y/o puesto en una carpeta de la libreta.
/// Guarda nombre y tipo para dibujarlo antes de leer el cluster.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PveGuestPin {
    pub entry: uuid::Uuid,
    pub vmid: u32,
    #[serde(default)]
    pub name: String,
    pub kind: GuestKind,
    #[serde(default)]
    pub favorite: bool,
    /// Carpeta de la libreta (`Uuid::nil()` = «Mis Dispositivos»). `None`: solo en «Proxmox».
    #[serde(default)]
    pub group: Option<uuid::Uuid>,
    /// Servicios web/TCP del invitado (se abren por el nodo hacia la IP de la VM).
    #[serde(default)]
    pub services: Vec<crate::config::LocalServiceEntry>,
}

/// Tipo de invitado.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GuestKind {
    Vm,
    Lxc,
}

impl GuestKind {
    /// Segmento de la API (`qemu` / `lxc`).
    pub fn api(self) -> &'static str {
        match self {
            Self::Vm => "qemu",
            Self::Lxc => "lxc",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Vm => "VM",
            Self::Lxc => "LXC",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PveGuest {
    pub kind: GuestKind,
    pub vmid: u32,
    pub name: String,
    pub node: String,
    /// `running`, `stopped`, `paused`…
    pub status: String,
    pub cpu: f64,
    pub maxcpu: f64,
    pub mem: u64,
    pub maxmem: u64,
    pub uptime: u64,
    pub tags: Vec<String>,
    pub template: bool,
    pub lock: Option<String>,
}

impl PveGuest {
    pub fn running(&self) -> bool {
        self.status == "running"
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PveNode {
    pub name: String,
    pub online: bool,
    pub ip: Option<String>,
    pub cpu: f64,
    pub mem: u64,
    pub maxmem: u64,
}

/// Lo que se ve del cluster (o del nodo suelto).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PveInventory {
    /// Nombre del cluster (vacío si es un nodo suelto).
    pub cluster: String,
    /// Nodo al que se entró por SSH.
    pub local_node: String,
    pub nodes: Vec<PveNode>,
    pub guests: Vec<PveGuest>,
}

impl PveInventory {
    pub fn node_ip(&self, node: &str) -> Option<String> {
        self.nodes.iter().find(|n| n.name == node).and_then(|n| n.ip.clone())
    }
}

const SEP: &str = "@@AGENTDESK@@";

/// Comando que trae todo el inventario en una sola ida y vuelta.
pub fn inventory_cmd() -> String {
    format!(
        "sh -c 'pvesh get /cluster/resources --output-format json && echo {SEP} && \
pvesh get /cluster/status --output-format json && echo {SEP} && hostname'"
    )
}

fn num(v: &serde_json::Value, k: &str) -> f64 {
    match v.get(k) {
        Some(serde_json::Value::Number(n)) => n.as_f64().unwrap_or(0.),
        Some(serde_json::Value::String(s)) => s.parse().unwrap_or(0.),
        _ => 0.,
    }
}

fn text(v: &serde_json::Value, k: &str) -> String {
    match v.get(k) {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(serde_json::Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// Interpreta la salida de [`inventory_cmd`].
pub fn parse_inventory(raw: &str) -> Result<PveInventory, String> {
    let mut parts = raw.split(SEP);
    let res = parts.next().unwrap_or_default();
    let status = parts.next().unwrap_or_default();
    let host = parts.next().unwrap_or_default().trim().to_string();
    let res: Vec<serde_json::Value> =
        serde_json::from_str(res.trim()).map_err(|e| format!("Respuesta inesperada de pvesh: {e}"))?;
    let status: Vec<serde_json::Value> = serde_json::from_str(status.trim()).unwrap_or_default();
    let mut inv = PveInventory { local_node: host, ..Default::default() };
    for s in &status {
        match text(s, "type").as_str() {
            "cluster" => inv.cluster = text(s, "name"),
            "node" if num(s, "local") > 0. => inv.local_node = text(s, "name"),
            _ => {}
        }
    }
    for r in &res {
        match text(r, "type").as_str() {
            "node" => {
                let name = text(r, "node");
                let st = status.iter().find(|s| text(s, "type") == "node" && text(s, "name") == name);
                inv.nodes.push(PveNode {
                    online: text(r, "status") == "online",
                    ip: st.map(|s| text(s, "ip")).filter(|s| !s.is_empty()),
                    cpu: num(r, "cpu"),
                    mem: num(r, "mem") as u64,
                    maxmem: num(r, "maxmem") as u64,
                    name,
                });
            }
            t @ ("qemu" | "lxc") => {
                let tags = text(r, "tags");
                inv.guests.push(PveGuest {
                    kind: if t == "qemu" { GuestKind::Vm } else { GuestKind::Lxc },
                    vmid: num(r, "vmid") as u32,
                    name: text(r, "name"),
                    node: text(r, "node"),
                    status: text(r, "status"),
                    cpu: num(r, "cpu"),
                    maxcpu: num(r, "maxcpu"),
                    mem: num(r, "mem") as u64,
                    maxmem: num(r, "maxmem") as u64,
                    uptime: num(r, "uptime") as u64,
                    tags: tags.split([';', ',', ' ']).filter(|s| !s.is_empty()).map(str::to_string).collect(),
                    template: num(r, "template") > 0.,
                    lock: Some(text(r, "lock")).filter(|s| !s.is_empty()),
                });
            }
            _ => {}
        }
    }
    if inv.nodes.is_empty() && !inv.local_node.is_empty() {
        inv.nodes.push(PveNode { name: inv.local_node.clone(), online: true, ip: None, cpu: 0., mem: 0, maxmem: 0 });
    }
    inv.nodes.sort_by(|a, b| a.name.cmp(&b.name));
    inv.guests.sort_by_key(|g| g.vmid);
    Ok(inv)
}

/// Acciones de energía.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerAction {
    Start,
    Shutdown,
    Reboot,
    Stop,
    Suspend,
    Resume,
}

impl PowerAction {
    pub fn api(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Shutdown => "shutdown",
            Self::Reboot => "reboot",
            Self::Stop => "stop",
            Self::Suspend => "suspend",
            Self::Resume => "resume",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Start => "Encender",
            Self::Shutdown => "Apagar",
            Self::Reboot => "Reiniciar",
            Self::Stop => "Detener (forzado)",
            Self::Suspend => "Pausar",
            Self::Resume => "Reanudar",
        }
    }
    /// Lo que se muestra mientras corre.
    pub fn doing(self) -> &'static str {
        match self {
            Self::Start => "Encendiendo",
            Self::Shutdown => "Apagando",
            Self::Reboot => "Reiniciando",
            Self::Stop => "Deteniendo",
            Self::Suspend => "Pausando",
            Self::Resume => "Reanudando",
        }
    }
}

/// Nombre válido para nodos y snapshots (evita inyectar en el shell).
pub fn safe_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

pub fn power_cmd(g: &PveGuest, a: PowerAction) -> Option<String> {
    safe_name(&g.node).then(|| format!("pvesh create /nodes/{}/{}/{}/status/{}", g.node, g.kind.api(), g.vmid, a.api()))
}

pub fn snapshot_cmd(g: &PveGuest, snap: &str) -> Option<String> {
    (safe_name(&g.node) && safe_name(snap) && snap.chars().next().is_some_and(|c| c.is_ascii_alphabetic())).then(|| {
        format!(
            "pvesh create /nodes/{}/{}/{}/snapshot --snapname {snap} --description 'AgentDesk'",
            g.node,
            g.kind.api(),
            g.vmid
        )
    })
}

/// Nombre de snapshot por defecto: `agentdesk_AAAAMMDD_HHMM`.
pub fn default_snapshot_name() -> String {
    chrono::Local::now().format("agentdesk_%Y%m%d_%H%M").to_string()
}

/// Comando que hay que correr en el nodo donde vive `g`, saltando por SSH entre nodos del
/// cluster si no es el nodo al que se entró. `tty`: el salto pide terminal (consolas).
pub fn on_guest_node(inv: &PveInventory, user: &str, g: &PveGuest, cmd: &str, tty: bool) -> Option<String> {
    on_node(inv, user, &g.node, cmd, tty)
}

/// Destino del salto SSH a otro nodo: su IP del cluster o su nombre.
fn hop_target(inv: &PveInventory, node: &str) -> String {
    inv.node_ip(node).filter(|ip| ip.chars().all(|c| c.is_ascii_hexdigit() || matches!(c, '.' | ':'))).unwrap_or_else(|| node.to_string())
}

fn hop_prefix(tty: bool, target: &str) -> String {
    format!(
        "ssh {} -o BatchMode=yes -o StrictHostKeyChecking=accept-new -o LogLevel=ERROR root@{target}",
        if tty { "-t" } else { "-T" }
    )
}

/// `cmd` corrido en el nodo `node` (salta por SSH si no es al que se entró), con sudo si
/// el usuario no es root.
pub fn on_node(inv: &PveInventory, user: &str, node: &str, cmd: &str, tty: bool) -> Option<String> {
    if !safe_name(node) {
        return None;
    }
    if node == inv.local_node || inv.local_node.is_empty() {
        return Some(wrap_for(user, cmd));
    }
    let hop = format!("{} {}", hop_prefix(tty, &hop_target(inv, node)), shell_quote(cmd));
    Some(wrap_for(user, &hop))
}

/// Terminal de un nodo: `None` = el shell de la sesión (es el nodo al que se entró);
/// `Some(cmd)` = salto por SSH al otro nodo.
pub fn node_shell_cmd(inv: &PveInventory, user: &str, node: &str) -> Option<Option<String>> {
    if !safe_name(node) {
        return None;
    }
    if node == inv.local_node || inv.local_node.is_empty() {
        return Some(if user == "root" { None } else { Some("sudo -i".to_string()) });
    }
    Some(Some(wrap_for(user, &hop_prefix(true, &hop_target(inv, node)))))
}

/// Busca el `sftp-server` de OpenSSH (Debian, RHEL, Arch/Alpine) y habla SFTP por la
/// entrada y salida estándar.
pub const SFTP_SERVER: &str = "for p in /usr/lib/openssh/sftp-server /usr/libexec/openssh/sftp-server /usr/lib/ssh/sftp-server /usr/libexec/sftp-server /usr/lib/sftp-server; do [ -x \"$p\" ] && exec \"$p\"; done; echo 'no hay sftp-server (instalá openssh-sftp-server)' >&2; exit 127";

/// Archivos de un nodo: `None` = subsistema SFTP de la sesión; `Some(cmd)` = `sftp-server`
/// corrido como root en ese nodo (con sudo o saltando a otro nodo).
pub fn node_sftp_cmd(inv: &PveInventory, user: &str, node: &str) -> Option<Option<String>> {
    if !safe_name(node) {
        return None;
    }
    if (node == inv.local_node || inv.local_node.is_empty()) && user == "root" {
        return Some(None);
    }
    on_node(inv, user, node, &format!("sh -c {}", shell_quote(SFTP_SERVER)), false).map(Some)
}

/// Puente hacia `host:puerto` visto desde adentro del contenedor (sirve aunque el
/// programa escuche solo en 127.0.0.1): usa lo que haya en el contenedor.
pub const LXC_RELAY: &str = r#"if command -v socat >/dev/null 2>&1; then exec socat - "TCP:$H:$P"; fi
if command -v python3 >/dev/null 2>&1; then exec python3 -c '
import os,socket,sys,threading
s=socket.create_connection((sys.argv[1],int(sys.argv[2])))
def up():
    while True:
        d=os.read(0,65536)
        if not d: break
        s.sendall(d)
    try: s.shutdown(socket.SHUT_WR)
    except Exception: pass
threading.Thread(target=up,daemon=True).start()
while True:
    d=s.recv(65536)
    if not d: break
    os.write(1,d)
' "$H" "$P"; fi
if command -v bash >/dev/null 2>&1; then exec bash -c 'exec 3<>"/dev/tcp/$0/$1" || exit 1; cat <&3 & cat >&3; wait' "$H" "$P"; fi
if command -v nc >/dev/null 2>&1; then exec nc "$H" "$P"; fi
echo 'no hay socat, python3, bash ni nc en el contenedor' >&2; exit 127"#;

/// ¿El contenedor tiene con qué armar el puente? (imprime algo si sí).
pub fn lxc_relay_check_cmd(inv: &PveInventory, user: &str, g: &PveGuest) -> Option<String> {
    (g.kind == GuestKind::Lxc).then_some(())?;
    let probe = "command -v socat || command -v python3 || command -v bash || command -v nc || true";
    on_guest_node(inv, user, g, &format!("pct exec {} -- sh -c {}", g.vmid, shell_quote(probe)), false)
}

/// Comando que deja una conexión a `host:port` (dentro del contenedor) en su entrada/salida.
pub fn lxc_relay_cmd(inv: &PveInventory, user: &str, g: &PveGuest, host: &str, port: u16) -> Option<String> {
    (g.kind == GuestKind::Lxc).then_some(())?;
    if host.is_empty() || !host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '-' | '_')) {
        return None;
    }
    let script = format!("H={host}; P={port}\n{LXC_RELAY}");
    on_guest_node(inv, user, g, &format!("pct exec {} -- sh -c {}", g.vmid, shell_quote(&script)), false)
}

/// Archivos de un contenedor: `sftp-server` adentro con `pct exec` (corre como root del
/// contenedor; tiene que estar encendido).
pub fn lxc_sftp_cmd(inv: &PveInventory, user: &str, g: &PveGuest) -> Option<String> {
    (g.kind == GuestKind::Lxc).then_some(())?;
    on_guest_node(inv, user, g, &format!("pct exec {} -- sh -c {}", g.vmid, shell_quote(SFTP_SERVER)), false)
}

/// Reiniciar o apagar un nodo (`reboot` / `shutdown`) por la API.
pub fn node_power_cmd(node: &str, what: &str) -> Option<String> {
    (safe_name(node) && matches!(what, "reboot" | "shutdown")).then(|| format!("pvesh create /nodes/{node}/status --command {what}"))
}

/// Mover un invitado a otro nodo (en vivo si está encendido).
pub fn migrate_cmd(g: &PveGuest, target: &str) -> Option<String> {
    if !safe_name(&g.node) || !safe_name(target) || g.node == target {
        return None;
    }
    Some(match g.kind {
        GuestKind::Vm => format!(
            "pvesh create /nodes/{}/qemu/{}/migrate --target {target}{}",
            g.node,
            g.vmid,
            if g.running() { " --online 1 --with-local-disks 1" } else { "" }
        ),
        GuestKind::Lxc => format!(
            "pvesh create /nodes/{}/lxc/{}/migrate --target {target}{}",
            g.node,
            g.vmid,
            if g.running() { " --restart 1" } else { "" }
        ),
    })
}

/// Copia completa de una plantilla (o de cualquier invitado) con un ID y nombre nuevos.
pub fn clone_cmd(g: &PveGuest, newid: u32, name: &str) -> Option<String> {
    let ok_name = !name.is_empty() && name.len() <= 63 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') && !name.starts_with('-');
    if !safe_name(&g.node) || !ok_name || newid < 100 {
        return None;
    }
    Some(match g.kind {
        GuestKind::Vm => format!("pvesh create /nodes/{}/qemu/{}/clone --newid {newid} --name {name} --full 1", g.node, g.vmid),
        GuestKind::Lxc => format!("pvesh create /nodes/{}/lxc/{}/clone --newid {newid} --hostname {name} --full 1", g.node, g.vmid),
    })
}

pub fn nextid_cmd() -> &'static str {
    "pvesh get /cluster/nextid --output-format json"
}

/// Tarea del cluster (lista de tareas recientes).
#[derive(Debug, Clone, PartialEq)]
pub struct PveTask {
    pub upid: String,
    pub node: String,
    pub kind: String,
    pub id: String,
    pub user: String,
    /// Vacío mientras corre.
    pub status: String,
    pub start: i64,
    pub end: i64,
}

impl PveTask {
    pub fn ok(&self) -> bool {
        self.status == "OK" || self.status.is_empty()
    }
    /// Nombre legible del tipo de tarea.
    pub fn label(&self) -> String {
        let t = task_kind_label(&self.kind);
        if self.id.is_empty() { t.to_string() } else { format!("{t} {}", self.id) }
    }
}

/// Nombre legible de un tipo de tarea de Proxmox.
pub fn task_kind_label(kind: &str) -> &str {
    match kind {
            "vzdump" => "Backup",
            "qmstart" | "vzstart" => "Encender",
            "qmshutdown" | "vzshutdown" => "Apagar",
            "qmstop" | "vzstop" => "Detener",
            "qmreboot" | "vzreboot" => "Reiniciar",
            "qmigrate" | "vzmigrate" => "Migrar",
            "qmclone" | "vzclone" => "Clonar",
            "qmsnapshot" | "vzsnapshot" => "Snapshot",
            "qmdelsnapshot" | "vzdelsnapshot" => "Borrar snapshot",
            "qmrollback" | "vzrollback" => "Volver a snapshot",
            "aptupdate" => "Buscar actualizaciones",
            "vncproxy" | "vncshell" | "termproxy" => "Consola",
            "startall" => "Encender todo",
            "stopall" => "Apagar todo",
            "srvreload" | "srvrestart" => "Reiniciar servicio",
            other => other,
        }
}

pub fn tasks_cmd() -> &'static str {
    "pvesh get /cluster/tasks --output-format json"
}

pub fn parse_tasks(raw: &str) -> Vec<PveTask> {
    let v: Vec<serde_json::Value> = serde_json::from_str(raw.trim()).unwrap_or_default();
    let mut out: Vec<PveTask> = v
        .iter()
        .map(|t| PveTask {
            upid: text(t, "upid"),
            node: text(t, "node"),
            kind: text(t, "type"),
            id: text(t, "id"),
            user: text(t, "user"),
            status: text(t, "status"),
            start: num(t, "starttime") as i64,
            end: num(t, "endtime") as i64,
        })
        .collect();
    out.sort_by(|a, b| b.start.cmp(&a.start));
    out.truncate(100);
    out
}

/// Registro de una tarea (`UPID:…`).
pub fn task_log_cmd(t: &PveTask) -> Option<String> {
    let ok = t.upid.starts_with("UPID:") && t.upid.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '-' | '_' | '.' | '@' | '!'));
    (ok && safe_name(&t.node)).then(|| format!("pvesh get /nodes/{}/tasks/{}/log --limit 1000 --output-format json", t.node, shell_quote(&t.upid)))
}

pub fn parse_task_log(raw: &str) -> String {
    let v: Vec<serde_json::Value> = serde_json::from_str(raw.trim()).unwrap_or_default();
    v.iter().map(|l| text(l, "t")).collect::<Vec<_>>().join("\n")
}

/// Instala (o actualiza) el agente de AgentDesk en el nodo con la contraseña dada y
/// devuelve el `agent.json` del agente (ID del equipo y su token).
pub fn install_agent_cmd(server_url: &str, password: &str) -> Option<String> {
    let base = server_url.trim_end_matches('/');
    let ok_url = (base.starts_with("https://") || base.starts_with("http://")) && !base.contains(['\'', ' ', '"', '\\']);
    let ok_pw = password.len() >= 8 && password.chars().all(|c| c.is_ascii_alphanumeric());
    (ok_url && ok_pw).then(|| {
        format!(
            "sh -c 'curl -fsSL {base}/dist/install-agent.sh | sh -s -- --password {password} >/tmp/agentdesk-install.log 2>&1 || {{ tail -n 5 /tmp/agentdesk-install.log >&2; exit 1; }}; cat /etc/agentdesk/agent.json'"
        )
    })
}

/// ¿El agente ya está en cada nodo? Salida: `nodo=si|no` por línea.
pub fn agent_check_cmd(inv: &PveInventory, user: &str) -> String {
    let mut parts = Vec::new();
    for n in inv.nodes.iter().filter(|n| n.online) {
        if let Some(c) = on_node(inv, user, &n.name, "test -f /etc/agentdesk/agent.json && systemctl is-active --quiet agentdesk-agent", false) {
            parts.push(format!("if {c} </dev/null; then echo {}=si; else echo {}=no; fi", n.name, n.name));
        }
    }
    parts.join("; ")
}

pub fn parse_agent_check(raw: &str) -> std::collections::HashMap<String, bool> {
    raw.lines().filter_map(|l| l.trim().split_once('=')).map(|(n, v)| (n.to_string(), v == "si")).collect()
}

/// Lo que importa del `agent.json` que devuelve [`install_agent_cmd`].
pub fn parse_agent_json(raw: &str) -> Option<(Uuid, String, String)> {
    let start = raw.find('{')?;
    let v: serde_json::Value = serde_json::from_str(raw[start..].trim()).ok()?;
    let id = v.get("device_id")?.as_str()?.parse().ok()?;
    let tok = v.get("device_token")?.as_str()?.to_string();
    let code = v.get("public_code").and_then(|c| c.as_str()).unwrap_or_default().to_string();
    Some((id, tok, code))
}

/// Contraseña de acceso nueva para el agente del nodo (se guarda en esta PC).
pub fn random_password() -> String {
    use rand::Rng;
    const CH: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";
    let mut r = rand::thread_rng();
    (0..16).map(|_| CH[r.gen_range(0..CH.len())] as char).collect()
}

pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Terminal de un contenedor (`pct enter`) o consola serie de una VM (`qm terminal`).
pub fn terminal_cmd(inv: &PveInventory, user: &str, g: &PveGuest) -> Option<String> {
    let inner = match g.kind {
        GuestKind::Lxc => format!("pct enter {}", g.vmid),
        GuestKind::Vm => format!("qm terminal {}", g.vmid),
    };
    on_guest_node(inv, user, g, &inner, true)
}

/// Clave de un solo uso para la consola VNC (QEMU usa los primeros 8 caracteres y la
/// clave vence a los 30 s).
pub fn vnc_ticket() -> String {
    use rand::Rng;
    const CH: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";
    let mut r = rand::thread_rng();
    (0..8).map(|_| CH[r.gen_range(0..CH.len())] as char).collect()
}

/// `qm vncproxy` deja el VNC de la VM en la entrada/salida del comando.
pub fn vncproxy_cmd(inv: &PveInventory, user: &str, g: &PveGuest, ticket: &str) -> Option<String> {
    on_guest_node(inv, user, g, &format!("env LC_PVE_TICKET={ticket} qm vncproxy {}", g.vmid), false)
}

/// Abre el canal con el VNC de la VM (flujo RFB) sobre la sesión SSH. El canal se queda
/// abierto mientras dure la consola.
pub async fn open_vnc_stream(
    s: &PveSession,
    inv: &PveInventory,
    g: &PveGuest,
    ticket: &str,
) -> Result<russh::ChannelStream<russh::client::Msg>, String> {
    let cmd = vncproxy_cmd(inv, &s.user, g, ticket).ok_or("nodo inválido")?;
    let ch = s.handle.channel_open_session().await.map_err(|e| format!("SSH: {e}"))?;
    // `exec` ya viene envuelto con sudo si hace falta.
    ch.exec(true, cmd).await.map_err(|e| format!("SSH: {e}"))?;
    Ok(ch.into_stream())
}

/// Lee lo que quedó en stderr de un comando que falló al arrancar (para el mensaje).
pub async fn drain_text<R: tokio::io::AsyncRead + Unpin>(r: &mut R) -> String {
    let mut buf = Vec::new();
    let _ = tokio::time::timeout(Duration::from_millis(500), r.read_to_end(&mut buf)).await;
    String::from_utf8_lossy(&buf).into_owned()
}

/// IPs del invitado: agente de QEMU en VMs (si está instalado) o interfaces del contenedor.
pub fn guest_ip_cmd(g: &PveGuest) -> Option<String> {
    if !safe_name(&g.node) {
        return None;
    }
    Some(match g.kind {
        GuestKind::Vm => format!("pvesh get /nodes/{}/qemu/{}/agent/network-get-interfaces --output-format json", g.node, g.vmid),
        GuestKind::Lxc => format!("pvesh get /nodes/{}/lxc/{}/interfaces --output-format json", g.node, g.vmid),
    })
}

/// IPv4 que no son loopback, de la salida de [`guest_ip_cmd`].
pub fn parse_guest_ips(raw: &str) -> Vec<String> {
    let v: serde_json::Value = serde_json::from_str(raw.trim()).unwrap_or_default();
    let list = v.get("result").cloned().unwrap_or(v);
    let mut out = Vec::new();
    for it in list.as_array().cloned().unwrap_or_default() {
        // VM: ip-addresses[{ip-address, ip-address-type}]; LXC: inet "a.b.c.d/24".
        if let Some(addrs) = it.get("ip-addresses").and_then(|a| a.as_array()) {
            for a in addrs {
                if text(a, "ip-address-type") == "ipv4" {
                    out.push(text(a, "ip-address"));
                }
            }
        }
        let inet = text(&it, "inet");
        if !inet.is_empty() {
            out.push(inet.split('/').next().unwrap_or_default().to_string());
        }
    }
    out.retain(|ip| !ip.is_empty() && !ip.starts_with("127."));
    out.dedup();
    out
}

/// IPs de todas las VMs y contenedores encendidos, en un solo comando (cada consulta en
/// paralelo, a archivos temporales). `pvesh` llega a los otros nodos del cluster solo.
pub fn all_guest_ips_cmd(inv: &PveInventory) -> Option<String> {
    let mut parts = Vec::new();
    for g in inv.guests.iter().filter(|g| g.running() && !g.template) {
        let Some(cmd) = guest_ip_cmd(g) else { continue };
        parts.push(format!("( timeout 20 {cmd} > \"$d/{}\" 2>/dev/null ) &", g.vmid));
    }
    if parts.is_empty() {
        return None;
    }
    Some(format!(
        "d=$(mktemp -d); {} wait; for f in \"$d\"/*; do [ -s \"$f\" ] || continue; printf '@@AGENTDESK@@ %s\\n' \"${{f##*/}}\"; cat \"$f\"; echo; done; rm -rf \"$d\"",
        parts.join(" ")
    ))
}

/// Salida de [`all_guest_ips_cmd`]: VMID → IPv4.
pub fn parse_all_guest_ips(raw: &str) -> std::collections::HashMap<u32, Vec<String>> {
    let mut out = std::collections::HashMap::new();
    for chunk in raw.split("@@AGENTDESK@@ ").skip(1) {
        let (id, body) = chunk.split_once('\n').unwrap_or((chunk, ""));
        let Ok(vmid) = id.trim().parse::<u32>() else { continue };
        let ips = parse_guest_ips(body);
        if !ips.is_empty() {
            out.insert(vmid, ips);
        }
    }
    out
}

/// Tamaño legible (GiB/MiB).
pub fn human_bytes(b: u64) -> String {
    let g = b as f64 / 1024f64.powi(3);
    if g >= 1. {
        format!("{g:.1} GB")
    } else {
        format!("{:.0} MB", b as f64 / 1024f64.powi(2))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RES: &str = r#"[{"id":"node/pve1","type":"node","node":"pve1","status":"online","cpu":0.05,"maxmem":67108864000,"mem":20000000000},
{"id":"node/pve2","type":"node","node":"pve2","status":"offline"},
{"id":"qemu/100","type":"qemu","vmid":100,"name":"win11","node":"pve1","status":"running","cpu":0.1,"maxcpu":4,"mem":4000000000,"maxmem":8589934592,"uptime":3600,"tags":"prod;windows","template":0},
{"id":"lxc/101","type":"lxc","vmid":101,"name":"agentdesk","node":"pve2","status":"stopped","maxmem":1073741824,"template":0},
{"id":"storage/pve1/local","type":"storage","node":"pve1"}]"#;
    const ST: &str = r#"[{"type":"cluster","name":"casa","nodes":2},{"type":"node","name":"pve1","ip":"10.0.0.1","local":1,"online":1},{"type":"node","name":"pve2","ip":"10.0.0.2","local":0,"online":0}]"#;

    #[test]
    fn parses_cluster() {
        let inv = parse_inventory(&format!("{RES}\n{SEP}\n{ST}\n{SEP}\npve1\n")).unwrap();
        assert_eq!(inv.cluster, "casa");
        assert_eq!(inv.local_node, "pve1");
        assert_eq!(inv.nodes.len(), 2);
        assert_eq!(inv.node_ip("pve2").as_deref(), Some("10.0.0.2"));
        assert_eq!(inv.guests.len(), 2);
        let vm = &inv.guests[0];
        assert_eq!((vm.kind, vm.vmid, vm.running()), (GuestKind::Vm, 100, true));
        assert_eq!(vm.tags, vec!["prod", "windows"]);
        let ct = &inv.guests[1];
        assert_eq!((ct.kind, ct.node.as_str(), ct.running()), (GuestKind::Lxc, "pve2", false));
    }

    #[test]
    fn single_node_without_cluster() {
        let res = r#"[{"type":"qemu","vmid":"105","name":"x","node":"solo","status":"running"}]"#;
        let st = r#"[{"type":"node","name":"solo","ip":"192.168.1.5","local":1}]"#;
        let inv = parse_inventory(&format!("{res}{SEP}{st}{SEP}solo")).unwrap();
        assert!(inv.cluster.is_empty());
        assert_eq!(inv.nodes.len(), 1);
        assert_eq!(inv.guests[0].vmid, 105);
    }

    #[test]
    fn commands_hop_and_sudo() {
        let inv = parse_inventory(&format!("{RES}{SEP}{ST}{SEP}pve1")).unwrap();
        let vm = inv.guests[0].clone();
        let ct = inv.guests[1].clone();
        assert_eq!(terminal_cmd(&inv, "root", &vm).unwrap(), "qm terminal 100");
        assert_eq!(
            terminal_cmd(&inv, "root", &ct).unwrap(),
            "ssh -t -o BatchMode=yes -o StrictHostKeyChecking=accept-new -o LogLevel=ERROR root@10.0.0.2 'pct enter 101'"
        );
        assert!(terminal_cmd(&inv, "admin", &vm).unwrap().starts_with("sudo -n qm terminal"));
        assert_eq!(vncproxy_cmd(&inv, "root", &vm, "Abc12345").unwrap(), "env LC_PVE_TICKET=Abc12345 qm vncproxy 100");
        assert_eq!(power_cmd(&vm, PowerAction::Shutdown).unwrap(), "pvesh create /nodes/pve1/qemu/100/status/shutdown");
        assert!(snapshot_cmd(&vm, "x; rm -rf /").is_none());
        assert!(snapshot_cmd(&vm, "antes_update").is_some());
    }

    #[test]
    fn guest_ips() {
        let vm = r#"{"result":[{"name":"lo","ip-addresses":[{"ip-address":"127.0.0.1","ip-address-type":"ipv4"}]},
{"name":"eth0","ip-addresses":[{"ip-address":"192.168.1.50","ip-address-type":"ipv4"},{"ip-address":"fe80::1","ip-address-type":"ipv6"}]}]}"#;
        assert_eq!(parse_guest_ips(vm), vec!["192.168.1.50"]);
        let ct = r#"[{"name":"lo","inet":"127.0.0.1/8"},{"name":"eth0","inet":"10.1.1.9/24","hwaddr":"aa"}]"#;
        assert_eq!(parse_guest_ips(ct), vec!["10.1.1.9"]);
        let all = format!("@@AGENTDESK@@ 100\n{vm}\n@@AGENTDESK@@ 101\n{ct}\n@@AGENTDESK@@ 102\n");
        let m = parse_all_guest_ips(&all);
        assert_eq!(m.get(&100), Some(&vec!["192.168.1.50".to_string()]));
        assert_eq!(m.get(&101), Some(&vec!["10.1.1.9".to_string()]));
        assert!(!m.contains_key(&102));
    }
}
