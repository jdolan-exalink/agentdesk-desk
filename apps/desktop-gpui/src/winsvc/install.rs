//! Instalador propio (sin Inno/WiX): `AgentDesk.exe --install` y `--uninstall`.
//!
//! `--install [--server URL] [--owner EMAIL] [--identity-from RUTA] [--quiet]`
//!   Se relanza elevado (UAC) si hace falta. Copia el exe a `%ProgramFiles%\AgentDesk`,
//!   crea accesos directos (menú Inicio y escritorio público), la entrada de "Aplicaciones
//!   instaladas", el inicio automático de la interfaz, la regla de firewall y el servicio
//!   `AgentDesk` (LocalSystem, automático). Conserva el ID del equipo copiando la identidad del
//!   usuario a `%ProgramData%\AgentDesk` (ACL solo SYSTEM y Administradores).
//! `--uninstall [--quiet]` deshace todo.
//! `--repair [--new-id]` rehace permisos y servicio (Ajustes → «Reparar»); con `--new-id`, el
//!   equipo se registra de nuevo.

use super::*;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_SET_VALUE, KEY_WOW64_64KEY,
    REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
use windows::Win32::UI::Shell::{
    IShellLinkW, ShellExecuteExW, ShellLink, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, MB_ICONERROR, MB_ICONINFORMATION, MB_OK, SW_HIDE,
};
use windows_service::service::{
    ServiceAccess, ServiceAction, ServiceActionType, ServiceErrorControl, ServiceFailureActions,
    ServiceFailureResetPeriod, ServiceInfo, ServiceStartType, ServiceState, ServiceType,
};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};

const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\AgentDesk";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "AgentDeskDesktop";
const FIREWALL_RULE: &str = "AgentDesk";
/// Servicio viejo de agent-host: enrolaba el equipo como un dispositivo aparte.
const LEGACY_HOST_SERVICE: &str = "AgentDeskHost";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn log(msg: &str) {
    super::service::svc_log(&format!("[install] {msg}"));
}

/// Pasos visibles para el asistente de instalación.
pub static PROGRESS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

fn step(msg: &str) {
    log(msg);
    PROGRESS.lock().unwrap_or_else(|e| e.into_inner()).push(msg.to_string());
}

fn message_box(text: &str, error: bool) {
    let t = wide(text);
    let c = wide("AgentDesk");
    unsafe {
        let _ = MessageBoxW(
            None,
            PCWSTR(t.as_ptr()),
            PCWSTR(c.as_ptr()),
            MB_OK | if error { MB_ICONERROR } else { MB_ICONINFORMATION },
        );
    }
}

pub fn message_box_pub(text: &str, error: bool) {
    message_box(text, error);
}

/// Relanza este exe con "Ejecutar como administrador" sin esperar.
pub fn relaunch_elevated_detached(args: &[String]) -> Result<(), String> {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let params = args.iter().map(|a| format!("\"{a}\"")).collect::<Vec<_>>().join(" ");
    let (verb, file, par) = (wide("runas"), wide(&exe.to_string_lossy()), wide(&params));
    let r = unsafe {
        ShellExecuteW(None, PCWSTR(verb.as_ptr()), PCWSTR(file.as_ptr()), PCWSTR(par.as_ptr()), PCWSTR::null(), SW_SHOWNORMAL)
    };
    if r.0 as isize > 32 { Ok(()) } else { Err("Se canceló el permiso de administrador (UAC).".into()) }
}

pub fn is_elevated() -> bool {
    use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut tok = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok).is_err() {
            return false;
        }
        let mut el = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        let ok = GetTokenInformation(
            tok,
            TokenElevation,
            Some(&mut el as *mut _ as *mut _),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(tok);
        ok && el.TokenIsElevated != 0
    }
}

/// Ejecuta `exe args` con "Ejecutar como administrador" y espera el código de salida.
fn run_elevated_and_wait(exe: &Path, args: &[String]) -> Result<u32, String> {
    let params = args
        .iter()
        .map(|a| format!("\"{a}\""))
        .collect::<Vec<_>>()
        .join(" ");
    let verb = wide("runas");
    let file = wide(&exe.to_string_lossy());
    let params_w = wide(&params);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params_w.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe {
        ShellExecuteExW(&mut info).map_err(|_| "Se canceló el permiso de administrador (UAC)".to_string())?;
        if info.hProcess.is_invalid() {
            return Err("no se pudo seguir el proceso elevado".into());
        }
        WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 1u32;
        let _ = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        Ok(code)
    }
}

