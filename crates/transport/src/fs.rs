//! Explorador de archivos v2: listado remoto, operaciones básicas y copias en streaming
//! (sin límite de tamaño, con progreso y cancelación) en ambos sentidos.
//!
//! El mismo motor corre en el visor y en los hosts. Quien envía archivos los lee de a
//! `CHUNK` y los pasa por un canal acotado, así el bucle de sesión intercala los bloques con
//! el video y la entrada en lugar de bloquearse hasta terminar la copia.
//!
//! Seguridad: el visor nunca atiende pedidos de listado del host, y solo acepta archivos
//! que él mismo pidió (`pull`) o que van a su portapapeles (carpeta temporal propia).
//! El host atiende todo solo si la sesión tiene control.
//!
//! Versión 2 (los dos lados saludan con `FsHello { version >= 2 }`; el trabajo se anuncia con
//! `FsJobStartV2`):
//! * Cada archivo termina con `FsItemEnd { sha256 }`. El receptor calcula el SHA-256 de lo que
//!   escribió y solo renombra el `.agentdesk-part` si coincide.
//! * Para archivos de `FS_RESUME_MIN_BYTES` o más, el emisor espera `FsItemAck { offset }`.
//!   Si quedó un `.agentdesk-part` de una copia cortada (con su `.agentdesk-meta` que dice
//!   tamaño y fecha del original), el receptor contesta desde dónde seguir; el emisor manda
//!   solo lo que falta y el hash final cubre el archivo entero.
//! * `FsConflict::Resume` además saltea los archivos que ya están completos.

use agentdesk_protocol::{
    ControlMessage, DataPacket, FsConflict, FsDest, FsDrive, FsEntry, FsOp, FsReply, FS_RESUME_MIN_BYTES,
};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Read, Seek, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::sync::mpsc;
use uuid::Uuid;

