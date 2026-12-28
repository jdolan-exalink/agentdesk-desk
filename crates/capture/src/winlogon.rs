//! Lado del equipo remoto de «entrar con la contraseña guardada»: le avisa al visor cuando
//! Windows está en la pantalla de bloqueo o de inicio de sesión y, cuando el técnico toca el
//! botón, escribe ahí el usuario y la contraseña. Un solo intento por toque: reintentar solo
//! podría bloquear la cuenta. Los datos no se guardan en este equipo ni van al log.

use agentdesk_protocol::winlogon::{
    LogonCredentials, LogonOutcome, LogonResult, LogonState, WINLOGON_HELLO_ACTION,
    WINLOGON_RESULT_ACTION, WINLOGON_SIGNIN_ACTION, WINLOGON_STATE_ACTION,
};
use agentdesk_protocol::{ControlMessage, DataPacket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

fn packet(action: &str, json: String) -> DataPacket {
    DataPacket::Control(ControlMessage::SessionAction {
        action: action.into(),
        target_user: Some(json),
        delay_secs: None,
    })
}

/// Manda Ctrl+Alt+Supr. Windows ignora el que no viene de un servicio, y sin avisar: si el host
/// corre en el ayudante de sesión, se lo tiene que pedir al servicio.
pub type SecureAttention = fn() -> Result<(), String>;

pub struct LogonHost {
    secure_attention: SecureAttention,
    tx: UnboundedSender<DataPacket>,
    rx: UnboundedReceiver<DataPacket>,
    watching: bool,
    busy: Arc<AtomicBool>,
}

impl LogonHost {
    pub fn new(secure_attention: SecureAttention) -> Self {
        let (tx, rx) = unbounded_channel();
        Self { secure_attention, tx, rx, watching: false, busy: Arc::new(AtomicBool::new(false)) }
    }

    /// Lo que hay que mandarle al visor (nada hasta que saluda).
    pub async fn recv(&mut self) -> Option<DataPacket> {
        self.rx.recv().await
    }

    /// Mensaje `winlogon-*` del visor. `may_control`: la sesión tiene control;
    /// `may_type`: y además no está en pausa.
    pub fn handle(&mut self, action: &str, payload: Option<&str>, may_control: bool, may_type: bool) {
        match action {
            WINLOGON_HELLO_ACTION if may_control && !self.watching => {
                self.watching = true;
                let tx = self.tx.clone();
                std::thread::spawn(move || watch(tx));
            }
            WINLOGON_SIGNIN_ACTION => {
                let Some(creds) = payload.and_then(|p| serde_json::from_str::<LogonCredentials>(p).ok()) else { return };
                if !may_type {
                    return reply(&self.tx, LogonOutcome::NotAllowed, String::new());
                }
                if self.busy.swap(true, Ordering::AcqRel) {
                    return reply(&self.tx, LogonOutcome::Busy, String::new());
                }
                let (tx, busy) = (self.tx.clone(), self.busy.clone());
                let secure_attention = self.secure_attention;
                // Hilo propio: se queda pegado al escritorio de Winlogon mientras escribe.
                std::thread::spawn(move || {
                    let outcome = sign_in(&creds, secure_attention);
                    let user = if outcome == LogonOutcome::OtherUser { current().user } else { String::new() };
                    crate::hostdiag::log(&format!("windows sign-in requested by the viewer: {outcome:?}"));
                    busy.store(false, Ordering::Release);
                    reply(&tx, outcome, user);
                });
            }
            _ => {}
        }
    }
}

fn reply(tx: &UnboundedSender<DataPacket>, outcome: LogonOutcome, user: String) {
    if let Ok(json) = serde_json::to_string(&LogonResult { outcome, user }) {
        let _ = tx.send(packet(WINLOGON_RESULT_ACTION, json));
    }
}

/// Avisa el estado al empezar y cada vez que cambia, hasta que termina la sesión.
fn watch(tx: UnboundedSender<DataPacket>) {
    let mut last: Option<LogonState> = None;
    while !tx.is_closed() {
        let now = current();
        if last.as_ref() != Some(&now) {
            if let Ok(json) = serde_json::to_string(&now) {
                let _ = tx.send(packet(WINLOGON_STATE_ACTION, json));
            }
            last = Some(now);
        }
        // Fuera de Windows el estado no cambia nunca: alcanza con un aviso.
        if !cfg!(windows) {
            return;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

#[cfg(not(windows))]
pub fn current() -> LogonState {
    LogonState::default()
}

#[cfg(not(windows))]
fn sign_in(_creds: &LogonCredentials, _secure_attention: SecureAttention) -> LogonOutcome {
    LogonOutcome::NotLogon
}

#[cfg(windows)]
pub use imp::current;
#[cfg(windows)]
use imp::sign_in;

#[cfg(windows)]
mod imp {
    use super::*;
    use agentdesk_protocol::winlogon::{plan_logon, LogonPlan, LogonScreen};
    use agentdesk_protocol::InputEvent;
    use windows::core::{w, PCWSTR, PWSTR};
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ};
    use windows::Win32::System::RemoteDesktop::{
        WTSFreeMemory, WTSQuerySessionInformationW, WTSSessionInfoEx, WTSINFOEXW,
    };

    const POLICIES: PCWSTR = w!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System");
    const LOGON_UI: PCWSTR = w!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Authentication\LogonUI");
    /// `WTS_SESSIONSTATE_LOCK`.
    const SESSION_LOCKED: i32 = 0;
    const VK_BACK: u16 = 0x08;
    const VK_TAB: u16 = 0x09;
    const VK_RETURN: u16 = 0x0D;
    const VK_CONTROL: u16 = 0x11;
    const VK_SPACE: u16 = 0x20;
    const VK_A: u16 = 0x41;

    fn reg_dword(key: PCWSTR, name: PCWSTR) -> Option<u32> {
        let (mut v, mut len) = (0u32, 4u32);
        unsafe {
            RegGetValueW(HKEY_LOCAL_MACHINE, key, name, RRF_RT_REG_DWORD, None, Some(&mut v as *mut _ as *mut _), Some(&mut len))
        }
        .is_ok()
        .then_some(v)
    }

    fn reg_text(key: PCWSTR, name: PCWSTR) -> Option<String> {
        let mut buf = [0u16; 512];
        let mut len = std::mem::size_of_val(&buf) as u32;
        unsafe {
            RegGetValueW(HKEY_LOCAL_MACHINE, key, name, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut len))
        }
        .is_ok()
        .then(|| text(&buf))
        .filter(|s| !s.is_empty())
    }

    fn text(buf: &[u16]) -> String {
        String::from_utf16_lossy(&buf[..buf.iter().position(|c| *c == 0).unwrap_or(buf.len())])
    }

    /// Usuario (`DOMINIO\usuario`, vacío si no entró nadie) y si la sesión está bloqueada.
    fn session(id: u32) -> Option<(String, bool)> {
        let mut buffer = PWSTR::null();
        let mut size = 0u32;
        unsafe {
            WTSQuerySessionInformationW(None, id, WTSSessionInfoEx, &mut buffer, &mut size).ok()?;
            if buffer.is_null() {
                return None;
            }
            let info = (size as usize >= std::mem::size_of::<WTSINFOEXW>())
                .then(|| buffer.0.cast::<WTSINFOEXW>().read_unaligned())
                .filter(|i| i.Level == 1)
                .map(|i| {
                    let l = i.Data.WTSInfoExLevel1;
                    let (user, domain) = (text(&l.UserName), text(&l.DomainName));
                    let full = if user.is_empty() || domain.is_empty() { user } else { format!("{domain}\\{user}") };
                    (full, l.SessionFlags == SESSION_LOCKED)
                });
            WTSFreeMemory(buffer.0.cast());
            info
        }
    }

    /// Qué está mostrando Windows en la sesión de este proceso. El cartel de UAC también vive en
    /// el escritorio «Winlogon», pero con la sesión abierta y sin bloquear: cuenta como escritorio.
    pub fn current() -> LogonState {
        let env = crate::hostdiag::host_environment();
        let secure = env.input_desktop.as_deref().map(|d| d.eq_ignore_ascii_case("Winlogon"));
        if secure == Some(false) || env.process_session == 0 {
            return LogonState::default();
        }
        let Some((user, locked)) = session(env.process_session) else { return LogonState::default() };
        let screen = match (user.is_empty(), locked) {
            (true, _) => LogonScreen::SignIn,
            (false, true) => LogonScreen::Locked,
            (false, false) => return LogonState::default(),
        };
        LogonState {
            screen,
            user: if screen == LogonScreen::SignIn {
                reg_text(LOGON_UI, w!("LastLoggedOnSAMUser")).or_else(|| reg_text(LOGON_UI, w!("LastLoggedOnUser"))).unwrap_or_default()
            } else {
                user
            },
            asks_user: reg_dword(POLICIES, w!("DontDisplayLastUserName")) == Some(1),
            can_type: secure == Some(true) && crate::win::is_running_as_system(),
        }
    }

    fn pause(ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }

    fn key(vk: u16, pressed: bool) {
        crate::win::inject_input_event(&InputEvent::Key { vk, pressed });
    }

    fn press(vk: u16) {
        key(vk, true);
        key(vk, false);
        pause(40);
    }

    /// Vacía el campo con foco y escribe `value`.
    fn fill(value: &str) {
        key(VK_CONTROL, true);
        press(VK_A);
        key(VK_CONTROL, false);
        press(VK_BACK);
        for ch in value.chars() {
            crate::win::inject_input_event(&InputEvent::UnicodeChar { ch });
            pause(12);
        }
        pause(80);
    }

    pub(super) fn sign_in(creds: &LogonCredentials, secure_attention: SecureAttention) -> LogonOutcome {
        if let Err(why) = plan_logon(&current(), &creds.username, creds.force) {
            return why;
        }
        // Levanta la cortina: Ctrl+Alt+Supr salvo que la directiva diga que no hace falta, y
        // Espacio, que también cierra un aviso de «contraseña incorrecta» que haya quedado. Si
        // el campo ya tenía el foco, `fill` borra ese espacio.
        if reg_dword(POLICIES, w!("DisableCAD")) != Some(1) {
            if let Err(e) = secure_attention() {
                crate::hostdiag::log(&format!("windows sign-in: Ctrl+Alt+Del not sent: {e}"));
                return LogonOutcome::NoSecureAttention;
            }
            pause(2000);
        }
        press(VK_SPACE);
        pause(1200);
        // Pudo cambiar en el medio (la persona entró): nunca se escribe en el escritorio.
        let plan = match plan_logon(&current(), &creds.username, creds.force) {
            Ok(p) => p,
            Err(why) => return why,
        };
        if plan == LogonPlan::UserAndPassword {
            fill(&creds.username);
            press(VK_TAB);
            if current().screen == LogonScreen::Desktop {
                return LogonOutcome::NotLogon;
            }
        }
        fill(&creds.password);
        press(VK_RETURN);
        for _ in 0..50 {
            pause(500);
            if current().screen == LogonScreen::Desktop {
                return LogonOutcome::Ok;
            }
        }
        LogonOutcome::Rejected
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn action(p: DataPacket) -> (String, String) {
        match p {
            DataPacket::Control(ControlMessage::SessionAction { action, target_user, .. }) => (action, target_user.unwrap_or_default()),
            _ => panic!("paquete inesperado"),
        }
    }

    #[tokio::test]
    async fn avisa_el_estado_solo_a_quien_saluda_con_control() {
        let mut h = LogonHost::new(|| Ok(()));
        h.handle(WINLOGON_HELLO_ACTION, None, false, false);
        assert!(!h.watching);
        h.handle(WINLOGON_HELLO_ACTION, None, true, true);
        let (a, json) = action(h.recv().await.unwrap());
        assert_eq!(a, WINLOGON_STATE_ACTION);
        serde_json::from_str::<LogonState>(&json).unwrap();
    }

    #[tokio::test]
    async fn sin_permiso_no_intenta() {
        let mut h = LogonHost::new(|| Ok(()));
        h.handle(WINLOGON_SIGNIN_ACTION, Some(r#"{"username":"a","password":"secreta"}"#), true, false);
        let (a, json) = action(h.recv().await.unwrap());
        assert_eq!(a, WINLOGON_RESULT_ACTION);
        assert_eq!(serde_json::from_str::<LogonResult>(&json).unwrap().outcome, LogonOutcome::NotAllowed);
        assert!(!json.contains("secreta"));
    }
}