fn arg_value(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn safe_arg(s: &str) -> bool {
    !s.contains('"') && !s.contains('\0') && s.len() < 1024
}

/// Desde la UI portable: pide UAC, instala y espera. `Ok` cuando quedó instalado.
pub fn install_from_ui(server_url: &str, owner_email: &str) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut args = vec!["--install".to_string(), "--quiet".into(), "--server".into(), server_url.trim().into()];
    if !owner_email.trim().is_empty() {
        args.push("--owner".into());
        args.push(owner_email.trim().into());
    }
    args.push("--identity-from".into());
    args.push(crate::host::desktop_identity_path().to_string_lossy().to_string());
    if !args.iter().all(|a| safe_arg(a)) {
        return Err("La URL del servidor o el correo tienen caracteres no válidos".into());
    }
    match run_elevated_and_wait(&exe, &args)? {
        0 => Ok(()),
        code => Err(format!(
            "La instalación falló (código {code}). Detalle en {}",
            data_dir().join("logs").join("service.log").display()
        )),
    }
}

/// Desde la UI instalada: desinstalar (pide UAC). El proceso elevado cierra esta UI.
pub fn uninstall_from_ui() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    match run_elevated_and_wait(&exe, &["--uninstall".to_string()])? {
        0 => Ok(()),
        code => Err(format!("La desinstalación falló (código {code})")),
    }
}

/// Abre la copia instalada (sin elevar: este proceso no lo está) y cierra esta.
pub fn launch_installed_and_exit() -> ! {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    let mut cmd = std::process::Command::new(installed_exe());
    cmd.arg("--after-update").arg(std::process::id().to_string());
    // Si estaba en la bandeja (p. ej. actualización automática), vuelve a la bandeja.
    if crate::main_window_hidden() {
        cmd.arg("--minimized");
    }
    let _ = cmd.creation_flags(DETACHED_PROCESS).spawn();
    std::process::exit(0);
}

/// `--install`: devuelve el código de salida del proceso.
pub fn cli_install(args: &[String]) -> i32 {
    let quiet = args.iter().any(|a| a == "--quiet");
    if !is_elevated() {
        let exe = match std::env::current_exe() {
            Ok(e) => e,
            Err(_) => return 1,
        };
        let mut fwd: Vec<String> = args.iter().skip(1).cloned().collect();
        if arg_value(args, "--identity-from").is_none() {
            fwd.push("--identity-from".into());
            fwd.push(crate::host::desktop_identity_path().to_string_lossy().to_string());
        }
        if !fwd.iter().all(|a| safe_arg(a)) {
            return 2;
        }
        return match run_elevated_and_wait(&exe, &fwd) {
            Ok(c) => c as i32,
            Err(e) => {
                if !quiet {
                    message_box(&e, true);
                }
                1
            }
        };
    }
    match do_install(args) {
        Ok(note) => {
            log(&format!("install ok: {note}"));
            if !quiet {
                message_box(&format!("AgentDesk quedó instalado en este equipo.\n{note}"), false);
            }
            0
        }
        Err(e) => {
            log(&format!("install FAILED: {e}"));
            if !quiet {
                message_box(&format!("No se pudo instalar AgentDesk:\n{e}"), true);
            }
            3
        }
    }
}

/// `--uninstall`.
pub fn cli_uninstall(args: &[String]) -> i32 {
    let quiet = args.iter().any(|a| a == "--quiet");
    if !is_elevated() {
        let Ok(exe) = std::env::current_exe() else { return 1 };
        let fwd: Vec<String> = args.iter().skip(1).cloned().collect();
        return match run_elevated_and_wait(&exe, &fwd) {
            Ok(c) => c as i32,
            Err(e) => {
                if !quiet {
                    message_box(&e, true);
                }
                1
            }
        };
    }
    match do_uninstall() {
        Ok(()) => {
            log("uninstall ok");
            if !quiet {
                message_box("AgentDesk se desinstaló de este equipo.", false);
            }
            0
        }
        Err(e) => {
            log(&format!("uninstall FAILED: {e}"));
            if !quiet {
                message_box(&format!("No se pudo desinstalar AgentDesk:\n{e}"), true);
            }
            3
        }
    }
}