/// Tamaño de cada bloque de datos (bien por debajo del máximo de paquete).
pub const CHUNK: usize = 64 * 1024;
const PROGRESS_EVERY: Duration = Duration::from_millis(120);
const PART_SUFFIX: &str = ".agentdesk-part";
/// Al lado del `.agentdesk-part`: "tamaño fecha_ms" del original, para saber si se puede seguir.
const META_SUFFIX: &str = ".agentdesk-meta";
/// Comienzo de los mensajes de error de verificación (esa copia a medias no se guarda).
const HASH_FAIL: &str = "SHA-256 no coincide";
/// Cuánto espera el emisor el `FsItemAck` de un archivo grande.
const ACK_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Debug, Clone)]
pub enum FsEvent {
    /// El otro lado habla el protocolo v2.
    Hello(u32),
    Reply { req_id: u64, result: Result<FsReply, String> },
    Started { job: Uuid, incoming: bool, dest: FsDest, total_bytes: u64, total_files: u32, label: String },
    Progress { job: Uuid, incoming: bool, done_bytes: u64, total_bytes: u64, files_done: u32, total_files: u32, current: String },
    /// `top_level`: lo que quedó en disco del lado receptor (para el portapapeles).
    Finished { job: Uuid, incoming: bool, ok: bool, message: String, dest: FsDest, top_level: Vec<PathBuf> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsRole {
    /// Equipo remoto: atiende pedidos y acepta archivos si `allow` (sesión con control).
    Host { allow: bool },
    /// Técnico: solo acepta lo que pidió y lo que va a su portapapeles.
    Viewer,
}

/// Salida del motor: control (respuestas, veredictos) antes que datos.
pub struct FsOutbox {
    ctrl: mpsc::UnboundedReceiver<DataPacket>,
    data: mpsc::Receiver<DataPacket>,
}

impl FsOutbox {
    /// Siguiente paquete a mandar por el túnel. Nunca termina mientras viva el motor.
    pub async fn recv(&mut self) -> Option<DataPacket> {
        tokio::select! {
            biased;
            Some(p) = self.ctrl.recv() => Some(p),
            Some(p) = self.data.recv() => Some(p),
            else => None,
        }
    }
}

/// Hash de la parte ya recibida de una copia reanudada; lo llena una tarea aparte antes de
/// mandar el `FsItemAck`, así que ya está listo cuando llegan los datos.
type PrefixSlot = Arc<Mutex<Option<Sha256>>>;

struct CurFile {
    file: std::io::BufWriter<std::fs::File>,
    part: PathBuf,
    final_path: PathBuf,
    remaining: u64,
    mtime_ms: i64,
    skip: bool,
    /// v2: se verifica con `FsItemEnd` (y el archivo no se cierra al llegar el último byte).
    verify: bool,
    hasher: Option<Sha256>,
    prefix: Option<PrefixSlot>,
    /// `.agentdesk-meta` (solo archivos reanudables).
    meta: Option<PathBuf>,
}

impl CurFile {
    fn resumable(&self) -> bool {
        self.meta.is_some()
    }
}

/// Qué contestarle al emisor después de `FsItem` (v2, archivos grandes).
enum AckPlan {
    Now(u64),
    /// Seguir desde `offset`: antes hay que calcular el hash de lo que ya está en `part`.
    AfterPrefix { part: PathBuf, offset: u64, slot: PrefixSlot },
}

struct Incoming {
    root: PathBuf,
    dest: FsDest,
    conflict: FsConflict,
    /// Trabajo anunciado con `FsJobStartV2`.
    v2: bool,
    /// Bytes que no hizo falta mandar (reanudados o ya presentes).
    resumed_bytes: u64,
    total_bytes: u64,
    total_files: u32,
    done_bytes: u64,
    files_done: u32,
    cur: Option<CurFile>,
    current_name: String,
    top_level: Vec<PathBuf>,
    /// Nombre de primer nivel → nombre real usado (para "mantener ambos").
    top_map: HashMap<String, String>,
    last_emit: Instant,
}

struct Outgoing {
    cancel: Arc<AtomicBool>,
    dest: FsDest,
    acks: mpsc::UnboundedSender<u64>,
}

pub struct FsEngine {
    role: FsRole,
    ctrl: mpsc::UnboundedSender<DataPacket>,
    data: mpsc::Sender<DataPacket>,
    ev: mpsc::UnboundedSender<FsEvent>,
    incoming: HashMap<Uuid, Incoming>,
    outgoing: HashMap<Uuid, Outgoing>,
    /// Visor: trabajos pedidos con `pull` → carpeta local de destino.
    expected: HashMap<Uuid, PathBuf>,
    get_reqs: HashMap<u64, Uuid>,
    next_req: u64,
    clip_job: Option<Uuid>,
    /// El otro lado respondió el saludo (visor) o lo pidió (host).
    pub peer_ready: bool,
    /// Versión que anunció el otro lado (0 = no saludó con `FsHello`).
    peer_version: u32,
}

impl FsEngine {
    pub fn new(role: FsRole) -> (Self, FsOutbox, mpsc::UnboundedReceiver<FsEvent>) {
        let (ctrl_tx, ctrl_rx) = mpsc::unbounded_channel();
        let (data_tx, data_rx) = mpsc::channel(24);
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        (
            Self {
                role,
                ctrl: ctrl_tx,
                data: data_tx,
                ev: ev_tx,
                incoming: HashMap::new(),
                outgoing: HashMap::new(),
                expected: HashMap::new(),
                get_reqs: HashMap::new(),
                next_req: 1,
                clip_job: None,
                peer_ready: false,
                peer_version: 0,
            },
            FsOutbox { ctrl: ctrl_rx, data: data_rx },
            ev_rx,
        )
    }

    pub fn set_allow(&mut self, allow: bool) {
        if let FsRole::Host { .. } = self.role {
            self.role = FsRole::Host { allow };
        }
    }

    /// El otro lado entiende copias reanudables y verificación por archivo.
    pub fn supports_resume(&self) -> bool {
        self.peer_version >= 2
    }

    /// `Resume` solo existe en v2: a un par viejo se le manda `Overwrite`.
    fn normalize(&self, conflict: FsConflict) -> FsConflict {
        if conflict == FsConflict::Resume && !self.supports_resume() {
            FsConflict::Overwrite
        } else {
            conflict
        }
    }

    fn send_ctrl(&self, msg: ControlMessage) {
        let _ = self.ctrl.send(DataPacket::Control(msg));
    }

    fn emit(&self, ev: FsEvent) {
        let _ = self.ev.send(ev);
    }

    /// ¿Es un mensaje del explorador v2? (para enrutarlo a `handle`).
    pub fn is_fs_message(msg: &ControlMessage) -> bool {
        matches!(
            msg,
            ControlMessage::FsHello { .. }
                | ControlMessage::FsRequest { .. }
                | ControlMessage::FsResponse { .. }
                | ControlMessage::FsJobStart { .. }
                | ControlMessage::FsItem { .. }
                | ControlMessage::FsData { .. }
                | ControlMessage::FsJobEnd { .. }
                | ControlMessage::FsJobResult { .. }
                | ControlMessage::FsItemAck { .. }
                | ControlMessage::FsItemEnd { .. }
                | ControlMessage::FsJobStartV2 { .. }
        )
    }

    /// Host: respuesta al saludo `SessionAction { action: "fs2" }` del visor.
    pub fn accept_hello(&mut self) {
        self.peer_ready = true;
        if matches!(self.role, FsRole::Host { allow: true }) {
            self.send_ctrl(ControlMessage::FsHello { version: agentdesk_protocol::FS_PROTOCOL_VERSION });
        }
    }

    // ------------------------------------------------------------------ iniciadores

    /// Manda una operación al otro lado; la respuesta llega como `FsEvent::Reply`.
    pub fn request(&mut self, op: FsOp) -> u64 {
        let req_id = self.next_req;
        self.next_req += 1;
        if let FsOp::Get { job, .. } = &op {
            self.get_reqs.insert(req_id, *job);
        }
        self.send_ctrl(ControlMessage::FsRequest { req_id, op });
        req_id
    }

    /// Envía archivos locales al otro lado.
    pub fn push(&mut self, job: Uuid, paths: Vec<PathBuf>, dest: FsDest, conflict: FsConflict) {
        if dest == FsDest::Clipboard {
            if let Some(prev) = self.clip_job.replace(job) {
                self.cancel(prev);
            }
        }
        let conflict = self.normalize(conflict);
        let cancel = Arc::new(AtomicBool::new(false));
        let (ack_tx, ack_rx) = mpsc::unbounded_channel();
        self.outgoing.insert(job, Outgoing { cancel: cancel.clone(), dest: dest.clone(), acks: ack_tx });
        let (data, ev) = (self.data.clone(), self.ev.clone());
        let v2 = self.supports_resume();
        tokio::spawn(run_push(job, paths, dest, conflict, data, ev, cancel, v2, ack_rx));
    }

    /// Visor: pide archivos remotos hacia una carpeta local.
    pub fn pull(&mut self, job: Uuid, remote_paths: Vec<String>, local_dest: PathBuf, conflict: FsConflict) {
        let conflict = self.normalize(conflict);
        let dest = FsDest::Dir(local_dest.to_string_lossy().into_owned());
        self.expected.insert(job, local_dest);
        self.request(FsOp::Get { job, paths: remote_paths, dest, conflict });
    }

    pub fn cancel(&mut self, job: Uuid) {
        if let Some(out) = self.outgoing.remove(&job) {
            out.cancel.store(true, Ordering::Release);
            self.emit(FsEvent::Finished {
                job,
                incoming: false,
                ok: false,
                message: "Cancelado".into(),
                dest: out.dest,
                top_level: Vec::new(),
            });
        }
        if let Some(inc) = self.incoming.remove(&job) {
            self.abort_incoming(job, inc, "Cancelado".into(), true);
        } else if self.expected.remove(&job).is_some() {
            self.send_ctrl(ControlMessage::FsJobResult { job, ok: false, message: "Cancelado".into() });
            self.emit(FsEvent::Finished {
                job,
                incoming: true,
                ok: false,
                message: "Cancelado".into(),
                dest: FsDest::Clipboard,
                top_level: Vec::new(),
            });
        }
    }

    /// Hay copias en curso (para avisar antes de cerrar).
    pub fn busy(&self) -> bool {
        !self.incoming.is_empty() || !self.outgoing.is_empty()
    }

    // ------------------------------------------------------------------ entrada

    /// Procesa un mensaje del explorador v2 que llegó por el túnel.
    pub fn handle(&mut self, msg: ControlMessage) {
        match msg {
            ControlMessage::FsHello { version } => {
                self.peer_ready = true;
                self.peer_version = version;
                // El visor contesta el saludo de un host v2 para que el host sepa que puede
                // mandarle trabajos v2 (un host v1 nunca recibe esto).
                if self.role == FsRole::Viewer && version >= 2 {
                    self.send_ctrl(ControlMessage::FsHello { version: agentdesk_protocol::FS_PROTOCOL_VERSION });
                }
                self.emit(FsEvent::Hello(version));
            }
            ControlMessage::FsRequest { req_id, op } => self.on_request(req_id, op),
            ControlMessage::FsResponse { req_id, result } => {
                if let Some(job) = self.get_reqs.remove(&req_id) {
                    if let Err(e) = &result {
                        self.expected.remove(&job);
                        self.emit(FsEvent::Finished {
                            job,
                            incoming: true,
                            ok: false,
                            message: e.clone(),
                            dest: FsDest::Clipboard,
                            top_level: Vec::new(),
                        });
                    }
                }
                self.emit(FsEvent::Reply { req_id, result });
            }
            ControlMessage::FsJobStart { job, dest, conflict, total_bytes, total_files } => {
                self.on_job_start(job, dest, conflict, total_bytes, total_files, false)
            }
            ControlMessage::FsJobStartV2 { job, dest, conflict, total_bytes, total_files } => {
                self.on_job_start(job, dest, conflict, total_bytes, total_files, true)
            }
            ControlMessage::FsItem { job, rel_path, size, is_dir, mtime_ms } => {
                if let Some(mut inc) = self.incoming.remove(&job) {
                    match begin_item(&mut inc, &rel_path, size, is_dir, mtime_ms) {
                        Ok(plan) => {
                            match plan {
                                None => {}
                                Some(AckPlan::Now(offset)) => {
                                    self.send_ctrl(ControlMessage::FsItemAck { job, offset });
                                }
                                Some(AckPlan::AfterPrefix { part, offset, slot }) => {
                                    let ctrl = self.ctrl.clone();
                                    tokio::task::spawn_blocking(move || {
                                        let offset = match hash_prefix(&part, offset) {
                                            Ok(h) => {
                                                *slot.lock().unwrap() = Some(h);
                                                offset
                                            }
                                            Err(_) => {
                                                // No se pudo leer lo que había: se empieza de cero.
                                                let _ = std::fs::OpenOptions::new().write(true).open(&part).and_then(|f| f.set_len(0));
                                                *slot.lock().unwrap() = Some(Sha256::new());
                                                0
                                            }
                                        };
                                        let _ = ctrl.send(DataPacket::Control(ControlMessage::FsItemAck { job, offset }));
                                    });
                                }
                            }
                            self.maybe_progress(job, &mut inc, false);
                            self.incoming.insert(job, inc);
                        }
                        Err(e) => self.abort_incoming(job, inc, e, true),
                    }
                }
            }
            ControlMessage::FsItemAck { job, offset } => {
                if let Some(out) = self.outgoing.get(&job) {
                    let _ = out.acks.send(offset);
                }
            }
            ControlMessage::FsItemEnd { job, sha256 } => {
                if let Some(mut inc) = self.incoming.remove(&job) {
                    match end_item(&mut inc, &sha256) {
                        Ok(()) => {
                            self.maybe_progress(job, &mut inc, false);
                            self.incoming.insert(job, inc);
                        }
                        Err(e) => self.abort_incoming(job, inc, e, true),
                    }
                }
            }
            ControlMessage::FsData { job, data } => {
                if let Some(mut inc) = self.incoming.remove(&job) {
                    match write_data(&mut inc, &data) {
                        Ok(()) => {
                            self.maybe_progress(job, &mut inc, false);
                            self.incoming.insert(job, inc);
                        }
                        Err(e) => self.abort_incoming(job, inc, e, true),
                    }
                }
            }
            ControlMessage::FsJobEnd { job, ok, message } => {
                if let Some(mut inc) = self.incoming.remove(&job) {
                    if !ok {
                        self.abort_incoming(job, inc, message, false);
                    } else if inc.cur.as_ref().is_some_and(|c| c.remaining > 0) {
                        self.abort_incoming(job, inc, "La copia llegó incompleta".into(), true);
                    } else if inc.cur.as_ref().is_some_and(|c| c.verify) {
                        self.abort_incoming(job, inc, "Falta la verificación SHA-256 del último archivo".into(), true);
                    } else {
                        if let Some(c) = inc.cur.take() {
                            if let Err(e) = finish_file(c) {
                                self.abort_incoming(job, inc, e, true);
                                return;
                            }
                        }
                        self.maybe_progress(job, &mut inc, true);
                        let n = inc.files_done;
                        let mut message = format!("{n} archivo(s) recibidos");
                        if inc.v2 {
                            message.push_str(" · SHA-256 verificado");
                            if inc.resumed_bytes > 0 {
                                message.push_str(&format!(" · {} reanudados", human_size(inc.resumed_bytes)));
                            }
                        }
                        self.send_ctrl(ControlMessage::FsJobResult { job, ok: true, message: message.clone() });
                        self.emit(FsEvent::Finished {
                            job,
                            incoming: true,
                            ok: true,
                            message,
                            dest: inc.dest.clone(),
                            top_level: inc.top_level.clone(),
                        });
                    }
                }
            }
            ControlMessage::FsJobResult { job, ok, message } => {
                if let Some(out) = self.outgoing.remove(&job) {
                    if !ok {
                        out.cancel.store(true, Ordering::Release);
                    }
                    if self.clip_job == Some(job) {
                        self.clip_job = None;
                    }
                    self.emit(FsEvent::Finished { job, incoming: false, ok, message, dest: out.dest, top_level: Vec::new() });
                }
            }
            _ => {}
        }
    }

    fn on_request(&mut self, req_id: u64, op: FsOp) {
        let allowed = matches!(self.role, FsRole::Host { allow: true });
        if !allowed {
            self.send_ctrl(ControlMessage::FsResponse {
                req_id,
                result: Err("El equipo remoto no permite acceder a sus archivos en esta sesión".into()),
            });
            return;
        }
        if let FsOp::Get { job, paths, dest, conflict } = op {
            self.send_ctrl(ControlMessage::FsResponse { req_id, result: Ok(FsReply::Done) });
            let paths = paths.into_iter().map(PathBuf::from).collect();
            self.push(job, paths, dest, conflict);
            return;
        }
        let ctrl = self.ctrl.clone();
        tokio::task::spawn_blocking(move || {
            let result = run_op(op);
            let _ = ctrl.send(DataPacket::Control(ControlMessage::FsResponse { req_id, result }));
        });
    }

    fn on_job_start(&mut self, job: Uuid, dest: FsDest, conflict: FsConflict, total_bytes: u64, total_files: u32, v2: bool) {
        let root = match (&self.role, &dest) {
            (_, FsDest::Clipboard) => {
                if matches!(self.role, FsRole::Host { allow: false }) {
                    None
                } else {
                    Some(std::env::temp_dir().join("AgentDesk").join("Clipboard").join(job.to_string()))
                }
            }
            (FsRole::Viewer, FsDest::Dir(_)) => self.expected.remove(&job),
            (FsRole::Host { allow: true }, FsDest::Dir(d)) => Some(PathBuf::from(d)),
            (FsRole::Host { allow: false }, FsDest::Dir(_)) => None,
        };
        let Some(root) = root else {
            self.send_ctrl(ControlMessage::FsJobResult {
                job,
                ok: false,
                message: "Transferencia rechazada".into(),
            });
            return;
        };
        if dest == FsDest::Clipboard {
            if let Err(e) = std::fs::create_dir_all(&root) {
                self.send_ctrl(ControlMessage::FsJobResult { job, ok: false, message: e.to_string() });
                return;
            }
        } else if !root.is_dir() {
            self.send_ctrl(ControlMessage::FsJobResult {
                job,
                ok: false,
                message: format!("No existe la carpeta {}", root.display()),
            });
            return;
        }
        self.emit(FsEvent::Started {
            job,
            incoming: true,
            dest: dest.clone(),
            total_bytes,
            total_files,
            label: root.display().to_string(),
        });
        self.incoming.insert(
            job,
            Incoming {
                root,
                dest,
                conflict,
                v2,
                resumed_bytes: 0,
                total_bytes,
                total_files,
                done_bytes: 0,
                files_done: 0,
                cur: None,
                current_name: String::new(),
                top_level: Vec::new(),
                top_map: HashMap::new(),
                last_emit: Instant::now() - PROGRESS_EVERY,
            },
        );
    }

    fn maybe_progress(&self, job: Uuid, inc: &mut Incoming, force: bool) {
        if force || inc.last_emit.elapsed() >= PROGRESS_EVERY {
            inc.last_emit = Instant::now();
            self.emit(FsEvent::Progress {
                job,
                incoming: true,
                done_bytes: inc.done_bytes,
                total_bytes: inc.total_bytes,
                files_done: inc.files_done,
                total_files: inc.total_files,
                current: inc.current_name.clone(),
            });
        }
    }

    fn abort_incoming(&mut self, job: Uuid, mut inc: Incoming, message: String, tell_sender: bool) {
        if let Some(c) = inc.cur.take() {
            // Una copia grande cortada por un error (no cancelada ni dañada) queda a medias
            // para poder reanudarla.
            let keep = c.resumable() && !c.skip && message != "Cancelado" && !message.starts_with(HASH_FAIL);
            if keep {
                let _ = c.file.into_inner().map(|f| f.sync_all());
            } else {
                drop(c.file);
                let _ = std::fs::remove_file(&c.part);
                if let Some(m) = &c.meta {
                    let _ = std::fs::remove_file(m);
                }
            }
        }
        if inc.dest == FsDest::Clipboard {
            let _ = std::fs::remove_dir_all(&inc.root);
        }
        if tell_sender {
            self.send_ctrl(ControlMessage::FsJobResult { job, ok: false, message: message.clone() });
        }
        self.emit(FsEvent::Finished { job, incoming: true, ok: false, message, dest: inc.dest, top_level: Vec::new() });
    }
}

// ---------------------------------------------------------------------- recepción

/// Ruta relativa segura: solo componentes normales, sin `..`, raíz ni unidad.
pub fn sanitize_rel(rel: &str) -> Option<Vec<String>> {
    let norm = rel.replace('\\', "/");
    let mut parts = Vec::new();
    for c in Path::new(&norm).components() {
        match c {
            Component::Normal(s) => {
                let s = s.to_string_lossy().into_owned();
                if s.contains(':') || s.trim().is_empty() {
                    return None;
                }
                parts.push(s);
            }
            Component::CurDir => {}
            _ => return None,
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts)
    }
}

/// "nombre (2).ext" libre dentro de `dir`.
fn unique_name(dir: &Path, name: &str) -> String {
    let p = Path::new(name);
    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| name.to_string());
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    for i in 2..10_000 {
        let cand = format!("{stem} ({i}){ext}");
        if !dir.join(&cand).exists() {
            return cand;
        }
    }
    format!("{stem} ({}){ext}", Uuid::new_v4().simple())
}

fn begin_item(inc: &mut Incoming, rel: &str, size: u64, is_dir: bool, mtime_ms: i64) -> Result<Option<AckPlan>, String> {
    if let Some(c) = inc.cur.take() {
        if c.remaining > 0 {
            drop_partial(c);
            return Err("La copia llegó incompleta".into());
        }
        if c.verify {
            drop_partial(c);
            return Err("Falta la verificación SHA-256 de un archivo".into());
        }
        finish_file(c)?;
    }
    let mut parts = sanitize_rel(rel).ok_or_else(|| format!("Ruta no válida: {rel}"))?;
    let top = parts[0].clone();
    let mapped = if let Some(m) = inc.top_map.get(&top) {
        m.clone()
    } else {
        let exists = inc.root.join(&top).exists();
        let m = if exists && inc.conflict == FsConflict::KeepBoth { unique_name(&inc.root, &top) } else { top.clone() };
        inc.top_map.insert(top.clone(), m.clone());
        inc.top_level.push(inc.root.join(&m));
        m
    };
    parts[0] = mapped;
    let target = parts.iter().fold(inc.root.clone(), |acc, p| acc.join(p));
    inc.current_name = parts.last().cloned().unwrap_or_default();
    if is_dir {
        std::fs::create_dir_all(&target).map_err(|e| format!("{}: {e}", target.display()))?;
        return Ok(None);
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let big = inc.v2 && size >= FS_RESUME_MIN_BYTES;
    let exists = target.exists();
    // Archivo grande que no hace falta: se le avisa al emisor que no lo mande.
    let already = exists
        && (inc.conflict == FsConflict::Skip
            || (inc.conflict == FsConflict::Resume && same_file(&target, size, mtime_ms)));
    if big && already {
        inc.files_done += 1;
        inc.done_bytes += size;
        inc.resumed_bytes += size;
        return Ok(Some(AckPlan::Now(size)));
    }
    let skip = exists && inc.conflict == FsConflict::Skip;
    let part = if skip { PathBuf::new() } else { with_suffix(&target, PART_SUFFIX) };
    let meta = (big && !skip).then(|| with_suffix(&target, META_SUFFIX));
    let mut plan = None;
    let mut prefix = None;
    let file = if skip {
        // Se descartan los datos: un sumidero que no toca el disco.
        std::fs::OpenOptions::new()
            .write(true)
            .open(if cfg!(windows) { "NUL" } else { "/dev/null" })
            .map_err(|e| e.to_string())?
    } else if let Some(meta) = &meta {
        let tag = format!("{size} {mtime_ms}");
        let prev = resumable_len(&part, meta, &tag, size);
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&part)
            .map_err(|e| format!("{}: {e}", target.display()))?;
        f.set_len(prev).map_err(|e| format!("{}: {e}", target.display()))?;
        f.seek(std::io::SeekFrom::End(0)).map_err(|e| e.to_string())?;
        std::fs::write(meta, &tag).map_err(|e| format!("{}: {e}", meta.display()))?;
        if prev > 0 {
            let slot: PrefixSlot = Arc::new(Mutex::new(None));
            prefix = Some(slot.clone());
            plan = Some(AckPlan::AfterPrefix { part: part.clone(), offset: prev, slot });
            inc.done_bytes += prev;
            inc.resumed_bytes += prev;
        } else {
            plan = Some(AckPlan::Now(0));
        }
        f
    } else {
        std::fs::File::create(&part).map_err(|e| format!("{}: {e}", target.display()))?
    };
    let remaining = match &plan {
        Some(AckPlan::AfterPrefix { offset, .. }) => size - offset,
        _ => size,
    };
    let cur = CurFile {
        file: std::io::BufWriter::with_capacity(256 * 1024, file),
        part,
        final_path: target,
        remaining,
        mtime_ms,
        skip,
        verify: inc.v2,
        hasher: (inc.v2 && prefix.is_none()).then(Sha256::new),
        prefix,
        meta,
    };
    if size == 0 && !inc.v2 {
        inc.files_done += 1;
        finish_file(cur)?;
    } else {
        inc.cur = Some(cur);
    }
    Ok(plan)
}

fn with_suffix(p: &Path, suffix: &str) -> PathBuf {
    let mut s = p.to_path_buf().into_os_string();
    s.push(suffix);
    PathBuf::from(s)
}

/// Mismo tamaño y misma fecha (±2 s: FAT y algunos recursos de red redondean).
fn same_file(path: &Path, size: u64, mtime: i64) -> bool {
    std::fs::metadata(path).is_ok_and(|md| md.is_file() && md.len() == size && (mtime_ms(&md) - mtime).abs() <= 2000)
}

/// Cuánto de `part` sirve para seguir: 0 si no hay copia previa del mismo original. Nunca
/// devuelve el tamaño completo, así siempre llegan datos y el `FsItemEnd` que la verifica.
fn resumable_len(part: &Path, meta: &Path, tag: &str, size: u64) -> u64 {
    let same = std::fs::read_to_string(meta).is_ok_and(|t| t.trim() == tag);
    if !same {
        return 0;
    }
    let len = std::fs::metadata(part).map(|m| m.len()).unwrap_or(0);
    if len > size || size == 0 {
        return 0;
    }
    // Se retrocede al bloque anterior: lo último escrito antes del corte es lo menos confiable.
    let back = len.min(size - 1);
    back - back % CHUNK as u64
}

fn hash_prefix(part: &Path, len: u64) -> std::io::Result<Sha256> {
    let mut f = std::fs::File::open(part)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    let mut left = len;
    while left > 0 {
        let want = (left as usize).min(buf.len());
        let n = f.read(&mut buf[..want])?;
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        h.update(&buf[..n]);
        left -= n as u64;
    }
    Ok(h)
}

fn drop_partial(c: CurFile) {
    drop(c.file);
    if !c.skip {
        let _ = std::fs::remove_file(&c.part);
    }
    if let Some(m) = &c.meta {
        let _ = std::fs::remove_file(m);
    }
}

fn write_data(inc: &mut Incoming, data: &[u8]) -> Result<(), String> {
    let Some(cur) = inc.cur.as_mut() else {
        return Err("Datos sin archivo en curso".into());
    };
    if data.len() as u64 > cur.remaining {
        return Err("El archivo recibido es más grande de lo anunciado".into());
    }
    if !cur.skip {
        cur.file.write_all(data).map_err(|e| format!("{}: {e}", cur.final_path.display()))?;
    }
    if cur.verify && !cur.skip {
        if cur.hasher.is_none() {
            let slot = cur.prefix.take().ok_or("Datos sin hash en curso")?;
            let h = slot.lock().unwrap().take().ok_or("Llegaron datos antes de confirmar la reanudación")?;
            cur.hasher = Some(h);
        }
        if let Some(h) = cur.hasher.as_mut() {
            h.update(data);
        }
    }
    cur.remaining -= data.len() as u64;
    inc.done_bytes += data.len() as u64;
    if cur.remaining == 0 && !cur.verify {
        inc.files_done += 1;
        let c = inc.cur.take().unwrap();
        finish_file(c)?;
    }
    Ok(())
}

/// v2: el emisor terminó el archivo y manda su SHA-256.
fn end_item(inc: &mut Incoming, sha256: &str) -> Result<(), String> {
    let Some(mut cur) = inc.cur.take() else {
        return Err("Verificación sin archivo en curso".into());
    };
    if cur.remaining > 0 || !cur.verify {
        drop_partial(cur);
        return Err("La copia llegó incompleta".into());
    }
    if !cur.skip {
        // Archivo vacío o reanudado sin datos nuevos: el hash puede seguir en la ranura.
        let h = match cur.hasher.take() {
            Some(h) => h,
            None => cur.prefix.take().and_then(|s| s.lock().unwrap().take()).unwrap_or_default(),
        };
        let got = hex_lower(&h.finalize());
        if !got.eq_ignore_ascii_case(sha256.trim()) {
            let name = cur.final_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            drop_partial(cur);
            return Err(format!("{HASH_FAIL} en {name}: el archivo llegó dañado y se descartó"));
        }
    }
    inc.files_done += 1;
    finish_file(cur)
}

fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn finish_file(c: CurFile) -> Result<(), String> {
    if c.skip {
        return Ok(());
    }
    let file = c.file.into_inner().map_err(|e| e.to_string())?;
    if c.mtime_ms > 0 {
        let t = std::time::UNIX_EPOCH + Duration::from_millis(c.mtime_ms as u64);
        let _ = file.set_modified(t);
    }
    drop(file);
    if let Some(m) = &c.meta {
        let _ = std::fs::remove_file(m);
    }
    if c.final_path.exists() {
        // Overwrite (Skip ya se descartó, KeepBoth renombró el primer nivel).
        if c.final_path.is_dir() {
            let _ = std::fs::remove_file(&c.part);
            return Err(format!("{} es una carpeta", c.final_path.display()));
        }
        let _ = std::fs::remove_file(&c.final_path);
    }
    std::fs::rename(&c.part, &c.final_path).map_err(|e| {
        let _ = std::fs::remove_file(&c.part);
        format!("{}: {e}", c.final_path.display())
    })
}

// ---------------------------------------------------------------------- envío

struct PlanItem {
    abs: PathBuf,
    rel: String,
    size: u64,
    is_dir: bool,
    mtime_ms: i64,
}

fn mtime_ms(md: &std::fs::Metadata) -> i64 {
    md.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn plan(paths: &[PathBuf]) -> Result<Vec<PlanItem>, String> {
    let mut out = Vec::new();
    for p in paths {
        let md = std::fs::metadata(p).map_err(|e| format!("{}: {e}", p.display()))?;
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| p.to_string_lossy().trim_end_matches([':', '\\', '/']).replace(':', ""));
        walk(p, name, &md, &mut out, 0);
    }
    Ok(out)
}

fn walk(abs: &Path, rel: String, md: &std::fs::Metadata, out: &mut Vec<PlanItem>, depth: u32) {
    if md.is_dir() {
        out.push(PlanItem { abs: abs.to_path_buf(), rel: rel.clone(), size: 0, is_dir: true, mtime_ms: mtime_ms(md) });
        if depth > 64 {
            return;
        }
        let Ok(rd) = std::fs::read_dir(abs) else { return };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                continue; // evita ciclos de enlaces/uniones
            }
            let Ok(cmd) = e.metadata() else { continue };
            let child_rel = format!("{rel}/{}", e.file_name().to_string_lossy());
            walk(&e.path(), child_rel, &cmd, out, depth + 1);
        }
    } else {
        out.push(PlanItem { abs: abs.to_path_buf(), rel, size: md.len(), is_dir: false, mtime_ms: mtime_ms(md) });
    }
}

