//! Canales virtuales de las sesiones RDP: portapapeles (CLIPRDR) y carpeta local compartida
//! como unidad del equipo remoto (RDPDR), como hace el Escritorio remoto de Windows.
//!
//! - Windows: portapapeles nativo de IronRDP con texto, imágenes y archivos en los dos
//!   sentidos (copiar en el Explorador de un lado y pegar en el otro). Corre en un hilo propio
//!   con bucle de mensajes, porque necesita una ventana oculta y OLE.
//! - Linux: portapapeles nativo de IronRDP (texto e imágenes).
//! - macOS: portapapeles de texto propio (IronRDP no trae uno), sobre `arboard`.
//!
//! La carpeta compartida usa los backends de archivos nativos de IronRDP (Windows y unix),
//! que no dejan salir de la carpeta elegida.

use std::path::Path;

use ironrdp_cliprdr::backend::{ClipboardMessage, ClipboardMessageProxy, CliprdrBackendFactory};
use ironrdp_rdpdr::backend::RdpdrBackendFactory as _;
use tokio::sync::mpsc;

use crate::rdp_engine::RdpCmd;

/// Device ID de la carpeta compartida (los 1–26 quedan para letras de unidad).
const SHARED_DRIVE_ID: u32 = 100;

/// Lleva los mensajes del portapapeles del sistema al bucle de la sesión.
#[derive(Debug, Clone)]
pub struct Proxy(pub mpsc::UnboundedSender<RdpCmd>);

impl ClipboardMessageProxy for Proxy {
    fn send_clipboard_message(&self, message: ClipboardMessage) {
        let _ = self.0.send(RdpCmd::Clipboard(message));
    }
}

/// Mantiene vivo el portapapeles del sistema mientras dura la sesión.
pub struct ClipboardGuard {
    #[cfg(windows)]
    thread_id: Option<u32>,
    #[cfg(target_os = "linux")]
    _linux: Option<ironrdp_cliprdr_native::LinuxClipboard>,
    #[cfg(target_os = "macos")]
    _mac: Option<mac::MacClipboard>,
}

impl ClipboardGuard {
    /// Sin portapapeles.
    pub fn none() -> Self {
        Self {
            #[cfg(windows)]
            thread_id: None,
            #[cfg(target_os = "linux")]
            _linux: None,
            #[cfg(target_os = "macos")]
            _mac: None,
        }
    }
}

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        #[cfg(windows)]
        if let Some(id) = self.thread_id.take() {
            use windows::Win32::Foundation::{LPARAM, WPARAM};
            use windows::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};
            // SAFETY: mandar un mensaje a otro hilo es seguro; si ya terminó, falla y no pasa nada.
            unsafe {
                let _ = PostThreadMessageW(id, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
    }
}

/// Arranca el portapapeles del sistema para una sesión. Si no se puede, la sesión sigue sin él.
pub fn start_clipboard(proxy: Proxy) -> (Option<Box<dyn CliprdrBackendFactory + Send>>, ClipboardGuard) {
    #[cfg(windows)]
    {
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new().name("agentdesk-rdp-clipboard".into()).spawn(move || {
            use windows::Win32::System::Threading::GetCurrentThreadId;
            use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, GetMessageW, TranslateMessage, MSG};
            match ironrdp_cliprdr_native::WinClipboard::with_file_transfer(proxy, true) {
                Ok(cb) => {
                    // SAFETY: siempre se puede llamar.
                    let id = unsafe { GetCurrentThreadId() };
                    let _ = tx.send(Some((cb.backend_factory(), id)));
                    let mut msg = MSG::default();
                    // SAFETY: bucle de mensajes clásico del hilo dueño de la ventana del portapapeles.
                    unsafe {
                        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                            let _ = TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                    }
                    drop(cb);
                }
                Err(e) => {
                    eprintln!("[rdp] portapapeles no disponible: {e:?}");
                    let _ = tx.send(None);
                }
            }
        });
        if spawned.is_err() {
            return (None, ClipboardGuard { thread_id: None });
        }
        match rx.recv().ok().flatten() {
            Some((factory, id)) => (Some(factory), ClipboardGuard { thread_id: Some(id) }),
            None => (None, ClipboardGuard { thread_id: None }),
        }
    }
    #[cfg(target_os = "linux")]
    {
        match ironrdp_cliprdr_native::LinuxClipboard::new(proxy) {
            Ok(cb) => {
                let f = cb.backend_factory();
                (Some(f), ClipboardGuard { _linux: Some(cb) })
            }
            Err(e) => {
                eprintln!("[rdp] portapapeles no disponible: {e:?}");
                (None, ClipboardGuard { _linux: None })
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        let cb = mac::MacClipboard::new(proxy);
        let f = cb.backend_factory();
        (Some(f), ClipboardGuard { _mac: Some(cb) })
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        let _ = proxy;
        (None, ClipboardGuard {})
    }
}

/// Carpeta que se comparte: la elegida o, si no hay, Descargas\AgentDesk.
pub fn shared_folder_path(custom: Option<&str>) -> std::path::PathBuf {
    match custom.map(str::trim).filter(|s| !s.is_empty()) {
        Some(c) => std::path::PathBuf::from(c),
        None => std::env::var("USERPROFILE")
            .or_else(|_| std::env::var("HOME"))
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::env::temp_dir())
            .join("Downloads")
            .join("AgentDesk"),
    }
}