fn run_quiet(program: &str, args: &[&str]) -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new(program)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Solo SYSTEM y Administradores (dueño: Administradores). Con `recursive`, `path` es una
/// carpeta: los usuarios la pueden leer, y lo que ya tiene adentro hereda sus permisos.
fn lock_down(path: &Path, recursive: bool) {
    let p = path.to_string_lossy().to_string();
    let mut a = vec![p.as_str(), "/inheritance:r", "/grant:r"];
    if recursive {
        // Sin /T: en un archivo, un permiso (OI)(CI) no vale y `/inheritance:r` lo dejaba sin
        // ninguno. Al reinstalar, ni el instalador ni el servicio podían leer sus datos.
        a.extend(["*S-1-5-18:(OI)(CI)F", "*S-1-5-32-544:(OI)(CI)F", "*S-1-5-32-545:(OI)(CI)RX"]);
    } else {
        a.extend(["*S-1-5-18:F", "*S-1-5-32-544:F"]);
    }
    run_quiet("icacls.exe", &a);
    // El dueño puede cambiar los permisos aunque el archivo haya quedado sin ninguno.
    run_quiet("icacls.exe", &[p.as_str(), "/setowner", "*S-1-5-32-544", if recursive { "/T" } else { "/C" }]);
    if recursive {
        run_quiet("icacls.exe", &[&format!("{p}\\*"), "/reset", "/T", "/C"]);
    }
}

fn stop_service(mgr: &ServiceManager, name: &str, delete: bool) {
    let access = ServiceAccess::QUERY_STATUS | ServiceAccess::STOP | ServiceAccess::DELETE;
    let Ok(svc) = mgr.open_service(name, access) else { return };
    if svc.query_status().is_ok_and(|s| s.current_state != ServiceState::Stopped) {
        let _ = svc.stop();
        for _ in 0..40 {
            std::thread::sleep(Duration::from_millis(250));
            if svc.query_status().is_ok_and(|s| s.current_state == ServiceState::Stopped) {
                break;
            }
        }
    }
    if delete {
        let _ = svc.delete();
    }
}

/// Crea o corrige el servicio `AgentDesk` para que corra `exe`.
fn configure_service(mgr: &ServiceManager, exe: &Path) -> Result<windows_service::service::Service, String> {
    let info = ServiceInfo {
        name: OsString::from(SERVICE_NAME),
        display_name: OsString::from(SERVICE_DISPLAY_NAME),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: exe.to_path_buf(),
        launch_arguments: vec![OsString::from("--service")],
        dependencies: vec![],
        account_name: None,
        account_password: None,
    };
    let svc_access = ServiceAccess::QUERY_STATUS
        | ServiceAccess::START
        | ServiceAccess::STOP
        | ServiceAccess::CHANGE_CONFIG;
    let svc = match mgr.open_service(SERVICE_NAME, svc_access) {
        Ok(s) => {
            s.change_config(&info).map_err(|e| format!("configurar servicio: {e}"))?;
            s
        }
        Err(_) => mgr
            .create_service(&info, svc_access)
            .map_err(|e| format!("crear servicio: {e}"))?,
    };
    let _ = svc.set_description(
        "Acceso remoto desatendido de AgentDesk: permite ver y aceptar UAC y pantallas de administrador.",
    );
    let restart = ServiceAction { action_type: ServiceActionType::Restart, delay: Duration::from_secs(5) };
    let _ = svc.update_failure_actions(ServiceFailureActions {
        reset_period: ServiceFailureResetPeriod::After(Duration::from_secs(86_400)),
        reboot_msg: None,
        command: None,
        actions: Some(vec![restart.clone(), restart.clone(), restart]),
    });
    let _ = svc.set_failure_actions_on_non_crash_failures(true);
    Ok(svc)
}

/// Lo que se espera a que el servicio reparado consiga su ID.
const REPAIR_WAIT: Duration = Duration::from_secs(30);

