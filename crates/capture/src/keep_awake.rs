//! Mantiene despierto un equipo mientras hay una sesión conectada.
//!
//! Dos modos:
//! - [`KeepAwake::acquire`] (equipo controlado): ni suspensión ni apagado de pantalla.
//! - [`KeepAwake::system_only`] (equipo que controla): no se suspende, para no perder la
//!   conexión, pero la pantalla se apaga según la configuración del usuario.
//!
//! Mientras vive un [`KeepAwake`], el sistema no entra en suspensión ni apaga la pantalla por
//! inactividad. Al soltarse (fin de la sesión) vuelve el comportamiento normal de energía.
//! Cada sesión tiene su propio guard, así varias sesiones simultáneas no se pisan.
//!
//! - Windows: `PowerCreateRequest` + `PowerSetRequest` (SystemRequired + DisplayRequired).
//!   Aparece en `powercfg /requests` con el motivo. Funciona también desde un servicio.
//! - macOS: proceso `caffeinate -d -i -m -w <pid>`; si AgentDesk muere, caffeinate termina solo.
//! - Linux: `systemd-inhibit --what=sleep:idle` (logind) envolviendo `tail --pid=<pid>`, en su
//!   propio grupo de procesos; si AgentDesk muere, el inhibidor se libera solo. Además, si el
//!   proceso corre dentro de la sesión gráfica, pide al escritorio (GNOME/KDE, por el bus de
//!   sesión) que no apague la pantalla ni suspenda: logind solo no frena el apagado de pantalla
//!   de GNOME. Ese pedido vive lo que la conexión D-Bus de un hilo propio.
//!
//! Todo es "best effort": si el mecanismo no existe, se registra y la sesión sigue igual.

pub struct KeepAwake {
    #[cfg(windows)]
    request: Option<windows::Win32::Foundation::HANDLE>,
    /// Pedido con pantalla (DisplayRequired) además de SystemRequired.
    #[cfg(windows)]
    display: bool,
    /// `PowerCreateRequest` puede conservar el puntero al motivo: vive lo que el pedido.
    #[cfg(windows)]
    _reason: Vec<u16>,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    child: Option<std::process::Child>,
    /// Inhibición del escritorio (bus de sesión); al soltarse termina el hilo y se libera.
    #[cfg(target_os = "linux")]
    session: Option<std::sync::mpsc::Sender<()>>,
}

// El HANDLE de Windows es un puntero crudo; el pedido de energía se puede soltar desde
// cualquier hilo (el guard del visor vive en tareas de tokio).
unsafe impl Send for KeepAwake {}

impl KeepAwake {
    /// Equipo controlado: no se suspende ni apaga la pantalla mientras viva el guard.
    pub fn acquire(reason: &str) -> Self {
        let guard = Self::acquire_impl(reason, true);
        if guard.is_active() {
            agentdesk_protocol::telemetry::tlog("host", "keep-awake ON: el equipo no se suspende durante la sesión");
        }
        guard
    }

    /// Equipo que controla: no se suspende (la sesión no se corta), pero la pantalla sí se
    /// puede apagar por inactividad como siempre.
    pub fn system_only(reason: &str) -> Self {
        let guard = Self::acquire_impl(reason, false);
        if guard.is_active() {
            agentdesk_protocol::telemetry::tlog("viewer", "keep-awake ON (solo sistema): esta PC no se suspende con sesiones abiertas");
        }
        guard
    }

    fn is_active(&self) -> bool {
        #[cfg(windows)]
        {
            return self.request.is_some();
        }
        #[cfg(target_os = "macos")]
        {
            return self.child.is_some();
        }
        #[cfg(target_os = "linux")]
        {
            return self.child.is_some() || self.session.is_some();
        }
        #[allow(unreachable_code)]
        false
    }

