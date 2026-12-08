//! Explorador de archivos sobre SFTP para servidores Linux (con agente o SSH directo).
//!
//! El explorador de dos paneles (`file_browser`) habla con un "motor" mandando `FsCmd` y
//! recibiendo `FsEvent`. Con los equipos de escritorio ese motor es el `FsEngine` del canal
//! de la sesión; con los servidores Linux es este: atiende los mismos pedidos (unidades,
//! listar, crear carpeta, borrar, renombrar, subir y bajar con reanudación) sobre el
//! subsistema SFTP de la misma conexión SSH de la terminal. Así no hace falta nada nuevo en
//! el agente ni en el servidor: alcanza con que el `sshd` del equipo tenga SFTP (viene
//! activado en todas las distribuciones).

use crate::file_browser::FsCmd;
use agentdesk_protocol::{FsConflict, FsDest, FsDrive, FsEntry, FsOp, FsReply};
use agentdesk_transport::fs::FsEvent;
use russh_sftp::client::fs::Metadata;
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::OpenFlags;
use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, UNIX_EPOCH};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc::{self, UnboundedReceiver};
use uuid::Uuid;

/// Versión del explorador que se anuncia a la interfaz (2 = copias reanudables).
const SFTP_FS_VERSION: u32 = 2;
const CHUNK: usize = 256 * 1024;
const PROGRESS_EVERY: Duration = Duration::from_millis(150);

pub trait SftpIo: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> SftpIo for T {}

pub type SftpStream = Box<dyn SftpIo>;
pub type OpenFuture = Pin<Box<dyn Future<Output = Result<SftpStream, String>> + Send>>;
/// Abre un canal nuevo con el subsistema `sftp` (en la conexión SSH viva de la terminal).
pub type Opener = Arc<dyn Fn() -> OpenFuture + Send + Sync>;

/// Sesión SFTP perezosa: se abre al primer pedido y se vuelve a abrir si la conexión SSH se
/// cortó y la terminal se reconectó.
struct Conn {
    opener: Opener,
    sess: tokio::sync::Mutex<Option<Arc<SftpSession>>>,
}

impl Conn {
    async fn get(&self) -> Result<Arc<SftpSession>, String> {
        let mut g = self.sess.lock().await;
        if let Some(s) = g.as_ref() {
            return Ok(s.clone());
        }
        let stream = tokio::time::timeout(Duration::from_secs(20), (self.opener)())
            .await
            .map_err(|_| "El servidor no respondió al abrir SFTP".to_string())??;
        let cfg = russh_sftp::client::Config { request_timeout_secs: 30, ..Default::default() };
        let s = SftpSession::new_with_config(stream, cfg).await.map_err(|e| {
            format!("No se pudo abrir SFTP en el servidor ({e}). ¿Tiene habilitado el subsistema sftp en sshd?")
        })?;
        let s = Arc::new(s);
        *g = Some(s.clone());
        Ok(s)
    }

    /// Descarta la sesión si es la que falló (la próxima vez se abre otra).
    async fn reset(&self, old: &Arc<SftpSession>) {
        let mut g = self.sess.lock().await;
        if g.as_ref().is_some_and(|s| Arc::ptr_eq(s, old)) {
            *g = None;
        }
    }

    async fn alive(s: &SftpSession) -> bool {
        matches!(tokio::time::timeout(Duration::from_secs(5), s.canonicalize(".")).await, Ok(Ok(_)))
    }

    /// Corre `f`; si falla porque se cayó la conexión, la reabre y lo intenta una vez más.
    async fn run<T, F, Fut>(&self, f: F) -> Result<T, String>
    where
        F: Fn(Arc<SftpSession>) -> Fut,
        Fut: Future<Output = Result<T, String>>,
    {
        let s = self.get().await?;
        match f(s.clone()).await {
            Ok(v) => Ok(v),
            Err(e) => {
                if Self::alive(&s).await {
                    return Err(e);
                }
                self.reset(&s).await;
                let s = self.get().await?;
                f(s).await
            }
        }
    }
}

fn sftp_err(e: impl std::fmt::Display) -> String {
    let t = e.to_string();
    let l = t.to_ascii_lowercase();
    if l.contains("permission denied") {
        "Permiso denegado".into()
    } else if l.contains("no such file") {
        "No existe".into()
    } else {
        t
    }
}