/// `--repair [--new-id]`, ya elevado: deja el servicio como recién instalado sin tocar el
/// programa. Con `new_id` descarta la identidad y el equipo se registra de nuevo.
fn do_repair(new_id: bool) -> Result<String, String> {
    log(&format!("repair v{} new_id={new_id}", env!("CARGO_PKG_VERSION")));
    let exe = installed_exe();
    if !exe.exists() {
        return Err(format!("falta {}: volvé a instalar AgentDesk", exe.display()));
    }
    let mgr = ServiceManager::local_computer(
        None::<&str>,
        ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
    )
    .map_err(|e| format!("administrador de servicios: {e}"))?;
    stop_service(&mgr, SERVICE_NAME, false);
    // Un servicio colgado no se detiene solo. El filtro no toca la ventana de AgentDesk.
    run_quiet("taskkill.exe", &["/F", "/FI", &format!("SERVICES eq {SERVICE_NAME}")]);

    let data = data_dir();
    std::fs::create_dir_all(data.join("logs")).map_err(|e| e.to_string())?;
    lock_down(&data, true);
    if ServiceConfig::load().is_none() {
        let cfg = ServiceConfig {
            server_url: crate::config::DesktopConfig::default().server_url,
            ..Default::default()
        };
        std::fs::write(service_config_path(), serde_json::to_vec_pretty(&cfg).unwrap_or_default())
            .map_err(|e| format!("service.json: {e}"))?;
    }
    let ident = service_identity_path();
    if new_id {
        discard_identity(&ident)?;
    } else if ident.exists() {
        lock_down(&ident, false);
    }

    let svc = configure_service(&mgr, &exe)?;
    if let Err(e) = svc.start::<&str>(&[]) {
        // El administrador de servicios lo pudo haber levantado antes (reinicio en fallo).
        if !svc.query_status().is_ok_and(|s| s.current_state != ServiceState::Stopped) {
            return Err(format!("iniciar servicio: {e}"));
        }
    }
    let limit = std::time::Instant::now() + REPAIR_WAIT;
    loop {
        std::thread::sleep(Duration::from_secs(1));
        let st = pipe_call(&PipeRequest::Status);
        match repair_result(&st) {
            Err(_) if std::time::Instant::now() < limit => {}
            done => return done,
        }
    }
}

/// El equipo quedó bien cuando el servicio contesta y ya tiene ID.
fn repair_result(st: &Result<PipeStatus, String>) -> Result<String, String> {
    match st {
        Ok(st) if st.device_id.is_some() && !st.connection_id.is_empty() => Ok(st.connection_id.clone()),
        Ok(st) => Err(format!("el servicio arrancó pero no consiguió su ID ({})", st.status)),
        Err(e) => Err(format!("el servicio no responde ({e})")),
    }
}

/// Borra la identidad del servicio; al arrancar crea otra.
fn discard_identity(path: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("borrar la identidad: {e}")),
        _ => Ok(()),
    }
}

/// `--repair`.
pub fn cli_repair(args: &[String]) -> i32 {
    if !is_elevated() {
        return 1;
    }
    match do_repair(args.iter().any(|a| a == "--new-id")) {
        Ok(id) => {
            log(&format!("repair ok: {id}"));
            0
        }
        Err(e) => {
            log(&format!("repair FAILED: {e}"));
            3
        }
    }
}

/// Desde la UI: reparar el servicio (pide UAC). Devuelve el ID con el que quedó el equipo.
pub fn repair_from_ui(new_id: bool) -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut args = vec!["--repair".to_string()];
    if new_id {
        args.push("--new-id".into());
    }
    let code = run_elevated_and_wait(&exe, &args)?;
    let now = repair_result(&pipe_call(&PipeRequest::Status));
    if code == 0 {
        return now;
    }
    let why = now.err().unwrap_or_else(|| format!("código {code}"));
    Err(format!("{why}. Detalle en {}", data_dir().join("logs").join("service.log").display()))
}

