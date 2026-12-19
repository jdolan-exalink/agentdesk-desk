//! Actualizador del cliente: consulta el manifiesto firmado del servidor, muestra
//! el changelog y, SOLO cuando el usuario acepta, descarga, verifica (firma
//! ed25519 + SHA-256 + tamaño), reemplaza el ejecutable y reinicia.

use crate::theme::Palette;
use crate::ui::{ghost_btn, icon_btn, primary_btn};
use crate::Client;
use agentdesk_identity::release::{is_newer, SignedUpdateManifest, UpdateInfo};
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Clave pública de firma de releases (la privada está en la PC de compilación,
/// `%LOCALAPPDATA%\AgentDesk\release-signing.key`, protegida con DPAPI).
pub const RELEASE_PUBKEY_HEX: &str = "64299d5e222291646ab16c088d14553d205086b046ac7695ac5a74ccf766c249";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
#[cfg(windows)]
const PRODUCT: &str = "desktop";
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
const PRODUCT: &str = "desktop-macos-arm64";
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
const PRODUCT: &str = "desktop-macos-x64";
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const PRODUCT: &str = "desktop-linux-x64";
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
const PRODUCT: &str = "desktop-linux-arm64";
#[cfg(not(any(
    windows,
    all(target_os = "macos", target_arch = "aarch64"),
    all(target_os = "macos", target_arch = "x86_64"),
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "linux", target_arch = "aarch64"),
)))]
const PRODUCT: &str = "desktop";
const FIRST_CHECK: Duration = Duration::from_secs(20);
/// Mientras el cliente está abierto consulta cada minuto (pedido de Juan).
const CHECK_EVERY: Duration = Duration::from_secs(60);
const MAX_SIZE: u64 = 512 * 1024 * 1024;
/// Arranques sin confirmar de una versión nueva antes de volver a la anterior.
const MAX_UNCONFIRMED_STARTS: u32 = 3;
/// Una versión nueva que sigue viva este tiempo se da por buena.
const CONFIRM_AFTER: Duration = Duration::from_secs(45);

/// ID del equipo en el servidor (lo fija el host al registrarse). Con él el servidor decide
/// el canal (estable o beta) que le toca a este equipo o a su grupo.
static DEVICE_ID: std::sync::OnceLock<uuid::Uuid> = std::sync::OnceLock::new();

pub fn set_device_id(id: uuid::Uuid) {
    let _ = DEVICE_ID.set(id);
    // Registrarse en el servidor también prueba que la versión nueva anda.
    confirm_update_ok();
}

pub fn device_id() -> Option<uuid::Uuid> {
    DEVICE_ID.get().copied()
}

#[derive(Clone, Debug)]
pub enum UpdateState {
    Idle,
    Checking,
    UpToDate,
    Available(UpdateInfo),
    Downloading(UpdateInfo),
    Installing(UpdateInfo),
    /// No hay permiso para reemplazar el exe: queda verificado en esta ruta.
    Manual(UpdateInfo, PathBuf),
    Failed(String),
}

pub struct Updater {
    pub state: UpdateState,
    /// "Más tarde": oculta el aviso del topbar hasta el próximo reinicio.
    pub dismissed: bool,
    pub progress: Arc<AtomicU64>,
    pub last_check: Option<chrono::DateTime<chrono::Local>>,
    /// Hay una consulta en curso (la automática no pasa por `Checking`).
    pub in_flight: bool,
    /// Popup "Nueva versión" abierto (desde el botón del topbar).
    pub popup_open: bool,
    /// Tablero de versiones (`GET /api/v1/releases`): estable/beta por plataforma.
    pub releases: Option<serde_json::Value>,
    pub releases_loading: bool,
    pub releases_msg: String,
    /// Intentos de instalación automática de una versión en esta ejecución. Si uno falla (por
    /// ejemplo, se cortó la red mientras bajaba), se reintenta pasado `AUTO_RETRY_AFTER`,
    /// hasta `MAX_AUTO_ATTEMPTS`; después queda el aviso para hacerlo a mano.
    pub auto_attempted: Option<AutoAttempt>,
}

#[derive(Clone, Debug)]
pub struct AutoAttempt {
    pub version: String,
    pub count: u32,
    pub at: std::time::Instant,
}

/// Intentos automáticos por versión y espera entre uno y otro.
pub const MAX_AUTO_ATTEMPTS: u32 = 3;
pub const AUTO_RETRY_AFTER: Duration = Duration::from_secs(10 * 60);

impl Default for Updater {
    fn default() -> Self {
        Self {
            state: UpdateState::Idle,
            dismissed: false,
            progress: Arc::new(AtomicU64::new(0)),
            last_check: None,
            in_flight: false,
            popup_open: false,
            releases: None,
            releases_loading: false,
            releases_msg: String::new(),
            auto_attempted: None,
        }
    }
}

impl Updater {
    pub fn available(&self) -> Option<&UpdateInfo> {
        match &self.state {
            UpdateState::Available(i) => Some(i),
            _ => None,
        }
    }
}

/// ¿Se instala sola la versión `candidate`? Solo con el tilde «Instalar actualizaciones
/// automáticamente», sin sesiones abiertas en este equipo (alguien lo controla, o hay
/// pestañas de escritorio remoto o SSH abiertas), si no es la versión que ya volvió atrás
/// sola (`skipped`) y respetando los reintentos: `attempts` intentos previos de esta misma
/// versión, el último hace `since_last`.
pub fn should_auto_install(
    enabled: bool,
    sessions_open: usize,
    candidate: &str,
    skipped: Option<&str>,
    attempts: u32,
    since_last: Option<Duration>,
) -> bool {
    let retry_ok = attempts == 0
        || (attempts < MAX_AUTO_ATTEMPTS && since_last.is_some_and(|d| d >= AUTO_RETRY_AFTER));
    enabled && sessions_open == 0 && skipped != Some(candidate) && retry_ok
}

// ---------------------------------------------------------------------------
// Lógica sin UI (corre en el background executor)
// ---------------------------------------------------------------------------

fn http() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(900))
        .build()
        .map_err(|e| e.to_string())
}

/// Llamada JSON autenticada para el tablero de versiones; devuelve el error del servidor.
fn releases_call(method: &str, url: &str, tok: &str, body: Option<serde_json::Value>) -> Result<serde_json::Value, String> {
    let c = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())?;
    let rb = match method {
        "PUT" => c.put(url),
        "POST" => c.post(url),
        "DELETE" => c.delete(url),
        _ => c.get(url),
    }
    .bearer_auth(tok);
    let rb = match body {
        Some(b) => rb.json(&b),
        None => rb,
    };
    let r = rb.send().map_err(|e| e.to_string())?;
    let ok = r.status().is_success();
    let v: serde_json::Value = r.json().unwrap_or_default();
    if ok {
        Ok(v)
    } else {
        Err(v.get("error").and_then(|e| e.as_str()).unwrap_or("error del servidor").to_string())
    }
}

/// `Ok(None)` = no hay nada más nuevo (o el servidor aún no publica manifiesto).
pub fn fetch_update(base: &str) -> Result<Option<UpdateInfo>, String> {
    let info = fetch_update_with(base, RELEASE_PUBKEY_HEX, CURRENT_VERSION)?;
    // Una versión que ya se volvió atrás en este equipo no se ofrece de nuevo.
    Ok(info.filter(|i| skipped_version().as_deref() != Some(i.version.as_str())))
}

/// Tilde «Recibir versiones beta» de Configuración (preferencia de este equipo).
static WANT_BETA: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_want_beta(on: bool) {
    WANT_BETA.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn manifest_url(base: &str) -> String {
    manifest_url_for(base, device_id(), WANT_BETA.load(std::sync::atomic::Ordering::Relaxed))
}

fn manifest_url_for(base: &str, device: Option<uuid::Uuid>, beta: bool) -> String {
    let mut q = Vec::new();
    if let Some(d) = device {
        q.push(format!("device={d}"));
    }
    if beta {
        q.push("channel=beta".to_string());
    }
    if q.is_empty() {
        format!("{base}/api/v1/updates/{PRODUCT}")
    } else {
        format!("{base}/api/v1/updates/{PRODUCT}?{}", q.join("&"))
    }
}

fn fetch_update_with(base: &str, pubkey: &str, current: &str) -> Result<Option<UpdateInfo>, String> {
    let r = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?
        .get(manifest_url(base))
        .send()
        .map_err(|e| format!("sin conexión con el servidor: {e}"))?;
    if r.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !r.status().is_success() {
        return Err(format!("HTTP {}", r.status()));
    }
    // El servidor dice qué canal sirvió (por el tilde, el equipo o su carpeta).
    let served_beta = r
        .headers()
        .get("x-agentdesk-channel")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.eq_ignore_ascii_case("beta"))
        .unwrap_or(false);
    let manifest: SignedUpdateManifest = r.json().map_err(|e| format!("manifiesto ilegible: {e}"))?;
    let info = manifest
        .verify(pubkey)
        .map_err(|e| format!("manifiesto rechazado: {e}"))?;
    if info.product != PRODUCT || info.size_bytes == 0 || info.size_bytes > MAX_SIZE {
        return Err("manifiesto rechazado: producto o tamaño inválido".into());
    }
    Ok(agentdesk_identity::release::should_install(&info.version, current, served_beta).then_some(info))
}