async fn run_push(
    job: Uuid,
    paths: Vec<PathBuf>,
    dest: FsDest,
    conflict: FsConflict,
    data: mpsc::Sender<DataPacket>,
    ev: mpsc::UnboundedSender<FsEvent>,
    cancel: Arc<AtomicBool>,
    v2: bool,
    mut acks: mpsc::UnboundedReceiver<u64>,
) {
    let send = |m: ControlMessage| {
        let data = data.clone();
        async move { data.send(DataPacket::Control(m)).await.is_ok() }
    };
    let fail = |message: String| {
        let _ = ev.send(FsEvent::Finished {
            job,
            incoming: false,
            ok: false,
            message,
            dest: dest.clone(),
            top_level: Vec::new(),
        });
    };
    let paths2 = paths.clone();
    let items = match tokio::task::spawn_blocking(move || plan(&paths2)).await {
        Ok(Ok(items)) => items,
        Ok(Err(e)) => {
            let _ = send(ControlMessage::FsJobEnd { job, ok: false, message: e.clone() }).await;
            fail(e);
            return;
        }
        Err(e) => {
            fail(e.to_string());
            return;
        }
    };
    let total_bytes: u64 = items.iter().map(|i| i.size).sum();
    let total_files = items.iter().filter(|i| !i.is_dir).count() as u32;
    let label = match paths.as_slice() {
        [one] => one.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        many => format!("{} elementos", many.len()),
    };
    let _ = ev.send(FsEvent::Started { job, incoming: false, dest: dest.clone(), total_bytes, total_files, label });
    let start = if v2 {
        ControlMessage::FsJobStartV2 { job, dest: dest.clone(), conflict, total_bytes, total_files }
    } else {
        ControlMessage::FsJobStart { job, dest: dest.clone(), conflict, total_bytes, total_files }
    };
    if !send(start).await {
        return;
    }
    let mut done_bytes = 0u64;
    let mut files_done = 0u32;
    let mut last_emit = Instant::now() - PROGRESS_EVERY;
    let mut buf = vec![0u8; CHUNK];
    for it in items {
        if cancel.load(Ordering::Acquire) {
            let _ = send(ControlMessage::FsJobEnd { job, ok: false, message: "Cancelado".into() }).await;
            return;
        }
        let current = Path::new(&it.rel).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut file = None;
        if !it.is_dir {
            match tokio::fs::File::open(&it.abs).await {
                Ok(f) => file = Some(f),
                Err(e) => {
                    let msg = format!("{}: {e}", it.abs.display());
                    let _ = send(ControlMessage::FsJobEnd { job, ok: false, message: msg.clone() }).await;
                    fail(msg);
                    return;
                }
            }
        }
        if !send(ControlMessage::FsItem { job, rel_path: it.rel.clone(), size: it.size, is_dir: it.is_dir, mtime_ms: it.mtime_ms }).await {
            return;
        }
        if let Some(mut f) = file {
            let mut left = it.size;
            let mut hasher = Sha256::new();
            if v2 && it.size >= FS_RESUME_MIN_BYTES {
                // El receptor dice desde dónde seguir (o que ya lo tiene).
                let deadline = Instant::now() + ACK_TIMEOUT;
                let offset = loop {
                    if cancel.load(Ordering::Acquire) {
                        let _ = send(ControlMessage::FsJobEnd { job, ok: false, message: "Cancelado".into() }).await;
                        return;
                    }
                    match tokio::time::timeout(Duration::from_millis(500), acks.recv()).await {
                        Ok(Some(o)) => break o,
                        Ok(None) => return,
                        Err(_) if Instant::now() >= deadline => {
                            let msg = "El otro equipo no respondió a tiempo".to_string();
                            let _ = send(ControlMessage::FsJobEnd { job, ok: false, message: msg.clone() }).await;
                            fail(msg);
                            return;
                        }
                        Err(_) => {}
                    }
                };
                if offset >= it.size {
                    done_bytes += it.size;
                    files_done += 1;
                    continue;
                }
                if offset > 0 {
                    // Lo que ya tiene el receptor no viaja, pero entra en el hash.
                    let mut pre = offset;
                    while pre > 0 {
                        let want = (pre as usize).min(CHUNK);
                        match f.read(&mut buf[..want]).await {
                            Ok(n) if n > 0 => {
                                hasher.update(&buf[..n]);
                                pre -= n as u64;
                            }
                            r => {
                                let msg = match r {
                                    Err(e) => format!("{}: {e}", it.abs.display()),
                                    _ => format!("{} cambió de tamaño durante la copia", it.abs.display()),
                                };
                                let _ = send(ControlMessage::FsJobEnd { job, ok: false, message: msg.clone() }).await;
                                fail(msg);
                                return;
                            }
                        }
                    }
                    left -= offset;
                    done_bytes += offset;
                }
            }
            while left > 0 {
                if cancel.load(Ordering::Acquire) {
                    let _ = send(ControlMessage::FsJobEnd { job, ok: false, message: "Cancelado".into() }).await;
                    return;
                }
                let want = (left as usize).min(CHUNK);
                let n = match f.read(&mut buf[..want]).await {
                    Ok(0) => {
                        let msg = format!("{} cambió de tamaño durante la copia", it.abs.display());
                        let _ = send(ControlMessage::FsJobEnd { job, ok: false, message: msg.clone() }).await;
                        fail(msg);
                        return;
                    }
                    Ok(n) => n,
                    Err(e) => {
                        let msg = format!("{}: {e}", it.abs.display());
                        let _ = send(ControlMessage::FsJobEnd { job, ok: false, message: msg.clone() }).await;
                        fail(msg);
                        return;
                    }
                };
                if v2 {
                    hasher.update(&buf[..n]);
                }
                if !send(ControlMessage::FsData { job, data: buf[..n].to_vec() }).await {
                    return;
                }
                left -= n as u64;
                done_bytes += n as u64;
                if last_emit.elapsed() >= PROGRESS_EVERY {
                    last_emit = Instant::now();
                    let _ = ev.send(FsEvent::Progress {
                        job,
                        incoming: false,
                        done_bytes,
                        total_bytes,
                        files_done,
                        total_files,
                        current: current.clone(),
                    });
                }
            }
            if v2 {
                let sha256 = hex_lower(&hasher.finalize());
                if !send(ControlMessage::FsItemEnd { job, sha256 }).await {
                    return;
                }
            }
            files_done += 1;
        }
    }
    let _ = send(ControlMessage::FsJobEnd { job, ok: true, message: String::new() }).await;
    let _ = ev.send(FsEvent::Progress {
        job,
        incoming: false,
        done_bytes,
        total_bytes,
        files_done,
        total_files,
        current: String::new(),
    });
}