pub(crate) fn do_install(args: &[String]) -> Result<String, String> {
    let mut notes = Vec::new();
    let src = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = install_dir();
    let dest = installed_exe();
    log(&format!("install v{} from {}", env!("CARGO_PKG_VERSION"), src.display()));
    let flag = |f: &str| args.iter().any(|a| a == f);
    let (no_service, no_desktop, no_autostart) = (flag("--no-service"), flag("--no-desktop-shortcut"), flag("--no-autostart"));
    if flag("--close-clients") {
        step("Cerrando AgentDesk si está abierto");
        let me = std::process::id().to_string();
        for image in ["agentdesk-desktop*", INSTALLED_EXE_NAME] {
            run_quiet("taskkill.exe", &["/F", "/IM", image, "/FI", &format!("PID ne {me}")]);
        }
    }

    let mgr = ServiceManager::local_computer(
        None::<&str>,
        ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
    )
    .map_err(|e| format!("administrador de servicios: {e}"))?;
    stop_service(&mgr, SERVICE_NAME, false);
    if mgr.open_service(LEGACY_HOST_SERVICE, ServiceAccess::QUERY_STATUS).is_ok() {
        stop_service(&mgr, LEGACY_HOST_SERVICE, true);
        notes.push("Se quitó el servicio viejo AgentDeskHost (ahora hay un solo ID por equipo).".to_string());
    }

    // 1. Archivos.
    step(&format!("Copiando archivos a {}", dir.display()));
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if !paths_equal(&src, &dest) {
        if dest.exists() {
            // Un exe en uso no se puede pisar pero sí renombrar; el próximo arranque borra el .old.
            let old = PathBuf::from(format!("{}.old", dest.display()));
            let _ = std::fs::remove_file(&old);
            std::fs::rename(&dest, &old).map_err(|e| format!("no se pudo reemplazar {}: {e}", dest.display()))?;
        }
        std::fs::copy(&src, &dest).map_err(|e| format!("copiar a {}: {e}", dest.display()))?;
    }

    // 2. Datos del servicio.
    step("Preparando los datos del equipo (mismo ID)");
    let data = data_dir();
    std::fs::create_dir_all(data.join("logs")).map_err(|e| e.to_string())?;
    lock_down(&data, true);
    // La identidad no la leen los usuarios, aunque la carpeta sí.
    if service_identity_path().exists() {
        lock_down(&service_identity_path(), false);
    }
    let mut cfg = ServiceConfig::load().unwrap_or_default();
    if let Some(s) = arg_value(args, "--server").filter(|s| !s.trim().is_empty()) {
        cfg.server_url = crate::config::normalize_server_url(&s);
    }
    if let Some(o) = arg_value(args, "--owner") {
        cfg.owner_email = o.trim().to_string();
    }
    if cfg.server_url.is_empty() {
        cfg.server_url = crate::config::DesktopConfig::default().server_url;
    }
    std::fs::write(service_config_path(), serde_json::to_vec_pretty(&cfg).unwrap_or_default())
        .map_err(|e| format!("service.json: {e}"))?;
    if cfg.server_url.is_empty() || arg_value(args, "--server").is_none() {
        let (ucfg, _) = crate::config::DesktopConfig::load();
        if arg_value(args, "--server").is_none() && !ucfg.server_url.trim().is_empty() {
            cfg.server_url = crate::config::normalize_server_url(&ucfg.server_url);
        }
        if arg_value(args, "--owner").is_none() && cfg.owner_email.is_empty() {
            cfg.owner_email = ucfg.owner_email.trim().to_string();
        }
        let _ = std::fs::write(service_config_path(), serde_json::to_vec_pretty(&cfg).unwrap_or_default());
    }
    let ident_from = arg_value(args, "--identity-from")
        .or_else(|| Some(crate::host::desktop_identity_path().to_string_lossy().to_string()));
    if let Some(n) = migrate_identity(ident_from.as_deref()) {
        notes.push(n);
    }

    // 3. Servicio.
    step(if no_service { "Sin servicio (acceso desatendido desactivado)" } else { "Instalando el servicio de acceso desatendido" });
    let svc = configure_service(&mgr, &dest)?;
    if no_service {
        let _ = svc.stop();
        let _ = svc.delete();
    } else {
        svc.start::<&str>(&[]).map_err(|e| format!("iniciar servicio: {e}"))?;
    }

    // 4. Accesos directos, inicio automático, Aplicaciones instaladas, firewall.
    step("Creando accesos directos y la entrada en Aplicaciones instaladas");
    for lnk in shortcut_paths().into_iter().filter(|l| !(no_desktop && l.to_string_lossy().contains(r"\Desktop\"))) {
        if let Err(e) = create_shortcut(&lnk, &dest) {
            log(&format!("shortcut {}: {e}", lnk.display()));
        }
    }
    if no_autostart {
        reg_delete_value(HKEY_LOCAL_MACHINE, RUN_KEY, RUN_VALUE);
    } else {
        reg_set_sz(HKEY_LOCAL_MACHINE, RUN_KEY, RUN_VALUE, &format!("\"{}\" --minimized", dest.display()));
    }
    // El inicio automático del usuario apuntaba a la copia portable.
    reg_delete_value(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE);
    write_uninstall_entry(&dest);
    step("Agregando la regla del firewall");
    let prog = format!("program={}", dest.display());
    run_quiet("netsh.exe", &["advfirewall", "firewall", "delete", "rule", &format!("name={FIREWALL_RULE}")]);
    run_quiet(
        "netsh.exe",
        &["advfirewall", "firewall", "add", "rule", &format!("name={FIREWALL_RULE}"), "dir=in", "action=allow", &prog, "enable=yes", "profile=any"],
    );
    Ok(notes.join("\n"))
}

fn paths_equal(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())
}

/// Copia la identidad del usuario (DPAPI del usuario que eleva) al archivo del servicio, en
/// claro pero con ACL solo SYSTEM/Administradores; el servicio la vuelve a cifrar al arrancar.
fn migrate_identity(from: Option<&str>) -> Option<String> {
    let target = service_identity_path();
    let from = from.map(PathBuf::from)?;
    let raw = std::fs::read(&from).ok()?;
    let plain = agentdesk_identity::unprotect_local_secret(&raw).or_else(|| {
        serde_json::from_slice::<serde_json::Value>(&raw).ok().map(|_| raw.clone())
    });
    let Some(plain) = plain.filter(|p| {
        serde_json::from_slice::<serde_json::Value>(p)
            .ok()
            .is_some_and(|v| v.get("ed25519_seed_hex").is_some())
    }) else {
        log("identity: could not read the user identity (another admin account?); the service keeps/creates its own");
        return Some("El equipo va a tener un ID nuevo (la identidad anterior era de otro usuario).".into());
    };
    // Archivo vacío con la ACL final antes de escribir el secreto.
    let _ = std::fs::write(&target, b"");
    lock_down(&target, false);
    match std::fs::write(&target, &plain) {
        Ok(()) => {
            log("identity: user identity handed to the service (same device ID)");
            None
        }
        Err(e) => {
            log(&format!("identity write: {e}"));
            Some("No se pudo conservar el ID anterior del equipo.".into())
        }
    }
}

fn shortcut_paths() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(pd) = std::env::var_os("ProgramData") {
        v.push(PathBuf::from(pd).join(r"Microsoft\Windows\Start Menu\Programs\AgentDesk.lnk"));
    }
    if let Some(public) = std::env::var_os("PUBLIC") {
        v.push(PathBuf::from(public).join(r"Desktop\AgentDesk.lnk"));
    }
    v
}