pub fn join_remote(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

fn remote_base(path: &str) -> String {
    let t = path.trim_end_matches('/');
    t.rsplit('/').next().filter(|s| !s.is_empty()).unwrap_or(t).to_string()
}

fn mtime_ms(m: &Metadata) -> i64 {
    m.mtime.map(|t| t as i64 * 1000).unwrap_or(0)
}

/// "nombre (2).ext" a partir de `name` (para «conservar ambos»).
pub fn numbered_name(name: &str, i: u32) -> String {
    match name.rfind('.') {
        Some(dot) if dot > 0 => format!("{} ({i}){}", &name[..dot], &name[dot..]),
        _ => format!("{name} ({i})"),
    }
}

// ------------------------------------------------------------------------- pedidos

async fn list(s: &SftpSession, path: &str) -> Result<Vec<FsEntry>, String> {
    let rd = s.read_dir(path).await.map_err(sftp_err)?;
    let mut out = Vec::new();
    for e in rd {
        let name = e.file_name();
        if name == "." || name == ".." {
            continue;
        }
        let mut md = e.metadata();
        if md.is_symlink() {
            // Enlace: se muestra como lo que apunta (carpeta o archivo).
            if let Ok(t) = s.metadata(join_remote(path, &name)).await {
                md = t;
            }
        }
        out.push(FsEntry {
            hidden: name.starts_with('.'),
            is_dir: md.is_dir(),
            size: if md.is_dir() { 0 } else { md.size.unwrap_or(0) },
            mtime_ms: mtime_ms(&md),
            name,
        });
    }
    Ok(out)
}

async fn drives(s: &SftpSession) -> (Vec<FsDrive>, Vec<FsDrive>) {
    let (total, free) = match s.fs_info("/").await {
        Ok(Some(v)) => (v.blocks * v.fragment_size, v.blocks_avail * v.fragment_size),
        _ => (0, 0),
    };
    let drives = vec![FsDrive { path: "/".into(), label: "Raíz (/)".into(), total_bytes: total, free_bytes: free, kind: "fixed".into() }];
    let mut places = Vec::new();
    if let Ok(home) = s.canonicalize(".").await {
        if home != "/" {
            places.push(FsDrive { path: home, label: "Inicio".into(), total_bytes: 0, free_bytes: 0, kind: "place".into() });
        }
    }
    for (p, label) in [("/tmp", "Temporales (/tmp)"), ("/var/log", "Registros (/var/log)"), ("/etc", "Configuración (/etc)")] {
        if s.metadata(p).await.is_ok_and(|m| m.is_dir()) {
            places.push(FsDrive { path: p.into(), label: label.into(), total_bytes: 0, free_bytes: 0, kind: "place".into() });
        }
    }
    (drives, places)
}

/// Borra archivos o carpetas completas (los enlaces se borran sin seguirlos).
fn remove_tree<'a>(s: &'a SftpSession, path: String) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
    Box::pin(async move {
        let md = s.symlink_metadata(path.clone()).await.map_err(sftp_err)?;
        if md.is_dir() {
            for e in s.read_dir(path.clone()).await.map_err(sftp_err)? {
                let n = e.file_name();
                if n == "." || n == ".." {
                    continue;
                }
                remove_tree(s, join_remote(&path, &n)).await?;
            }
            s.remove_dir(path).await.map_err(sftp_err)
        } else {
            s.remove_file(path).await.map_err(sftp_err)
        }
    })
}

async fn run_op(conn: &Conn, op: FsOp) -> Result<FsReply, String> {
    match op {
        FsOp::Drives => conn
            .run(|s| async move {
                let (drives, places) = drives(&s).await;
                Ok(FsReply::Drives { drives, places })
            })
            .await,
        FsOp::List { path } => conn
            .run(|s| {
                let path = path.clone();
                async move {
                    let entries = list(&s, &path).await?;
                    Ok(FsReply::Listing { path, entries })
                }
            })
            .await,
        FsOp::Mkdir { path } => conn
            .run(|s| {
                let path = path.clone();
                async move { s.create_dir(path).await.map_err(sftp_err).map(|_| FsReply::Done) }
            })
            .await,
        FsOp::Rename { from, to } => conn
            .run(|s| {
                let (from, to) = (from.clone(), to.clone());
                async move { s.rename(from, to).await.map_err(sftp_err).map(|_| FsReply::Done) }
            })
            .await,
        FsOp::Delete { paths } => conn
            .run(|s| {
                let paths = paths.clone();
                async move {
                    for p in paths {
                        if p.trim_end_matches('/').is_empty() {
                            return Err("No se puede borrar la raíz".into());
                        }
                        remove_tree(&s, p).await?;
                    }
                    Ok(FsReply::Done)
                }
            })
            .await,
        FsOp::Get { .. } => Err("No disponible por SFTP".into()),
    }
}