// ---------------------------------------------------------------------- operaciones

fn run_op(op: FsOp) -> Result<FsReply, String> {
    match op {
        FsOp::Drives => Ok(FsReply::Drives { drives: list_drives(), places: list_places() }),
        FsOp::List { path } => list_dir(Path::new(&path)).map(|entries| FsReply::Listing { path, entries }),
        FsOp::Mkdir { path } => std::fs::create_dir(&path).map(|_| FsReply::Done).map_err(|e| io_msg(&path, e)),
        FsOp::Delete { paths } => {
            for p in paths {
                let path = Path::new(&p);
                let r = if path.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) };
                r.map_err(|e| io_msg(&p, e))?;
            }
            Ok(FsReply::Done)
        }
        FsOp::Rename { from, to } => {
            if Path::new(&to).exists() {
                return Err(format!("Ya existe {to}"));
            }
            std::fs::rename(&from, &to).map(|_| FsReply::Done).map_err(|e| io_msg(&from, e))
        }
        FsOp::Get { .. } => Err("operación no válida".into()),
    }
}

/// Ejecuta una operación sobre el disco local (lo usa el panel local del visor).
pub fn run_local_op(op: FsOp) -> Result<FsReply, String> {
    run_op(op)
}

fn io_msg(path: &str, e: std::io::Error) -> String {
    let what = match e.kind() {
        std::io::ErrorKind::PermissionDenied => "acceso denegado".to_string(),
        std::io::ErrorKind::NotFound => "no existe".to_string(),
        std::io::ErrorKind::AlreadyExists => "ya existe".to_string(),
        _ => e.to_string(),
    };
    format!("{path}: {what}")
}