fn create_shortcut(lnk: &Path, target: &Path) -> Result<(), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let link: IShellLinkW =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(|e| e.to_string())?;
        let t = wide(&target.to_string_lossy());
        link.SetPath(PCWSTR(t.as_ptr())).map_err(|e| e.to_string())?;
        if let Some(dir) = target.parent() {
            let d = wide(&dir.to_string_lossy());
            let _ = link.SetWorkingDirectory(PCWSTR(d.as_ptr()));
        }
        let _ = link.SetIconLocation(PCWSTR(t.as_ptr()), 0);
        let desc = wide("AgentDesk: soporte y acceso remoto");
        let _ = link.SetDescription(PCWSTR(desc.as_ptr()));
        let pf: IPersistFile = link.cast().map_err(|e| e.to_string())?;
        let l = wide(&lnk.to_string_lossy());
        pf.Save(PCWSTR(l.as_ptr()), true).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn reg_open_create(root: HKEY, subkey: &str) -> Option<HKEY> {
    let sk = wide(subkey);
    let mut h = HKEY::default();
    unsafe {
        RegCreateKeyExW(
            root,
            PCWSTR(sk.as_ptr()),
            0,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE | KEY_WOW64_64KEY,
            None,
            &mut h,
            None,
        )
        .is_ok()
        .then_some(h)
    }
}

fn reg_set_sz(root: HKEY, subkey: &str, name: &str, value: &str) {
    let Some(h) = reg_open_create(root, subkey) else { return };
    let n = wide(name);
    let v = wide(value);
    unsafe {
        let bytes = std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 2);
        let _ = RegSetValueExW(h, PCWSTR(n.as_ptr()), 0, REG_SZ, Some(bytes));
        let _ = RegCloseKey(h);
    }
}

fn reg_set_dword(root: HKEY, subkey: &str, name: &str, value: u32) {
    let Some(h) = reg_open_create(root, subkey) else { return };
    let n = wide(name);
    unsafe {
        let _ = RegSetValueExW(h, PCWSTR(n.as_ptr()), 0, REG_DWORD, Some(&value.to_le_bytes()));
        let _ = RegCloseKey(h);
    }
}