// ------------------------------------------------------------------------- copias

/// Un elemento a copiar: ruta relativa (con `/`) bajo la carpeta destino.
struct Item {
    rel: String,
    is_dir: bool,
    size: u64,
    mtime_ms: i64,
    src: String,
}

struct Job {
    job: Uuid,
    incoming: bool,
    dest: String,
    conflict: FsConflict,
    cancel: Arc<AtomicBool>,
    ev: std::sync::mpsc::Sender<FsEvent>,
    done: u64,
    total: u64,
    files_done: u32,
    total_files: u32,
    last: Instant,
    resumed: u64,
    skipped: u32,
}

impl Job {
    fn progress(&mut self, current: &str, force: bool) {
        if force || self.last.elapsed() >= PROGRESS_EVERY {
            self.last = Instant::now();
            let _ = self.ev.send(FsEvent::Progress {
                job: self.job,
                incoming: self.incoming,
                done_bytes: self.done,
                total_bytes: self.total,
                files_done: self.files_done,
                total_files: self.total_files,
                current: current.to_string(),
            });
        }
    }

    fn check(&self) -> Result<(), String> {
        if self.cancel.load(Ordering::Relaxed) {
            Err("Cancelado".into())
        } else {
            Ok(())
        }
    }

    fn finish(&self, res: Result<(), String>) {
        let (ok, message) = match res {
            Ok(()) => {
                let verb = if self.incoming { "descargados" } else { "subidos" };
                let mut m = format!("{} archivo(s) {verb} por SFTP", self.files_done.saturating_sub(self.skipped));
                if self.skipped > 0 {
                    m.push_str(&format!(" · {} ya estaban", self.skipped));
                }
                if self.resumed > 0 {
                    m.push_str(&format!(" · {} reanudados", agentdesk_transport::fs::human_size(self.resumed)));
                }
                (true, m)
            }
            Err(e) => (false, e),
        };
        let _ = self.ev.send(FsEvent::Finished {
            job: self.job,
            incoming: self.incoming,
            ok,
            message,
            dest: FsDest::Dir(self.dest.clone()),
            top_level: Vec::new(),
        });
    }
}

fn local_mtime_ms(m: &std::fs::Metadata) -> i64 {
    m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Recorre lo local que se va a subir.
fn walk_local(path: &Path, rel: String, out: &mut Vec<Item>) -> Result<(), String> {
    let md = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if md.is_dir() {
        out.push(Item { rel: rel.clone(), is_dir: true, size: 0, mtime_ms: local_mtime_ms(&md), src: path.to_string_lossy().into_owned() });
        let mut kids: Vec<_> = std::fs::read_dir(path).map_err(|e| format!("{}: {e}", path.display()))?.flatten().collect();
        kids.sort_by_key(|e| e.file_name());
        for k in kids {
            let name = k.file_name().to_string_lossy().into_owned();
            walk_local(&k.path(), format!("{rel}/{name}"), out)?;
        }
    } else {
        out.push(Item { rel, is_dir: false, size: md.len(), mtime_ms: local_mtime_ms(&md), src: path.to_string_lossy().into_owned() });
    }
    Ok(())
}

/// Recorre lo remoto que se va a bajar (los enlaces a carpetas no se siguen para no entrar en
/// bucles; los enlaces a archivos se bajan como archivos).
fn walk_remote<'a>(s: &'a SftpSession, path: String, rel: String, out: &'a mut Vec<Item>) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
    Box::pin(async move {
        let lmd = s.symlink_metadata(path.clone()).await.map_err(|e| format!("{path}: {}", sftp_err(e)))?;
        let md = if lmd.is_symlink() { s.metadata(path.clone()).await.unwrap_or(lmd.clone()) } else { lmd.clone() };
        if md.is_dir() && !lmd.is_symlink() {
            out.push(Item { rel: rel.clone(), is_dir: true, size: 0, mtime_ms: mtime_ms(&md), src: path.clone() });
            let mut kids: Vec<String> = s
                .read_dir(path.clone())
                .await
                .map_err(|e| format!("{path}: {}", sftp_err(e)))?
                .map(|e| e.file_name())
                .filter(|n| n != "." && n != "..")
                .collect();
            kids.sort();
            for n in kids {
                walk_remote(s, join_remote(&path, &n), format!("{rel}/{n}"), out).await?;
            }
        } else if md.is_dir() {
            // Enlace a carpeta: se crea la carpeta vacía.
            out.push(Item { rel, is_dir: true, size: 0, mtime_ms: mtime_ms(&md), src: path });
        } else if md.is_regular() {
            out.push(Item { rel, is_dir: false, size: md.size.unwrap_or(0), mtime_ms: mtime_ms(&md), src: path });
        }
        // Sockets, dispositivos y tuberías se saltean.
        Ok(())
    })
}