/// Contenido de una carpeta: carpetas primero, orden alfabético sin mayúsculas.
pub fn list_dir(path: &Path) -> Result<Vec<FsEntry>, String> {
    let label = path.display().to_string();
    let rd = std::fs::read_dir(path).map_err(|e| io_msg(&label, e))?;
    let mut entries = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Ok(md) = e.metadata() else {
            entries.push(FsEntry { name, is_dir: false, size: 0, mtime_ms: 0, hidden: true });
            continue;
        };
        #[cfg(windows)]
        let hidden = {
            use std::os::windows::fs::MetadataExt;
            md.file_attributes() & 0x6 != 0 // oculto o sistema
        };
        #[cfg(not(windows))]
        let hidden = name.starts_with('.');
        entries.push(FsEntry { name, is_dir: md.is_dir(), size: if md.is_dir() { 0 } else { md.len() }, mtime_ms: mtime_ms(&md), hidden });
    }
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Ok(entries)
}

/// Accesos rápidos (Escritorio, Documentos, Descargas) del perfil que corre el proceso.
pub fn list_places() -> Vec<FsDrive> {
    let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from) else {
        return Vec::new();
    };
    if home.to_string_lossy().to_lowercase().contains("systemprofile") {
        return Vec::new();
    }
    let mut xdg_dirs: std::collections::HashMap<String, PathBuf> = std::collections::HashMap::new();
    #[cfg(not(windows))]
    {
        let cfg_home = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));
        if let Ok(raw) = std::fs::read_to_string(cfg_home.join("user-dirs.dirs")) {
            for line in raw.lines() {
                let line = line.trim();
                if line.starts_with('#') || line.is_empty() {
                    continue;
                }
                if let Some((k, v)) = line.split_once('=') {
                    let val = v.trim().trim_matches('"');
                    let path = if let Some(rel) = val.strip_prefix("$HOME/") {
                        home.join(rel)
                    } else if val == "$HOME" {
                        home.clone()
                    } else {
                        PathBuf::from(val)
                    };
                    xdg_dirs.insert(k.trim().to_string(), path);
                }
            }
        }
    }

    let candidates = [
        ("Escritorio", "XDG_DESKTOP_DIR", "Desktop"),
        ("Documentos", "XDG_DOCUMENTS_DIR", "Documents"),
        ("Descargas", "XDG_DOWNLOAD_DIR", "Downloads"),
    ];
    let mut out = Vec::new();
    for (label, xdg_key, fallback) in candidates {
        let p = xdg_dirs
            .remove(xdg_key)
            .unwrap_or_else(|| home.join(fallback));
        if p.is_dir() {
            out.push(FsDrive {
                path: p.to_string_lossy().into_owned(),
                label: label.into(),
                total_bytes: 0,
                free_bytes: 0,
                kind: "place".into(),
            });
        }
    }
    out
}