fn dir_writable(dir: &Path) -> bool {
    let probe = dir.join(".agentdesk-write-test");
    let ok = std::fs::write(&probe, b"x").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

/// Lo que hay que reemplazar al actualizar: el ejecutable, o en Linux el AppImage entero
/// (el exe en uso vive dentro del AppImage montado, de solo lectura).
fn install_target() -> Result<PathBuf, String> {
    #[cfg(all(unix, not(target_os = "macos")))]
    if let Some(p) = std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_file()) {
        return Ok(p);
    }
    current_exe()
}

fn current_exe() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|e| e.to_string())
}

fn old_exe_path(exe: &Path) -> PathBuf {
    PathBuf::from(format!("{}.old", exe.display()))
}

/// Descarga a un temporal hasheando en streaming; solo deja el archivo final si
/// el tamaño y el SHA-256 coinciden con el manifiesto firmado.
pub fn download_verified(base: &str, info: &UpdateInfo, progress: &AtomicU64) -> Result<PathBuf, String> {
    let exe = install_target()?;
    let exe_dir = exe.parent().map(Path::to_path_buf).unwrap_or_else(std::env::temp_dir);
    // En Mac el dmg no va adentro del .app (se copiaría con la versión vieja).
    let dir = if cfg!(not(target_os = "macos")) && dir_writable(&exe_dir) { exe_dir } else { std::env::temp_dir() };
    download_verified_to(&dir, base, info, progress)
}

pub(crate) fn download_verified_to(dir: &Path, base: &str, info: &UpdateInfo, progress: &AtomicU64) -> Result<PathBuf, String> {
    let safe_name = Path::new(&info.filename)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty() && !n.contains(".."))
        .ok_or_else(|| "nombre de descarga inválido".to_string())?;
    let part = dir.join(format!("{safe_name}.download"));
    #[cfg(windows)]
    let done = dir.join(format!("agentdesk-desktop-v{}.new.exe", info.version));
    #[cfg(not(windows))]
    let done = dir.join(safe_name);

    let mut resp = http()?
        .get(format!("{base}{}", info.download_path))
        .send()
        .map_err(|e| format!("descarga: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("descarga: HTTP {}", resp.status()));
    }
    let mut file = std::fs::File::create(&part).map_err(|e| format!("{}: {e}", part.display()))?;
    let mut hasher = Sha256::new();
    let mut total: u64 = 0;
    let mut buf = vec![0u8; 256 * 1024];
    let res: Result<(), String> = (|| loop {
        let n = resp.read(&mut buf).map_err(|e| format!("descarga: {e}"))?;
        if n == 0 {
            return Ok(());
        }
        total += n as u64;
        if total > info.size_bytes {
            return Err("el archivo es más grande que lo anunciado".into());
        }
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        progress.store(total * 100 / info.size_bytes, Ordering::Relaxed);
    })();
    drop(file);
    let check = res.and_then(|_| {
        if total != info.size_bytes {
            return Err(format!("descarga incompleta ({total} de {} bytes)", info.size_bytes));
        }
        let got = hex::encode(hasher.finalize());
        if !got.eq_ignore_ascii_case(&info.sha256) {
            return Err("SHA-256 no coincide: el archivo fue alterado o está corrupto".into());
        }
        Ok(())
    });
    if let Err(e) = check {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    let _ = std::fs::remove_file(&done);
    std::fs::rename(&part, &done).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let lower = safe_name.to_ascii_lowercase();
        let is_pkg_archive = lower.ends_with(".dmg")
            || lower.ends_with(".pkg")
            || lower.ends_with(".deb")
            || lower.ends_with(".tar.gz");
        if !is_pkg_archive {
            let _ = std::fs::set_permissions(&done, std::fs::Permissions::from_mode(0o755));
        }
    }
    Ok(done)
}

pub enum InstallError {
    /// Sin permiso sobre la carpeta del exe: el usuario tiene que ejecutarlo a mano.
    NoPermission,
    Other(String),
}

/// Reemplaza el exe en uso (Windows permite renombrar un exe que está
/// corriendo) y lanza la versión nueva, que espera a que este proceso termine.
pub fn install_and_relaunch(new_exe: &Path) -> Result<(), InstallError> {
    #[cfg(target_os = "macos")]
    {
        let lower = new_exe
            .file_name()
            .and_then(|n| n.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if lower.ends_with(".dmg") {
            match install_mac_dmg(new_exe) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    agentdesk_protocol::telemetry::tlog("updater", format!("instalación automática en Mac: {e}; se abre el dmg"));
                    let _ = std::process::Command::new("open").arg(new_exe).spawn();
                    return Err(InstallError::NoPermission);
                }
            }
        }
        if lower.ends_with(".pkg") {
            let _ = std::process::Command::new("open").arg(new_exe).spawn();
            return Err(InstallError::NoPermission);
        }
    }

    let exe = install_target().map_err(InstallError::Other)?;
    swap_in(&exe, new_exe)?;
    let old = old_exe_path(&exe);

    // Linux (0.3.3): como en Mac, la versión vieja se cierra del todo y recién ahí se abre la
    // nueva, en un proceso aparte y sin las variables del AppImage viejo (APPDIR,
    // LD_LIBRARY_PATH…), que apuntan a un montaje que desaparece al cerrarse.
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = linux_relaunch_command(&exe, std::process::id());
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    let mut cmd = std::process::Command::new(&exe);
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    cmd.arg("--after-update").arg(std::process::id().to_string());
    #[cfg(windows)]
    if crate::main_window_hidden() {
        cmd.arg("--minimized");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    if let Err(e) = cmd.spawn() {
        // Volver atrás: que el usuario no quede sin cliente.
        let _ = std::fs::remove_file(&exe);
        let _ = std::fs::rename(&old, &exe);
        return Err(InstallError::Other(format!("no pude iniciar la versión nueva: {e}")));
    }
    Ok(())
}

/// Linux: `setsid sh -c` espera a que este proceso termine y abre el AppImage nuevo con
/// un entorno limpio de las rutas del AppImage anterior.
#[cfg(all(unix, not(target_os = "macos")))]
fn linux_relaunch_command(exe: &Path, pid: u32) -> std::process::Command {
    let script = "while kill -0 \"$1\" 2>/dev/null; do sleep 0.2; done; exec \"$0\" --after-update \"$1\"";
    let mut cmd = if Path::new("/usr/bin/setsid").exists() || Path::new("/bin/setsid").exists() {
        let mut c = std::process::Command::new("setsid");
        c.arg("sh");
        c
    } else {
        std::process::Command::new("sh")
    };
    cmd.arg("-c").arg(script).arg(exe).arg(pid.to_string());
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    for (k, v) in clean_appimage_env(std::env::vars_os()) {
        match v {
            Some(v) => cmd.env(k, v),
            None => cmd.env_remove(k),
        };
    }
    cmd
}

/// Variables a tocar para que el proceso nuevo no herede el AppImage viejo: se borran las
/// propias del runtime y, en las listas tipo PATH, se quitan las rutas dentro de `APPDIR`.
#[cfg(all(unix, not(target_os = "macos")))]
fn clean_appimage_env(
    vars: impl Iterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
) -> Vec<(std::ffi::OsString, Option<std::ffi::OsString>)> {
    let vars: Vec<_> = vars.collect();
    let appdir = vars.iter().find(|(k, _)| k == "APPDIR").map(|(_, v)| v.to_string_lossy().to_string());
    let mut out = Vec::new();
    for (k, v) in &vars {
        let key = k.to_string_lossy();
        if matches!(key.as_ref(), "APPDIR" | "APPIMAGE" | "ARGV0" | "OWD" | "APPIMAGE_SILENT_INSTALL") {
            out.push((k.clone(), None));
            continue;
        }
        let Some(dir) = appdir.as_deref().filter(|d| !d.is_empty()) else { continue };
        let val = v.to_string_lossy();
        if !val.contains(dir) {
            continue;
        }
        let kept: Vec<&str> = val.split(':').filter(|p| !p.is_empty() && !p.starts_with(dir)).collect();
        if kept.is_empty() {
            out.push((k.clone(), None));
        } else {
            out.push((k.clone(), Some(kept.join(":").into())));
        }
    }
    out
}