/// Nombre final de cada elemento de primer nivel según el conflicto.
async fn map_top<F, Fut>(items: &mut [Item], conflict: FsConflict, exists: F)
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = bool>,
{
    if conflict != FsConflict::KeepBoth {
        return;
    }
    let mut renames: HashMap<String, String> = HashMap::new();
    for it in items.iter() {
        if it.rel.contains('/') || renames.contains_key(&it.rel) {
            continue;
        }
        if exists(it.rel.clone()).await {
            let mut i = 2;
            let mut cand = numbered_name(&it.rel, i);
            while exists(cand.clone()).await && i < 10_000 {
                i += 1;
                cand = numbered_name(&it.rel, i);
            }
            renames.insert(it.rel.clone(), cand);
        }
    }
    if renames.is_empty() {
        return;
    }
    for it in items.iter_mut() {
        let (top, rest) = match it.rel.split_once('/') {
            Some((t, r)) => (t.to_string(), Some(r.to_string())),
            None => (it.rel.clone(), None),
        };
        if let Some(n) = renames.get(&top) {
            it.rel = match rest {
                Some(r) => format!("{n}/{r}"),
                None => n.clone(),
            };
        }
    }
}

/// Qué hacer con un archivo que ya existe en el destino.
enum Plan {
    Write,
    Skip,
    ResumeFrom(u64),
}

fn plan_for(conflict: FsConflict, existing: Option<(u64, i64)>, size: u64, mtime: i64) -> Plan {
    match (conflict, existing) {
        (_, None) => Plan::Write,
        (FsConflict::Skip, Some(_)) => Plan::Skip,
        (FsConflict::Resume, Some((len, m))) if len == size && (m / 1000 == mtime / 1000 || size == 0) => Plan::Skip,
        (FsConflict::Resume, Some((len, _))) if len > 0 && len < size => Plan::ResumeFrom(len),
        _ => Plan::Write,
    }
}

