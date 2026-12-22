//! Lado servicio: lanza `AgentDesk.exe --session-helper` en la sesión de consola activa con un
//! token de SYSTEM (como hace TeamViewer). El ayudante sigue al escritorio de entrada, así que
//! captura e inyecta también en el UAC (escritorio seguro) y en la pantalla de bloqueo.
//!
//! La URL del relay y su token viajan por un pipe anónimo heredado como stdin del ayudante,
//! nunca en la línea de comandos (que cualquier usuario local puede leer). Por el mismo pipe el
//! servicio le pide que termine ("stop"); si el servicio muere, el ayudante ve EOF y corta.

use crate::host::HostEvent;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tokio::sync::watch;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, SetHandleInformation, BOOL, HANDLE, HANDLE_FLAGS, HANDLE_FLAG_INHERIT,
    WAIT_OBJECT_0,
};
use windows::Win32::Security::{
    DuplicateTokenEx, SecurityImpersonation, SetTokenInformation, TokenPrimary, TokenSessionId,
    SECURITY_ATTRIBUTES, TOKEN_ALL_ACCESS,
};
use windows::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::RemoteDesktop::WTSQueryUserToken;
use windows::Win32::System::Threading::{
    CreateProcessAsUserW, GetCurrentProcess, OpenProcessToken, TerminateProcess,
    WaitForSingleObject, CREATE_NEW_PROCESS_GROUP, CREATE_UNICODE_ENVIRONMENT,
    PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOW,
};

/// Lo que el servicio le pasa al ayudante por stdin (primera línea).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelperLaunch {
    pub caller_name: String,
    pub relay_url: String,
    pub allow_control: bool,
    pub local_label: String,
    #[serde(default)]
    pub connection_id: String,
    /// Para que el servicio reconozca los pedidos de este ayudante (ver `is_helper_key`).
    #[serde(default)]
    pub key: String,
}

/// Clave del ayudante en curso: viaja solo por su stdin.
static KEY: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

pub fn is_helper_key(key: &str) -> bool {
    !key.is_empty() && *KEY.lock().unwrap_or_else(|e| e.into_inner()) == key
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Proceso ayudante vivo. Los HANDLE se guardan como isize para poder moverlos entre hilos.
pub struct HelperProcess {
    process: isize,
    stdin_wr: std::sync::Mutex<std::fs::File>,
    pub pid: u32,
}

impl HelperProcess {
    fn h(v: isize) -> HANDLE {
        HANDLE(v as *mut _)
    }

    pub fn has_exited(&self) -> bool {
        unsafe { WaitForSingleObject(Self::h(self.process), 0) == WAIT_OBJECT_0 }
    }

    pub fn write_line(&self, line: &str) -> bool {
        use std::io::Write;
        let mut data = line.as_bytes().to_vec();
        data.push(b'\n');
        let mut f = self.stdin_wr.lock().unwrap_or_else(|e| e.into_inner());
        f.write_all(&data).and_then(|_| f.flush()).is_ok()
    }

    pub fn terminate(&self) {
        unsafe {
            let _ = TerminateProcess(Self::h(self.process), 1);
        }
    }
}

impl Drop for HelperProcess {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(Self::h(self.process));
        }
    }
}