#[cfg(windows)]
pub fn list_drives() -> Vec<FsDrive> {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW};
    let mask = unsafe { GetLogicalDrives() };
    let mut out = Vec::new();
    for i in 0..26u32 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let letter = (b'A' + i as u8) as char;
        let root = format!("{letter}:\\");
        let wide: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
        let pw = PCWSTR(wide.as_ptr());
        let kind = match unsafe { GetDriveTypeW(pw) } {
            2 => "removable",
            3 => "fixed",
            4 => "network",
            5 => "cdrom",
            6 => "fixed",
            _ => continue,
        };
        let mut label = String::new();
        let (mut total, mut free) = (0u64, 0u64);
        // Red: sin consultas (un recurso caído tarda segundos en responder).
        if kind != "network" {
            let mut name = [0u16; 261];
            if unsafe { GetVolumeInformationW(pw, Some(&mut name), None, None, None, None) }.is_ok() {
                let len = name.iter().position(|&c| c == 0).unwrap_or(0);
                label = String::from_utf16_lossy(&name[..len]);
            }
            let _ = unsafe { GetDiskFreeSpaceExW(pw, Some(&mut free), Some(&mut total), None) };
        }
        if label.is_empty() {
            label = match kind {
                "removable" => "Extraíble",
                "network" => "Red",
                "cdrom" => "CD/DVD",
                _ => "Disco local",
            }
            .into();
        }
        out.push(FsDrive { path: root, label, total_bytes: total, free_bytes: free, kind: kind.into() });
    }
    out
}

#[cfg(unix)]
fn statvfs_bytes(path: &str) -> (u64, u64) {
    let Ok(c) = std::ffi::CString::new(path) else {
        return (0, 0);
    };
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } == 0 {
        let block = if st.f_frsize > 0 {
            st.f_frsize as u64
        } else {
            st.f_bsize as u64
        };
        let total = (st.f_blocks as u64).saturating_mul(block);
        let free = (st.f_bavail as u64).saturating_mul(block);
        (total, free)
    } else {
        (0, 0)
    }
}