async fn push(conn: Arc<Conn>, j: &mut Job, paths: Vec<PathBuf>) -> Result<(), String> {
    let mut items = Vec::new();
    for p in &paths {
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.to_string_lossy().into_owned());
        walk_local(p, name, &mut items)?;
    }
    let s = conn.get().await?;
    let dest = j.dest.clone();
    {
        let s2 = s.clone();
        let d2 = dest.clone();
        map_top(&mut items, j.conflict, move |n| {
            let s = s2.clone();
            let p = join_remote(&d2, &n);
            async move { s.try_exists(p).await.unwrap_or(false) }
        })
        .await;
    }
    j.total = items.iter().map(|i| i.size).sum();
    j.total_files = items.iter().filter(|i| !i.is_dir).count() as u32;
    let label = match paths.as_slice() {
        [one] => one.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        many => format!("{} elementos", many.len()),
    };
    let _ = j.ev.send(FsEvent::Started {
        job: j.job,
        incoming: false,
        dest: FsDest::Dir(dest.clone()),
        total_bytes: j.total,
        total_files: j.total_files,
        label,
    });
    let mut buf = vec![0u8; CHUNK];
    for it in &items {
        j.check()?;
        let target = join_remote(&dest, &it.rel);
        if it.is_dir {
            if !s.try_exists(target.clone()).await.unwrap_or(false) {
                s.create_dir(target.clone()).await.map_err(|e| format!("{target}: {}", sftp_err(e)))?;
            }
            continue;
        }
        let existing = s.metadata(target.clone()).await.ok().filter(|m| !m.is_dir()).map(|m| (m.size.unwrap_or(0), mtime_ms(&m)));
        let plan = plan_for(j.conflict, existing, it.size, it.mtime_ms);
        let (mut remote, start) = match plan {
            Plan::Skip => {
                j.done += it.size;
                j.files_done += 1;
                j.skipped += 1;
                j.progress(&it.rel, false);
                continue;
            }
            Plan::Write => (
                s.create(target.clone()).await.map_err(|e| format!("{target}: {}", sftp_err(e)))?,
                0,
            ),
            Plan::ResumeFrom(off) => {
                let mut f = s.open_with_flags(target.clone(), OpenFlags::WRITE).await.map_err(|e| format!("{target}: {}", sftp_err(e)))?;
                f.seek(std::io::SeekFrom::Start(off)).await.map_err(|e| format!("{target}: {e}"))?;
                j.resumed += off;
                (f, off)
            }
        };
        let mut local = tokio::fs::File::open(&it.src).await.map_err(|e| format!("{}: {e}", it.src))?;
        if start > 0 {
            local.seek(std::io::SeekFrom::Start(start)).await.map_err(|e| format!("{}: {e}", it.src))?;
            j.done += start;
        }
        loop {
            if let Err(e) = j.check() {
                let _ = remote.shutdown().await;
                return Err(e);
            }
            let n = local.read(&mut buf).await.map_err(|e| format!("{}: {e}", it.src))?;
            if n == 0 {
                break;
            }
            remote.write_all(&buf[..n]).await.map_err(|e| format!("{target}: {}", sftp_err(e)))?;
            j.done += n as u64;
            j.progress(&it.rel, false);
        }
        remote.shutdown().await.map_err(|e| format!("{target}: {}", sftp_err(e)))?;
        // Conserva la fecha de modificación (como el explorador de escritorio).
        if it.mtime_ms > 0 {
            let mut attrs = Metadata::empty();
            let secs = (it.mtime_ms / 1000) as u32;
            attrs.mtime = Some(secs);
            attrs.atime = Some(secs);
            let _ = s.set_metadata(target.clone(), attrs).await;
        }
        j.files_done += 1;
        j.progress(&it.rel, false);
    }
    j.progress("", true);
    Ok(())
}

/// Nombre libre para un archivo o carpeta local (la ruta no existe).
fn local_exists(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok()
}

async fn pull(conn: Arc<Conn>, j: &mut Job, paths: Vec<String>) -> Result<(), String> {
    let s = conn.get().await?;
    let mut items = Vec::new();
    for p in &paths {
        walk_remote(&s, p.clone(), remote_base(p), &mut items).await?;
    }
    let dest = PathBuf::from(&j.dest);
    if !dest.is_dir() {
        return Err(format!("No existe la carpeta {}", dest.display()));
    }
    {
        let d2 = dest.clone();
        map_top(&mut items, j.conflict, move |n| {
            let p = d2.join(n);
            async move { local_exists(&p) }
        })
        .await;
    }
    j.total = items.iter().map(|i| i.size).sum();
    j.total_files = items.iter().filter(|i| !i.is_dir).count() as u32;
    let label = match paths.as_slice() {
        [one] => remote_base(one),
        many => format!("{} elementos", many.len()),
    };
    let _ = j.ev.send(FsEvent::Started {
        job: j.job,
        incoming: true,
        dest: FsDest::Dir(j.dest.clone()),
        total_bytes: j.total,
        total_files: j.total_files,
        label,
    });
    let mut buf = vec![0u8; CHUNK];
    for it in &items {
        j.check()?;
        // Nombres que Windows no acepta (`:` `*` `?`…) se reemplazan por `_`.
        let mut target = dest.clone();
        for seg in it.rel.split('/') {
            target.push(local_safe_name(seg));
        }
        if it.is_dir {
            tokio::fs::create_dir_all(&target).await.map_err(|e| format!("{}: {e}", target.display()))?;
            continue;
        }
        if let Some(parent) = target.parent() {
            let _ = tokio::fs::create_dir_all(parent).await;
        }
        let existing = std::fs::metadata(&target).ok().filter(|m| m.is_file()).map(|m| (m.len(), local_mtime_ms(&m)));
        let plan = plan_for(j.conflict, existing, it.size, it.mtime_ms);
        let (mut local, start) = match plan {
            Plan::Skip => {
                j.done += it.size;
                j.files_done += 1;
                j.skipped += 1;
                j.progress(&it.rel, false);
                continue;
            }
            Plan::Write => (tokio::fs::File::create(&target).await.map_err(|e| format!("{}: {e}", target.display()))?, 0),
            Plan::ResumeFrom(off) => {
                let mut f = tokio::fs::OpenOptions::new()
                    .write(true)
                    .open(&target)
                    .await
                    .map_err(|e| format!("{}: {e}", target.display()))?;
                f.seek(std::io::SeekFrom::Start(off)).await.map_err(|e| format!("{}: {e}", target.display()))?;
                j.resumed += off;
                (f, off)
            }
        };
        let mut remote = s.open(it.src.clone()).await.map_err(|e| format!("{}: {}", it.src, sftp_err(e)))?;
        if start > 0 {
            remote.seek(std::io::SeekFrom::Start(start)).await.map_err(|e| format!("{}: {e}", it.src))?;
            j.done += start;
        }
        loop {
            j.check()?;
            let n = remote.read(&mut buf).await.map_err(|e| format!("{}: {}", it.src, sftp_err(e)))?;
            if n == 0 {
                break;
            }
            local.write_all(&buf[..n]).await.map_err(|e| format!("{}: {e}", target.display()))?;
            j.done += n as u64;
            j.progress(&it.rel, false);
        }
        local.flush().await.map_err(|e| format!("{}: {e}", target.display()))?;
        let file = local.into_std().await;
        if it.mtime_ms > 0 {
            let _ = file.set_modified(UNIX_EPOCH + Duration::from_millis(it.mtime_ms as u64));
        }
        drop(file);
        j.files_done += 1;
        j.progress(&it.rel, false);
    }
    j.progress("", true);
    Ok(())
}