    #[cfg(windows)]
    fn acquire_impl(reason: &str, display: bool) -> Self {
        use windows::core::PWSTR;
        use windows::Win32::System::Power::{
            PowerCreateRequest, PowerRequestDisplayRequired, PowerRequestSystemRequired, PowerSetRequest,
        };
        use windows::Win32::System::Threading::{
            POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0,
        };

        let mut wide: Vec<u16> = reason.encode_utf16().chain(std::iter::once(0)).collect();
        let ctx = REASON_CONTEXT {
            Version: 0, // POWER_REQUEST_CONTEXT_VERSION
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 { SimpleReasonString: PWSTR(wide.as_mut_ptr()) },
        };
        let handle = match unsafe { PowerCreateRequest(&ctx) } {
            Ok(h) => h,
            Err(e) => {
                tracing::warn!(error = %e, "keep-awake: PowerCreateRequest falló");
                return Self { request: None, display, _reason: wide };
            }
        };
        let sys = unsafe { PowerSetRequest(handle, PowerRequestSystemRequired) };
        let disp = if display {
            unsafe { PowerSetRequest(handle, PowerRequestDisplayRequired) }
        } else {
            Err(windows::core::Error::empty())
        };
        if let Err(e) = &sys {
            tracing::warn!(error = %e, "keep-awake: PowerRequestSystemRequired falló");
        }
        if let (true, Err(e)) = (display, &disp) {
            tracing::debug!(error = %e, "keep-awake: PowerRequestDisplayRequired falló");
        }
        if sys.is_err() && disp.is_err() {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(handle);
            }
            return Self { request: None, display, _reason: wide };
        }
        Self { request: Some(handle), display, _reason: wide }
    }

    #[cfg(target_os = "macos")]
    fn acquire_impl(_reason: &str, display: bool) -> Self {
        let pid = std::process::id().to_string();
        // -d pantalla, -i reposo por inactividad, -m disco; -w termina si muere AgentDesk.
        let mut args = vec!["-i", "-m", "-w", &pid];
        if display {
            args.insert(0, "-d");
        }
        let child = std::process::Command::new("/usr/bin/caffeinate")
            .args(&args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        match child {
            Ok(c) => Self { child: Some(c) },
            Err(e) => {
                tracing::warn!(error = %e, "keep-awake: no se pudo iniciar caffeinate");
                Self { child: None }
            }
        }
    }

    #[cfg(target_os = "linux")]
    fn acquire_impl(reason: &str, display: bool) -> Self {
        use std::os::unix::process::CommandExt;
        let pid = std::process::id().to_string();
        let child = std::process::Command::new("systemd-inhibit")
            .args([
                if display { "--what=sleep:idle" } else { "--what=sleep" },
                "--who=AgentDesk",
                &format!("--why={reason}"),
                "--mode=block",
                "tail",
                &format!("--pid={pid}"),
                "-f",
                "/dev/null",
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            // Grupo propio: al soltar matamos systemd-inhibit y tail juntos.
            .process_group(0)
            .spawn();
        let child = match child {
            Ok(c) => Some(c),
            Err(e) => {
                tracing::warn!(error = %e, "keep-awake: systemd-inhibit no disponible");
                None
            }
        };
        Self { child, session: desktop_inhibit(reason, display) }
    }

    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    fn acquire_impl(_reason: &str, _display: bool) -> Self {
        Self {}
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        #[cfg(windows)]
        if let Some(handle) = self.request.take() {
            use windows::Win32::System::Power::{
                PowerClearRequest, PowerRequestDisplayRequired, PowerRequestSystemRequired,
            };
            unsafe {
                if self.display {
                    let _ = PowerClearRequest(handle, PowerRequestDisplayRequired);
                }
                let _ = PowerClearRequest(handle, PowerRequestSystemRequired);
                let _ = windows::Win32::Foundation::CloseHandle(handle);
            }
            agentdesk_protocol::telemetry::tlog("host", "keep-awake OFF: energía normal");
        }
        #[cfg(target_os = "linux")]
        if let Some(tx) = self.session.take() {
            let _ = tx.send(());
        }
        #[cfg(target_os = "linux")]
        if let Some(mut child) = self.child.take() {
            unsafe {
                libc::kill(-(child.id() as i32), libc::SIGTERM);
            }
            let _ = child.wait();
            agentdesk_protocol::telemetry::tlog("host", "keep-awake OFF: energía normal");
        }
        #[cfg(target_os = "macos")]
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
            agentdesk_protocol::telemetry::tlog("host", "keep-awake OFF: energía normal");
        }
    }
}

/// Pide al escritorio (bus de sesión) que no apague la pantalla ni suspenda mientras dure la
/// sesión: `org.gnome.SessionManager.Inhibit` (GNOME) y `org.freedesktop.ScreenSaver.Inhibit`
/// (KDE, XFCE, Cinnamon…). Ambos se liberan solos cuando se cierra la conexión D-Bus, que vive
/// en un hilo propio hasta que se suelta el guard (o muere el proceso). Sin bus de sesión (el
/// agente como servicio de root) no hace nada.
#[cfg(target_os = "linux")]
fn desktop_inhibit(reason: &str, display: bool) -> Option<std::sync::mpsc::Sender<()>> {
    std::env::var_os("DBUS_SESSION_BUS_ADDRESS")?;
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let reason = reason.to_string();
    std::thread::Builder::new()
        .name("keep-awake-dbus".into())
        .spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else {
                return;
            };
            let conn = rt.block_on(async {
                let t = std::time::Duration::from_secs(3);
                let conn = tokio::time::timeout(t, zbus::Connection::session()).await.ok()?.ok()?;
                // 4 = suspender, 8 = inactividad (pantalla en reposo). Sin pantalla: solo 4.
                let flags: u32 = if display { 12 } else { 4 };
                let gnome = tokio::time::timeout(
                    t,
                    conn.call_method(
                        Some("org.gnome.SessionManager"),
                        "/org/gnome/SessionManager",
                        Some("org.gnome.SessionManager"),
                        "Inhibit",
                        &("AgentDesk", 0u32, reason.as_str(), flags),
                    ),
                )
                .await
                .is_ok_and(|r| r.is_ok());
                // ScreenSaver.Inhibit frena el apagado de pantalla: solo en el equipo controlado.
                let fdo = display && tokio::time::timeout(
                    t,
                    conn.call_method(
                        Some("org.freedesktop.ScreenSaver"),
                        "/org/freedesktop/ScreenSaver",
                        Some("org.freedesktop.ScreenSaver"),
                        "Inhibit",
                        &("AgentDesk", reason.as_str()),
                    ),
                )
                .await
                .is_ok_and(|r| r.is_ok());
                tracing::info!(gnome, freedesktop = fdo, "keep-awake: inhibición del escritorio");
                (gnome || fdo).then_some(conn)
            });
            if conn.is_some() {
                // Hasta que se suelte el guard (envío o Sender descartado).
                let _ = rx.recv();
            }
            drop(conn);
        })
        .ok()?;
    // No se espera al hilo: la captura arranca sin demora aunque el bus tarde en responder.
    Some(tx)
}

#[cfg(test)]
mod tests {
    #[test]
    fn acquire_and_release_never_panics() {
        // Sin systemd/caffeinate (CI, contenedores) debe degradar sin error.
        let g = super::KeepAwake::acquire("test AgentDesk");
        drop(g);
        let g = super::KeepAwake::system_only("test AgentDesk");
        drop(g);
    }
}