fn reg_delete_value(root: HKEY, subkey: &str, name: &str) {
    let sk = wide(subkey);
    let n = wide(name);
    let mut h = HKEY::default();
    unsafe {
        if RegOpenKeyExW(root, PCWSTR(sk.as_ptr()), 0, KEY_SET_VALUE | KEY_WOW64_64KEY, &mut h).is_ok() {
            let _ = RegDeleteValueW(h, PCWSTR(n.as_ptr()));
            let _ = RegCloseKey(h);
        }
    }
}

fn reg_delete_tree(root: HKEY, subkey: &str) {
    let sk = wide(subkey);
    unsafe {
        let _ = RegDeleteTreeW(root, PCWSTR(sk.as_ptr()));
    }
}

fn write_uninstall_entry(exe: &Path) {
    let k = UNINSTALL_KEY;
    let e = exe.display().to_string();
    reg_set_sz(HKEY_LOCAL_MACHINE, k, "DisplayName", "AgentDesk");
    reg_set_sz(HKEY_LOCAL_MACHINE, k, "DisplayVersion", env!("CARGO_PKG_VERSION"));
    reg_set_sz(HKEY_LOCAL_MACHINE, k, "Publisher", "AgentDesk");
    reg_set_sz(HKEY_LOCAL_MACHINE, k, "DisplayIcon", &format!("{e},0"));
    reg_set_sz(HKEY_LOCAL_MACHINE, k, "InstallLocation", &install_dir().display().to_string());
    reg_set_sz(HKEY_LOCAL_MACHINE, k, "UninstallString", &format!("\"{e}\" --uninstall"));
    reg_set_sz(HKEY_LOCAL_MACHINE, k, "QuietUninstallString", &format!("\"{e}\" --uninstall --quiet"));
    reg_set_dword(HKEY_LOCAL_MACHINE, k, "NoModify", 1);
    reg_set_dword(HKEY_LOCAL_MACHINE, k, "NoRepair", 1);
    let kb = std::fs::metadata(exe).map(|m| (m.len() / 1024) as u32).unwrap_or(0);
    reg_set_dword(HKEY_LOCAL_MACHINE, k, "EstimatedSize", kb);
}

fn do_uninstall() -> Result<(), String> {
    log(&format!("uninstall v{}", env!("CARGO_PKG_VERSION")));
    if let Ok(mgr) = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT) {
        stop_service(&mgr, SERVICE_NAME, true);
    }
    // Cerrar las interfaces abiertas desde la carpeta instalada (menos este proceso).
    let me = std::process::id().to_string();
    run_quiet(
        "taskkill.exe",
        &["/F", "/IM", INSTALLED_EXE_NAME, "/FI", &format!("PID ne {me}")],
    );
    run_quiet("netsh.exe", &["advfirewall", "firewall", "delete", "rule", &format!("name={FIREWALL_RULE}")]);
    for lnk in shortcut_paths() {
        let _ = std::fs::remove_file(lnk);
    }
    reg_delete_value(HKEY_LOCAL_MACHINE, RUN_KEY, RUN_VALUE);
    reg_delete_tree(HKEY_LOCAL_MACHINE, UNINSTALL_KEY);
    let data = data_dir();
    let _ = std::fs::remove_file(service_identity_path());
    let _ = std::fs::remove_file(service_config_path());
    let _ = std::fs::remove_dir_all(data.join("updates"));
    // El exe en uso no se puede borrar: lo borra un proceso aparte cuando este termine.
    let dir = install_dir();
    if dir.exists() {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = std::process::Command::new("cmd.exe")
            .raw_arg(format!("/c ping -n 4 127.0.0.1 >nul & rmdir /s /q \"{}\"", dir.display()))
            .creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW)
            .spawn();
    }
    Ok(())
}