/// Nombre de archivo válido en este sistema (en Windows `\ : * ? " < > |` no se aceptan).
pub fn local_safe_name(seg: &str) -> String {
    if cfg!(windows) {
        let s: String = seg.chars().map(|c| if matches!(c, '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || (c as u32) < 32 { '_' } else { c }).collect();
        let s = s.trim_end_matches([' ', '.']).to_string();
        if s.is_empty() { "_".into() } else { s }
    } else {
        seg.to_string()
    }
}

// ------------------------------------------------------------------------- bucle

/// Atiende los pedidos del explorador hasta que se cierre su ventana.
pub async fn run(opener: Opener, mut cmds: UnboundedReceiver<FsCmd>, ev: std::sync::mpsc::Sender<FsEvent>) {
    let conn = Arc::new(Conn { opener, sess: tokio::sync::Mutex::new(None) });
    // Se abre ya para que el panel remoto arranque cargado (si falla, el error se ve al listar).
    let _ = conn.get().await;
    let _ = ev.send(FsEvent::Hello(SFTP_FS_VERSION));
    // Los pedidos van en orden por su propia cola; las copias corren en paralelo.
    let (op_tx, mut op_rx) = mpsc::unbounded_channel::<FsOp>();
    {
        let conn = conn.clone();
        let ev = ev.clone();
        tokio::spawn(async move {
            let mut req_id = 0u64;
            while let Some(op) = op_rx.recv().await {
                req_id += 1;
                let result = run_op(&conn, op).await;
                if ev.send(FsEvent::Reply { req_id, result }).is_err() {
                    break;
                }
            }
        });
    }
    let mut cancels: HashMap<Uuid, Arc<AtomicBool>> = HashMap::new();
    while let Some(cmd) = cmds.recv().await {
        cancels.retain(|_, c| Arc::strong_count(c) > 1);
        match cmd {
            FsCmd::Request(op) => {
                let _ = op_tx.send(op);
            }
            FsCmd::Push { job, paths, dest, conflict } => {
                let FsDest::Dir(dest) = dest else { continue };
                let cancel = Arc::new(AtomicBool::new(false));
                cancels.insert(job, cancel.clone());
                let mut j = new_job(job, false, dest, conflict, cancel, ev.clone());
                let conn = conn.clone();
                tokio::spawn(async move {
                    let r = push(conn, &mut j, paths).await;
                    j.finish(r);
                });
            }
            FsCmd::Pull { job, paths, local_dest, conflict } => {
                let cancel = Arc::new(AtomicBool::new(false));
                cancels.insert(job, cancel.clone());
                let mut j = new_job(job, true, local_dest.to_string_lossy().into_owned(), conflict, cancel, ev.clone());
                let conn = conn.clone();
                tokio::spawn(async move {
                    let r = pull(conn, &mut j, paths).await;
                    j.finish(r);
                });
            }
            FsCmd::Cancel(job) => {
                if let Some(c) = cancels.get(&job) {
                    c.store(true, Ordering::Relaxed);
                }
            }
            FsCmd::LegacyPush(_) => {}
        }
    }
    // Ventana cerrada: se cortan las copias en curso.
    for c in cancels.values() {
        c.store(true, Ordering::Relaxed);
    }
    let sess = conn.sess.lock().await.take();
    if let Some(s) = sess {
        let _ = s.close().await;
    }
}

fn new_job(job: Uuid, incoming: bool, dest: String, conflict: FsConflict, cancel: Arc<AtomicBool>, ev: std::sync::mpsc::Sender<FsEvent>) -> Job {
    Job {
        job,
        incoming,
        dest,
        conflict,
        cancel,
        ev,
        done: 0,
        total: 0,
        files_done: 0,
        total_files: 0,
        last: Instant::now() - PROGRESS_EVERY,
        resumed: 0,
        skipped: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(numbered_name("a.txt", 2), "a (2).txt");
        assert_eq!(numbered_name("carpeta", 3), "carpeta (3)");
        assert_eq!(numbered_name(".bashrc", 2), ".bashrc (2)");
        assert_eq!(join_remote("/", "etc"), "/etc");
        assert_eq!(join_remote("/home/juan", "x"), "/home/juan/x");
        assert_eq!(remote_base("/var/log/"), "log");
    }

    #[test]
    fn plans() {
        assert!(matches!(plan_for(FsConflict::Resume, Some((10, 5000)), 10, 5999), Plan::Skip));
        assert!(matches!(plan_for(FsConflict::Resume, Some((4, 0)), 10, 0), Plan::ResumeFrom(4)));
        assert!(matches!(plan_for(FsConflict::Resume, Some((20, 0)), 10, 0), Plan::Write));
        assert!(matches!(plan_for(FsConflict::Skip, Some((1, 0)), 10, 0), Plan::Skip));
        assert!(matches!(plan_for(FsConflict::Overwrite, Some((1, 0)), 10, 0), Plan::Write));
        assert!(matches!(plan_for(FsConflict::KeepBoth, None, 10, 0), Plan::Write));
    }
}

/// Prueba contra un `sshd` real: `SFTP_TEST_ADDR=127.0.0.1:2222 SFTP_TEST_USER=… SFTP_TEST_PW=…
/// cargo test -p agentdesk-desktop-gpui sftp_real -- --ignored`.
#[cfg(test)]
mod real {
    use super::*;

    async fn recv(rx: &std::sync::mpsc::Receiver<FsEvent>, pred: impl Fn(&FsEvent) -> bool) -> FsEvent {
        let t0 = Instant::now();
        loop {
            while let Ok(ev) = rx.try_recv() {
                if pred(&ev) {
                    return ev;
                }
            }
            assert!(t0.elapsed() < Duration::from_secs(60), "timeout");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn finished(rx: &std::sync::mpsc::Receiver<FsEvent>, job: Uuid) -> (bool, String) {
        match recv(rx, |e| matches!(e, FsEvent::Finished { job: j, .. } if *j == job)).await {
            FsEvent::Finished { ok, message, .. } => (ok, message),
            _ => unreachable!(),
        }
    }

    async fn reply(rx: &std::sync::mpsc::Receiver<FsEvent>) -> Result<FsReply, String> {
        match recv(rx, |e| matches!(e, FsEvent::Reply { .. })).await {
            FsEvent::Reply { result, .. } => result,
            _ => unreachable!(),
        }
    }

    #[tokio::test]
    #[ignore]
    async fn sftp_real() {
        let addr = std::env::var("SFTP_TEST_ADDR").unwrap();
        let user = std::env::var("SFTP_TEST_USER").unwrap();
        let pw = std::env::var("SFTP_TEST_PW").unwrap();
        let h = Arc::new(crate::ssh_term::connect_direct_ssh_handle(&addr, &user, Some(&pw), None, |_| {}).await.unwrap());
        let opener: Opener = Arc::new(move || {
            let h = h.clone();
            Box::pin(async move {
                let ch = h.channel_open_session().await.map_err(|e| e.to_string())?;
                ch.request_subsystem(true, "sftp").await.map_err(|e| e.to_string())?;
                Ok::<SftpStream, String>(Box::new(ch.into_stream()))
            })
        });
        let (tx, rx_cmd) = mpsc::unbounded_channel();
        let (ev_tx, rx) = std::sync::mpsc::channel();
        tokio::spawn(run(opener, rx_cmd, ev_tx));
        recv(&rx, |e| matches!(e, FsEvent::Hello(2))).await;

        tx.send(FsCmd::Request(FsOp::Drives)).unwrap();
        let Ok(FsReply::Drives { drives, places }) = reply(&rx).await else { panic!() };
        assert_eq!(drives[0].path, "/");
        let home = places.iter().find(|p| p.label == "Inicio").unwrap().path.clone();

        // Carpeta local con un archivo grande y una subcarpeta.
        let local = std::env::temp_dir().join(format!("sftp-test-{}", Uuid::new_v4().simple()));
        let src = local.join("datos");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        let big: Vec<u8> = (0..5_000_000u32).map(|i| (i * 31 % 251) as u8).collect();
        std::fs::write(src.join("grande.bin"), &big).unwrap();
        std::fs::write(src.join("sub").join("hola.txt"), b"hola linux").unwrap();

        let rdir = join_remote(&home, &format!("prueba-{}", Uuid::new_v4().simple()));
        tx.send(FsCmd::Request(FsOp::Mkdir { path: rdir.clone() })).unwrap();
        assert!(matches!(reply(&rx).await, Ok(FsReply::Done)));

        // Subir.
        let job = Uuid::new_v4();
        tx.send(FsCmd::Push { job, paths: vec![src.clone()], dest: FsDest::Dir(rdir.clone()), conflict: FsConflict::KeepBoth }).unwrap();
        let (ok, msg) = finished(&rx, job).await;
        assert!(ok, "{msg}");
        tx.send(FsCmd::Request(FsOp::List { path: join_remote(&rdir, "datos") })).unwrap();
        let Ok(FsReply::Listing { entries, .. }) = reply(&rx).await else { panic!() };
        assert!(entries.iter().any(|e| e.name == "grande.bin" && e.size == big.len() as u64));
        assert!(entries.iter().any(|e| e.name == "sub" && e.is_dir));

        // Subir otra vez con «conservar ambos» → «datos (2)».
        let job = Uuid::new_v4();
        tx.send(FsCmd::Push { job, paths: vec![src.clone()], dest: FsDest::Dir(rdir.clone()), conflict: FsConflict::KeepBoth }).unwrap();
        assert!(finished(&rx, job).await.0);
        tx.send(FsCmd::Request(FsOp::List { path: rdir.clone() })).unwrap();
        let Ok(FsReply::Listing { entries, .. }) = reply(&rx).await else { panic!() };
        assert!(entries.iter().any(|e| e.name == "datos (2)"));

        // Bajar.
        let down = local.join("bajadas");
        std::fs::create_dir_all(&down).unwrap();
        let job = Uuid::new_v4();
        tx.send(FsCmd::Pull { job, paths: vec![join_remote(&rdir, "datos")], local_dest: down.clone(), conflict: FsConflict::KeepBoth }).unwrap();
        let (ok, msg) = finished(&rx, job).await;
        assert!(ok, "{msg}");
        assert_eq!(std::fs::read(down.join("datos").join("grande.bin")).unwrap(), big);
        assert_eq!(std::fs::read(down.join("datos").join("sub").join("hola.txt")).unwrap(), b"hola linux");

        // Reanudar una bajada cortada a la mitad.
        let part = down.join("datos").join("grande.bin");
        std::fs::write(&part, &big[..1_234_567]).unwrap();
        let job = Uuid::new_v4();
        tx.send(FsCmd::Pull { job, paths: vec![join_remote(&rdir, "datos")], local_dest: down.clone(), conflict: FsConflict::Resume }).unwrap();
        let (ok, msg) = finished(&rx, job).await;
        assert!(ok, "{msg}");
        assert!(msg.contains("reanudados"), "{msg}");
        assert_eq!(std::fs::read(&part).unwrap(), big);

        // Renombrar y borrar todo.
        tx.send(FsCmd::Request(FsOp::Rename { from: join_remote(&rdir, "datos (2)"), to: join_remote(&rdir, "otro") })).unwrap();
        assert!(matches!(reply(&rx).await, Ok(FsReply::Done)));
        tx.send(FsCmd::Request(FsOp::Delete { paths: vec![rdir.clone()] })).unwrap();
        assert!(matches!(reply(&rx).await, Ok(FsReply::Done)));
        tx.send(FsCmd::Request(FsOp::List { path: rdir.clone() })).unwrap();
        assert!(reply(&rx).await.is_err());
        let _ = std::fs::remove_dir_all(&local);
    }
}
