//! Arrastrar del remoto al local: qué está arrastrando la persona en este equipo.
//!
//! Las ventanas del Explorador solo se ven con el usuario de la sesión. El ayudante de sesión
//! corre como SYSTEM, así que en ese caso lanza `AgentDesk.exe --drag-probe` con el token del
//! usuario y lee las rutas (JSON) de su salida.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, SetHandleInformation, BOOL, HANDLE, HANDLE_FLAGS, HANDLE_FLAG_INHERIT,
    WAIT_OBJECT_0,
};
use windows::Win32::Security::SECURITY_ATTRIBUTES;
use windows::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::RemoteDesktop::{ProcessIdToSessionId, WTSQueryUserToken};
use windows::Win32::System::Threading::{
    CreateProcessAsUserW, GetCurrentProcessId, TerminateProcess, WaitForSingleObject,
    CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, PROCESS_INFORMATION, STARTF_USESTDHANDLES,
    STARTUPINFOW,
};

/// Lo marca `session_ui::run`: este proceso es el ayudante de SYSTEM.
pub static IN_SESSION_HELPER: AtomicBool = AtomicBool::new(false);

fn strings(v: Vec<std::path::PathBuf>) -> Vec<String> {
    v.into_iter().map(|p| p.to_string_lossy().into_owned()).collect()
}

/// `AgentDesk.exe --drag-probe`: imprime `{"ok":[rutas]}` o `{"err":"motivo"}` y sale.
pub fn run_cli() {
    let out = match agentdesk_capture::shell_drag::dragged_selection_diag() {
        Ok(p) => serde_json::json!({ "ok": strings(p) }),
        Err(e) => serde_json::json!({ "err": e }),
    };
    println!("{out}");
}

/// `AgentDesk.exe --clip-probe`: imprime los archivos copiados (`null` = portapapeles ocupado).
pub fn run_clip_cli() {
    let out = agentdesk_capture::win::try_read_clipboard_paths().map(strings);
    println!("{}", serde_json::to_string(&out).unwrap_or_else(|_| "null".into()));
}

fn log(msg: &str) {
    super::service::svc_log(&format!("[archivos {}] {msg}", std::process::id()));
}

/// Rutas de lo que se está arrastrando en este equipo (vacío si no se pudo saber).
pub fn dragged_selection() -> Vec<String> {
    let res = if IN_SESSION_HELPER.load(Ordering::Relaxed) {
        probe_as_user("--drag-probe").and_then(|out| {
            let v: serde_json::Value = serde_json::from_str(out.trim()).map_err(|e| format!("salida inválida ({e}): {out:?}"))?;
            if let Some(e) = v.get("err").and_then(|e| e.as_str()) {
                return Err(e.to_string());
            }
            Ok(serde_json::from_value(v.get("ok").cloned().unwrap_or_default()).unwrap_or_default())
        })
    } else {
        agentdesk_capture::shell_drag::dragged_selection_diag().map(strings)
    };
    match res {
        Ok(paths) => {
            log(&format!("arrastre hacia el visor: {} elemento(s)", paths.len()));
            paths
        }
        Err(e) => {
            log(&format!("arrastre hacia el visor: no se pudo saber qué se arrastraba: {e}"));
            Vec::new()
        }
    }
}