/// Doble clic en `AgentDesk-Setup.exe` (o cualquier nombre con "setup"/"instal"): se comporta
/// como un instalador clásico. Pregunta, instala (UAC) y abre la copia instalada. Devuelve
/// `true` si este proceso ya terminó su trabajo; `false` para seguir como cliente portable.
pub fn setup_double_click() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{IDYES, MB_ICONQUESTION, MB_YESNO};
    let args: Vec<String> = std::env::args().collect();
    if args.len() > 1 || running_installed() || !super::installer_enabled() {
        return false;
    }
    let name = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()))
        .unwrap_or_default();
    if !(name.contains("setup") || name.contains("instal")) {
        return false;
    }
    let upgrade = service_installed();
    let text = wide(if upgrade {
        "AgentDesk ya está instalado en este equipo.\n\n¿Actualizarlo con esta versión? Se va a pedir permiso de administrador."
    } else {
        "¿Instalar AgentDesk en este equipo?\n\nQueda en Program Files con un servicio de Windows para el acceso desatendido: el técnico puede ver y aceptar el UAC, la pantalla de bloqueo y las ventanas de administrador.\nSe va a pedir permiso de administrador.\n\nCon «No» se abre AgentDesk sin instalar."
    });
    let caption = wide("Instalar AgentDesk");
    let answer = unsafe {
        MessageBoxW(None, PCWSTR(text.as_ptr()), PCWSTR(caption.as_ptr()), MB_YESNO | MB_ICONQUESTION)
    };
    if answer != IDYES {
        return false;
    }
    // Un cliente portable abierto seguiría siendo host con el mismo ID (y retiene el mutex de
    // instancia única): cerrarlo antes de instalar.
    let me = std::process::id().to_string();
    for image in ["agentdesk-desktop*", "AgentDesk.exe"] {
        run_quiet("taskkill.exe", &["/F", "/IM", image, "/FI", &format!("PID ne {me}")]);
    }
    let (cfg, _) = crate::config::DesktopConfig::load();
    let mut a = vec![args[0].clone(), "--install".into(), "--server".into(), cfg.server_url.clone()];
    if !cfg.owner_email.trim().is_empty() {
        a.push("--owner".into());
        a.push(cfg.owner_email.trim().into());
    }
    if cli_install(&a) == 0 {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        let _ = std::process::Command::new(installed_exe()).creation_flags(DETACHED_PROCESS).spawn();
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repair_is_done_only_with_an_id() {
        let ok = PipeStatus { device_id: Some(Uuid::new_v4()), connection_id: "177 181 503".into(), ..Default::default() };
        assert_eq!(repair_result(&Ok(ok.clone())), Ok("177 181 503".into()));
        let no_id = PipeStatus { device_id: None, connection_id: String::new(), status: "Error identidad".into(), ..ok };
        assert!(repair_result(&Ok(no_id)).unwrap_err().contains("Error identidad"));
        assert!(repair_result(&Err("no existe".into())).is_err());
    }

    #[test]
    fn discarding_the_identity_gives_a_new_one() {
        let path = std::env::temp_dir().join(format!("agentdesk-id-{}", Uuid::new_v4()));
        let id = |p: &Path| agentdesk_identity::DeviceIdentity::load_or_create(p).unwrap().public_key_hex();
        let old = id(&path);
        assert_eq!(id(&path), old);
        discard_identity(&path).unwrap();
        discard_identity(&path).unwrap();
        assert_ne!(id(&path), old);
        let _ = std::fs::remove_file(&path);
    }

    /// Reinstalar encima: la carpeta ya tiene archivos y el servicio los tiene que poder leer.
    #[test]
    fn lock_down_keeps_existing_files_readable() {
        let dir = std::env::temp_dir().join(format!("agentdesk-acl-{}", Uuid::new_v4()));
        let files = [dir.join("service.json"), dir.join("device_identity.dpapi"), dir.join("logs").join("service.log")];
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        for f in &files {
            std::fs::write(f, b"x").unwrap();
        }
        // Como los dejaban las versiones hasta la 0.4.28: sin ningún permiso.
        for f in &files {
            run_quiet("icacls.exe", &[&f.to_string_lossy(), "/inheritance:r"]);
        }
        lock_down(&dir, true);
        lock_down(&dir, true);
        let acls: Vec<String> = files
            .iter()
            .map(|f| {
                let out = std::process::Command::new("icacls.exe").arg(f).output().unwrap();
                String::from_utf8_lossy(&out.stdout).into_owned()
            })
            .collect();
        let read: Vec<_> = files.iter().map(|f| std::fs::read(f).map_err(|e| e.to_string())).collect();
        run_quiet("icacls.exe", &[&dir.to_string_lossy(), "/reset", "/T", "/C"]);
        run_quiet("icacls.exe", &[&dir.to_string_lossy(), "/reset", "/T", "/C"]);
        let _ = std::fs::remove_dir_all(&dir);
        for ((f, acl), r) in files.iter().zip(&acls).zip(&read) {
            // SYSTEM y Administradores: control total.
            assert_eq!(acl.matches("(F)").count(), 2, "{}: {acl}", f.display());
            assert_eq!(r.as_deref(), Ok(b"x".as_slice()), "{}", f.display());
        }
    }
}