/// Crea el ayudante en la sesión de consola. Requiere correr como SYSTEM (SE_TCB_NAME).
pub fn spawn_helper(
    payload: &HelperLaunch,
    expected_console_session: Option<u32>,
    rdp_session: Option<agentdesk_protocol::WindowsSessionKey>,
) -> Result<HelperProcess, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let session = if let Some(key) = rdp_session {
        if !super::rdp::is_active(key) {
            return Err("la sesión RDP ya no está disponible".into());
        }
        key.id
    } else {
        let console = super::console_session_id().ok_or("no hay sesión de consola activa")?;
        if expected_console_session.is_some_and(|expected| expected != console) {
            return Err("la sesión de consola cambió desde la confirmación".into());
        }
        console
    };
    unsafe {
        let mut own = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut own)
            .map_err(|e| format!("OpenProcessToken: {e}"))?;
        let mut dup = HANDLE::default();
        let r = DuplicateTokenEx(own, TOKEN_ALL_ACCESS, None, SecurityImpersonation, TokenPrimary, &mut dup);
        let _ = CloseHandle(own);
        r.map_err(|e| format!("DuplicateTokenEx: {e}"))?;
        let guard_token = TokenGuard(dup);
        SetTokenInformation(
            dup,
            TokenSessionId,
            &session as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        )
        .map_err(|e| format!("SetTokenInformation(TokenSessionId): {e}"))?;

        // Entorno del usuario conectado (USERPROFILE, Descargas…); en la pantalla de inicio de
        // sesión no hay usuario y queda el de SYSTEM.
        let mut env: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut user_tok = HANDLE::default();
        let have_user = WTSQueryUserToken(session, &mut user_tok).is_ok();
        let env_ok = if have_user {
            let ok = CreateEnvironmentBlock(&mut env, user_tok, BOOL(0)).is_ok();
            let _ = CloseHandle(user_tok);
            ok
        } else {
            CreateEnvironmentBlock(&mut env, dup, BOOL(0)).is_ok()
        };

        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: std::ptr::null_mut(),
            bInheritHandle: BOOL(1),
        };
        let mut rd = HANDLE::default();
        let mut wr = HANDLE::default();
        CreatePipe(&mut rd, &mut wr, Some(&sa), 0).map_err(|e| format!("CreatePipe: {e}"))?;
        // Solo el extremo de lectura se hereda.
        let _ = SetHandleInformation(wr, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0));

        let mut desktop = wide("winsta0\\default");
        let si = STARTUPINFOW {
            cb: std::mem::size_of::<STARTUPINFOW>() as u32,
            lpDesktop: PWSTR(desktop.as_mut_ptr()),
            dwFlags: STARTF_USESTDHANDLES,
            hStdInput: rd,
            hStdOutput: HANDLE::default(),
            hStdError: HANDLE::default(),
            ..Default::default()
        };
        let exe_s = exe.to_string_lossy().to_string();
        let app = wide(&exe_s);
        let mut cmd = wide(&format!("\"{exe_s}\" --session-helper"));
        let cwd = exe.parent().map(|p| wide(&p.to_string_lossy())).unwrap_or_else(|| wide("C:\\"));
        let mut pi = PROCESS_INFORMATION::default();
        let created = CreateProcessAsUserW(
            dup,
            PCWSTR(app.as_ptr()),
            PWSTR(cmd.as_mut_ptr()),
            None,
            None,
            BOOL(1),
            CREATE_UNICODE_ENVIRONMENT | CREATE_NEW_PROCESS_GROUP,
            if env_ok { Some(env as *const _) } else { None },
            PCWSTR(cwd.as_ptr()),
            &si,
            &mut pi,
        );
        if env_ok {
            let _ = DestroyEnvironmentBlock(env);
        }
        let _ = CloseHandle(rd);
        drop(guard_token);
        if let Err(e) = created {
            let _ = CloseHandle(wr);
            return Err(format!("CreateProcessAsUserW: {e}"));
        }
        let _ = CloseHandle(pi.hThread);
        let proc = HelperProcess {
            process: pi.hProcess.0 as isize,
            stdin_wr: std::sync::Mutex::new({
                use std::os::windows::io::FromRawHandle;
                std::fs::File::from_raw_handle(wr.0)
            }),
            pid: pi.dwProcessId,
        };
        let line = serde_json::to_string(payload).map_err(|e| e.to_string())?;
        if !proc.write_line(&line) {
            proc.terminate();
            return Err("no se pudo pasar la sesión al ayudante".into());
        }
        Ok(proc)
    }
}

struct TokenGuard(HANDLE);
impl Drop for TokenGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Corre una sesión entrante en el ayudante y espera a que termine (o a que el servidor la corte).
pub async fn run_helper_session(
    caller_name: String,
    relay_url: String,
    allow_control: bool,
    local_label: String,
    expected_console_session: Option<u32>,
    rdp_session: Option<agentdesk_protocol::WindowsSessionKey>,
    tx: std::sync::mpsc::Sender<HostEvent>,
    mut stop_rx: watch::Receiver<bool>,
) -> anyhow::Result<()> {
    let connection_id = super::service::current_connection_id();
    let key = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
    *KEY.lock().unwrap_or_else(|e| e.into_inner()) = key.clone();
    let payload = HelperLaunch { caller_name, relay_url, allow_control, local_label, connection_id, key };
    let proc = match tokio::task::spawn_blocking(move || spawn_helper(&payload, expected_console_session, rdp_session)).await? {
        Ok(p) => p,
        Err(e) => {
            super::service::svc_log(&format!("session helper failed: {e}"));
            let _ = tx.send(HostEvent::Status(format!("No se pudo abrir la sesión en el escritorio: {e}")));
            return Err(anyhow::anyhow!(e));
        }
    };
    super::service::svc_log(&format!("session helper started (pid {})", proc.pid));
    let mut tick = tokio::time::interval(Duration::from_millis(500));
    loop {
        tokio::select! {
            _ = tick.tick() => {
                if proc.has_exited() {
                    break;
                }
                if rdp_session.is_some_and(|key| !super::rdp::is_active(key)) {
                    proc.terminate();
                    break;
                }
            }
            r = stop_rx.changed() => {
                if r.is_err() || *stop_rx.borrow() {
                    proc.write_line(if crate::host::is_dropping() { "drop" } else { "stop" });
                    for _ in 0..20 {
                        if proc.has_exited() { break; }
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    }
                    if !proc.has_exited() {
                        proc.terminate();
                    }
                    break;
                }
            }
        }
    }
    super::service::svc_log("session helper ended");
    Ok(())
}