#[cfg(not(windows))]
pub fn list_drives() -> Vec<FsDrive> {
    #[cfg(target_os = "linux")]
    {
        use std::ffi::CString;

        let mut out = Vec::new();
        let mut seen_paths = std::collections::HashSet::new();
        let mut seen_btrfs_devs = std::collections::HashSet::new();
        let allowed_fs = [
            "ext4", "ext3", "ext2", "btrfs", "xfs", "f2fs", "zfs", "ntfs", "ntfs3", "fuseblk",
            "vfat", "exfat", "nfs", "nfs4", "cifs", "smb3",
        ];

        if let Ok(mounts) = std::fs::read_to_string("/proc/mounts") {
            for line in mounts.lines() {
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() < 3 {
                    continue;
                }
                let dev = parts[0];
                let mount = parts[1].replace("\\040", " ");
                let fstype = parts[2];

                if !allowed_fs.contains(&fstype) {
                    continue;
                }
                if mount.starts_with("/boot")
                    || mount.starts_with("/var/")
                    || mount.starts_with("/snap/")
                    || mount == "/srv"
                    || mount == "/root"
                {
                    continue;
                }
                if fstype == "btrfs" && !seen_btrfs_devs.insert(dev.to_string()) && mount != "/" {
                    // Evitar duplicados de subvolúmenes Btrfs del mismo dispositivo físico.
                    continue;
                }
                if !seen_paths.insert(mount.clone()) {
                    continue;
                }

                let kind = if matches!(fstype, "nfs" | "nfs4" | "cifs" | "smb3") {
                    "network"
                } else if mount.starts_with("/run/media") || mount.starts_with("/media") || mount.starts_with("/mnt") {
                    "removable"
                } else {
                    "fixed"
                };

                let (mut total_bytes, mut free_bytes) = (0u64, 0u64);
                if kind != "network" {
                    if let Ok(c_path) = CString::new(mount.as_str()) {
                        unsafe {
                            let mut st: libc::statvfs = std::mem::zeroed();
                            if libc::statvfs(c_path.as_ptr(), &mut st) == 0 {
                                let frsize = st.f_frsize as u64;
                                total_bytes = (st.f_blocks as u64).saturating_mul(frsize);
                                free_bytes = (st.f_bavail as u64).saturating_mul(frsize);
                            }
                        }
                    }
                }

                let label = if mount == "/" {
                    "Sistema (/)".into()
                } else {
                    std::path::Path::new(&mount)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&mount)
                        .to_string()
                };

                out.push(FsDrive {
                    path: mount,
                    label,
                    total_bytes,
                    free_bytes,
                    kind: kind.into(),
                });
            }
        }

        if out.is_empty() {
            out.push(FsDrive {
                path: "/".into(),
                label: "/".into(),
                total_bytes: 0,
                free_bytes: 0,
                kind: "fixed".into(),
            });
        }
        out
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        let (total, free) = statvfs_bytes("/");
        let root_label = if cfg!(target_os = "macos") {
            "Macintosh HD"
        } else {
            "/"
        };
        let mut out = vec![FsDrive {
            path: "/".into(),
            label: root_label.into(),
            total_bytes: total,
            free_bytes: free,
            kind: "fixed".into(),
        }];
        #[cfg(target_os = "macos")]
        if let Ok(rd) = std::fs::read_dir("/Volumes") {
            for e in rd.flatten() {
                let Ok(ft) = e.file_type() else { continue };
                if ft.is_symlink() || !ft.is_dir() {
                    continue;
                }
                let p = e.path();
                let path_str = p.to_string_lossy().into_owned();
                let label = e.file_name().to_string_lossy().into_owned();
                let (vt, vf) = statvfs_bytes(&path_str);
                out.push(FsDrive {
                    path: path_str,
                    label,
                    total_bytes: vt,
                    free_bytes: vf,
                    kind: "removable".into(),
                });
            }
        }
        out
    }
    #[cfg(not(unix))]
    {
        vec![FsDrive { path: "/".into(), label: "/".into(), total_bytes: 0, free_bytes: 0, kind: "fixed".into() }]
    }
}