/// Mac: monta el dmg (verificado), copia la app nueva al lado de la instalada, cambia una por
/// otra y la abre. La app vieja queda como `AgentDesk.app.old` hasta que la nueva se
/// confirma (`confirm_update_ok`). Si la carpeta no se puede escribir (usuario sin permisos de administrador),
/// devuelve error y se abre el dmg como antes.
#[cfg(target_os = "macos")]
fn install_mac_dmg(dmg: &Path) -> Result<(), String> {
    use std::process::Command;
    let exe = current_exe()?;
    let app = exe
        .ancestors()
        .find(|p| p.extension().and_then(|e| e.to_str()) == Some("app"))
        .ok_or("la app no corre desde un .app")?
        .to_path_buf();
    let parent = app.parent().ok_or("sin carpeta de la app")?.to_path_buf();
    if !dir_writable(&parent) {
        return Err(format!("sin permiso de escritura en {}", parent.display()));
    }
    let name = app.file_name().ok_or("nombre de la app")?.to_os_string();
    let mnt = std::env::temp_dir().join(format!("agentdesk-update-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&mnt);
    let st = Command::new("hdiutil")
        .args(["attach", "-nobrowse", "-readonly", "-noautoopen", "-mountpoint"])
        .arg(&mnt)
        .arg(dmg)
        .status()
        .map_err(|e| format!("hdiutil: {e}"))?;
    if !st.success() {
        return Err("no se pudo montar el dmg".into());
    }
    let detach = |m: &Path| {
        let _ = Command::new("hdiutil").args(["detach", "-quiet", "-force"]).arg(m).status();
    };
    let src = {
        let same = mnt.join(&name);
        if same.is_dir() {
            Some(same)
        } else {
            std::fs::read_dir(&mnt)
                .ok()
                .and_then(|rd| rd.flatten().map(|e| e.path()).find(|p| p.extension().and_then(|e| e.to_str()) == Some("app")))
        }
    };
    let Some(src) = src else {
        detach(&mnt);
        return Err("el dmg no trae la app".into());
    };
    let staging = parent.join(format!("{}.new", name.to_string_lossy()));
    let _ = std::fs::remove_dir_all(&staging);
    let copied = Command::new("ditto").arg(&src).arg(&staging).status().map(|s| s.success()).unwrap_or(false);
    detach(&mnt);
    let _ = std::fs::remove_dir(&mnt);
    if !copied {
        let _ = std::fs::remove_dir_all(&staging);
        return Err("no se pudo copiar la app nueva".into());
    }
    let old = parent.join(format!("{}.old", name.to_string_lossy()));
    let _ = std::fs::remove_dir_all(&old);
    std::fs::rename(&app, &old).map_err(|e| format!("apartar la app vieja: {e}"))?;
    if let Err(e) = std::fs::rename(&staging, &app) {
        let _ = std::fs::rename(&old, &app);
        return Err(format!("poner la app nueva: {e}"));
    }
    let _ = std::fs::remove_file(dmg);
    let pid = std::process::id().to_string();
    if let Err(e) = Command::new("open").arg("-n").arg(&app).args(["--args", "--after-update", &pid]).spawn() {
        // Volver atrás: que el usuario no quede sin cliente.
        let _ = std::fs::remove_dir_all(&app);
        let _ = std::fs::rename(&old, &app);
        return Err(format!("no pude abrir la versión nueva: {e}"));
    }
    Ok(())
}

/// Aparta `exe` como `exe.old` y pone `new_exe` en su lugar (o deshace).
pub(crate) fn swap_in(exe: &Path, new_exe: &Path) -> Result<(), InstallError> {
    let old = old_exe_path(exe);
    let _ = std::fs::remove_file(&old);
    if let Err(e) = std::fs::rename(&exe, &old) {
        return Err(if matches!(e.kind(), std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem) {
            InstallError::NoPermission
        } else {
            InstallError::Other(format!("no pude apartar el ejecutable actual: {e}"))
        });
    }
    let placed = std::fs::rename(new_exe, &exe).or_else(|_| std::fs::copy(new_exe, &exe).map(|_| ()));
    if let Err(e) = placed {
        let _ = std::fs::rename(&old, &exe);
        return Err(InstallError::Other(format!("no pude colocar la versión nueva: {e}")));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755));
    }
    let _ = std::fs::remove_file(new_exe);
    // La versión nueva queda «a prueba» hasta que demuestre que arranca.
    write_pending(exe, &PendingUpdate { from: CURRENT_VERSION.to_string(), starts: 0 });
    Ok(())
}

// ---------------------------------------------------------------------------
// Vuelta atrás automática
// ---------------------------------------------------------------------------
//
// Al instalar se deja `<exe>.old` (la versión anterior) y `<exe>.update-pending`.
// Cada arranque de la versión nueva suma uno; si sigue viva 45 s o se registra en el
// servidor, se confirma (se borran los dos). Si arranca 3 veces sin confirmarse
// (se cierra o se cuelga al empezar), se vuelve a poner la anterior y esa versión ya
// no se ofrece en este equipo (`<exe>.skip-version`).

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct PendingUpdate {
    from: String,
    starts: u32,
}

fn pending_path(exe: &Path) -> PathBuf {
    PathBuf::from(format!("{}.update-pending", exe.display()))
}

fn skip_path(exe: &Path) -> PathBuf {
    PathBuf::from(format!("{}.skip-version", exe.display()))
}

fn write_pending(exe: &Path, p: &PendingUpdate) {
    if let Ok(json) = serde_json::to_vec(p) {
        let _ = std::fs::write(pending_path(exe), json);
    }
}

fn read_pending(exe: &Path) -> Option<PendingUpdate> {
    serde_json::from_slice(&std::fs::read(pending_path(exe)).ok()?).ok()
}

fn skipped_version() -> Option<String> {
    let exe = install_target().ok()?;
    std::fs::read_to_string(skip_path(&exe)).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Si este equipo volvió solo a la versión anterior, se lo cuenta al servidor (una vez por
/// versión fallida) para que el panel de Versiones lo muestre antes de promover una beta.
pub fn report_rollback(base: &str, device: uuid::Uuid) {
    let Some(bad) = skipped_version() else { return };
    let Ok(exe) = install_target() else { return };
    let sent = PathBuf::from(format!("{}.skip-reported", exe.display()));
    if std::fs::read_to_string(&sent).map(|s| s.trim() == bad).unwrap_or(false) {
        return;
    }
    let url = format!("{}/api/v1/updates/rollback", base.trim_end_matches('/'));
    let body = serde_json::json!({
        "device_id": device,
        "product": PRODUCT,
        "bad_version": bad,
        "restored_version": CURRENT_VERSION,
    });
    std::thread::spawn(move || {
        let ok = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .ok()
            .and_then(|c| c.post(&url).json(&body).send().ok())
            .map(|r| r.status().is_success())
            .unwrap_or(false);
        if ok {
            let _ = std::fs::write(&sent, body["bad_version"].as_str().unwrap_or_default());
        }
    });
}

/// La versión en uso funciona: borra la anterior y la marca de prueba.
pub fn confirm_update_ok() {
    let Ok(exe) = install_target() else { return };
    if std::fs::remove_file(pending_path(&exe)).is_ok() {
        agentdesk_protocol::telemetry::tlog("updater", format!("versión {CURRENT_VERSION} confirmada"));
    }
    let old = old_exe_path(&exe);
    for _ in 0..20 {
        if !old.exists() || std::fs::remove_file(&old).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    // Mac: la actualización deja la app anterior entera como `AgentDesk.app.old` al lado de
    // la instalada (~100 MB). Una vez que la nueva arrancó y se registró, ya no hace falta.
    #[cfg(target_os = "macos")]
    if let Some(app) = exe.ancestors().find(|p| p.extension().and_then(|e| e.to_str()) == Some("app")) {
        let old_app = PathBuf::from(format!("{}.old", app.display()));
        if old_app.is_dir() && std::fs::remove_dir_all(&old_app).is_ok() {
            agentdesk_protocol::telemetry::tlog("updater", format!("borrada la app anterior {}", old_app.display()));
        }
    }
}

/// Qué hacer al arrancar con una actualización a prueba.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum GuardAction {
    /// No hay nada a prueba.
    Nothing,
    /// Seguir a prueba (ya se contó este arranque).
    OnTrial,
    /// Se restauró la versión anterior: hay que relanzarla y salir.
    RolledBack { bad: String, back_to: String },
}

/// Cuenta el arranque y, si la versión nueva ya falló demasiadas veces, restaura la anterior.
pub(crate) fn update_guard_at(exe: &Path) -> GuardAction {
    let Some(mut p) = read_pending(exe) else { return GuardAction::Nothing };
    let old = old_exe_path(exe);
    if !old.exists() {
        // Sin la versión anterior no hay a dónde volver.
        let _ = std::fs::remove_file(pending_path(exe));
        return GuardAction::Nothing;
    }
    p.starts += 1;
    if p.starts <= MAX_UNCONFIRMED_STARTS {
        write_pending(exe, &p);
        return GuardAction::OnTrial;
    }
    // En Windows el exe en uso se puede renombrar; en Linux/macOS, reemplazar.
    let bad = PathBuf::from(format!("{}.bad", exe.display()));
    let _ = std::fs::remove_file(&bad);
    if std::fs::rename(exe, &bad).is_err() {
        return GuardAction::OnTrial;
    }
    if std::fs::rename(&old, exe).is_err() {
        let _ = std::fs::rename(&bad, exe);
        return GuardAction::OnTrial;
    }
    let _ = std::fs::remove_file(pending_path(exe));
    let _ = std::fs::write(skip_path(exe), CURRENT_VERSION);
    GuardAction::RolledBack { bad: CURRENT_VERSION.to_string(), back_to: p.from }
}

/// Llamar al arrancar (UI o servicio). Devuelve `true` si se volvió a la versión anterior
/// y este proceso tiene que terminar (la UI la relanza; el servicio se reinicia).
pub fn update_guard(relaunch: bool) -> bool {
    let Ok(exe) = install_target() else { return false };
    match update_guard_at(&exe) {
        GuardAction::Nothing => false,
        GuardAction::OnTrial => {
            std::thread::spawn(|| {
                std::thread::sleep(CONFIRM_AFTER);
                confirm_update_ok();
            });
            false
        }
        GuardAction::RolledBack { bad, back_to } => {
            agentdesk_protocol::telemetry::tlog(
                "updater",
                format!("la versión {bad} no arrancó bien: se volvió a la {back_to}"),
            );
            if relaunch {
                let _ = std::process::Command::new(&exe).spawn();
            }
            true
        }
    }
}

/// Actualización pedida por el servidor ("Forzar actualización" en Informes), sin nadie
/// frente al equipo. Responde enseguida y reinstala en segundo plano: el servicio reemplaza
/// su exe y se reinicia; un cliente sin servicio se reemplaza y se vuelve a abrir.
/// Devuelve lo mismo que un diagnóstico: (ok, datos, captura, error).
pub fn remote_self_update(base: &str) -> (bool, serde_json::Value, Option<String>, Option<String>) {
    let info = match fetch_update(base) {
        Ok(Some(i)) => i,
        Ok(None) => {
            return (
                true,
                serde_json::json!({ "started": false, "message": format!("ya tiene la última versión ({CURRENT_VERSION})") }),
                None,
                None,
            )
        }
        Err(e) => return (false, serde_json::Value::Null, None, Some(format!("no pude consultar la versión nueva: {e}"))),
    };
    let base = base.to_string();
    let to = info.version.clone();
    std::thread::spawn(move || {
        #[cfg(windows)]
        if crate::winsvc::in_service() {
            match crate::winsvc::service::apply_update(&base) {
                Ok(Some(_)) => crate::winsvc::service::restart_self(),
                Ok(None) => {}
                Err(e) => crate::winsvc::service::svc_log(&format!("remote update failed: {e}")),
            }
            return;
        }
        let progress = AtomicU64::new(0);
        match download_verified(&base, &info, &progress).map_err(InstallError::Other).and_then(|p| install_and_relaunch(&p)) {
            Ok(()) => std::process::exit(0),
            Err(InstallError::NoPermission) => {
                agentdesk_protocol::telemetry::tlog("updater", "actualización remota: sin permiso sobre la carpeta del exe".to_string())
            }
            Err(InstallError::Other(e)) => {
                agentdesk_protocol::telemetry::tlog("updater", format!("actualización remota falló: {e}"))
            }
        }
    });
    (
        true,
        serde_json::json!({ "started": true, "message": format!("actualizando de {CURRENT_VERSION} a {to}; vuelve en línea en menos de un minuto") }),
        None,
        None,
    )
}

/// Llamar al principio de `main`, antes del mutex de instancia única: si nos
/// lanzó el actualizador, espera a que la versión anterior cierre y borra su exe.
pub fn after_update_startup() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(pid) = args
        .iter()
        .position(|a| a == "--after-update")
        .and_then(|i| args.get(i + 1))
        .and_then(|p| p.parse::<u32>().ok())
    {
        wait_for_process_exit(pid, Duration::from_secs(30));
    }
    // La versión anterior (`.old`) se borra recién cuando esta se confirma.
    if update_guard(true) {
        std::process::exit(0);
    }
}

#[cfg(windows)]
fn wait_for_process_exit(pid: u32, timeout: Duration) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            let _ = WaitForSingleObject(h, timeout.as_millis() as u32);
            let _ = CloseHandle(h);
        }
    }
}