/// Archivos copiados en este equipo. Como SYSTEM, Explorer no le entrega la lista (CF_HDROP
/// se genera a pedido desde el proceso del usuario), así que el ayudante la pide con el usuario
/// de la sesión. `None` = portapapeles ocupado: se reintenta.
pub fn clipboard_paths() -> Option<Vec<std::path::PathBuf>> {
    if !IN_SESSION_HELPER.load(Ordering::Relaxed) {
        return agentdesk_capture::win::try_read_clipboard_paths();
    }
    let has_files = unsafe {
        windows::Win32::System::DataExchange::IsClipboardFormatAvailable(15 /* CF_HDROP */).is_ok()
    };
    if !has_files {
        return Some(Vec::new());
    }
    match probe_as_user("--clip-probe") {
        Ok(out) => match serde_json::from_str::<Option<Vec<String>>>(out.trim()) {
            Ok(Some(v)) => {
                log(&format!("portapapeles: {} archivo(s)/carpeta(s) copiados", v.len()));
                Some(v.into_iter().map(std::path::PathBuf::from).collect())
            }
            Ok(None) => None,
            Err(e) => {
                log(&format!("portapapeles: salida inválida ({e}): {out:?}"));
                Some(Vec::new())
            }
        },
        Err(e) => {
            log(&format!("portapapeles: no se pudo leer con el usuario: {e}; se intenta directo"));
            agentdesk_capture::win::try_read_clipboard_paths()
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0 .0.is_null() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

fn probe_as_user(flag: &str) -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    unsafe {
        let mut session = 0u32;
        ProcessIdToSessionId(GetCurrentProcessId(), &mut session).map_err(|e| format!("ProcessIdToSessionId: {e}"))?;
        let mut tok = HANDLE::default();
        WTSQueryUserToken(session, &mut tok).map_err(|e| format!("WTSQueryUserToken: {e}"))?;
        let tok = Handle(tok);

        let mut env: *mut core::ffi::c_void = std::ptr::null_mut();
        let env_ok = CreateEnvironmentBlock(&mut env, tok.0, BOOL(0)).is_ok();

        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: std::ptr::null_mut(),
            bInheritHandle: BOOL(1),
        };
        let mut rd = HANDLE::default();
        let mut wr = HANDLE::default();
        CreatePipe(&mut rd, &mut wr, Some(&sa), 0).map_err(|e| format!("CreatePipe: {e}"))?;
        let rd = Handle(rd);
        let mut wr = Handle(wr);
        // Solo el extremo de escritura (stdout del hijo) se hereda.
        let _ = SetHandleInformation(rd.0, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0));

        let mut desktop = wide("winsta0\\default");
        let si = STARTUPINFOW {
            cb: std::mem::size_of::<STARTUPINFOW>() as u32,
            lpDesktop: PWSTR(desktop.as_mut_ptr()),
            dwFlags: STARTF_USESTDHANDLES,
            hStdInput: HANDLE::default(),
            hStdOutput: wr.0,
            hStdError: HANDLE::default(),
            ..Default::default()
        };
        let exe_s = exe.to_string_lossy().to_string();
        let app = wide(&exe_s);
        let mut cmd = wide(&format!("\"{exe_s}\" {flag}"));
        let cwd = exe.parent().map(|p| wide(&p.to_string_lossy())).unwrap_or_else(|| wide("C:\\"));
        let mut pi = PROCESS_INFORMATION::default();
        let created = CreateProcessAsUserW(
            tok.0,
            PCWSTR(app.as_ptr()),
            PWSTR(cmd.as_mut_ptr()),
            None,
            None,
            BOOL(1),
            CREATE_UNICODE_ENVIRONMENT | CREATE_NO_WINDOW,
            if env_ok { Some(env as *const _) } else { None },
            PCWSTR(cwd.as_ptr()),
            &si,
            &mut pi,
        );
        if env_ok {
            let _ = DestroyEnvironmentBlock(env);
        }
        created.map_err(|e| format!("CreateProcessAsUserW: {e}"))?;
        let process = Handle(pi.hProcess);
        let _thread = Handle(pi.hThread);
        // Sin nuestro extremo de escritura, la lectura termina cuando el hijo sale.
        drop(std::mem::replace(&mut wr, Handle(HANDLE::default())));

        let rd_raw = rd.0 .0 as isize;
        std::mem::forget(rd);
        let reader = std::thread::spawn(move || {
            use std::io::Read;
            use std::os::windows::io::FromRawHandle;
            let mut f = std::fs::File::from_raw_handle(rd_raw as *mut _);
            let mut s = String::new();
            let _ = f.read_to_string(&mut s);
            s
        });
        if WaitForSingleObject(process.0, 8000) != WAIT_OBJECT_0 {
            let _ = TerminateProcess(process.0, 1);
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !reader.is_finished() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        if !reader.is_finished() {
            return Err("la consulta no terminó".into());
        }
        reader.join().map_err(|_| "lectura fallida".to_string())
    }
}