/// Tamaño legible ("1,2 MB").
pub fn human_size(bytes: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{bytes} B")
    } else {
        format!("{:.1} {}", v, U[i]).replace('.', ",")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_blocks_escapes() {
        assert_eq!(sanitize_rel("a/b.txt"), Some(vec!["a".into(), "b.txt".into()]));
        assert_eq!(sanitize_rel("a\\b.txt"), Some(vec!["a".into(), "b.txt".into()]));
        assert_eq!(sanitize_rel("../x"), None);
        assert_eq!(sanitize_rel("a/../../x"), None);
        assert_eq!(sanitize_rel("C:\\Windows\\x"), None);
        assert_eq!(sanitize_rel("/etc/passwd"), None);
        assert_eq!(sanitize_rel(""), None);
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("agentdesk-fs-test-{name}-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Copia de punta a punta: host envía una carpeta, el visor la recibe donde la pidió.
    #[tokio::test]
    async fn pull_roundtrip_with_conflicts() {
        let src = tmp("src");
        std::fs::create_dir_all(src.join("dir/sub")).unwrap();
        std::fs::create_dir_all(src.join("dir/empty")).unwrap();
        let big: Vec<u8> = (0..(CHUNK * 3 + 17)).map(|i| (i % 251) as u8).collect();
        std::fs::write(src.join("dir/sub/big.bin"), &big).unwrap();
        std::fs::write(src.join("dir/zero.txt"), b"").unwrap();
        std::fs::write(src.join("solo.txt"), b"hola").unwrap();
        let dst = tmp("dst");
        std::fs::write(dst.join("solo.txt"), b"viejo").unwrap();

        let (mut host, mut host_out, _host_ev) = FsEngine::new(FsRole::Host { allow: true });
        let (mut viewer, mut viewer_out, mut viewer_ev) = FsEngine::new(FsRole::Viewer);
        let job = Uuid::new_v4();
        viewer.pull(
            job,
            vec![src.join("dir").to_string_lossy().into(), src.join("solo.txt").to_string_lossy().into()],
            dst.clone(),
            FsConflict::KeepBoth,
        );
        // Bombea mensajes entre ambos motores hasta que el visor termine.
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut finished = None;
        while finished.is_none() && Instant::now() < deadline {
            tokio::select! {
                Some(DataPacket::Control(m)) = viewer_out.recv() => host.handle_or_hello(m),
                Some(DataPacket::Control(m)) = host_out.recv() => viewer.handle(m),
                Some(ev) = viewer_ev.recv() => {
                    if let FsEvent::Finished { ok, message, incoming: true, .. } = ev {
                        finished = Some((ok, message));
                    }
                }
            }
        }
        let (ok, msg) = finished.expect("terminó");
        assert!(ok, "{msg}");
        assert_eq!(std::fs::read(dst.join("dir/sub/big.bin")).unwrap(), big);
        assert_eq!(std::fs::read(dst.join("dir/zero.txt")).unwrap(), b"");
        assert!(dst.join("dir/empty").is_dir());
        assert_eq!(std::fs::read(dst.join("solo.txt")).unwrap(), b"viejo");
        assert_eq!(std::fs::read(dst.join("solo (2).txt")).unwrap(), b"hola");
        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&dst);
    }

    /// El visor rechaza archivos que no pidió.
    #[tokio::test]
    async fn viewer_rejects_unrequested_dir() {
        let (mut viewer, mut out, _ev) = FsEngine::new(FsRole::Viewer);
        let job = Uuid::new_v4();
        viewer.handle(ControlMessage::FsJobStart {
            job,
            dest: FsDest::Dir("C:\\Windows".into()),
            conflict: FsConflict::Overwrite,
            total_bytes: 1,
            total_files: 1,
        });
        match out.recv().await {
            Some(DataPacket::Control(ControlMessage::FsJobResult { ok: false, .. })) => {}
            other => panic!("esperaba rechazo, llegó {other:?}"),
        }
    }

    /// Saludo v2 completo (host → visor → host) y bombeo hasta que el visor termine el trabajo.
    async fn pull_v2(src: Vec<String>, dst: &Path, conflict: FsConflict) -> (bool, String) {
        let (mut host, mut host_out, _host_ev) = FsEngine::new(FsRole::Host { allow: true });
        let (mut viewer, mut viewer_out, mut viewer_ev) = FsEngine::new(FsRole::Viewer);
        host.accept_hello();
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut started = false;
        let mut finished = None;
        while finished.is_none() && Instant::now() < deadline {
            if !started && host.supports_resume() && viewer.supports_resume() {
                started = true;
                viewer.pull(Uuid::new_v4(), src.clone(), dst.to_path_buf(), conflict);
            }
            tokio::select! {
                Some(DataPacket::Control(m)) = viewer_out.recv() => host.handle(m),
                Some(DataPacket::Control(m)) = host_out.recv() => viewer.handle(m),
                Some(ev) = viewer_ev.recv() => {
                    if let FsEvent::Finished { ok, message, incoming: true, .. } = ev {
                        finished = Some((ok, message));
                    }
                }
            }
        }
        finished.expect("terminó")
    }

    fn pattern(len: usize, seed: u8) -> Vec<u8> {
        (0..len).map(|i| ((i * 7 + seed as usize) % 253) as u8).collect()
    }

    #[tokio::test]
    async fn v2_verifies_sha256() {
        let src = tmp("v2src");
        let big = pattern(FS_RESUME_MIN_BYTES as usize * 2 + 123, 1);
        std::fs::write(src.join("big.bin"), &big).unwrap();
        std::fs::write(src.join("chico.txt"), b"hola").unwrap();
        std::fs::write(src.join("vacio.txt"), b"").unwrap();
        let dst = tmp("v2dst");
        let paths = ["big.bin", "chico.txt", "vacio.txt"].iter().map(|n| src.join(n).to_string_lossy().into_owned()).collect();
        let (ok, msg) = pull_v2(paths, &dst, FsConflict::Overwrite).await;
        assert!(ok, "{msg}");
        assert!(msg.contains("SHA-256 verificado"), "{msg}");
        assert_eq!(std::fs::read(dst.join("big.bin")).unwrap(), big);
        assert_eq!(std::fs::read(dst.join("chico.txt")).unwrap(), b"hola");
        assert_eq!(std::fs::read(dst.join("vacio.txt")).unwrap(), b"");
        assert!(!with_suffix(&dst.join("big.bin"), META_SUFFIX).exists());
        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&dst);
    }

    fn fake_partial(src_file: &Path, dst_file: &Path, keep: usize, corrupt: bool) {
        let data = std::fs::read(src_file).unwrap();
        let mut part = data[..keep].to_vec();
        if corrupt {
            part[10] ^= 0xFF;
        }
        std::fs::write(with_suffix(dst_file, PART_SUFFIX), &part).unwrap();
        let md = std::fs::metadata(src_file).unwrap();
        std::fs::write(with_suffix(dst_file, META_SUFFIX), format!("{} {}", data.len(), mtime_ms(&md))).unwrap();
    }

    #[tokio::test]
    async fn v2_resumes_cut_copy() {
        let src = tmp("ressrc");
        let big = pattern(FS_RESUME_MIN_BYTES as usize * 3 + 999, 2);
        std::fs::write(src.join("big.bin"), &big).unwrap();
        let dst = tmp("resdst");
        fake_partial(&src.join("big.bin"), &dst.join("big.bin"), big.len() / 2 + 5, false);
        let (ok, msg) = pull_v2(vec![src.join("big.bin").to_string_lossy().into()], &dst, FsConflict::Resume).await;
        assert!(ok, "{msg}");
        assert!(msg.contains("reanudados"), "{msg}");
        assert_eq!(std::fs::read(dst.join("big.bin")).unwrap(), big);
        assert!(!with_suffix(&dst.join("big.bin"), PART_SUFFIX).exists());
        assert!(!with_suffix(&dst.join("big.bin"), META_SUFFIX).exists());

        // Segunda vez en modo reanudar: ya está completo y no se manda de nuevo.
        let (ok, msg) = pull_v2(vec![src.join("big.bin").to_string_lossy().into()], &dst, FsConflict::Resume).await;
        assert!(ok, "{msg}");
        assert!(msg.contains("reanudados"), "{msg}");
        assert_eq!(std::fs::read(dst.join("big.bin")).unwrap(), big);
        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&dst);
    }

    #[tokio::test]
    async fn v2_rejects_corrupt_partial() {
        let src = tmp("badsrc");
        let big = pattern(FS_RESUME_MIN_BYTES as usize * 2, 3);
        std::fs::write(src.join("big.bin"), &big).unwrap();
        let dst = tmp("baddst");
        fake_partial(&src.join("big.bin"), &dst.join("big.bin"), big.len() - 100, true);
        let (ok, msg) = pull_v2(vec![src.join("big.bin").to_string_lossy().into()], &dst, FsConflict::Resume).await;
        assert!(!ok);
        assert!(msg.starts_with(HASH_FAIL), "{msg}");
        assert!(!dst.join("big.bin").exists());
        assert!(!with_suffix(&dst.join("big.bin"), PART_SUFFIX).exists());
        // Reintento: sin la copia dañada, sale completo.
        let (ok, msg) = pull_v2(vec![src.join("big.bin").to_string_lossy().into()], &dst, FsConflict::Resume).await;
        assert!(ok, "{msg}");
        assert_eq!(std::fs::read(dst.join("big.bin")).unwrap(), big);
        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&dst);
    }

    #[test]
    fn resume_is_downgraded_for_old_peers() {
        let (e, _o, _ev) = FsEngine::new(FsRole::Viewer);
        assert_eq!(e.normalize(FsConflict::Resume), FsConflict::Overwrite);
    }

    impl FsEngine {
        fn handle_or_hello(&mut self, m: ControlMessage) {
            self.handle(m)
        }
    }

    /// Copiar en el remoto: el host empuja al portapapeles del visor (con carpeta y archivo grande).
    #[tokio::test]
    async fn host_clipboard_push_reaches_viewer() {
        let src = tmp("clipsrc");
        std::fs::create_dir_all(src.join("carpeta/sub")).unwrap();
        std::fs::write(src.join("carpeta/sub/a.txt"), b"hola").unwrap();
        let big = pattern(FS_RESUME_MIN_BYTES as usize * 2 + 7, 3);
        std::fs::write(src.join("big.bin"), &big).unwrap();
        let (mut host, mut host_out, _host_ev) = FsEngine::new(FsRole::Host { allow: true });
        let (mut viewer, mut viewer_out, mut viewer_ev) = FsEngine::new(FsRole::Viewer);
        host.accept_hello();
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut started = false;
        let mut finished = None;
        while finished.is_none() && Instant::now() < deadline {
            if !started && host.supports_resume() && viewer.supports_resume() {
                started = true;
                host.push(Uuid::new_v4(), vec![src.join("carpeta"), src.join("big.bin")], FsDest::Clipboard, FsConflict::Overwrite);
            }
            tokio::select! {
                Some(DataPacket::Control(m)) = viewer_out.recv() => host.handle(m),
                Some(DataPacket::Control(m)) = host_out.recv() => viewer.handle(m),
                Some(ev) = viewer_ev.recv() => {
                    if let FsEvent::Finished { ok, message, incoming: true, top_level, .. } = ev {
                        finished = Some((ok, message, top_level));
                    }
                }
            }
        }
        let (ok, msg, top) = finished.expect("terminó");
        assert!(ok, "{msg}");
        assert_eq!(top.len(), 2, "{top:?}");
        assert_eq!(std::fs::read(top[0].join("sub/a.txt")).unwrap(), b"hola");
        assert_eq!(std::fs::read(&top[1]).unwrap(), big);
        let _ = std::fs::remove_dir_all(&src);
    }
}