#[cfg(unix)]
fn wait_for_process_exit(pid: u32, timeout: Duration) {
    let deadline = std::time::Instant::now() + timeout;
    let pid_str = pid.to_string();
    while std::time::Instant::now() < deadline {
        let alive = std::process::Command::new("kill")
            .args(["-0", &pid_str])
            .output()
            .is_ok_and(|o| o.status.success());
        if !alive {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(not(any(windows, unix)))]
fn wait_for_process_exit(_pid: u32, timeout: Duration) {
    std::thread::sleep(timeout.min(Duration::from_secs(2)));
}

fn reveal_in_explorer(path: &Path) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer.exe")
            .arg(format!("/select,{}", path.display()))
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg("-R").arg(path).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let target = path.parent().unwrap_or(path);
        let _ = std::process::Command::new("xdg-open").arg(target).spawn();
    }
}

// ---------------------------------------------------------------------------
// Integración con el cliente
// ---------------------------------------------------------------------------

impl Client {
    /// Primera consulta a los 20 s y luego cada minuto. Nunca instala sola.
    pub fn schedule_update_checks(&mut self, cx: &mut Context<Self>) {
        // Vista previa del popup sin servidor: AGENTDESK_UPDATE_DEMO=1.
        if std::env::var("AGENTDESK_UPDATE_DEMO").is_ok_and(|v| v == "1") {
            self.updater.state = UpdateState::Available(UpdateInfo {
                product: PRODUCT.into(),
                version: "9.9.9".into(),
                filename: "demo.exe".into(),
                sha256: "0".repeat(64),
                size_bytes: 31_457_280,
                download_path: String::new(),
                published_at: 0,
                changelog: vec![agentdesk_identity::release::ChangelogEntry {
                    version: "9.9.9".into(),
                    date: "28/11/2026".into(),
                    items: vec![
                        "Popup de actualización con la versión y las novedades".into(),
                        "Versión instalada visible abajo a la derecha".into(),
                        "QuickSupport con tema claro y el mismo estilo que el cliente".into(),
                        "Scripts y automatizaciones (en Monitoreo › Automatización): biblioteca de scripts, ejecución en un equipo, un servidor Linux o un grupo entero, con resultados por equipo".into(),
                        "Al hacer clic en el cuadro del ID aparecen tus últimas conexiones; al escribir se filtran por nombre o por ID".into(),
                    ],
                }],
            });
            self.updater.popup_open = true;
            return;
        }
        cx.spawn(async move |this, cx| {
            let mut wait = FIRST_CHECK;
            loop {
                cx.background_executor().timer(wait).await;
                wait = CHECK_EVERY;
                if this.update(cx, |this, cx| this.check_updates(false, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn check_updates(&mut self, manual: bool, cx: &mut Context<Self>) {
        match self.updater.state {
            UpdateState::Checking | UpdateState::Downloading(_) | UpdateState::Installing(_) => return,
            // La consulta de cada minuto no pisa el aviso de "ejecutalo a mano".
            UpdateState::Manual(..) if !manual => return,
            _ => {}
        }
        if self.updater.in_flight {
            return;
        }
        // El tablero de versiones (canal beta de equipos y grupos) se carga una vez con la sesión.
        if self.updater.releases.is_none() && self.auth.is_some() {
            self.load_releases(cx);
        }
        self.updater.in_flight = true;
        let base = self.base_url(cx);
        // La consulta automática corre en silencio: el panel no parpadea cada minuto.
        let prev = if manual {
            let prev = std::mem::replace(&mut self.updater.state, UpdateState::Checking);
            cx.notify();
            prev
        } else {
            self.updater.state.clone()
        };
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { fetch_update(&base) })
                .await;
            this.update(cx, |this, cx| {
                this.updater.in_flight = false;
                this.updater.last_check = Some(chrono::Local::now());
                // Si mientras tanto el usuario aceptó actualizar, no lo pisamos.
                if matches!(
                    this.updater.state,
                    UpdateState::Downloading(_) | UpdateState::Installing(_) | UpdateState::Manual(..)
                ) {
                    return;
                }
                this.updater.state = match res {
                    Ok(Some(info)) => UpdateState::Available(info),
                    Ok(None) => UpdateState::UpToDate,
                    // Una consulta automática fallida no borra un aviso previo.
                    Err(e) if !manual => match prev {
                        UpdateState::Available(i) => UpdateState::Available(i),
                        _ => UpdateState::Failed(e),
                    },
                    Err(e) => UpdateState::Failed(e),
                };
                this.maybe_auto_install(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Solo se llama desde el botón "Actualizar y reiniciar" (consentimiento).
    pub fn start_update(&mut self, cx: &mut Context<Self>) {
        let Some(info) = self.updater.available().cloned() else { return };
        // Instalado en Program Files: la UI no puede escribir ahí; lo actualiza el servicio
        // (que verifica la firma y el SHA-256 por su cuenta) y después se reabre esta UI.
        #[cfg(windows)]
        if crate::winsvc::running_installed() && crate::winsvc::service_installed() {
            self.updater.state = UpdateState::Installing(info.clone());
            cx.notify();
            cx.spawn(async move |this, cx| {
                let res = cx
                    .background_executor()
                    .spawn(async move { crate::winsvc::pipe_call(&crate::winsvc::PipeRequest::Update) })
                    .await;
                this.update(cx, |this, cx| {
                    match res {
                        Ok(st) if st.error.is_none() => {
                            let _ = this.cfg.save(&this.config_path);
                            crate::winsvc::install::launch_installed_and_exit();
                        }
                        Ok(st) => this.updater.state = UpdateState::Failed(st.error.unwrap_or_default()),
                        Err(e) => this.updater.state = UpdateState::Failed(format!("el servicio no responde: {e}")),
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
            return;
        }
        let base = self.base_url(cx);
        let progress = self.updater.progress.clone();
        progress.store(0, Ordering::Relaxed);
        self.updater.state = UpdateState::Downloading(info.clone());
        cx.notify();

        // Refresco de la barra de progreso mientras descarga.
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(200)).await;
            let downloading = this
                .update(cx, |this, cx| {
                    cx.notify();
                    matches!(this.updater.state, UpdateState::Downloading(_))
                })
                .unwrap_or(false);
            if !downloading {
                break;
            }
        })
        .detach();

        cx.spawn(async move |this, cx| {
            let dl_info = info.clone();
            let res = cx
                .background_executor()
                .spawn(async move { download_verified(&base, &dl_info, &progress) })
                .await;
            let new_exe = match res {
                Ok(p) => p,
                Err(e) => {
                    agentdesk_protocol::telemetry::tlog("updater", format!("la descarga falló: {e}"));
                    this.update(cx, |this, cx| {
                        this.updater.state = UpdateState::Failed(e);
                        cx.notify();
                    })
                    .ok();
                    return;
                }
            };
            this.update(cx, |this, cx| {
                this.updater.state = UpdateState::Installing(info.clone());
                cx.notify();
            })
            .ok();
            let path = new_exe.clone();
            let res = cx
                .background_executor()
                .spawn(async move { install_and_relaunch(&path) })
                .await;
            this.update(cx, |this, cx| match res {
                Ok(()) => {
                    let _ = this.cfg.save(&this.config_path);
                    std::process::exit(0);
                }
                Err(InstallError::NoPermission) => {
                    reveal_in_explorer(&new_exe);
                    this.updater.state = UpdateState::Manual(info.clone(), new_exe.clone());
                    cx.notify();
                }
                Err(InstallError::Other(e)) => {
                    agentdesk_protocol::telemetry::tlog("updater", format!("la instalación falló: {e}"));
                    this.updater.state = UpdateState::Failed(e);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Botón del topbar: solo aparece cuando hay una versión nueva.
    pub fn render_update_badge(&mut self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let p = self.palette();
        let busy = matches!(
            self.updater.state,
            UpdateState::Downloading(_) | UpdateState::Installing(_)
        );
        let label = match &self.updater.state {
            UpdateState::Available(i) if !self.updater.dismissed => format!("Actualización disponible: v{}", i.version),
            UpdateState::Downloading(i) | UpdateState::Installing(i) => format!("Actualizando a v{}…", i.version),
            _ => return None,
        };
        Some(
            // `icon_btn` ya trae tooltip: un segundo `.tooltip` hace panic en gpui.
            icon_btn("topbar-update", IconName::ArrowDown, label, busy, p)
                .relative()
                .child(
                    div()
                        .absolute()
                        .top(px(7.))
                        .right(px(7.))
                        .size(px(7.))
                        .rounded_full()
                        .bg(rgb(p.success)),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.updater.popup_open = true;
                    cx.notify();
                })),
        )
    }

    /// Panel "Actualizaciones" de Ajustes → Acerca de.
    pub fn render_update_panel(&mut self, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let st = self.updater.state.clone();
        let checked = self
            .updater
            .last_check
            .map(|t| format!("Última consulta: {}", t.format("%d/%m %H:%M")))
            .unwrap_or_else(|| "Todavía no se consultó.".into());

        let (icon, color, status): (IconName, u32, String) = match &st {
            UpdateState::Idle => (IconName::Info, p.muted, format!("v{CURRENT_VERSION} · {checked}")),
            UpdateState::Checking => (IconName::RefreshCw, p.muted, "Buscando actualizaciones…".into()),
            UpdateState::UpToDate => (IconName::Check, p.success, format!("Tenés la última versión (v{CURRENT_VERSION}). {checked}")),
            UpdateState::Available(i) => (IconName::ArrowDown, p.accent, format!("Nueva versión v{} disponible (tenés v{CURRENT_VERSION}).", i.version)),
            UpdateState::Downloading(i) => (
                IconName::ArrowDown,
                p.accent,
                format!("Descargando v{}… {}%", i.version, self.updater.progress.load(Ordering::Relaxed)),
            ),
            UpdateState::Installing(i) => (IconName::ShieldCheck, p.success, format!("Verificado v{}. Instalando y reiniciando…", i.version)),
            UpdateState::Manual(i, path) => (
                IconName::ShieldCheck,
                p.warning,
                format!(
                    "v{} descargada y verificada, pero no tengo permiso para reemplazar el cliente. Cerralo y ejecutá: {}",
                    i.version,
                    path.display()
                ),
            ),
            UpdateState::Failed(e) => (IconName::X, p.danger, format!("No se pudo actualizar: {e}")),
        };

        let busy = matches!(st, UpdateState::Checking | UpdateState::Downloading(_) | UpdateState::Installing(_));
        let mut panel = crate::workspace_panel("Actualizaciones", p).child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(Icon::new(icon).size(px(18.)).text_color(rgb(color)))
                .child(div().flex_1().min_w_0().text_sm().child(status))
                .when(!busy, |d| {
                    d.child(
                        icon_btn("upd-check", IconName::RefreshCw, "Buscar actualizaciones", false, p)
                            .on_click(cx.listener(|this, _, _, cx| this.check_updates(true, cx))),
                    )
                }),
        );

        if let UpdateState::Downloading(_) = st {
            let pct = self.updater.progress.load(Ordering::Relaxed).min(100) as f32;
            panel = panel.child(
                div()
                    .h(px(6.))
                    .w_full()
                    .rounded_full()
                    .bg(rgb(p.raised))
                    .child(div().h_full().rounded_full().bg(rgb(p.accent)).w(relative(pct / 100.))),
            );
        }

        if let UpdateState::Available(info) = &st {
            panel = panel
                .child(changelog_view(info, p))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            primary_btn("upd-install", Some(IconName::ArrowDown), format!("Actualizar a v{} y reiniciar", info.version), p)
                                .on_click(cx.listener(|this, _, _, cx| this.start_update(cx))),
                        )
                        .child(
                            ghost_btn("upd-later", Some(IconName::Clock), "Más tarde", p).on_click(cx.listener(|this, _, _, cx| {
                                this.updater.dismissed = true;
                                cx.notify();
                            })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_xs()
                        .text_color(rgb(p.muted))
                        .child(Icon::new(IconName::ShieldCheck).size(px(14.)))
                        .child(format!(
                            "Firmada por AgentDesk · SHA-256 {}… · {:.1} MB. Se cierran las sesiones abiertas al reiniciar.",
                            &info.sha256[..12],
                            info.size_bytes as f64 / 1_048_576.0
                        )),
                );
        }
        panel
    }

    // -- Canal beta y tablero de versiones -------------------------------------

    fn auth_token(&self) -> Option<String> {
        self.auth.as_ref().map(|a| a.token.clone())
    }

    /// Carga `GET /api/v1/releases` (técnicos y administradores).
    pub fn load_releases(&mut self, cx: &mut Context<Self>) {
        let Some(tok) = self.auth_token() else { return };
        if self.updater.releases_loading {
            return;
        }
        self.updater.releases_loading = true;
        let base = self.base_url(cx);
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { releases_call("GET", &format!("{base}/api/v1/releases"), &tok, None) })
                .await;
            this.update(cx, |this, cx| {
                this.updater.releases_loading = false;
                match res {
                    Ok(v) => this.updater.releases = Some(v),
                    // Usuarios sin permiso: el panel simplemente no aparece.
                    Err(_) => this.updater.releases = Some(serde_json::json!({ "hidden": true })),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// ¿El equipo está en beta (él mismo, no su grupo)?
    pub fn device_in_beta(&self, device_id: uuid::Uuid) -> bool {
        self.updater
            .releases
            .as_ref()
            .and_then(|r| r.get("beta_devices"))
            .and_then(|v| v.as_array())
            .is_some_and(|a| a.iter().any(|x| x.as_str() == Some(&device_id.to_string())))
    }

    pub fn group_in_beta(&self, group_id: uuid::Uuid) -> bool {
        self.updater
            .releases
            .as_ref()
            .and_then(|r| r.get("beta_groups"))
            .and_then(|v| v.as_array())
            .is_some_and(|a| a.iter().any(|x| x.as_str() == Some(&group_id.to_string())))
    }

    /// Pone un equipo o un grupo en el canal beta (o lo devuelve a estable).
    pub fn set_update_channel(&mut self, kind: &'static str, id: uuid::Uuid, beta: bool, cx: &mut Context<Self>) {
        let Some(tok) = self.auth_token() else { return };
        let base = self.base_url(cx);
        let body = serde_json::json!({ "channel": if beta { "beta" } else { "stable" } });
        cx.spawn(async move |this, cx| {
            let url = format!("{base}/api/v1/{kind}/{id}/update-channel");
            let res = cx.background_executor().spawn(async move { releases_call("PUT", &url, &tok, Some(body)) }).await;
            this.update(cx, |this, cx| {
                this.updater.releases_msg = match res {
                    Ok(_) if beta => "Listo: recibe las versiones beta.".into(),
                    Ok(_) => "Listo: vuelve al canal estable.".into(),
                    Err(e) => format!("No se pudo cambiar el canal: {e}"),
                };
                this.load_releases(cx);
                // Este mismo equipo: que consulte enseguida con el canal nuevo.
                if device_id() == Some(id) || kind == "groups" {
                    this.check_updates(true, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Sesiones abiertas en este equipo: alguien lo está controlando, o hay pestañas de
    /// escritorio remoto o SSH abiertas, o la terminal de un servidor.
    fn open_session_count(&self) -> usize {
        usize::from(self.incoming_control.is_some() || crate::winsvc::service_in_session())
            + crate::session_restore::open_tab_count()
            + usize::from(self.term_open)
    }

    /// Después de cada consulta: si hay una versión instalable y está el tilde «Instalar
    /// actualizaciones automáticamente», la instala sola (lo mismo que el botón) cuando no hay
    /// sesiones abiertas. Si las hay, el aviso queda y se vuelve a probar en la próxima
    /// consulta (cada minuto).
    fn maybe_auto_install(&mut self, cx: &mut Context<Self>) {
        let Some(version) = self.updater.available().map(|i| i.version.clone()) else { return };
        // «Más tarde» en el aviso: tampoco se instala sola hasta el próximo inicio.
        if self.updater.dismissed {
            return;
        }
        let busy = self.open_session_count();
        let (attempts, since_last) = match &self.updater.auto_attempted {
            Some(a) if a.version == version => (a.count, Some(a.at.elapsed())),
            _ => (0, None),
        };
        if !should_auto_install(
            self.cfg.auto_install_updates,
            busy,
            &version,
            skipped_version().as_deref(),
            attempts,
            since_last,
        ) {
            return;
        }
        agentdesk_protocol::telemetry::tlog(
            "updater",
            format!(
                "instalación automática: {CURRENT_VERSION} → {version} (sin sesiones abiertas, intento {})",
                attempts + 1
            ),
        );
        self.updater.auto_attempted = Some(AutoAttempt { version, count: attempts + 1, at: std::time::Instant::now() });
        self.start_update(cx);
    }

    /// Tilde «Instalar actualizaciones automáticamente» de Configuración.
    pub fn toggle_send_my_layout(&mut self, cx: &mut Context<Self>) {
        self.cfg.send_my_layout = !self.cfg.send_my_layout;
        crate::local_layout::set_send_my_layout(self.cfg.send_my_layout);
        let _ = self.cfg.save(&self.config_path);
        cx.notify();
    }

    pub fn toggle_auto_install_updates(&mut self, cx: &mut Context<Self>) {
        self.cfg.auto_install_updates = !self.cfg.auto_install_updates;
        let _ = self.cfg.save(&self.config_path);
        if self.cfg.auto_install_updates {
            self.maybe_auto_install(cx);
        }
        cx.notify();
    }

    /// Tilde «Recibir versiones beta» de Configuración. Se guarda en este equipo (la app pide
    /// `?channel=beta`) y, si hay sesión, también se marca el equipo en el servidor para que
    /// el servicio de fondo baje las mismas versiones. Destildarlo no vuelve atrás la versión
    /// instalada: la próxima estable más nueva la reemplaza.
    pub fn toggle_beta_updates(&mut self, cx: &mut Context<Self>) {
        let next = !self.cfg.beta_updates;
        self.cfg.beta_updates = next;
        let _ = self.cfg.save(&self.config_path);
        set_want_beta(next);
        let me = self.cfg.last_local_device_id.or_else(device_id);
        match (me, self.auth_token()) {
            (Some(id), Some(_)) => self.set_update_channel("devices", id, next, cx),
            _ => self.check_updates(true, cx),
        }
        cx.notify();
    }

    /// Promover la beta a estable o retirarla (administrador de la instancia).
    fn release_action(&mut self, promote: bool, cx: &mut Context<Self>) {
        let Some(tok) = self.auth_token() else { return };
        let base = self.base_url(cx);
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    if promote {
                        releases_call("POST", &format!("{base}/api/v1/releases/promote"), &tok, None)
                    } else {
                        releases_call("DELETE", &format!("{base}/api/v1/releases/beta"), &tok, None)
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                this.updater.releases_msg = match res {
                    Ok(_) if promote => "La beta ahora es la versión estable para todos.".into(),
                    Ok(_) => "Beta retirada: todos vuelven a recibir la estable.".into(),
                    Err(e) => e,
                };
                this.load_releases(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Panel «Versiones» en Ajustes: siempre muestra la versión instalada en este equipo y su
    /// canal; con sesión, además la estable y la beta publicadas por plataforma, qué versiones
    /// tienen instaladas los equipos y si alguno volvió atrás solo.
    pub fn render_releases_panel(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        let logged = self.auth.is_some();
        if logged && self.updater.releases.is_none() {
            self.load_releases(cx);
        }
        let p = self.palette();
        let rel = self.updater.releases.clone().unwrap_or_default();
        let mut panel = crate::workspace_panel("Versiones y canal beta", p);

        let me = device_id();
        let me_beta = self.cfg.beta_updates || me.map(|d| self.device_in_beta(d)).unwrap_or(false);
        panel = panel.child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(Icon::new(if me_beta { IconName::FlaskConical } else { IconName::ShieldCheck }).size(px(18.)).text_color(rgb(if me_beta { p.accent } else { p.success })))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().text_sm().font_medium().child(format!(
                            "Este equipo: v{CURRENT_VERSION} · canal {}",
                            if me_beta { "beta" } else { "estable" }
                        )))
                        .child(div().text_xs().text_color(rgb(p.muted)).child(
                            "Las versiones nuevas llegan primero a los equipos en beta. Si una no arranca, vuelve sola a la anterior.",
                        )),
                )
                .when_some(me.filter(|_| logged), |d, me| {
                    let on = self.device_in_beta(me);
                    d.child(
                        crate::ui::toggle_chip("rel-me-beta", IconName::FlaskConical, Some(if on { "Beta" } else { "Estable" }), "Cambiar el canal de este equipo", on, p)
                            .on_click(cx.listener(move |this, _, _, cx| this.set_update_channel("devices", me, !on, cx))),
                    )
                }),
        );
        if !logged || rel.get("hidden").is_some() {
            return Some(panel);
        }

        let products = rel.get("products").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        let label = |prod: &str| match prod {
            "desktop" => "Windows",
            "desktop-macos-arm64" => "macOS (Apple Silicon)",
            "desktop-macos-x64" => "macOS (Intel)",
            "desktop-linux-x64" => "Linux x86_64",
            "desktop-linux-arm64" => "Linux ARM64",
            _ => "Otro",
        };
        let installed = rel.get("installed").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        let rollbacks = rel.get("rollbacks").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        panel = panel.child(
            div()
                .flex()
                .gap_3()
                .text_xs()
                .text_color(rgb(p.muted))
                .child(div().w(px(170.)).child("Plataforma"))
                .child(div().w(px(110.)).child("Estable"))
                .child(div().w(px(150.)).child("Beta"))
                .child(div().flex_1().child("Instalado en los equipos")),
        );
        for (i, x) in products.iter().enumerate() {
            let st = x["stable"]["version"].as_str().unwrap_or("");
            let be = x["beta"]["version"].as_str().unwrap_or("");
            let prod = x["product"].as_str().unwrap_or("").to_string();
            let mine: Vec<String> = installed
                .iter()
                .filter(|r| r["product"].as_str() == Some(prod.as_str()))
                .map(|r| format!("v{} ×{}", r["version"].as_str().unwrap_or("?"), r["devices"].as_i64().unwrap_or(0)))
                .collect();
            if st.is_empty() && be.is_empty() && mine.is_empty() {
                continue;
            }
            panel = panel.child(
                div()
                    .id(("rel-row", i))
                    .flex()
                    .items_center()
                    .gap_3()
                    .text_sm()
                    .child(div().w(px(170.)).text_color(rgb(p.muted)).child(label(&prod)))
                    .child(div().w(px(110.)).flex().items_center().gap_1().child(Icon::new(IconName::ShieldCheck).size(px(14.)).text_color(rgb(p.success))).child(
                        if st.is_empty() { "—".to_string() } else { format!("v{st}") },
                    ))
                    .child(div().w(px(150.)).flex().items_center().gap_1().text_color(rgb(if be.is_empty() { p.muted } else { p.accent })).child(Icon::new(IconName::FlaskConical).size(px(14.))).child(
                        if be.is_empty() { "—".to_string() } else { format!("v{be}") },
                    ))
                    .child(div().flex_1().min_w_0().text_xs().text_color(rgb(p.muted)).child(if mine.is_empty() { "—".to_string() } else { mine.join(" · ") })),
            );
        }
        for r in &rollbacks {
            panel = panel.child(
                div().flex().items_center().gap_1().text_xs().text_color(rgb(p.danger)).child(Icon::new(IconName::RotateCcw).size(px(14.))).child(format!(
                    "v{} volvió atrás sola en {} equipo(s)",
                    r["version"].as_str().unwrap_or("?"),
                    r["devices"].as_i64().unwrap_or(0)
                )),
            );
        }
        let nd = rel["beta_devices"].as_array().map(|a| a.len()).unwrap_or(0);
        let ng = rel["beta_groups"].as_array().map(|a| a.len()).unwrap_or(0);
        panel = panel.child(div().text_xs().text_color(rgb(p.muted)).child(format!(
            "En beta: {nd} equipo(s) y {ng} grupo(s). Se marcan desde Informes (equipo), con clic derecho en un grupo o con el tilde de Configuración."
        )));

        let any_beta = products.iter().any(|x| !x["beta"].is_null());
        let beta_is_pre = products
            .iter()
            .filter_map(|x| x["beta"]["version"].as_str())
            .any(agentdesk_identity::release::is_prerelease);
        if rel["can_manage"].as_bool() == Some(true) && any_beta {
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .when(!beta_is_pre, |d| {
                        d.child(
                            primary_btn("rel-promote", Some(IconName::Rocket), "Pasar la beta a estable", p)
                                .on_click(cx.listener(|this, _, _, cx| this.release_action(true, cx))),
                        )
                    })
                    .child(
                        ghost_btn("rel-withdraw", Some(IconName::RotateCcw), "Retirar la beta", p)
                            .on_click(cx.listener(|this, _, _, cx| this.release_action(false, cx))),
                    ),
            );
            if beta_is_pre {
                panel = panel.child(div().text_xs().text_color(rgb(p.muted)).child(
                    "Una beta «-beta.N» pasa a estable publicando la versión sin sufijo, compilada del mismo código.",
                ));
            }
        }
        if !self.updater.releases_msg.is_empty() {
            panel = panel.child(div().text_xs().text_color(rgb(p.accent)).child(self.updater.releases_msg.clone()));
        }
        Some(panel)
    }

    /// Popup "Nueva versión disponible": versión, changelog y botón de actualizar.
    pub fn render_update_popup(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.updater.popup_open {
            return None;
        }
        let p = self.palette();
        let st = self.updater.state.clone();
        let info = match &st {
            UpdateState::Available(i) | UpdateState::Downloading(i) | UpdateState::Installing(i) | UpdateState::Manual(i, _) => i.clone(),
            _ => {
                // El estado cambió (p. ej. falló): el popup muestra el error y se puede cerrar.
                if !matches!(st, UpdateState::Failed(_)) {
                    self.updater.popup_open = false;
                    return None;
                }
                UpdateInfo {
                    product: String::new(),
                    version: String::new(),
                    filename: String::new(),
                    sha256: String::new(),
                    size_bytes: 0,
                    download_path: String::new(),
                    published_at: 0,
                    changelog: vec![],
                }
            }
        };
        let busy = matches!(st, UpdateState::Downloading(_) | UpdateState::Installing(_));
        let close = cx.listener(|this, _, _, cx| {
            if !matches!(this.updater.state, UpdateState::Downloading(_) | UpdateState::Installing(_)) {
                this.updater.popup_open = false;
                cx.notify();
            }
        });

        // Encabezado: icono grande, título y "v actual → v nueva".
        let pill = |text: String, fg: u32, bg: u32| {
            div()
                .px(px(9.))
                .py(px(3.))
                .rounded_full()
                .text_xs()
                .font_family(crate::ui::MONO)
                .text_color(rgb(fg))
                .bg(rgb(bg))
                .child(text)
        };
        let header = div()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .pt(px(28.))
            .pb(px(18.))
            .px_6()
            .child(
                div()
                    .size(px(56.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgb(p.active))
                    .border_1()
                    .border_color(rgb(p.accent))
                    .text_color(rgb(p.accent))
                    .child(Icon::new(IconName::Rocket).size(px(26.))),
            )
            .child(div().text_lg().font_semibold().child(match &st {
                UpdateState::Failed(_) => "No se pudo actualizar".to_string(),
                UpdateState::Installing(_) => "Instalando…".to_string(),
                UpdateState::Manual(..) => "Lista para instalar".to_string(),
                _ => "Nueva versión disponible".to_string(),
            }))
            .when(!info.version.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(pill(format!("v{CURRENT_VERSION}"), p.muted, p.raised))
                        .child(Icon::new(IconName::ArrowRight).size(px(14.)).text_color(rgb(p.faint)))
                        .child(pill(format!("v{}", info.version), p.success, p.badge_ok_bg)),
                )
            });

        // Cuerpo: changelog con scroll, o el estado (progreso / manual / error).
        let body: AnyElement = match &st {
            UpdateState::Failed(e) => div()
                .px_6()
                .pb_4()
                .text_sm()
                .whitespace_normal()
                .text_color(rgb(p.danger))
                .child(e.clone())
                .into_any_element(),
            UpdateState::Manual(_, path) => div()
                .px_6()
                .pb_4()
                .text_sm()
                .text_color(rgb(p.warning))
                .child(format!(
                    "Descargada y verificada, pero no tengo permiso para reemplazar el cliente. Cerralo y ejecutá: {}",
                    path.display()
                ))
                .into_any_element(),
            _ => div()
                .id("upd-popup-notes")
                .mx_6()
                .mb_4()
                .p_4()
                .max_h(px(320.))
                .min_w_0()
                .overflow_y_scrollbar()
                .rounded(px(10.))
                .border_1()
                .border_color(rgb(p.border))
                .bg(rgb(p.raised))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .pb_2()
                        .text_xs()
                        .text_color(rgb(p.faint))
                        .child(Icon::new(IconName::Sparkles).size(px(13.)))
                        .child("NOVEDADES"),
                )
                .child(changelog_view(&info, p))
                .into_any_element(),
        };

        let progress = if let UpdateState::Downloading(_) = st {
            let pct = self.updater.progress.load(Ordering::Relaxed).min(100);
            Some(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_6()
                    .pb_4()
                    .child(
                        div()
                            .h(px(6.))
                            .w_full()
                            .rounded_full()
                            .bg(rgb(p.raised))
                            .child(div().h_full().rounded_full().bg(rgb(p.accent)).w(relative(pct as f32 / 100.))),
                    )
                    .child(div().text_xs().text_color(rgb(p.muted)).child(format!("Descargando… {pct}%"))),
            )
        } else {
            None
        };

        let footer = div()
            .flex()
            .items_center()
            .gap_2()
            .px_6()
            .py_4()
            .border_t_1()
            .border_color(rgb(p.border))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .text_color(rgb(p.faint))
                    .when(info.size_bytes > 0, |d| {
                        d.child(Icon::new(IconName::ShieldCheck).size(px(13.)).text_color(rgb(p.success)))
                            .child(format!("Firmada · {:.1} MB", info.size_bytes as f64 / 1_048_576.0))
                    }),
            )
            .when(!busy, |d| {
                d.child(ghost_btn("upd-pop-later", None, "Más tarde", p).on_click(cx.listener(|this, _, _, cx| {
                    this.updater.popup_open = false;
                    if this.updater.available().is_some() {
                        this.updater.dismissed = true;
                    }
                    cx.notify();
                })))
            })
            .when(matches!(st, UpdateState::Available(_)), |d| {
                d.child(
                    primary_btn("upd-pop-install", Some(IconName::ArrowDown), "Actualizar y reiniciar", p)
                        .on_click(cx.listener(|this, _, _, cx| this.start_update(cx))),
                )
            });

        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x00000099))
                .child(div().id("upd-pop-backdrop").absolute().inset_0().on_click(close))
                .child(
                    div()
                        .id("upd-pop-card")
                        .relative()
                        .w(px(540.))
                        .max_w(relative(0.92))
                        .flex()
                        .flex_col()
                        .rounded(px(16.))
                        .border_1()
                        .border_color(rgb(p.line2))
                        .bg(rgb(p.panel))
                        .shadow_lg()
                        .text_color(rgb(p.text))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .when(!busy, |d| {
                            d.child(
                                div().absolute().top(px(10.)).right(px(10.)).child(
                                    crate::ui::icon_btn_sm("upd-pop-x", IconName::X, "Cerrar", false, p).on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.updater.popup_open = false;
                                            cx.notify();
                                        },
                                    )),
                                ),
                            )
                        })
                        .child(header)
                        .child(body)
                        .when_some(progress, |d, pr| d.child(pr))
                        .child(footer),
                ),
        )
    }
}

fn changelog_view(info: &UpdateInfo, p: Palette) -> Div {
    let mut list = div().flex().flex_col().gap_2();
    let entries: Vec<_> = info
        .changelog
        .iter()
        .filter(|c| is_newer(&c.version, CURRENT_VERSION))
        .collect();
    if entries.is_empty() {
        return list.child(div().text_xs().text_color(rgb(p.muted)).child("Sin notas para esta versión."));
    }
    for c in entries {
        let mut block = div().flex().flex_col().gap_1().child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().text_sm().font_semibold().child(format!("v{}", c.version)))
                .when(!c.date.is_empty(), |d| d.child(div().text_xs().text_color(rgb(p.muted)).child(c.date.clone()))),
        );
        for item in &c.items {
            block = block.child(
                div()
                    .flex()
                    .gap_2()
                    .text_sm()
                    .child(div().flex_none().text_color(rgb(p.accent)).child("•"))
                    // min_w_0: sin esto el texto no se ajusta al ancho y queda cortado.
                    .child(div().flex_1().min_w_0().whitespace_normal().child(item.clone())),
            );
        }
        list = list.child(block);
    }
    list
}

#[cfg(test)]
mod tests {
    #[cfg(all(unix, not(target_os = "macos")))]
    #[::core::prelude::v1::test]
    fn linux_relaunch_drops_old_appimage_paths() {
        use super::clean_appimage_env;
        let vars = [
            ("APPDIR", "/tmp/.mount_AgentDXYZ"),
            ("APPIMAGE", "/home/u/AgentDesk.AppImage"),
            ("LD_LIBRARY_PATH", "/tmp/.mount_AgentDXYZ/usr/lib:/opt/lib"),
            ("PATH", "/tmp/.mount_AgentDXYZ/usr/bin:/usr/bin"),
            ("XDG_DATA_DIRS", "/tmp/.mount_AgentDXYZ/usr/share"),
            ("HOME", "/home/u"),
        ]
        .into_iter()
        .map(|(k, v)| (std::ffi::OsString::from(k), std::ffi::OsString::from(v)));
        let out: std::collections::HashMap<String, Option<String>> = clean_appimage_env(vars)
            .into_iter()
            .map(|(k, v)| (k.to_string_lossy().to_string(), v.map(|v| v.to_string_lossy().to_string())))
            .collect();
        assert_eq!(out["APPDIR"], None);
        assert_eq!(out["APPIMAGE"], None);
        assert_eq!(out["LD_LIBRARY_PATH"].as_deref(), Some("/opt/lib"));
        assert_eq!(out["PATH"].as_deref(), Some("/usr/bin"));
        assert_eq!(out["XDG_DATA_DIRS"], None);
        assert!(!out.contains_key("HOME"));
    }

    use super::*;
    use agentdesk_identity::{sha256_hex, DeviceIdentity};
    use std::net::TcpListener;

    #[::core::prelude::v1::test]
    fn auto_install_only_when_enabled_and_idle() {
        let min = |m: u64| Some(Duration::from_secs(m * 60));
        // Tilde activado, sin sesiones, primer intento: se instala.
        assert!(should_auto_install(true, 0, "0.3.2", None, 0, None));
        // Tilde desactivado: nunca sola.
        assert!(!should_auto_install(false, 0, "0.3.2", None, 0, None));
        // Con sesiones abiertas (entrante, pestañas, terminal): espera.
        assert!(!should_auto_install(true, 1, "0.3.2", None, 0, None));
        assert!(!should_auto_install(true, 3, "0.3.2", None, 0, None));
        assert!(!should_auto_install(false, 2, "0.3.2", None, 0, None));
        // La versión que ya volvió atrás sola no se reinstala.
        assert!(!should_auto_install(true, 0, "0.3.2", Some("0.3.2"), 0, None));
        // Otra versión que la que volvió atrás sí.
        assert!(should_auto_install(true, 0, "0.3.3", Some("0.3.2"), 0, None));
        // Un intento falló hace poco (p. ej. se cortó la red): no se reintenta cada minuto...
        assert!(!should_auto_install(true, 0, "0.3.2", None, 1, min(1)));
        // ...sí pasado AUTO_RETRY_AFTER...
        assert!(should_auto_install(true, 0, "0.3.2", None, 1, min(10)));
        assert!(should_auto_install(true, 0, "0.3.2", None, 2, min(30)));
        // ...y nunca más de MAX_AUTO_ATTEMPTS veces: queda el botón.
        assert!(!should_auto_install(true, 0, "0.3.2", None, MAX_AUTO_ATTEMPTS, min(60)));
        // Un reintento también espera a que no haya sesiones.
        assert!(!should_auto_install(true, 1, "0.3.2", None, 1, min(30)));
        // Betas: misma regla.
        assert!(should_auto_install(true, 0, "0.3.2-beta.1", None, 0, None));
        assert!(!should_auto_install(true, 1, "0.3.2-beta.1", None, 0, None));
    }

    #[::core::prelude::v1::test]
    fn auto_install_setting_defaults_on() {
        assert!(crate::config::DesktopConfig::default().auto_install_updates);
        // Configuraciones guardadas antes de este tilde: quedan activadas.
        let old = serde_json::to_string(&crate::config::DesktopConfig::default())
            .unwrap()
            .replace(",\"auto_install_updates\":true", "");
        assert!(!old.contains("auto_install_updates"));
        let cfg: crate::config::DesktopConfig = serde_json::from_str(&old).unwrap();
        assert!(cfg.auto_install_updates);
    }

    #[::core::prelude::v1::test]
    fn manifest_url_asks_for_beta_only_when_ticked() {
        let d = uuid::Uuid::nil();
        assert!(!manifest_url_for("https://x", Some(d), false).contains("channel"));
        assert!(manifest_url_for("https://x", Some(d), true).ends_with(&format!("?device={d}&channel=beta")));
        assert!(manifest_url_for("https://x", None, true).ends_with("?channel=beta"));
        assert!(!manifest_url_for("https://x", None, false).contains('?'));
    }

    /// Servidor HTTP mínimo: responde `routes` y cierra.
    fn serve(routes: Vec<(String, Vec<u8>)>) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in l.incoming().flatten() {
                let mut s = stream;
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = req.split_whitespace().nth(1).unwrap_or("").to_string();
                let (status, body) = routes
                    .iter()
                    .find(|(p, _)| *p == path)
                    .map(|(_, b)| ("200 OK", b.clone()))
                    .unwrap_or(("404 Not Found", Vec::new()));
                let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = s.write_all(head.as_bytes());
                let _ = s.write_all(&body);
            }
        });
        base
    }

    fn signed(key: &DeviceIdentity, version: &str, exe: &[u8]) -> (UpdateInfo, Vec<u8>) {
        let filename = format!("agentdesk-desktop-v{version}-x64.exe");
        let info = UpdateInfo {
            product: PRODUCT.into(),
            version: version.into(),
            download_path: format!("/downloads/file/{filename}"),
            filename,
            sha256: sha256_hex(exe),
            size_bytes: exe.len() as u64,
            published_at: 0,
            changelog: vec![],
        };
        let m = SignedUpdateManifest::sign(&info, key).unwrap();
        (info, serde_json::to_vec(&m).unwrap())
    }

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("agentdesk-upd-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[::core::prelude::v1::test]
    fn end_to_end_download_verifies() {
        let key = DeviceIdentity::generate();
        let exe = vec![7u8; 700_000];
        let (info, manifest) = signed(&key, "9.9.9", &exe);
        let base = serve(vec![
            (format!("/api/v1/updates/{PRODUCT}"), manifest),
            (info.download_path.clone(), exe.clone()),
        ]);
        let got = fetch_update_with(&base, &key.public_key_hex(), "0.1.7").unwrap().unwrap();
        assert_eq!(got.version, "9.9.9");
        // Misma versión o más vieja: nada que hacer (nunca downgrade).
        assert!(fetch_update_with(&base, &key.public_key_hex(), "9.9.9").unwrap().is_none());
        // Otra clave: rechazado.
        let other = DeviceIdentity::generate();
        assert!(fetch_update_with(&base, &other.public_key_hex(), "0.1.7").is_err());

        let dir = tmpdir("ok");
        let progress = AtomicU64::new(0);
        let path = download_verified_to(&dir, &base, &got, &progress).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), exe);
        assert_eq!(progress.load(Ordering::Relaxed), 100);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[::core::prelude::v1::test]
    fn tampered_binary_is_rejected() {
        let key = DeviceIdentity::generate();
        let (info, _) = signed(&key, "9.9.9", &[1u8; 1000]);
        let base = serve(vec![(info.download_path.clone(), vec![2u8; 1000])]);
        let dir = tmpdir("bad");
        let err = download_verified_to(&dir, &base, &info, &AtomicU64::new(0)).unwrap_err();
        assert!(err.contains("SHA-256"), "{err}");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "no debe quedar nada descargado");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[::core::prelude::v1::test]
    fn bad_update_rolls_back_after_three_failed_starts() {
        let dir = tmpdir("guard");
        let exe = dir.join("agentdesk.exe");
        let new = dir.join("new.exe");
        std::fs::write(&exe, b"v1").unwrap();
        std::fs::write(&new, b"v2").unwrap();
        assert!(swap_in(&exe, &new).is_ok());
        for _ in 0..MAX_UNCONFIRMED_STARTS {
            assert_eq!(update_guard_at(&exe), GuardAction::OnTrial);
        }
        assert!(matches!(update_guard_at(&exe), GuardAction::RolledBack { .. }));
        assert_eq!(std::fs::read(&exe).unwrap(), b"v1");
        assert!(!pending_path(&exe).exists());
        assert_eq!(std::fs::read_to_string(skip_path(&exe)).unwrap(), CURRENT_VERSION);
        assert_eq!(update_guard_at(&exe), GuardAction::Nothing);
    }

    #[::core::prelude::v1::test]
    fn swap_replaces_and_keeps_old() {
        let dir = tmpdir("swap");
        let exe = dir.join("agentdesk.exe");
        let new = dir.join("new.exe");
        std::fs::write(&exe, b"viejo").unwrap();
        std::fs::write(&new, b"nuevo").unwrap();
        assert!(swap_in(&exe, &new).is_ok());
        assert_eq!(std::fs::read(&exe).unwrap(), b"nuevo");
        assert_eq!(std::fs::read(old_exe_path(&exe)).unwrap(), b"viejo");
        assert!(!new.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
