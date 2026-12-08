use agentdesk_protocol::{WindowsSession, WindowsSessionKey};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::System::RemoteDesktop::{
    WTSActive, WTSClientProtocolType, WTSDomainName, WTSEnumerateSessionsW, WTSFreeMemory,
    WTSQuerySessionInformationW, WTSSendMessageW, WTSSessionInfo, WTSUserName, WTSINFOW,
    WTS_INFO_CLASS, WTS_SESSION_INFOW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    IDYES, MB_DEFBUTTON2, MB_ICONQUESTION, MB_YESNO, MESSAGEBOX_RESULT,
};

fn query<T>(
    id: u32,
    class: WTS_INFO_CLASS,
    read: impl FnOnce(*const u8, usize) -> Option<T>,
) -> Option<T> {
    let mut buffer = PWSTR::null();
    let mut size = 0;
    unsafe { WTSQuerySessionInformationW(None, id, class, &mut buffer, &mut size) }.ok()?;
    if buffer.is_null() {
        return None;
    }
    let result = read(buffer.0.cast(), size as usize);
    unsafe { WTSFreeMemory(buffer.0.cast()) };
    result
}

fn session_info(id: u32) -> Option<WTSINFOW> {
    query(id, WTSSessionInfo, |buffer, size| {
        (size >= std::mem::size_of::<WTSINFOW>())
            .then(|| unsafe { buffer.cast::<WTSINFOW>().read_unaligned() })
    })
}

fn session_text(id: u32, class: WTS_INFO_CLASS) -> Option<String> {
    query(id, class, |buffer, size| {
        let text = unsafe { std::slice::from_raw_parts(buffer.cast::<u16>(), size / 2) };
        Some(String::from_utf16_lossy(
            &text[..text.iter().position(|ch| *ch == 0).unwrap_or(text.len())],
        ))
    })
}

fn active_rdp_key(id: u32) -> Option<WindowsSessionKey> {
    if Some(id) == super::console_session_id() {
        return None;
    }
    let protocol = query(id, WTSClientProtocolType, |buffer, size| {
        (size >= 2).then(|| unsafe { buffer.cast::<u16>().read_unaligned() })
    })?;
    let info = session_info(id)?;
    (protocol == 2 && info.State == WTSActive && info.LogonTime > 0).then_some(WindowsSessionKey {
        id,
        logon_time: info.LogonTime,
    })
}

pub(super) fn is_active(key: WindowsSessionKey) -> bool {
    active_rdp_key(key.id) == Some(key)
}

pub(super) fn list() -> Vec<WindowsSession> {
    let mut entries: *mut WTS_SESSION_INFOW = std::ptr::null_mut();
    let mut count = 0;
    if unsafe { WTSEnumerateSessionsW(None, 0, 1, &mut entries, &mut count) }.is_err()
        || entries.is_null()
    {
        return Vec::new();
    }
    let result = unsafe { std::slice::from_raw_parts(entries, count as usize) }
        .iter()
        .filter(|entry| entry.State == WTSActive)
        .filter_map(|entry| {
            let key = active_rdp_key(entry.SessionId)?;
            let user = session_text(key.id, WTSUserName)?;
            if user.is_empty() {
                return None;
            }
            let domain = session_text(key.id, WTSDomainName).unwrap_or_default();
            let username = if domain.is_empty() {
                user
            } else {
                format!("{domain}\\{user}")
            };
            Some(WindowsSession { key, username })
        })
        .take(128)
        .collect();
    unsafe { WTSFreeMemory(entries.cast()) };
    result
}

pub(super) fn ask(key: WindowsSessionKey, caller: &str, allow_control: bool) -> bool {
    if !is_active(key) {
        return false;
    }
    let action = if allow_control {
        "ver y controlar"
    } else {
        "ver"
    };
    let title: Vec<u16> = "AgentDesk · Solicitud de conexión"
        .encode_utf16()
        .chain([0])
        .collect();
    let prompt: Vec<u16> =
        format!("{caller} solicita {action} tu sesión de Escritorio remoto. ¿Aceptás?")
            .encode_utf16()
            .chain([0])
            .collect();
    let mut answer = MESSAGEBOX_RESULT::default();
    let result = unsafe {
        WTSSendMessageW(
            None,
            key.id,
            PCWSTR(title.as_ptr()),
            ((title.len() - 1) * 2) as u32,
            PCWSTR(prompt.as_ptr()),
            ((prompt.len() - 1) * 2) as u32,
            MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION,
            crate::host::CONSENT_TIMEOUT.as_secs() as u32,
            &mut answer,
            true,
        )
    };
    result.is_ok() && answer == IDYES && is_active(key)
}