/// Nombre válido para la unidad (sin caracteres que el servidor rechaza).
pub fn drive_name(name: &str) -> String {
    let n: String = name
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '<' | '>' | '"' | '/' | '\\' | '|' | ':' | '*' | '?'))
        .collect();
    let n = n.trim().to_string();
    if n.is_empty() { "AgentDesk".into() } else { n.chars().take(30).collect() }
}

/// Canal RDPDR con la carpeta compartida. `None` si la carpeta no sirve.
pub fn shared_drive(folder: &Path, name: &str, computer: &str) -> Result<ironrdp_rdpdr::Rdpdr, String> {
    if !folder.is_dir() {
        return Err(format!("La carpeta compartida no existe: {}", folder.display()));
    }
    let name = drive_name(name);
    #[cfg(windows)]
    let factory = {
        let drive = ironrdp_rdpdr_native::RedirectedDrive::new(SHARED_DRIVE_ID, name.clone(), folder.to_path_buf(), false)
            .map_err(|e| format!("No se puede compartir {}: {e}", folder.display()))?;
        ironrdp_rdpdr_native::WindowsRdpdrBackendFactory::new(drive)
    };
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let factory = ironrdp_rdpdr_native::backend::NixRdpdrBackendFactory::new(folder.to_string_lossy().into_owned())
        .with_drive(SHARED_DRIVE_ID, name.clone());
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    return Err("Compartir carpetas no está disponible en este sistema.".into());

    let product = factory.build_rdpdr_backend().map_err(|e| format!("No se puede compartir {}: {e}", folder.display()))?;
    let (backend, drives) = product.into_parts();
    let drives: Vec<(u32, String)> = drives.into_iter().map(|d| d.into_parts()).collect();
    Ok(ironrdp_rdpdr::Rdpdr::new(backend, computer.to_string()).with_drives(Some(drives)))
}

#[cfg(target_os = "macos")]
mod mac {
    //! Portapapeles de texto para macOS: mira el portapapeles local cada medio segundo y
    //! le avisa al remoto cuando cambia; lo que copia el remoto se pega en el local.

    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use ironrdp_cliprdr::backend::{ClipboardMessage, ClipboardMessageProxy, CliprdrBackend, CliprdrBackendFactory};
    use ironrdp_cliprdr::pdu::{
        ClipboardFormat, ClipboardFormatId, ClipboardGeneralCapabilityFlags, FileContentsRequest, FileContentsResponse,
        FormatDataRequest, FormatDataResponse, LockDataId, OwnedFormatDataResponse,
    };
    use ironrdp_core::impl_as_any;

    use super::Proxy;

    #[derive(Default)]
    struct Shared {
        /// Último texto conocido (local o puesto por el remoto), para no reenviar ecos.
        last: Option<String>,
    }

    pub struct MacClipboard {
        proxy: Proxy,
        shared: Arc<Mutex<Shared>>,
        stop: Arc<AtomicBool>,
    }

    fn read_text() -> Option<String> {
        arboard::Clipboard::new().ok()?.get_text().ok()
    }

    fn text_formats() -> Vec<ClipboardFormat> {
        vec![ClipboardFormat::new(ClipboardFormatId::CF_UNICODETEXT)]
    }

    impl MacClipboard {
        pub fn new(proxy: Proxy) -> Self {
            let shared = Arc::new(Mutex::new(Shared { last: read_text() }));
            let stop = Arc::new(AtomicBool::new(false));
            let (p, s, st) = (proxy.clone(), shared.clone(), stop.clone());
            let _ = std::thread::Builder::new().name("agentdesk-rdp-clipboard".into()).spawn(move || {
                while !st.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(500));
                    let Some(t) = read_text() else { continue };
                    let changed = {
                        let mut g = s.lock().unwrap_or_else(|e| e.into_inner());
                        if g.last.as_deref() != Some(t.as_str()) {
                            g.last = Some(t);
                            true
                        } else {
                            false
                        }
                    };
                    if changed {
                        p.send_clipboard_message(ClipboardMessage::SendInitiateCopy(text_formats()));
                    }
                }
            });
            Self { proxy, shared, stop }
        }

        pub fn backend_factory(&self) -> Box<dyn CliprdrBackendFactory + Send> {
            Box::new(Factory { proxy: self.proxy.clone(), shared: self.shared.clone() })
        }
    }

    impl Drop for MacClipboard {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
        }
    }

    struct Factory {
        proxy: Proxy,
        shared: Arc<Mutex<Shared>>,
    }

    impl CliprdrBackendFactory for Factory {
        fn build_cliprdr_backend(&self) -> Box<dyn CliprdrBackend> {
            Box::new(Backend { proxy: self.proxy.clone(), shared: self.shared.clone() })
        }
    }

    #[derive(Debug)]
    struct Backend {
        proxy: Proxy,
        shared: Arc<Mutex<Shared>>,
    }

    impl std::fmt::Debug for Shared {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("Shared")
        }
    }

    impl_as_any!(Backend);

    impl CliprdrBackend for Backend {
        fn temporary_directory(&self) -> &str {
            ".cliprdr"
        }
        fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
            ClipboardGeneralCapabilityFlags::empty()
        }
        fn on_ready(&mut self) {}
        fn on_request_format_list(&mut self) {
            let has = read_text().is_some_and(|t| !t.is_empty());
            self.proxy.send_clipboard_message(ClipboardMessage::SendInitiateCopy(if has { text_formats() } else { Vec::new() }));
        }
        fn on_process_negotiated_capabilities(&mut self, _c: ClipboardGeneralCapabilityFlags) {}
        fn on_remote_copy(&mut self, formats: &[ClipboardFormat]) {
            if formats.iter().any(|f| f.id() == ClipboardFormatId::CF_UNICODETEXT) {
                self.proxy.send_clipboard_message(ClipboardMessage::SendInitiatePaste(ClipboardFormatId::CF_UNICODETEXT));
            }
        }
        fn on_format_data_request(&mut self, req: FormatDataRequest) {
            let resp: OwnedFormatDataResponse = match (req.format == ClipboardFormatId::CF_UNICODETEXT).then(read_text).flatten() {
                Some(t) => FormatDataResponse::new_unicode_string(&t),
                None => FormatDataResponse::new_error(),
            };
            self.proxy.send_clipboard_message(ClipboardMessage::SendFormatData(resp));
        }
        fn on_format_data_response(&mut self, resp: FormatDataResponse<'_>) {
            if resp.is_error() {
                return;
            }
            if let Ok(t) = resp.to_unicode_string() {
                let t = t.trim_end_matches('\0').to_string();
                self.shared.lock().unwrap_or_else(|e| e.into_inner()).last = Some(t.clone());
                if let Ok(mut cb) = arboard::Clipboard::new() {
                    let _ = cb.set_text(t);
                }
            }
        }
        fn on_file_contents_request(&mut self, _r: FileContentsRequest) {}
        fn on_file_contents_response(&mut self, _r: FileContentsResponse<'_>) {}
        fn on_lock(&mut self, _d: LockDataId) {}
        fn on_unlock(&mut self, _d: LockDataId) {}
        fn now_ms(&self) -> u64 {
            ironrdp_cliprdr_native::native_now_ms()
        }
        fn elapsed_ms(&self, since: u64) -> u64 {
            self.now_ms().saturating_sub(since)
        }
    }
}
