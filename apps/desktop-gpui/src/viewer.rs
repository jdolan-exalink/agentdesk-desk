use crate::file_browser::{progress_bar, FileBrowser, FsCmd, TransferBook, TransferState};
use crate::host::{now_ms, runtime};
use crate::remote_keys;
use agentdesk_transport::fs::{FsEngine, FsEvent, FsRole};
use crate::theme::{render_hardware_resources, Palette, DARK, LIGHT};
use agentdesk_capture::win::{
    clipboard_sequence_number, try_read_clipboard_paths, read_clipboard_text, write_clipboard_files,
    write_clipboard_text,
};
use agentdesk_capture::{
    enumerate_printers, is_voice_packet, print_file_to_printer, AudioPlayer,
    ViewerFrameCanvas,
};
use agentdesk_protocol::{
    ControlMessage, CursorShape, DataPacket, FileDropTarget, InputEvent, MonitorInfo, MouseBtn,
    PrinterInfo, VideoCodecPreference, VideoFrame, WhiteboardStroke, WhiteboardTool,
};
use agentdesk_transport::{
    bind_p2p_udp_socket, discover_udp_candidates, extract_stun_addr_from_ws_url,
    connect_ws, send_adaptive_packet, spawn_p2p_punch, store_received_file_for_target,
    verify_sha256_hex, P2pUdpChannel, RelayTunnel,
};
use gpui_kit::base::StyledExt;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use rand::RngCore;
use sha2::{Digest, Sha256};
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc as tokio_mpsc;
use uuid::Uuid;

#[path = "viewer_logon.rs"]
mod logon;

#[derive(Debug, Clone)]
pub enum ReconnectTarget {
    Direct {
        connection_id: String,
        hostname: String,
        reconnect_token: Option<String>,
        allow_control: bool,
        /// Se conectó pidiendo confirmación: al reconectar se vuelve a pedir.
        consent: bool,
    },
    Managed {
        device_id: Uuid,
        label: String,
        allow_control: bool,
        consent: bool,
        windows_session: Option<agentdesk_protocol::WindowsSessionKey>,
    },
}

impl ReconnectTarget {
    pub fn display_name(&self) -> &str {
        match self {
            Self::Direct { hostname, .. } => hostname,
            Self::Managed { label, .. } => label,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ViewerEndedNotice {
    pub reason: String,
    pub reboot_pending: bool,
    pub target: Option<ReconnectTarget>,
}

pub struct ViewerLaunch {
    pub session_id: Uuid,
    pub ws_url: String,
    pub allow_control: bool,
    pub label: String,
    /// Sistema operativo del equipo (de la lista de equipos), para el icono de la pestaña.
    pub os_name: String,
    pub device_id: Option<Uuid>,
    pub target: Option<ReconnectTarget>,
    pub server_url: String,
    pub auth_token: Option<String>,
    pub dark: bool,
    pub initial_panel: Option<String>,
    pub on_ended: Sender<ViewerEndedNotice>,
    pub client: Option<WeakEntity<crate::Client>>,
    /// Es la pantalla de quien nos estaba controlando (conexión invertida).
    pub reverse: bool,
}

/// Lo que el visor le pide a la app sobre invertir la conexión.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitchRequest {
    /// Mostrarle esta PC al equipo remoto.
    Start { allow_control: bool },
    /// Volver al sentido original.
    Back,
    /// El equipo remoto no la pudo abrir.
    Failed,
}

/// Esta sesión está en pausa porque la conexión se invirtió.
struct SwitchedOut {
    /// El otro equipo ya está abriendo esta pantalla.
    opened: bool,
    /// Modo de control que tenía el visor, para dejarlo igual al volver.
    prev_control: bool,
}

/// Arrastre empezado en el equipo remoto que salió de la ventana del visor (Windows).
#[derive(Debug)]
enum DragOut {
    /// El puntero salió del visor con el botón apretado: preguntarle al host qué arrastra.
    Left,
    /// Se soltó afuera; la carpeta local bajo el puntero (Explorador o escritorio), si hay.
    Dropped(Option<PathBuf>),
}

/// Qué hacer con un arrastre remoto soltado: carpeta destino (si se copia) y aviso.
fn drag_out_outcome(paths: &[String], dest: &Option<PathBuf>) -> (Option<PathBuf>, String) {
    match dest {
        None => (None, "Para copiar archivos del remoto, soltalos sobre una carpeta del Explorador o el escritorio".into()),
        Some(_) if paths.is_empty() => (
            None,
            "No se pudo saber qué archivos se arrastraban: arrastrá desde el Explorador de Windows o usá copiar y pegar".into(),
        ),
        Some(d) => (Some(d.clone()), format!("Copiando {} elemento(s) del remoto a {}", paths.len(), d.display())),
    }
}

enum TunnelEvent {
    Frame {
        width: u32,
        height: u32,
        bgra: Vec<u8>,
        kbps: f32,
    },
    Rtt(u64),
    Chat(String, String),
    Monitors {
        monitors: Vec<MonitorInfo>,
        active_index: usize,
    },
    Clipboard(String),
    FileAck(String),
    Resources(serde_json::Value),
    RebootPending(u64, String),
    TransportMode(bool, String),
    Cursor(f32, f32, bool, CursorShape),
    VideoCodecActive(String, bool),
    Printers(Vec<PrinterInfo>),
    PrintResult(bool, String),
    /// Explorador de archivos v2 (saludo, respuestas, progreso de copias).
    Fs(FsEvent),
    /// Connection progress while the status line still says "Negociando…".
    Stage(String),
    /// El usuario remoto borró la pizarra desde su panel.
    WhiteboardCleared,
    Ended(String),
    /// El equipo remoto cortó a propósito: no se reconecta solo.
    Terminated(String),
    /// Respuesta del host sobre la grabación (`record-allow`, `record-deny`, `record-revoke`).
    RecordAnswer(String),
    /// Respuesta del host sobre invertir la conexión (`switch-ready`, `switch-ok`, `switch-fail`).
    Switch(String),
    /// Pantalla de bloqueo o de inicio de sesión de Windows (acción y JSON, ver `logon`).
    Logon(String, String),
    /// El grabador cerró el archivo.
    RecordSaved(Result<agentdesk_capture::recording::RecordingSummary, String>),
}

/// Grabación consentida de la sesión (ver `agentdesk_capture::recording`).
#[derive(Clone, PartialEq)]
enum RecState {
    Off,
    /// Pedido enviado; espera que la persona frente al equipo acepte.
    Asking(Instant),
    On(Instant, PathBuf),
}

/// Sin respuesta del host en este tiempo (60 s del lado remoto + margen), se desiste.
const REC_ASK_TIMEOUT: Duration = Duration::from_secs(75);

/// Carpeta de grabaciones: Videos\AgentDesk (Películas/AgentDesk en macOS).
fn recordings_dir() -> PathBuf {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let videos = if cfg!(target_os = "macos") { "Movies" } else { "Videos" };
    home.join(videos).join("AgentDesk")
}

fn recording_path(label: &str) -> PathBuf {
    let clean: String = label
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect::<String>()
        .trim_matches('_')
        .chars()
        .take(40)
        .collect();
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let name = if clean.is_empty() { format!("AgentDesk-{stamp}.mp4") } else { format!("AgentDesk-{clean}-{stamp}.mp4") };
    recordings_dir().join(name)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SidePanel {
    None,
    Resources,
    Chat,
    Files,
    Print,
}

pub struct RemoteSession {
    /// Se terminó (Desconectar / cerrar pestaña): la ventana de pestañas la saca.
    closed: bool,
    session_id: Uuid,
    label: SharedString,
    os_name: String,
    allow_control: bool,
    /// Teclado del remoto: modificadores y teclas que dejamos apretados allá.
    kb: remote_keys::RemoteKeyboard,
    /// El visor tiene el teclado (ventana activa, foco en la pantalla remota y control).
    kb_active: bool,
    /// Distribución de teclado ya informada al remoto y cuándo se miró por última vez.
    layout_sent: Option<String>,
    layout_checked: Instant,
    layout_sent_at: Instant,
    server_url: String,
    auth_token: Option<String>,
    device_id: Option<Uuid>,
    target: Option<ReconnectTarget>,
    client: Option<WeakEntity<crate::Client>>,
    /// Pantalla de quien nos controlaba: se cierra sola al terminar.
    reverse: bool,
    /// El equipo remoto sabe abrir la pantalla de esta PC.
    switch_ready: bool,
    /// Usuario de Windows guardado y si el equipo está pidiendo la contraseña.
    logon: logon::Logon,
    switched: Option<SwitchedOut>,
    /// `switched`, para la tarea de red (pausa el portapapeles).
    switched_flag: Arc<std::sync::atomic::AtomicBool>,
    switch_request: Option<SwitchRequest>,
    /// Traer la ventana al frente en el próximo tick (se minimizó al invertir).
    raise_window: bool,
    dark: bool,
    services_loading: bool,
    services: Vec<crate::service_proxy::ServiceItem>,
    services_status: String,
    services_needs_pw: bool,
    services_busy: bool,
    /// Formulario «Nuevo servicio» del chip de servicios.
    add_svc: Option<crate::session_info::AddServiceForm>,

    out_tx: tokio_mpsc::UnboundedSender<DataPacket>,
    file_tx: tokio_mpsc::UnboundedSender<(Vec<PathBuf>, FileDropTarget)>,
    fs_cmd_tx: tokio_mpsc::UnboundedSender<FsCmd>,
    #[cfg_attr(not(windows), allow(dead_code))]
    drag_tx: tokio_mpsc::UnboundedSender<DragOut>,
    #[cfg_attr(not(windows), allow(dead_code))]
    /// Hay un hilo mirando si el arrastre sale del visor.
    drag_watch: Arc<std::sync::atomic::AtomicBool>,
    /// None = esperando saludo del host; Some(true) = explorador v2 disponible.
    fs_ready: Option<bool>,
    fs_book: TransferBook,
    files_win: Option<WindowHandle<FileBrowser>>,
    files_view: Option<WeakEntity<FileBrowser>>,
    rx: Receiver<TunnelEvent>,
    on_ended: Sender<ViewerEndedNotice>,

    current_frame: Option<Arc<RenderImage>>,
    frame_dims: (u32, u32),
    frame_count: u64,
    fps_window_start: Instant,
    fps: f32,
    kbps: f32,
    /// Bytes cifrados recibidos y enviados en la sesión (para el popup de Info).
    traffic: Arc<agentdesk_transport::TrafficCounters>,
    rtt_ms: u64,
    jpeg_quality: u8,
    max_fps: u8,
    quality_preset: u8,
    transport_p2p: bool,
    transport_label: String,
    /// Última posición/forma del cursor remoto. Ya no se dibuja ningún marcador encima del
    /// video (el anillo azul molestaba): el puntero local alcanza.
    #[allow(dead_code)]
    remote_cursor: Option<(f32, f32, bool, CursorShape)>,
    last_mouse_sent: Instant,
    /// Última posición que el límite de 16 ms no dejó salir: se manda en el próximo tick, así
    /// el puntero remoto no queda unos píxeles antes de donde se frenó el mouse.
    pending_mouse: Option<(f32, f32)>,
    monitors: Vec<MonitorInfo>,
    active_monitor: usize,

    audio_enabled: bool,
    audio_mute_flag: Arc<std::sync::atomic::AtomicBool>,
    /// Micrófono del técnico (voz hacia el equipo remoto).
    mic_on: bool,
    mic_flag: Arc<std::sync::atomic::AtomicBool>,
    codec_pref: VideoCodecPreference,
    active_codec_label: String,
    active_codec_hw: bool,
    last_bgra_frame: Option<(u32, u32, Vec<u8>)>,
    /// Sube con cada imagen nueva (para refrescar la miniatura de la barra de tareas).
    frame_seq: u64,

    whiteboard_active: bool,
    wb_tool: WhiteboardTool,
    wb_color: u32,
    wb_thickness: f32,
    wb_strokes: Vec<WhiteboardStroke>,
    wb_drawing: Option<WhiteboardStroke>,
    wb_next_id: u64,

    local_printers: Vec<PrinterInfo>,
    local_printer_idx: usize,
    remote_printers: Vec<PrinterInfo>,
    remote_printer_idx: usize,
    print_file_input: Entity<gpui_kit::component::input::InputState>,
    print_status: String,

    hw_resources: Option<serde_json::Value>,
    side_panel: SidePanel,
    confirm_reboot: bool,
    users_popup: bool,
    /// Copiloto IA flotante (se crea la primera vez que se abre).
    copilot: Option<Entity<crate::ai_copilot::Copilot>>,
    ai_summary_open: bool,
    ai_summary_busy: bool,
    ai_summary_text: String,
    chat_log: Vec<String>,
    /// Mensajes del usuario remoto sin leer (badge en el botón de chat).
    chat_unread: usize,
    /// Mantiene la barra visible y el aviso a la vista tras un mensaje entrante.
    chat_attention_until: Option<Instant>,
    /// Ya hay un redibujo programado para esconder la barra.
    bar_hide_armed: bool,
    chat_input: Entity<gpui_kit::component::input::InputState>,
    file_path_input: Entity<gpui_kit::component::input::InputState>,
    file_status: String,
    status_line: String,

    viewport_bounds: Rc<Cell<Bounds<Pixels>>>,
    focus_handle: FocusHandle,
    last_mouse_norm: (f32, f32),
    manual_disconnect: bool,
    /// Terminate already sent to host + server (idempotent session teardown).
    terminate_sent: bool,
    notified_end: bool,
    /// El equipo remoto colgó: no hay reconexión automática.
    remote_hung_up: bool,
    /// Cuándo se abrió la pestaña y cuándo llegó lo último del equipo (imagen, pong, chat…).
    /// Sin nada del equipo por un rato la sesión está congelada: se reemplaza o se corta.
    opened_at: Instant,
    last_rx_at: Option<Instant>,
    /// Segundos sin respuesta que muestra el aviso (para redibujar solo cuando cambian).
    lag_shown_secs: u64,
    /// Cerrar la ventana del explorador en el próximo render (al terminar la sesión).
    close_file_browser: bool,
    /// Estado de la barra flotante (solo presentación).
    ui: ToolbarUi,
    rec: RecState,
    /// Mientras graba, el hilo decodificador le pasa cada cuadro al grabador por acá.
    rec_tap: Arc<std::sync::Mutex<Option<std::sync::mpsc::SyncSender<VideoFrame>>>>,
    ev_tx_ui: mpsc::Sender<TunnelEvent>,
}

/// Estado de presentación de la barra flotante del visor: popover abierto,
/// última actividad del mouse cerca del borde superior (auto-ocultado) y si la
/// sesión se concedió con control (para el selector control / solo ver).
struct ToolbarUi {
    pop: Option<&'static str>,
    last_activity: Instant,
    granted_control: bool,
    /// Barra fijada (chinche): queda siempre visible.
    pinned: bool,
}

impl ToolbarUi {
    fn new(granted_control: bool) -> Self {
        Self { pop: None, last_activity: Instant::now(), granted_control, pinned: false }
    }
}

/// Segundos sin nada del equipo (tras haber tenido contacto) para dar la sesión por colgada.
/// La barra de acciones se esconde sola tras este tiempo sin usarla.
pub(crate) const BAR_IDLE: Duration = Duration::from_millis(3000);
const STALL_SECS: u64 = 12;
/// Segundos sin nada del equipo para avisar sobre la imagen que puede estar congelada
/// (el visor manda un ping cada 2 s, así que 5 s ya es mucho).
const LAG_NOTICE_SECS: u64 = 5;
/// Segundos sin ningún contacto desde que se abrió para considerarla reemplazable.
const NO_CONTACT_SECS: u64 = 25;

/// Fin de la última suspensión de esta PC (segundos Unix; 0 = ninguna).
static LOCAL_PAUSE_END: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
const PAUSE_TICK_SECS: i64 = 2;
const PAUSE_MIN_SECS: i64 = 15;

/// Segundos que faltan entre dos vueltas del vigía: si pasó mucho más que un tick, la PC
/// estuvo suspendida (nada corrió en el medio).
fn pause_between(prev: i64, now: i64) -> Option<i64> {
    let gap = now - prev - PAUSE_TICK_SECS;
    (gap >= PAUSE_MIN_SECS).then_some(gap)
}

/// Anota cuándo esta PC se suspende, para no echarle la culpa al equipo remoto.
fn watch_local_pauses() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        std::thread::spawn(|| {
            let mut prev = chrono::Utc::now().timestamp();
            loop {
                std::thread::sleep(Duration::from_secs(PAUSE_TICK_SECS as u64));
                let now = chrono::Utc::now().timestamp();
                if let Some(gap) = pause_between(prev, now) {
                    LOCAL_PAUSE_END.store(now, std::sync::atomic::Ordering::Relaxed);
                    agentdesk_protocol::telemetry::tlog("viewer", format!("this PC was suspended for about {gap} s"));
                }
                prev = now;
            }
        });
    });
}

fn local_pause_recent() -> bool {
    let end = LOCAL_PAUSE_END.load(std::sync::atomic::Ordering::Relaxed);
    end > 0 && chrono::Utc::now().timestamp() - end < 60
}

#[cfg(test)]
mod pause_tests {
    #[test]
    fn only_long_gaps_count_as_suspension() {
        assert_eq!(super::pause_between(100, 102), None);
        assert_eq!(super::pause_between(100, 110), None);
        assert_eq!(super::pause_between(100, 702), Some(600));
        assert_eq!(super::pause_between(100, 40), None);
    }
}

impl RemoteSession {
    pub fn new(launch: ViewerLaunch, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (out_tx, mut out_rx) = tokio_mpsc::unbounded_channel::<DataPacket>();
        let (file_tx, mut file_rx) = tokio_mpsc::unbounded_channel::<(Vec<PathBuf>, FileDropTarget)>();
        let (fs_cmd_tx, mut fs_cmd_rx) = tokio_mpsc::unbounded_channel::<FsCmd>();
        let (drag_tx, mut drag_rx) = tokio_mpsc::unbounded_channel::<DragOut>();
        let file_tx_legacy = file_tx.clone();
        let (ev_tx, ev_rx) = mpsc::channel::<TunnelEvent>();
        let ws_url = launch.ws_url.clone();
        let audio_mute_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let audio_mute_bg = audio_mute_flag.clone();
        let mic_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mic_bg = mic_flag.clone();

        let switched_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let switched_bg = switched_flag.clone();

        let (dec_tx, dec_rx) = std::sync::mpsc::sync_channel::<VideoFrame>(4);
        // Telemetry shared between the network task and the decoder thread.
        let tel_queue_drops = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let tel_rtt_ms = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let tel_transport = Arc::new(std::sync::atomic::AtomicBool::new(false));
        // Cortes de imagen por cuadros perdidos: los cuenta el decodificador y los mira la red
        // para dejar el P2P cuando pierde video.
        let video_breaks = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let video_breaks_dec = video_breaks.clone();
        let (tel_queue_drops_dec, tel_rtt_dec, tel_transport_dec) =
            (tel_queue_drops.clone(), tel_rtt_ms.clone(), tel_transport.clone());
        let ev_tx_dec = ev_tx.clone();
        let ev_tx_ui = ev_tx.clone();
        let ack_tx_dec = out_tx.clone();
        let rec_tap: Arc<std::sync::Mutex<Option<std::sync::mpsc::SyncSender<VideoFrame>>>> = Default::default();
        let rec_tap_dec = rec_tap.clone();
        let session_id = launch.session_id;
        watch_local_pauses();
        std::thread::spawn(move || {
            let mut canvas = ViewerFrameCanvas::new();
            use agentdesk_protocol::telemetry::{tlog, tlog_local, Stat};
            let mut perf = agentdesk_protocol::perf::ViewerPerf::new(session_id.to_string());
            let mut st_report = Instant::now();
            let (mut st_rx, mut st_dec_n, mut st_skip, mut st_kf, mut st_err) = (0u32, 0u32, 0u32, 0u32, 0u32);
            let mut st_bytes = 0u64;
            let mut st_dec = Stat::default();
            let mut st_age = Stat::default();
            let mut st_codec = String::new();
            let mut st_first = true;
            let opened = Instant::now();
            // Create the H.264 decoder now, while the tunnel is still being set up, instead of
            // on the first frame.
            canvas.prewarm_h264();
            let mut bytes_in_window = 0usize;
            let mut bw_start = Instant::now();
            while let Ok(vf) = dec_rx.recv() {
                bytes_in_window += vf.payload.len();
                let secs = bw_start.elapsed().as_secs_f32().max(0.1);
                let kbps = (bytes_in_window as f32 / 1024.0) / secs;
                if secs >= 1.5 {
                    bytes_in_window = 0;
                    bw_start = Instant::now();
                }
                if let Some(tx) = rec_tap_dec.lock().unwrap().as_ref() {
                    let _ = tx.try_send(vf.clone());
                }
                st_rx += 1;
                perf.received(
                    vf.payload.len(),
                    tel_transport_dec.load(std::sync::atomic::Ordering::Relaxed),
                    tel_rtt_dec.load(std::sync::atomic::Ordering::Relaxed),
                );
                st_bytes += vf.payload.len() as u64;
                st_codec = format!("{:?} {}x{}", vf.encoding, vf.width, vf.height);
                // Host wall clock vs ours: only meaningful if both clocks are NTP-synced.
                let now_wall = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0);
                st_age.add((now_wall - vf.timestamp_ms as i64) as f64);
                if st_first {
                    st_first = false;
                    tlog("viewer", format!("first video frame received {} ms after viewer start: {st_codec}, {} kB", opened.elapsed().as_millis(), vf.payload.len() / 1024));
                }
                if st_report.elapsed() >= Duration::from_secs(2) {
                    let secs = st_report.elapsed().as_secs_f32();
                    let dec = st_dec.take();
                    let age = st_age.take();
                    tlog_local("viewer", format!(
                        "video: recv {:.1} fps {:.0} kB/s decoded {:.1} fps (avg {:.1} ms max {:.1} ms) | skipped after loss {} kf_req {} decode_err {} dropped_in_queue {} | rtt {} ms via {} | host->viewer age avg {:.0} ms max {:.0} ms (clock-skew sensitive) | {}",
                        st_rx as f32 / secs,
                        st_bytes as f32 / secs / 1024.0,
                        st_dec_n as f32 / secs,
                        dec.avg(), dec.max,
                        st_skip, st_kf, st_err,
                        tel_queue_drops_dec.swap(0, std::sync::atomic::Ordering::Relaxed),
                        tel_rtt_dec.load(std::sync::atomic::Ordering::Relaxed),
                        if tel_transport_dec.load(std::sync::atomic::Ordering::Relaxed) { "P2P UDP" } else { "relay" },
                        age.avg(), age.max,
                        st_codec,
                    ));
                    st_report = Instant::now();
                    st_rx = 0; st_dec_n = 0; st_skip = 0; st_kf = 0; st_err = 0; st_bytes = 0;
                }
                let admission = canvas.admit(vf.seq, vf.encoding, &vf.payload);
                if admission.request_keyframe {
                    st_kf += 1;
                    video_breaks_dec.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let _ = ack_tx_dec.send(DataPacket::Control(ControlMessage::RequestKeyframe));
                }
                if !admission.decode {
                    st_skip += 1;
                    perf.skipped();
                    // Lost frame: keep the last good image instead of decoding grey smears.
                    // Still ACK so the host's send window keeps moving.
                    let _ = ack_tx_dec.send(DataPacket::Control(ControlMessage::FrameAck {
                        seq: vf.seq,
                        decode_ms: 0,
                    }));
                    continue;
                }
                let t_dec = Instant::now();
                match canvas.apply_frame(vf.encoding, vf.width, vf.height, &vf.payload) {
                    Ok((w, h, bgra)) => {
                        let decode_ms = t_dec.elapsed().as_millis().min(u16::MAX as u128) as u16;
                        st_dec_n += 1;
                        perf.shown(t_dec.elapsed().as_secs_f64() * 1000.0);
                        st_dec.add(t_dec.elapsed().as_secs_f64() * 1000.0);
                        let _ = ack_tx_dec.send(DataPacket::Control(ControlMessage::FrameAck {
                            seq: vf.seq,
                            decode_ms,
                        }));
                        let _ = ev_tx_dec.send(TunnelEvent::Frame {
                            width: w,
                            height: h,
                            bgra,
                            kbps,
                        });
                    }
                    Err(e) => {
                        st_err += 1;
                        perf.skipped();
                        tlog("viewer", format!("decode error ({:?}): {e}", vf.encoding));
                        let _ = ack_tx_dec.send(DataPacket::Control(ControlMessage::RequestKeyframe));
                    }
                }
            }
        });

        let peer_check = (
            launch.session_id,
            launch.server_url.clone(),
            launch.target.clone(),
            launch.label.clone(),
        );
        let connect_started = Instant::now();
        let traffic = Arc::new(agentdesk_transport::TrafficCounters::default());
        let traffic_bg = traffic.clone();
        runtime().spawn(async move {
            // Esta PC (la que controla) no se suspende mientras dura la sesión, pero su pantalla
            // se apaga como siempre.
            let _local_awake = agentdesk_capture::KeepAwake::system_only("Conectado a un equipo con AgentDesk");
            let stage = |txt: &str| {
                let secs = connect_started.elapsed().as_secs_f32();
                agentdesk_protocol::telemetry::tlog("viewer", format!("stage: {txt} at {secs:.2} s"));
                let _ = ev_tx.send(TunnelEvent::Stage(format!("Negociando · {txt} ({secs:.1} s)")));
            };
            stage("conectando al relay");
            let ws = match connect_ws(&ws_url).await {
                Ok((ws, _)) => ws,
                Err(e) => {
                    agentdesk_protocol::telemetry::tlog("viewer", format!("relay connect FAILED: {e}"));
                    let _ = ev_tx.send(TunnelEvent::Ended(format!("Error Relay: {e}")));
                    return;
                }
            };
            stage("esperando al equipo remoto");
            let mut tunnel = match RelayTunnel::handshake_over_ws(ws, true).await {
                Ok(t) => t,
                Err(e) => {
                    agentdesk_protocol::telemetry::tlog("viewer", format!("Noise handshake FAILED: {e}"));
                    let _ = ev_tx.send(TunnelEvent::Ended(format!("Error E2EE: {e}")));
                    return;
                }
            };
            tunnel.set_traffic(traffic_bg.clone());
            // SEC-01: el host tiene que probar la identidad que el servidor y esta PC conocen.
            {
                let (sid, server_url, target, label) = &peer_check;
                match crate::peer_trust::verify(*sid, server_url, target.as_ref(), label, tunnel.peer_identity()) {
                    Ok(agentdesk_transport::trust::PeerCheck::Verified { fingerprint, newly_pinned }) => {
                        agentdesk_protocol::telemetry::tlog(
                            "viewer",
                            format!("peer identity verified ({fingerprint}){}", if newly_pinned { ", pinned" } else { "" }),
                        );
                    }
                    Ok(agentdesk_transport::trust::PeerCheck::Unverified) => {
                        agentdesk_protocol::telemetry::tlog("viewer", "peer identity NOT verified (old host version)");
                    }
                    Err(msg) => {
                        agentdesk_protocol::telemetry::tlog("viewer", format!("peer identity REJECTED: {msg}"));
                        let _ = tunnel.close().await;
                        let _ = ev_tx.send(TunnelEvent::Ended(msg));
                        return;
                    }
                }
            }
            stage("túnel cifrado listo, esperando la primera imagen");
            let audio_player = AudioPlayer::new();
            // Voz: la del usuario remoto suena aparte del audio del equipo; el micrófono propio
            // solo se abre cuando el técnico lo activa en la barra.
            let voice_player = AudioPlayer::new();
            let (voice_tx, mut voice_rx) = tokio_mpsc::channel::<DataPacket>(12);
            let (voice_stop_tx, voice_stop_rx) = tokio::sync::watch::channel(false);
            // La voz sale en Opus solo si el host avisa que lo reproduce ("audio-opus").
            let voice_codec = agentdesk_capture::AudioCodecSel::new();
            agentdesk_capture::spawn_voice_capture_worker_with(voice_stop_rx, mic_bg, voice_codec.clone(), voice_tx);

            tel_transport.store(false, std::sync::atomic::Ordering::Relaxed);
                            let _ = ev_tx.send(TunnelEvent::TransportMode(false, "☁ Relay WSS".into()));
            let _ = tunnel
                .send_packet(&DataPacket::Control(ControlMessage::RequestHardwareResources))
                .await;
            if !agentdesk_capture::supports_h264_decode() {
                let _ = tunnel
                    .send_packet(&DataPacket::Control(ControlMessage::VideoCodecPolicy {
                        preference: VideoCodecPreference::HybridTiles,
                    }))
                    .await;
            }

            // Level 3: Bind UDP socket and start parallel LAN + STUN discovery for Direct P2P upgrade.
            let mut session_nonce = [0u8; 16];
            let mut p2p_key = [0u8; 32];
            rand::thread_rng().fill_bytes(&mut session_nonce);
            rand::thread_rng().fill_bytes(&mut p2p_key);

            let (ep_tx, ep_rx) = tokio::sync::oneshot::channel();
            let ws_for_stun = ws_url.clone();
            tokio::spawn(async move {
                if let Ok(sock) = bind_p2p_udp_socket() {
                    let stun = extract_stun_addr_from_ws_url(&ws_for_stun);
                    let eps = discover_udp_candidates(&sock, stun.as_deref()).await;
                    let _ = ep_tx.send((sock, eps));
                }
            });

            let mut p2p_sock: Option<std::sync::Arc<tokio::net::UdpSocket>> = None;
            let mut p2p_ep_rx: Option<tokio::sync::oneshot::Receiver<(std::sync::Arc<tokio::net::UdpSocket>, Vec<String>)>> = Some(ep_rx);
            let mut p2p_ch_rx: Option<tokio::sync::oneshot::Receiver<P2pUdpChannel>> = None;
            let mut udp_ch: Option<P2pUdpChannel> = None;
            let mut p2p_loss = agentdesk_transport::P2pLossMonitor::default();
            // Cuadros que tiró esta PC por no dar abasto: cortan la imagen igual que una pérdida,
            // pero cambiar de camino no los arregla.
            let mut local_drop = false;
            let mut udp_buf = vec![0u8; 2048];
            let mut ka_interval = tokio::time::interval(Duration::from_secs(1));

            let mut ping_interval = tokio::time::interval(Duration::from_secs(2));
            let mut clip_tick = tokio::time::interval(Duration::from_millis(250));
            let mut last_clip_seq = clipboard_sequence_number();
            let mut last_clip_text = read_clipboard_text().unwrap_or_default();
            let mut incoming_uploads: std::collections::HashMap<Uuid, (String, String, FileDropTarget, Vec<u8>)> =
                std::collections::HashMap::new();
            // Explorador v2: saludo con una acción que los hosts viejos ignoran; el host nuevo
            // responde FsHello y recién ahí se usan los mensajes Fs*.
            let (mut fs, mut fs_out, mut fs_ev) = FsEngine::new(FsRole::Viewer);
            let _ = tunnel
                .send_packet(&DataPacket::Control(ControlMessage::SessionAction {
                    action: "fs2".into(),
                    target_user: None,
                    delay_secs: None,
                }))
                .await;
            // Este visor reproduce Opus: el host puede pasar el audio a Opus (un host viejo
            // ignora la acción y sigue en IMA-ADPCM).
            let _ = tunnel
                .send_packet(&DataPacket::Control(ControlMessage::SessionAction {
                    action: agentdesk_protocol::AUDIO_OPUS_ACTION.into(),
                    target_user: None,
                    delay_secs: None,
                }))
                .await;
            // ¿Se puede invertir? Un host que no sabe no contesta y el botón queda apagado.
            let _ = tunnel
                .send_packet(&DataPacket::Control(ControlMessage::SessionAction {
                    action: agentdesk_protocol::SWITCH_HELLO_ACTION.into(),
                    target_user: None,
                    delay_secs: None,
                }))
                .await;
            // Avisá cuando Windows esté pidiendo usuario o contraseña (un host viejo no contesta).
            let _ = tunnel
                .send_packet(&DataPacket::Control(ControlMessage::SessionAction {
                    action: agentdesk_protocol::winlogon::WINLOGON_HELLO_ACTION.into(),
                    target_user: None,
                    delay_secs: None,
                }))
                .await;
            // Arrastrar del remoto al local: respuesta del host y dónde se soltó.
            let mut drag_active = false;
            let mut drag_paths: Option<Vec<String>> = None;
            let mut drag_drop: Option<(Option<PathBuf>, Instant)> = None;
            let mut tick_n = 0u32;
            let mut last_vf_seq = 0u64;
            let mut last_kf_req = Instant::now() - Duration::from_secs(2);

            loop {
                tokio::select! {
                    biased;
                    Some(pkt) = out_rx.recv() => {
                        let is_term = matches!(pkt, DataPacket::Control(ControlMessage::Terminate { .. }));
                        let was_udp = udp_ch.is_some();
                        if send_adaptive_packet(&mut tunnel, &mut udp_ch, &pkt).await.is_err() || is_term {
                            break;
                        }
                        if was_udp && udp_ch.is_none() {
                            tel_transport.store(false, std::sync::atomic::Ordering::Relaxed);
                            let _ = ev_tx.send(TunnelEvent::TransportMode(false, "☁ Relay WSS".into()));
                        }
                    }
                    Some(vp) = voice_rx.recv() => {
                        let _ = send_adaptive_packet(&mut tunnel, &mut udp_ch, &vp).await;
                    }
                    Some((paths, target)) = file_rx.recv() => {
                        match tunnel.send_files_to_target(&paths, target).await {
                            Ok(n) if n > 0 => {
                                let dest_txt = match target {
                                    FileDropTarget::Desktop => "al Escritorio remoto",
                                    FileDropTarget::Clipboard => "al portapapeles remoto",
                                    FileDropTarget::RemotePrint => "a la cola de impresión remota",
                                    FileDropTarget::Downloads => "a Descargas remotas",
                                };
                                let _ = ev_tx.send(TunnelEvent::FileAck(format!("Enviados {n} archivo(s) {dest_txt}")));
                            }
                            Err(e) => {
                                let _ = ev_tx.send(TunnelEvent::FileAck(format!("Error enviando archivo: {e}")));
                            }
                            _ => {}
                        }
                    }
                    _ = clip_tick.tick() => {
                        // Host viejo o no Windows: nunca contesta qué se arrastraba.
                        if drag_active && drag_paths.is_none() && drag_drop.as_ref().is_some_and(|(_, t)| t.elapsed() > Duration::from_secs(5)) {
                            drag_active = false;
                            let _ = ev_tx.send(TunnelEvent::FileAck(
                                "El equipo remoto no permite arrastrar archivos hacia afuera (requiere AgentDesk 0.3.10 en Windows): usá copiar y pegar".into(),
                            ));
                        }
                        let seq = clipboard_sequence_number();
                        if switched_bg.load(std::sync::atomic::Ordering::Relaxed) {
                            // Lo copiado ya viaja por la conexión invertida.
                            last_clip_seq = seq;
                            continue;
                        }
                        // `None` = otro proceso tiene el portapapeles abierto (Explorer recién copiando,
                        // historial de Windows, rdpclip): no se marca como visto y se reintenta en el próximo tick.
                        let paths = if seq != last_clip_seq { try_read_clipboard_paths() } else { None };
                        if let Some(paths) = paths {
                            last_clip_seq = seq;
                            if !paths.is_empty() && fs.peer_ready {
                                // Archivos y carpetas, en streaming con progreso y sin tope de tamaño.
                                fs.push(Uuid::new_v4(), paths, agentdesk_protocol::FsDest::Clipboard, agentdesk_protocol::FsConflict::Overwrite);
                            } else if !paths.is_empty() {
                                // Par viejo sin explorador v2: solo archivos sueltos hasta 64 MB.
                                let files = agentdesk_capture::legacy_clipboard_files(&paths);
                                if let Ok(n) = tunnel.send_files_to_target(&files, FileDropTarget::Clipboard).await {
                                    if n > 0 {
                                        let _ = ev_tx.send(TunnelEvent::Clipboard(format!("{n} archivo(s) listos para pegar")));
                                    }
                                }
                            } else if let Some(txt) = read_clipboard_text() {
                                if !txt.is_empty() && txt != last_clip_text {
                                    last_clip_text = txt.clone();
                                    let _ = tunnel.send_packet(&DataPacket::Control(ControlMessage::ClipboardText { text: txt })).await;
                                }
                            }
                        }
                    }
                    Some(cmd) = drag_rx.recv() => {
                        match cmd {
                            DragOut::Left => {
                                drag_active = true;
                                drag_paths = None;
                                drag_drop = None;
                                let _ = tunnel
                                    .send_packet(&DataPacket::Control(ControlMessage::SessionAction {
                                        action: agentdesk_protocol::DRAG_OUT_ACTION.into(),
                                        target_user: None,
                                        delay_secs: None,
                                    }))
                                    .await;
                                let _ = ev_tx.send(TunnelEvent::FileAck("Soltá sobre una carpeta o el escritorio para copiar ahí".into()));
                            }
                            DragOut::Dropped(dest) => {
                                if drag_active {
                                    drag_drop = Some((dest, Instant::now()));
                                }
                            }
                        }
                        if let (true, Some(paths), Some((dest, _))) = (drag_active, &drag_paths, &drag_drop) {
                            let (to, msg) = drag_out_outcome(paths, dest);
                            if let Some(to) = to {
                                fs.pull(Uuid::new_v4(), paths.clone(), to, agentdesk_protocol::FsConflict::KeepBoth);
                            }
                            let _ = ev_tx.send(TunnelEvent::FileAck(msg));
                            drag_active = false;
                        }
                    }
                    Some(cmd) = fs_cmd_rx.recv() => {
                        match cmd {
                            FsCmd::Request(op) => {
                                fs.request(op);
                            }
                            FsCmd::Push { job, paths, dest, conflict } => fs.push(job, paths, dest, conflict),
                            FsCmd::Pull { job, paths, local_dest, conflict } => fs.pull(job, paths, local_dest, conflict),
                            FsCmd::Cancel(job) => fs.cancel(job),
                            FsCmd::LegacyPush(paths) => {
                                let _ = file_tx_legacy.send((paths, FileDropTarget::Desktop));
                            }
                        }
                    }
                    Some(ev) = fs_ev.recv() => {
                        if let FsEvent::Finished { incoming: true, ok: true, dest: agentdesk_protocol::FsDest::Clipboard, top_level, .. } = &ev {
                            let _ = write_clipboard_files(top_level);
                            last_clip_seq = clipboard_sequence_number();
                        }
                        let _ = ev_tx.send(TunnelEvent::Fs(ev));
                    }
                    p2p_res = async {
                        match p2p_ep_rx.as_mut() {
                            Some(rx) => rx.await,
                            None => std::future::pending().await,
                        }
                    } => {
                        p2p_ep_rx = None;
                        // A failed P2P attempt drops the sender. Matching `Some(..)` used to leave the
                        // receiver in place, the next loop polled it again and tokio panicked ("called
                        // after complete"), killing the whole session task: frozen image, no input.
                        let Ok((sock, eps)) = p2p_res else { continue };
                        p2p_sock = Some(sock);
                        let _ = tunnel
                            .send_packet(&DataPacket::Control(ControlMessage::P2pOffer {
                                session_nonce,
                                p2p_key,
                                endpoints: eps,
                            }))
                            .await;
                    }
                    p2p_res = async {
                        match p2p_ch_rx.as_mut() {
                            Some(rx) => rx.await,
                            None => std::future::pending().await,
                        }
                    } => {
                        p2p_ch_rx = None;
                        // A failed P2P attempt drops the sender. Matching `Some(..)` used to leave the
                        // receiver in place, the next loop polled it again and tokio panicked ("called
                        // after complete"), killing the whole session task: frozen image, no input.
                        let Ok(mut ch) = p2p_res else { continue };
                        ch.set_traffic(traffic_bg.clone());
                        let peer_label = format!("⚡ P2P Directo ({})", ch.peer_addr().ip());
                        udp_ch = Some(ch);
                        p2p_loss.reset(video_breaks.load(std::sync::atomic::Ordering::Relaxed));
                        tel_transport.store(true, std::sync::atomic::Ordering::Relaxed);
                        agentdesk_protocol::telemetry::tlog("viewer", format!("transport: P2P UDP {peer_label}"));
                        let _ = ev_tx.send(TunnelEvent::TransportMode(true, peer_label));
                        let _ = tunnel
                            .send_packet(&DataPacket::Control(ControlMessage::RequestKeyframe))
                            .await;
                    }
                    udp_recv = async {
                        match udp_ch.as_ref() {
                            Some(ch) => ch.socket().recv_from(&mut udp_buf).await.ok(),
                            None => std::future::pending().await,
                        }
                    } => {
                        if let Some((n, _)) = udp_recv {
                            if let Some(pkt) = udp_ch.as_mut().and_then(|c| c.try_feed_datagram(&udp_buf[..n])) {
                                match pkt {
                                    DataPacket::VideoFrame(vf) => {
                                        if vf.seq > last_vf_seq + 1
                                            && last_vf_seq > 0
                                            && last_kf_req.elapsed() > Duration::from_millis(400)
                                        {
                                            last_kf_req = Instant::now();
                                            let _ = tunnel
                                                .send_packet(&DataPacket::Control(ControlMessage::RequestKeyframe))
                                                .await;
                                        }
                                        last_vf_seq = last_vf_seq.max(vf.seq);
                                        if dec_tx.try_send(vf).is_err() {
                                    local_drop = true;
                                    tel_queue_drops.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                }
                                    }
                                    DataPacket::Audio(ap) if is_voice_packet(&ap) => {
                                        voice_player.push(ap);
                                    }
                                    DataPacket::Audio(ap) => {
                                        audio_player
                                            .set_muted(audio_mute_bg.load(std::sync::atomic::Ordering::Relaxed));
                                        audio_player.push(ap);
                                    }
                                    DataPacket::Control(ControlMessage::CursorUpdate { x_norm, y_norm, visible, shape }) => {
                                        let _ = ev_tx.send(TunnelEvent::Cursor(x_norm, y_norm, visible, shape));
                                    }
                                    DataPacket::Control(ControlMessage::VideoCodecActive { codec_name, hardware }) => {
                                        let _ = ev_tx.send(TunnelEvent::VideoCodecActive(codec_name, hardware));
                                    }
                                    DataPacket::Control(ControlMessage::Pong { ts_ms }) => {
                                        let rtt_v = now_ms().saturating_sub(ts_ms);
                                tel_rtt_ms.store(rtt_v, std::sync::atomic::Ordering::Relaxed);
                                let _ = ev_tx.send(TunnelEvent::Rtt(rtt_v));
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                    _ = ka_interval.tick() => {
                        if let Some(ch) = udp_ch.as_mut().filter(|ch| !ch.is_retiring()) {
                            let breaks = video_breaks.load(std::sync::atomic::Ordering::Relaxed);
                            if std::mem::take(&mut local_drop) {
                                p2p_loss.reset(breaks);
                            } else if p2p_loss.tick(breaks) {
                                ch.retire();
                                tel_transport.store(false, std::sync::atomic::Ordering::Relaxed);
                                agentdesk_protocol::telemetry::tlog("viewer", "P2P UDP keeps losing video; back to relay");
                                let _ = ev_tx.send(TunnelEvent::TransportMode(false, "☁ Relay WSS".into()));
                                let _ = tunnel
                                    .send_packet(&DataPacket::Control(ControlMessage::SessionAction {
                                        action: agentdesk_protocol::P2P_STOP_ACTION.into(),
                                        target_user: None,
                                        delay_secs: None,
                                    }))
                                    .await;
                            }
                        }
                        if let Some(ch) = udp_ch.as_mut() {
                            ch.maybe_send_keepalive().await;
                            if !ch.is_alive() {
                                udp_ch = None;
                                tel_transport.store(false, std::sync::atomic::Ordering::Relaxed);
                            let _ = ev_tx.send(TunnelEvent::TransportMode(false, "☁ Relay WSS".into()));
                                let _ = tunnel
                                    .send_packet(&DataPacket::Control(ControlMessage::RequestKeyframe))
                                    .await;
                            }
                        }
                    }
                    _ = ping_interval.tick() => {
                        let ts = now_ms();
                        let _ = send_adaptive_packet(&mut tunnel, &mut udp_ch, &DataPacket::Control(ControlMessage::Ping { ts_ms: ts })).await;
                        if tick_n % 5 == 0 {
                            let _ = tunnel.send_packet(&DataPacket::Control(ControlMessage::RequestHardwareResources)).await;
                        }
                        tick_n = tick_n.wrapping_add(1);
                    }
                    incoming = tunnel.recv_packet() => {
                        match incoming {
                            Ok(DataPacket::VideoFrame(vf)) => {
                                // El host ya manda por el relay: el canal retirado no hace falta.
                                if udp_ch.as_ref().is_some_and(|ch| ch.is_retiring()) {
                                    udp_ch = None;
                                    let _ = tunnel
                                        .send_packet(&DataPacket::Control(ControlMessage::RequestKeyframe))
                                        .await;
                                }
                                last_vf_seq = last_vf_seq.max(vf.seq);
                                if dec_tx.try_send(vf).is_err() {
                                    tel_queue_drops.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                }
                            }
                            Ok(DataPacket::Audio(ap)) if is_voice_packet(&ap) => {
                                voice_player.push(ap);
                            }
                            Ok(DataPacket::Audio(ap)) => {
                                audio_player
                                    .set_muted(audio_mute_bg.load(std::sync::atomic::Ordering::Relaxed));
                                audio_player.push(ap);
                            }
                            Ok(DataPacket::Control(ControlMessage::WhiteboardClear)) => {
                                let _ = ev_tx.send(TunnelEvent::WhiteboardCleared);
                            }
                            Ok(DataPacket::Control(ControlMessage::CursorUpdate { x_norm, y_norm, visible, shape })) => {
                                let _ = ev_tx.send(TunnelEvent::Cursor(x_norm, y_norm, visible, shape));
                            }
                            Ok(DataPacket::Control(ControlMessage::VideoCodecActive { codec_name, hardware })) => {
                                let _ = ev_tx.send(TunnelEvent::VideoCodecActive(codec_name, hardware));
                            }
                            Ok(DataPacket::Control(ControlMessage::PrinterList { printers })) => {
                                let _ = ev_tx.send(TunnelEvent::Printers(printers));
                            }
                            Ok(DataPacket::Control(ControlMessage::RemotePrintResult { ok, message, .. })) => {
                                let _ = ev_tx.send(TunnelEvent::PrintResult(ok, message));
                            }
                            Ok(DataPacket::Control(ControlMessage::P2pOffer { session_nonce: h_nonce, endpoints, .. })) => {
                                if h_nonce == session_nonce {
                                    if let Some(sock) = p2p_sock.take() {
                                        p2p_ch_rx = Some(spawn_p2p_punch(sock, session_nonce, p2p_key, endpoints, false));
                                    }
                                }
                            }
                            Ok(DataPacket::Control(ControlMessage::Pong { ts_ms })) => {
                                let rtt_v = now_ms().saturating_sub(ts_ms);
                                tel_rtt_ms.store(rtt_v, std::sync::atomic::Ordering::Relaxed);
                                let _ = ev_tx.send(TunnelEvent::Rtt(rtt_v));
                            }
                            Ok(DataPacket::Control(ControlMessage::Chat { sender, text })) => {
                                let _ = ev_tx.send(TunnelEvent::Chat(sender, text));
                            }
                            Ok(DataPacket::Control(ControlMessage::MonitorList { monitors, active_index })) => {
                                let _ = ev_tx.send(TunnelEvent::Monitors { monitors, active_index });
                            }
                            Ok(DataPacket::Control(ControlMessage::DragSelection { paths })) => {
                                if drag_active {
                                    if let Some((dest, _)) = &drag_drop {
                                        let (to, msg) = drag_out_outcome(&paths, dest);
                                        if let Some(to) = to {
                                            fs.pull(Uuid::new_v4(), paths, to, agentdesk_protocol::FsConflict::KeepBoth);
                                        }
                                        let _ = ev_tx.send(TunnelEvent::FileAck(msg));
                                        drag_active = false;
                                    } else {
                                        drag_paths = Some(paths);
                                    }
                                }
                            }
                            Ok(DataPacket::Control(ControlMessage::ClipboardText { text })) => {
                                write_clipboard_text(&text);
                                last_clip_text = text.clone();
                                last_clip_seq = clipboard_sequence_number();
                                let _ = ev_tx.send(TunnelEvent::Clipboard(text));
                            }
                            Ok(DataPacket::Control(ControlMessage::FileOfferEx { transfer_id, filename, size_bytes, sha256, target })) => {
                                if size_bytes <= 64 * 1024 * 1024 && incoming_uploads.len() < 8 {
                                    incoming_uploads.insert(transfer_id, (filename, sha256, target, Vec::with_capacity((size_bytes as usize).min(1 << 20))));
                                }
                            }
                            Ok(DataPacket::Control(ControlMessage::FileChunk { transfer_id, data, eof, .. })) => {
                                if let Some(up) = incoming_uploads.get_mut(&transfer_id) {
                                    if up.3.len() + data.len() <= 64 * 1024 * 1024 { up.3.extend_from_slice(&data); }
                                    if eof {
                                        let (fname, exp_sha, target, bytes) = incoming_uploads.remove(&transfer_id).unwrap();
                                        if verify_sha256_hex(&exp_sha, &bytes) {
                                            if let Ok(dest) = store_received_file_for_target(target, transfer_id, &fname, &bytes) {
                                                if target == FileDropTarget::Clipboard {
                                                    let _ = write_clipboard_files(&[dest]);
                                                    last_clip_seq = clipboard_sequence_number();
                                                    let _ = ev_tx.send(TunnelEvent::Clipboard(format!("Archivo remoto copiado: {fname}")));
                                                } else if target == FileDropTarget::RemotePrint {
                                                    let res = print_file_to_printer(&dest, None);
                                                    match res {
                                                        Ok(m) => {
                                                            let _ = ev_tx.send(TunnelEvent::PrintResult(true, m));
                                                        }
                                                        Err(e) => {
                                                            let _ = ev_tx.send(TunnelEvent::PrintResult(false, e));
                                                        }
                                                    }
                                                } else {
                                                    // 0.3.3: siempre avisar qué dejó el equipo remoto y dónde.
                                                    let _ = ev_tx.send(TunnelEvent::FileAck(format!("⬇ El equipo remoto envió {fname}: guardado en {}", dest.display())));
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            Ok(DataPacket::Control(ControlMessage::FileAck { ok, message, .. })) => {
                                let prefix = if ok { "✓ " } else { "✗ " };
                                let _ = ev_tx.send(TunnelEvent::FileAck(format!("{prefix}{message}")));
                            }
                            Ok(DataPacket::Control(ControlMessage::HardwareResourcesSnapshot { resources_json })) => {
                                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&resources_json) {
                                    let _ = ev_tx.send(TunnelEvent::Resources(v));
                                }
                            }
                            Ok(DataPacket::Control(ControlMessage::RebootPending { delay_secs, reason })) => {
                                let _ = ev_tx.send(TunnelEvent::RebootPending(delay_secs, reason));
                            }
                            Ok(DataPacket::Control(m)) if FsEngine::is_fs_message(&m) => {
                                fs.handle(m);
                            }
                            Ok(DataPacket::Control(ControlMessage::SessionAction { action, .. })) if action == agentdesk_protocol::AUDIO_OPUS_ACTION => {
                                voice_codec.set_opus(true);
                            }
                            Ok(DataPacket::Control(ControlMessage::SessionAction { action, .. })) if action.starts_with("switch-") => {
                                let _ = ev_tx.send(TunnelEvent::Switch(action));
                            }
                            Ok(DataPacket::Control(ControlMessage::SessionAction { action, target_user, .. })) if action.starts_with("winlogon-") => {
                                let _ = ev_tx.send(TunnelEvent::Logon(action, target_user.unwrap_or_default()));
                            }
                            Ok(DataPacket::Control(ControlMessage::SessionAction { action, .. })) if action.starts_with("record-") => {
                                let _ = ev_tx.send(TunnelEvent::RecordAnswer(action));
                            }
                            Ok(DataPacket::Control(ControlMessage::Terminate { reason })) => {
                                let _ = ev_tx.send(TunnelEvent::Terminated(reason));
                                break;
                            }
                            Err(_) => {
                                let _ = ev_tx.send(TunnelEvent::Ended("Conexión cerrada".into()));
                                break;
                            }
                            _ => {}
                        }
                    }
                    // Último: los bloques de archivo usan solo el hueco que dejan video y entrada.
                    Some(fs_pkt) = fs_out.recv() => {
                        if tunnel.send_packet(&fs_pkt).await.is_err() {
                            let _ = ev_tx.send(TunnelEvent::Ended("Conexión cerrada".into()));
                            break;
                        }
                    }
                }
            }
            let _ = voice_stop_tx.send(true);
            let _ = tunnel.close().await;
        });

        let chat_input = cx.new(|cx| {
            gpui_kit::component::input::InputState::new(window, cx)
                .placeholder("Escribí un mensaje al equipo remoto…")
        });
        let file_path_input = cx.new(|cx| {
            gpui_kit::component::input::InputState::new(window, cx)
                .placeholder(r"C:\ruta\archivo.zip")
        });
        let print_file_input = cx.new(|cx| {
            gpui_kit::component::input::InputState::new(window, cx)
                .placeholder(r"C:\ruta\documento.pdf")
        });
        let focus_handle = cx.focus_handle();

        // El bucle de eventos lo corre la ventana de pestañas que muestra esta sesión
        // (session_tabs.rs), así la sesión puede pasar de una ventana a otra.

        let initial_side = match launch.initial_panel.as_deref() {
            Some("resources") => SidePanel::Resources,
            Some("chat") => SidePanel::Chat,
            Some("files") => SidePanel::Files,
            Some("print") => SidePanel::Print,
            _ => SidePanel::None,
        };
        let initial_users = launch.initial_panel.as_deref() == Some("users");
        let local_printers = enumerate_printers();

        let initial_codec_pref = if agentdesk_capture::supports_h264_decode() {
            VideoCodecPreference::Auto
        } else {
            VideoCodecPreference::HybridTiles
        };
        let mut s = Self {
            session_id: launch.session_id,
            closed: false,
            label: launch.label.into(),
            os_name: launch.os_name,
            allow_control: launch.allow_control,
            kb: {
                let mut kb = remote_keys::RemoteKeyboard::new(cfg!(target_os = "macos"));
                kb.swap_ctrl_cmd = SWAP_CTRL_CMD.load(std::sync::atomic::Ordering::Relaxed);
                kb
            },
            kb_active: false,
            layout_sent: None,
            layout_checked: Instant::now(),
            layout_sent_at: Instant::now(),
            server_url: launch.server_url,
            auth_token: launch.auth_token,
            device_id: launch.device_id,
            target: launch.target,
            client: launch.client,
            reverse: launch.reverse,
            switch_ready: false,
            logon: logon::Logon::default(),
            switched: None,
            switched_flag,
            switch_request: None,
            raise_window: false,
            dark: launch.dark,
            services_loading: false,
            services: Vec::new(),
            services_status: String::new(),
            services_needs_pw: false,
            services_busy: false,
            add_svc: None,
            out_tx,
            file_tx,
            fs_cmd_tx,
            drag_tx,
            drag_watch: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            fs_ready: None,
            fs_book: TransferBook::default(),
            files_win: None,
            files_view: None,
            rx: ev_rx,
            on_ended: launch.on_ended,
            current_frame: None,
            frame_dims: (1280, 720),
            frame_count: 0,
            fps_window_start: Instant::now(),
            fps: 0.0,
            kbps: 0.0,
            traffic,
            rtt_ms: 0,
            jpeg_quality: 66,
            max_fps: 25,
            quality_preset: 0,
            transport_p2p: false,
            transport_label: "☁ Relay WSS".into(),
            remote_cursor: None,
            last_mouse_sent: Instant::now() - Duration::from_secs(1),
            pending_mouse: None,
            monitors: Vec::new(),
            active_monitor: 0,
            audio_enabled: true,
            audio_mute_flag,
            mic_on: false,
            mic_flag,
            codec_pref: initial_codec_pref,
            active_codec_label: if initial_codec_pref == VideoCodecPreference::HybridTiles {
                "Tiles".into()
            } else {
                "Auto".into()
            },
            active_codec_hw: false,
            last_bgra_frame: None,
            frame_seq: 0,
            whiteboard_active: false,
            wb_tool: WhiteboardTool::Pen,
            wb_color: 0xEF44_44FF,
            wb_thickness: 3.5,
            wb_strokes: Vec::new(),
            wb_drawing: None,
            wb_next_id: 1,
            local_printers,
            local_printer_idx: 0,
            remote_printers: Vec::new(),
            remote_printer_idx: 0,
            print_file_input,
            print_status: String::new(),
            hw_resources: None,
            side_panel: initial_side,
            confirm_reboot: false,
            users_popup: initial_users,
            copilot: None,
            ai_summary_open: false,
            ai_summary_busy: false,
            ai_summary_text: String::new(),
            chat_log: Vec::new(),
            chat_unread: 0,
            chat_attention_until: None,
            bar_hide_armed: false,
            chat_input,
            file_path_input,
            file_status: String::new(),
            status_line: "Negociando túnel E2EE Noise_XX…".into(),
            viewport_bounds: Rc::new(Cell::new(Bounds::default())),
            focus_handle,
            last_mouse_norm: (0.0, 0.0),
            manual_disconnect: false,
            terminate_sent: false,
            notified_end: false,
            remote_hung_up: false,
            opened_at: Instant::now(),
            last_rx_at: None,
            lag_shown_secs: 0,
            close_file_browser: false,
            ui: ToolbarUi::new(launch.allow_control),
            rec: RecState::Off,
            rec_tap,
            ev_tx_ui,
        };
        if s.resolved_device_id().is_some() && s.auth_token.is_some() && s.client.is_some() {
            s.load_services(cx);
        }
        s.load_logon(cx);
        s
    }

    fn resolved_device_id(&self) -> Option<(Uuid, String)> {
        let did = self.device_id?;
        let name = self
            .target
            .as_ref()
            .map(|t| t.display_name().to_string())
            .unwrap_or_else(|| self.label.to_string());
        Some((did, name))
    }

    fn load_services(&mut self, cx: &mut Context<Self>) {
        let Some((did, _)) = self.resolved_device_id() else { return };
        let Some(tok) = self.auth_token.clone().filter(|t| !t.is_empty()) else { return };
        if !self.server_url.starts_with("http") {
            return;
        }
        self.services_loading = true;
        let base = self.server_url.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { crate::service_proxy::fetch_device_services_blocking(&base, &tok, did) })
                .await;
            this.update(cx, |this, cx| {
                this.services_loading = false;
                match res {
                    Ok(list) => {
                        this.services = list;
                    }
                    Err(e) => {
                        this.services_status = format!("No se pudieron cargar los servicios: {e}");
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn toggle_whiteboard(&mut self) {
        self.whiteboard_active = !self.whiteboard_active;
        self.send_control(ControlMessage::WhiteboardToggle {
            active: self.whiteboard_active || !self.wb_strokes.is_empty(),
        });
    }

    /// Abre el popup «Nuevo servicio» (el formulario se crea la primera vez).
    fn open_add_service(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.add_svc.is_none() {
            self.add_svc = Some(crate::session_info::AddServiceForm::new(window, cx));
        }
        if let Some(f) = self.add_svc.as_mut() {
            f.status.clear();
            f.busy = false;
        }
        self.ui.pop = Some("svcadd");
    }

    fn save_added_service(&mut self, cx: &mut Context<Self>) {
        let Some((did, host)) = self.resolved_device_id() else { return };
        let Some(form) = self.add_svc.as_mut() else { return };
        if form.busy {
            return;
        }
        form.busy = true;
        form.status.clear();
        let target = crate::service_proxy::ServicePopupTarget::Device { device_id: did, hostname: host, online: true };
        let task = crate::session_info::save_new_service(
            &target,
            self.client.clone(),
            self.server_url.clone(),
            self.auth_token.clone().unwrap_or_default(),
            self.add_svc.as_ref().unwrap(),
            cx,
        );
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok(svc) => {
                        this.add_svc = None;
                        this.ui.pop = None;
                        this.services.push(svc.clone());
                        this.launch_proxy_service(svc, cx);
                    }
                    Err(e) => {
                        if let Some(f) = this.add_svc.as_mut() {
                            f.busy = false;
                            f.status = e;
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Popup de Info: todo lo que antes ensuciaba la barra.
    fn render_info_card(&mut self, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        use crate::session_info::{fmt_bytes, fmt_elapsed, quality, spaced_code, InfoRow, InfoStat};
        use gpui_kit::assets::IconName;
        let (rx, tx) = self.traffic.totals();
        let dev = crate::session_info::device_details(&self.client, self.device_id, cx);
        let code = dev
            .as_ref()
            .map(|d| d.public_code.clone())
            .filter(|c| !c.is_empty())
            .or_else(|| match &self.target {
                Some(ReconnectTarget::Direct { connection_id, .. }) => Some(connection_id.clone()),
                _ => None,
            })
            .map(|c| spaced_code(&c))
            .unwrap_or_default();
        let lan = dev.as_ref().map(|d| d.lan_ips.join(", ")).unwrap_or_default();
        let (q_col, q_name) = quality(self.rtt_ms, p);
        let route = if self.transport_p2p { "P2P directo" } else { "Relay" };
        let transport = self.transport_label.trim_start_matches(|c: char| !c.is_alphanumeric()).to_string();
        let monitor = if self.monitors.len() > 1 {
            format!("{}×{} · monitor {} de {}", self.frame_dims.0, self.frame_dims.1, self.active_monitor + 1, self.monitors.len())
        } else {
            format!("{}×{}", self.frame_dims.0, self.frame_dims.1)
        };
        let equipo = match &dev {
            Some(d) if !d.agent_version.is_empty() => format!("{} · agente {}", d.os, d.agent_version),
            Some(d) => d.os.clone(),
            None => self.os_name.clone(),
        };
        let rows = vec![
            InfoRow::copy(IconName::Hash, "ID", code),
            InfoRow::copy(IconName::Network, "IP LAN", lan),
            InfoRow::new(IconName::ArrowUpDown, "Tráfico", format!("↓ {} · ↑ {}", fmt_bytes(rx), fmt_bytes(tx))),
            InfoRow::new(
                IconName::Zap,
                "Ahora",
                format!("{:.0} KB/s · {:.0} fps · {}", self.kbps, self.fps, self.active_codec_label),
            ),
            InfoRow::new(
                IconName::ShieldCheck,
                "Ruta",
                if transport.is_empty() || transport.contains(route) {
                    format!("{route} · cifrado E2EE")
                } else {
                    format!("{route} · {transport} · cifrado E2EE")
                },
            ),
            InfoRow::new(IconName::Monitor, "Pantalla", monitor),
            InfoRow::new(IconName::Cpu, "Equipo", equipo),
        ];
        let stats = vec![
            InfoStat { value: fmt_elapsed(self.opened_at.elapsed()), label: "Conectado", color: None },
            InfoStat { value: fmt_bytes(rx + tx), label: "Consumido", color: None },
            InfoStat {
                value: if self.rtt_ms == 0 { "—".into() } else { format!("{} ms", self.rtt_ms) },
                label: "Latencia",
                color: Some(q_col),
            },
        ];
        crate::session_info::info_card(
            self.label.clone(),
            Some((q_col, q_name)),
            stats,
            rows,
            p,
            Box::new(cx.listener(|this, _, _, cx| {
                this.ui.pop = None;
                cx.notify();
            })),
        )
    }

    fn launch_proxy_service(&mut self, svc: crate::service_proxy::ServiceItem, cx: &mut Context<Self>) {
        let Some((did, host)) = self.resolved_device_id() else { return };
        let Some(client_weak) = self.client.clone() else { return };
        self.services_busy = true;
        self.services_needs_pw = false;
        self.services_status = format!("Abriendo {}…", svc.name);
        let item = crate::service_proxy::PendingLaunch {
            service_id: svc.id,
            name: svc.name.clone(),
            scheme: svc.scheme.clone(),
            remote_host: svc.remote_host.clone(),
            remote_port: svc.remote_port,
            path: svc.path.clone(),
        };
        let weak = cx.entity().downgrade();
        let on_done: Box<dyn FnOnce(Result<String, (bool, String)>, &mut App)> = Box::new(move |res, cx| {
            let _ = weak.update(cx, |this, cx| {
                this.services_busy = false;
                match res {
                    Ok(msg) => {
                        this.services_needs_pw = false;
                        this.services_status = msg;
                    }
                    Err((need_pw, msg)) => {
                        this.services_needs_pw = need_pw;
                        this.services_status = msg;
                        // Abierto desde el chip: mostrar el error donde se puede resolver.
                        this.ui.pop = Some("svc");
                    }
                }
                cx.notify();
            });
        });
        cx.spawn(async move |_, cx| {
            let _ = cx.update(|cx| {
                let Some(client) = client_weak.upgrade() else { return };
                client.update(cx, |c, cx| {
                    c.quick_launch_device_service(did, host, item, None, on_done, cx);
                });
            });
        })
        .detach();
        cx.notify();
    }

    // ---------------------------------------------------------------- grabación

    fn toggle_recording(&mut self) {
        match self.rec.clone() {
            RecState::Off => {
                if self.active_codec_label.contains("Tiles") {
                    self.status_line = "La grabación necesita video H.264: poné el códec en Automático".into();
                    return;
                }
                self.send_control(ControlMessage::SessionAction {
                    action: agentdesk_protocol::RECORD_REQUEST_ACTION.into(),
                    target_user: None,
                    delay_secs: None,
                });
                self.rec = RecState::Asking(Instant::now());
                self.status_line = "Grabación: esperando que el usuario del equipo acepte…".into();
            }
            RecState::Asking(_) => {
                self.rec = RecState::Off;
                self.status_line = "Pedido de grabación cancelado".into();
            }
            RecState::On(..) => self.stop_recording(true),
        }
    }

    fn start_recording(&mut self) {
        let path = recording_path(self.label.as_ref());
        let (tx, rx) = std::sync::mpsc::sync_channel::<VideoFrame>(120);
        let ev = self.ev_tx_ui.clone();
        let p = path.clone();
        std::thread::spawn(move || {
            let mut rec = agentdesk_capture::recording::Mp4Recorder::new(&p);
            let mut err = None;
            while let Ok(vf) = rx.recv() {
                if let Err(e) = rec.push(&vf) {
                    err = Some(format!("No se pudo escribir {}: {e}", p.display()));
                    break;
                }
            }
            let res = match (err, rec.finish()) {
                (Some(e), _) => Err(e),
                (None, Ok(sum)) => Ok(sum),
                (None, Err(e)) => Err(format!("No se pudo cerrar {}: {e}", p.display())),
            };
            let _ = ev.send(TunnelEvent::RecordSaved(res));
        });
        *self.rec_tap.lock().unwrap() = Some(tx);
        // El archivo arranca en un cuadro clave.
        self.send_control(ControlMessage::RequestKeyframe);
        agentdesk_protocol::telemetry::tlog_local("viewer", format!("recording started: {}", path.display()));
        self.status_line = format!("● Grabando con permiso del usuario · {}", path.display());
        self.rec = RecState::On(Instant::now(), path);
    }

    /// Cierra el archivo; `tell_host` avisa al equipo remoto (no hace falta si lo cortó él).
    fn stop_recording(&mut self, tell_host: bool) {
        if !matches!(self.rec, RecState::On(..)) {
            return;
        }
        *self.rec_tap.lock().unwrap() = None;
        if tell_host {
            self.send_control(ControlMessage::SessionAction {
                action: agentdesk_protocol::RECORD_STOP_ACTION.into(),
                target_user: None,
                delay_secs: None,
            });
        }
        self.rec = RecState::Off;
        self.status_line = "Guardando la grabación…".into();
    }

    fn on_record_answer(&mut self, action: &str) {
        match (action, self.rec.clone()) {
            (a, RecState::Asking(_)) if a == agentdesk_protocol::RECORD_ALLOW_ACTION => self.start_recording(),
            (a, RecState::Asking(_)) if a == agentdesk_protocol::RECORD_DENY_ACTION => {
                self.rec = RecState::Off;
                self.status_line = "El usuario del equipo no aceptó la grabación".into();
            }
            (a, RecState::On(..)) if a == agentdesk_protocol::RECORD_REVOKE_ACTION => {
                self.stop_recording(false);
                self.status_line = "El usuario del equipo detuvo la grabación. Guardando lo grabado…".into();
            }
            // Aceptó tarde (el técnico ya había cancelado): que el host no quede marcando REC.
            (a, RecState::Off) if a == agentdesk_protocol::RECORD_ALLOW_ACTION => {
                self.send_control(ControlMessage::SessionAction {
                    action: agentdesk_protocol::RECORD_STOP_ACTION.into(),
                    target_user: None,
                    delay_secs: None,
                });
            }
            _ => {}
        }
    }

    fn palette(&self) -> Palette {
        if self.dark { DARK } else { LIGHT }
    }

    /// Antes de soltar un botón: el remoto tiene que estar donde se soltó (fin de un arrastre).
    fn flush_pending_mouse(&mut self) {
        if let Some((nx, ny)) = self.pending_mouse.take() {
            self.last_mouse_norm = (nx, ny);
            self.last_mouse_sent = Instant::now();
            let _ = self.out_tx.send(DataPacket::Input(InputEvent::MouseMoveNorm { x: nx, y: ny }));
        }
    }

    pub(crate) fn drain_events(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.update_keyboard_focus(window);
        if self.allow_control && self.last_mouse_sent.elapsed() >= Duration::from_millis(16) {
            if let Some((nx, ny)) = self.pending_mouse.take() {
                if (nx, ny) != self.last_mouse_norm {
                    self.last_mouse_norm = (nx, ny);
                    self.last_mouse_sent = Instant::now();
                    let _ = self.out_tx.send(DataPacket::Input(InputEvent::MouseMoveNorm { x: nx, y: ny }));
                }
            }
        }
        if std::mem::take(&mut self.raise_window) {
            window.activate_window();
        }
        let mut latest_frame: Option<(u32, u32, Vec<u8>, f32)> = None;
        let mut changed = false;

        while let Ok(ev) = self.rx.try_recv() {
            changed = true;
            if !matches!(ev, TunnelEvent::Stage(_) | TunnelEvent::Ended(_) | TunnelEvent::Terminated(_)) {
                self.last_rx_at = Some(Instant::now());
            }
            match ev {
                TunnelEvent::Frame { width, height, bgra, kbps } => {
                    latest_frame = Some((width, height, bgra, kbps));
                    self.frame_count += 1;
                    let secs = self.fps_window_start.elapsed().as_secs_f32();
                    if secs >= 1.0 {
                        self.fps = self.frame_count as f32 / secs;
                        self.frame_count = 0;
                        self.fps_window_start = Instant::now();
                    }
                }
                TunnelEvent::Rtt(ms) => {
                    self.rtt_ms = ms;
                }
                TunnelEvent::Chat(sender, text) => {
                    // Host-side notices (e.g. Windows blocking injected input) come as chat from
                    // "AgentDesk": surface them as a toast too, the chat panel is usually closed.
                    if sender == "AgentDesk" {
                        self.status_line = text.clone();
                        self.ui.last_activity = Instant::now();
                    } else {
                        // Mensaje del usuario remoto: mostrar la barra, el aviso y
                        // el badge; si la ventana no está al frente, hacerla titilar.
                        if self.side_panel != SidePanel::Chat {
                            self.chat_unread += 1;
                        }
                        let preview: String = text.chars().take(90).collect();
                        self.status_line = format!("💬 {sender}: {preview}");
                        self.ui.last_activity = Instant::now();
                        self.chat_attention_until = Some(Instant::now() + Duration::from_secs(10));
                        if !window.is_window_active() {
                            flash_window(window);
                        }
                    }
                    self.chat_log.push(format!("{sender}: {text}"));
                }
                TunnelEvent::Monitors { monitors, active_index } => {
                    self.monitors = monitors;
                    self.active_monitor = active_index;
                }
                TunnelEvent::Clipboard(txt) => {
                    self.status_line = format!("Portapapeles recibido ({} chars)", txt.len());
                }
                TunnelEvent::Fs(ev) => {
                    if matches!(ev, FsEvent::Hello(_)) {
                        self.fs_ready = Some(true);
                    }
                    self.fs_book.apply(&ev);
                    if let Some(view) = self.files_view.as_ref().and_then(|w| w.upgrade()) {
                        view.update(cx, |b, cx| b.on_fs_event(&ev, cx));
                    }
                }
                TunnelEvent::FileAck(msg) => {
                    self.file_status = msg.clone();
                    self.status_line = msg;
                }
                TunnelEvent::Resources(hw) => {
                    self.hw_resources = Some(hw);
                }
                TunnelEvent::RebootPending(delay, reason) => {
                    self.status_line = format!("Reinicio remoto en {delay}s: {reason}");
                    if !self.notified_end {
                        self.notified_end = true;
                        let _ = self.on_ended.send(ViewerEndedNotice {
                            reason: format!("Reinicio remoto ({delay}s)"),
                            reboot_pending: true,
                            target: self.target.clone(),
                        });
                    }
                }
                TunnelEvent::TransportMode(is_p2p, label) => {
                    self.transport_p2p = is_p2p;
                    self.transport_label = label;
                }
                TunnelEvent::Cursor(x, y, visible, shape) => {
                    self.remote_cursor = Some((x, y, visible, shape));
                }
                TunnelEvent::RecordAnswer(action) => self.on_record_answer(&action),
                TunnelEvent::Logon(action, json) => self.on_logon_message(&action, &json, cx),
                TunnelEvent::Switch(action) => match (action.as_str(), self.switched.as_mut()) {
                    (agentdesk_protocol::SWITCH_READY_ACTION, _) => self.switch_ready = true,
                    (agentdesk_protocol::SWITCH_OK_ACTION, Some(sw)) => {
                        sw.opened = true;
                        // Que el otro equipo vea el escritorio y no este cartel.
                        if window.is_fullscreen() {
                            window.toggle_fullscreen();
                        }
                        window.minimize_window();
                    }
                    (agentdesk_protocol::SWITCH_FAIL_ACTION, Some(_)) => self.switch_request = Some(SwitchRequest::Failed),
                    _ => {}
                },
                TunnelEvent::RecordSaved(res) => {
                    self.status_line = match res {
                        Ok(sum) if sum.files.is_empty() => {
                            "La grabación no guardó nada (no llegó ningún cuadro H.264)".into()
                        }
                        Ok(sum) => {
                            let secs = sum.duration_ms / 1000;
                            let first = sum.files[0].display();
                            let more = if sum.files.len() > 1 { format!(" y {} parte(s) más", sum.files.len() - 1) } else { String::new() };
                            format!("Grabación guardada ({}:{:02}): {first}{more}", secs / 60, secs % 60)
                        }
                        Err(e) => e,
                    };
                }
                TunnelEvent::VideoCodecActive(codec_name, hardware) => {
                    self.active_codec_label = codec_name;
                    self.active_codec_hw = hardware;
                }
                TunnelEvent::Printers(printers) => {
                    self.remote_printers = printers;
                    if self.remote_printer_idx >= self.remote_printers.len() {
                        self.remote_printer_idx = 0;
                    }
                }
                TunnelEvent::PrintResult(ok, message) => {
                    let prefix = if ok { "✓ " } else { "✗ " };
                    self.print_status = format!("{prefix}{message}");
                    self.status_line = self.print_status.clone();
                }
                TunnelEvent::WhiteboardCleared => {
                    self.wb_strokes.clear();
                    self.wb_drawing = None;
                }
                TunnelEvent::Stage(text) => {
                    if self.status_line.starts_with("Negociando") {
                        self.status_line = text;
                        changed = true;
                    }
                }
                TunnelEvent::Ended(reason) => {
                    self.stop_recording(false);
                    self.status_line = format!("Sesión finalizada: {reason}");
                    if !self.manual_disconnect && !self.notified_end {
                        self.notified_end = true;
                        self.log_cut(&reason);
                        let _ = self.on_ended.send(ViewerEndedNotice {
                            reason,
                            reboot_pending: false,
                            target: self.target.clone(),
                        });
                    }
                }
                TunnelEvent::Terminated(reason) => {
                    self.stop_recording(false);
                    self.status_line = format!("Sesión finalizada: {reason}");
                    if !self.manual_disconnect && !self.notified_end {
                        self.notified_end = true;
                        self.remote_hung_up = true;
                        self.log_cut(&format!("closed by the remote device ({reason})"));
                        let _ = self.on_ended.send(ViewerEndedNotice { reason, reboot_pending: false, target: None });
                    }
                }
            }
        }

        if let RecState::Asking(since) = self.rec {
            if since.elapsed() >= REC_ASK_TIMEOUT {
                self.rec = RecState::Off;
                self.status_line = "El equipo remoto no respondió al pedido de grabación (puede tener una versión sin grabación)".into();
                changed = true;
            }
        }

        if let Some((w, h, bgra, kbps)) = latest_frame {
            self.kbps = kbps;
            self.frame_dims = (w, h);
            self.last_bgra_frame = Some((w, h, bgra.clone()));
            self.frame_seq = self.frame_seq.wrapping_add(1);
            if self.status_line.starts_with("Negociando") {
                // Sin cartel "Sesión E2EE activa": la imagen ya lo dice.
                self.status_line.clear();
            }
            if let Some(buf) = image::RgbaImage::from_raw(w, h, bgra) {
                let next_img = Arc::new(RenderImage::new(vec![image::Frame::new(buf)]));
                if let Some(old) = self.current_frame.replace(next_img) {
                    let _ = window.drop_image(old);
                }
            }
        }

        // Vigía: el visor manda un ping cada 2 s y el equipo contesta. Si ya hubo contacto y
        // pasan STALL_SECS sin nada (ni imagen ni pong), la conexión quedó colgada (p. ej. el
        // servicio pasó la sesión a otra instancia): se marca cortada para que se reconecte y
        // la pestaña nueva reemplace a esta en vez de quedar dos.
        if !self.notified_end && !self.manual_disconnect && self.stalled() {
            self.notified_end = true;
            self.status_line = "El equipo dejó de responder: reconectando…".into();
            self.log_cut("sin respuesta");
            let _ = self.on_ended.send(ViewerEndedNotice {
                reason: "el equipo dejó de responder".into(),
                reboot_pending: false,
                target: self.target.clone(),
            });
            changed = true;
        }

        // La pantalla de quien nos controlaba no deja una pestaña muerta al terminar.
        if self.reverse && self.notified_end && !self.closed {
            self.finish_session(false);
            changed = true;
        }

        let lag = self.lag_secs();
        if lag != self.lag_shown_secs {
            self.lag_shown_secs = lag;
            changed = true;
        }

        if changed {
            cx.notify();
        }
    }

    /// Segundos sin nada del equipo (0 si todavía no hubo contacto o si está al día).
    fn lag_secs(&self) -> u64 {
        match self.last_rx_at {
            Some(t) if !self.closed => {
                let s = t.elapsed().as_secs();
                if s >= LAG_NOTICE_SECS { s } else { 0 }
            }
            _ => 0,
        }
    }

    /// Aviso sobre la última imagen cuando el equipo dejó de responder (tapa cerrada,
    /// suspensión, sin red, reinicio por actualización): antes quedaba la imagen congelada
    /// sin ninguna señal.
    fn render_lag_overlay(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let lag = self.lag_shown_secs;
        let ended = self.notified_end && !self.manual_disconnect;
        if self.current_frame.is_none() || (lag == 0 && !ended) {
            return None;
        }
        let (title, detail) = if self.remote_hung_up {
            (
                "El equipo remoto cerró la sesión".to_string(),
                "No se reconecta sola. Si no la cerró nadie, volvé a conectarte.".to_string(),
            )
        } else if ended || lag >= STALL_SECS {
            (
                "Se cortó la conexión".to_string(),
                if local_pause_recent() {
                    "Esta PC estuvo suspendida y la conexión se perdió. Se reconecta sola en unos segundos.".to_string()
                } else {
                    "Puede ser internet de esta PC, o que el equipo remoto esté suspendido, sin red o reiniciándose (por ejemplo, al actualizarse). Se reconecta sola apenas se pueda."
                        .to_string()
                },
            )
        } else {
            (
                format!("Sin respuesta del equipo hace {lag} s"),
                "La imagen puede estar congelada. Si no vuelve en unos segundos, se reconecta solo.".to_string(),
            )
        };
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x0000_0099))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_2()
                        .max_w(px(420.))
                        .px(px(22.))
                        .py(px(18.))
                        .rounded(px(12.))
                        .bg(rgb(p.panel))
                        .border_1()
                        .border_color(rgb(p.border))
                        .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(p.text)).child(title))
                        .child(div().text_sm().text_center().text_color(rgb(p.muted)).child(detail))
                        .child(
                            div()
                                .id("lag-close")
                                .mt(px(6.))
                                .px(px(14.))
                                .py(px(6.))
                                .rounded(px(8.))
                                .cursor_pointer()
                                .bg(rgb(p.raised))
                                .border_1()
                                .border_color(rgb(p.border))
                                .text_sm()
                                .text_color(rgb(p.text))
                                .child("Cerrar esta sesión")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.finish_session(false);
                                    cx.notify();
                                })),
                        ),
                ),
        )
    }

    /// Deja registrado por qué se cortó: sin esto no se sabe si falló esta PC o la remota.
    fn log_cut(&self, reason: &str) {
        agentdesk_protocol::telemetry::tlog(
            "viewer",
            format!(
                "session {} cut after {} s: {reason}; last contact {} s ago via {}{}",
                self.session_id,
                self.opened_at.elapsed().as_secs(),
                self.last_rx_at.map_or(0, |t| t.elapsed().as_secs()),
                if self.transport_p2p { "P2P" } else { "relay" },
                if local_pause_recent() { "; this PC was suspended" } else { "" },
            ),
        );
    }

    /// Hubo contacto con el equipo y después nada por `STALL_SECS`.
    fn stalled(&self) -> bool {
        self.last_rx_at.is_some_and(|t| t.elapsed() >= Duration::from_secs(STALL_SECS))
    }

    /// Abierta pero sin respuesta del equipo: colgada tras el contacto, o sin ningún contacto
    /// después de `NO_CONTACT_SECS`. Una conexión nueva al mismo equipo la reemplaza.
    pub fn is_stale(&self) -> bool {
        match self.last_rx_at {
            Some(_) => self.stalled(),
            None => self.opened_at.elapsed() >= Duration::from_secs(NO_CONTACT_SECS),
        }
    }

    fn send_control(&self, msg: ControlMessage) {
        let _ = self.out_tx.send(DataPacket::Control(msg));
    }

    /// Ends the session exactly once, whatever closed it (hang-up button, the window's X, or
    /// the view being dropped): tells the host and the server, and tells the main window so its
    /// "sesiones abiertas" count goes down. Before this, closing the window left the tunnel
    /// streaming and the session listed as connected.
    /// A qué equipo está conectada esta sesión (para no abrir dos al mismo).
    pub fn target_ref(&self) -> Option<&ReconnectTarget> {
        self.target.as_ref()
    }

    /// Sigue abierta y sin cortarse (las que terminaron se pueden reemplazar).
    pub fn is_active(&self) -> bool {
        !self.closed && !self.notified_end
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// Última imagen recibida (BGRA) y su número de secuencia, para miniaturas.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn last_frame(&self) -> Option<(u64, u32, u32, &[u8])> {
        self.last_bgra_frame.as_ref().map(|(w, h, b)| (self.frame_seq, *w, *h, b.as_slice()))
    }

    pub fn session_id(&self) -> Uuid {
        self.session_id
    }

    pub fn take_switch_request(&mut self) -> Option<SwitchRequest> {
        self.switch_request.take()
    }

    fn send_action(&self, action: &str, payload: Option<String>) {
        self.send_control(ControlMessage::SessionAction { action: action.into(), target_user: payload, delay_secs: None });
    }

    /// Se está invirtiendo: esta sesión queda en pausa detrás del cartel.
    pub fn pause_for_switch(&mut self, cx: &mut Context<Self>) {
        if self.switched.is_some() {
            return;
        }
        let events = self.kb.release_all();
        self.send_inputs(events);
        self.pending_mouse = None;
        self.switched = Some(SwitchedOut { opened: false, prev_control: self.allow_control });
        self.allow_control = false;
        self.switched_flag.store(true, std::sync::atomic::Ordering::Relaxed);
        self.ui.pop = None;
        cx.notify();
    }

    /// Le manda al equipo remoto la conexión hacia esta PC (por el túnel cifrado).
    pub fn send_switch_offer(&self, offer: &agentdesk_protocol::SwitchOffer) {
        if let Ok(json) = serde_json::to_string(offer) {
            self.send_action(agentdesk_protocol::SWITCH_START_ACTION, Some(json));
        }
    }

    /// Terminó la inversión (o no se pudo): esta sesión sigue donde estaba.
    pub fn resume_after_switch(&mut self, notice: &str, cx: &mut Context<Self>) {
        if let Some(sw) = self.switched.take() {
            self.allow_control = sw.prev_control;
            self.raise_window = sw.opened;
            self.switched_flag.store(false, std::sync::atomic::Ordering::Relaxed);
            self.send_action(agentdesk_protocol::SWITCH_END_ACTION, None);
        }
        if !notice.is_empty() {
            self.show_notice(notice.to_string());
        }
        cx.notify();
    }

    /// Cartel de la sesión en pausa: quién está viendo esta PC y cómo volver.
    fn render_switched_overlay(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        use crate::ui::primary_btn;
        use gpui_kit::assets::IconName;
        let sw = self.switched.as_ref()?;
        let (title, detail) = if sw.opened {
            (
                "Conexión invertida".to_string(),
                format!("{} está viendo esta PC. Al volver, se corta su acceso y seguís controlando ese equipo.", self.label),
            )
        } else {
            ("Invirtiendo la conexión…".to_string(), format!("Esperando que {} abra la pantalla de esta PC.", self.label))
        };
        Some(
            div().absolute().inset_0().flex().items_center().justify_center().bg(rgb(0x090B0E)).child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .max_w(px(420.))
                    .px(px(22.))
                    .py(px(18.))
                    .rounded(px(12.))
                    .bg(rgb(p.panel))
                    .border_1()
                    .border_color(rgb(p.border))
                    .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(p.text)).child(title))
                    .child(div().text_sm().text_center().text_color(rgb(p.muted)).child(detail))
                    .child(div().mt(px(6.)).child(
                        primary_btn("switch-back", Some(IconName::ArrowLeftRight), "Volver a controlar", p).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.switch_request = Some(SwitchRequest::Back);
                                cx.notify();
                            },
                        )),
                    )),
            ),
        )
    }

    pub fn label(&self) -> SharedString {
        self.label.clone()
    }

    pub fn os_name(&self) -> &str {
        &self.os_name
    }

    /// Con imagen y sin cortarse.
    pub fn is_live(&self) -> bool {
        self.current_frame.is_some() && !self.notified_end
    }

    pub fn unread_chat(&self) -> usize {
        self.chat_unread
    }

    pub fn palette_pub(&self) -> Palette {
        self.palette()
    }

    pub fn finish_session(&mut self, reboot_arm: bool) {
        if !self.closed {
            let events = self.kb.release_all();
            self.send_inputs(events);
            crate::keyboard_grab::clear_target(self.session_id);
            self.kb_active = false;
        }
        self.closed = true;
        self.manual_disconnect = true;
        self.close_file_browser = true;
        if !self.notified_end {
            self.notified_end = true;
            let _ = self.on_ended.send(ViewerEndedNotice {
                reason: if reboot_arm { "Reinicio solicitado".into() } else { "Cerrada por el usuario".into() },
                reboot_pending: reboot_arm,
                // No reconnect prompt for a session the user closed on purpose.
                target: if reboot_arm { self.target.clone() } else { None },
            });
        }
        if self.terminate_sent {
            return;
        }
        self.terminate_sent = true;
        self.send_control(ControlMessage::Terminate {
            reason: if reboot_arm {
                "reboot requested".into()
            } else {
                "closed by user".into()
            },
        });
        if let Some(tok) = self.auth_token.clone() {
            let url = format!(
                "{}/api/v1/sessions/{}/terminate",
                self.server_url.trim_end_matches('/'),
                self.session_id
            );
            runtime().spawn(async move {
                let _ = reqwest::Client::new()
                    .post(url)
                    .bearer_auth(tok)
                    .timeout(Duration::from_secs(5))
                    .send()
                    .await;
            });
        }
    }

    fn terminate_and_close(&mut self, reboot_arm: bool, _window: &mut Window) {
        // La pestaña se cierra sola (y la ventana si era la última).
        self.finish_session(reboot_arm);
    }

    fn send_file(&mut self, cx: &mut Context<Self>) {
        let raw = self.file_path_input.read(cx).value().to_string();
        let path = PathBuf::from(raw.trim().trim_matches('"'));
        match std::fs::read(&path) {
            Ok(bytes) => {
                let transfer_id = Uuid::new_v4();
                let filename = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "archivo.bin".into());
                let sha256 = hex::encode(Sha256::digest(&bytes));
                self.send_control(ControlMessage::FileOffer {
                    transfer_id,
                    filename: filename.clone(),
                    size_bytes: bytes.len() as u64,
                    sha256,
                });
                let chunk_size = 64 * 1024;
                let total = bytes.len();
                if total == 0 {
                    self.send_control(ControlMessage::FileChunk {
                        transfer_id,
                        offset: 0,
                        data: Vec::new(),
                        eof: true,
                    });
                } else {
                    for (i, chunk) in bytes.chunks(chunk_size).enumerate() {
                        let offset = (i * chunk_size) as u64;
                        let eof = (i + 1) * chunk_size >= total;
                        self.send_control(ControlMessage::FileChunk {
                            transfer_id,
                            offset,
                            data: chunk.to_vec(),
                            eof,
                        });
                    }
                }
                self.file_status = format!("Enviando {filename} ({total} bytes)…");
            }
            Err(e) => {
                self.file_status = format!("Error leyendo archivo: {e}");
            }
        }
        cx.notify();
    }

    fn norm_coords(&self, pos: Point<Pixels>) -> (f32, f32) {
        let bounds = self.viewport_bounds.get();
        let bx: f32 = bounds.origin.x.into();
        let by: f32 = bounds.origin.y.into();
        let bw: f32 = bounds.size.width.into();
        let bh: f32 = bounds.size.height.into();
        if bw <= 1.0 || bh <= 1.0 {
            return (0.0, 0.0);
        }
        let fw = self.frame_dims.0.max(1) as f32;
        let fh = self.frame_dims.1.max(1) as f32;
        let scale = (bw / fw).min(bh / fh);
        let dw = fw * scale;
        let dh = fh * scale;
        let ox = bx + (bw - dw) * 0.5;
        let oy = by + (bh - dh) * 0.5;
        let px: f32 = pos.x.into();
        let py: f32 = pos.y.into();
        (
            ((px - ox) / dw).clamp(0.0, 1.0),
            ((py - oy) / dh).clamp(0.0, 1.0),
        )
    }

    /// Mira (en un hilo) si un arrastre empezado en el remoto sale de la ventana del visor, y
    /// dónde se suelta. Solo Windows: el visor no recibe el soltar fuera de su ventana.
    fn start_drag_watch(&self) {
        #[cfg(windows)]
        {
            use std::sync::atomic::Ordering;
            if self.drag_watch.swap(true, Ordering::AcqRel) {
                return;
            }
            let (running, tx, out) = (self.drag_watch.clone(), self.drag_tx.clone(), self.out_tx.clone());
            std::thread::spawn(move || {
                drag_watch_loop(&tx, &out);
                running.store(false, Ordering::Release);
            });
        }
    }

    fn send_dropped_files(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        let valid: Vec<PathBuf> = paths
            .iter()
            .filter(|p| p.is_file())
            .cloned()
            .collect();
        if valid.is_empty() {
            self.status_line = "Soltá archivos válidos para enviar al Escritorio remoto".into();
            cx.notify();
            return;
        }
        let count = valid.len();
        let _ = self.file_tx.send((valid, FileDropTarget::Desktop));
        self.status_line = format!("Subiendo {count} archivo(s) al Escritorio remoto…");
        cx.notify();
    }

    fn finish_whiteboard_stroke(&mut self) {
        if let Some(st) = self.wb_drawing.take() {
            if !st.points.is_empty() {
                self.wb_strokes.push(st.clone());
                self.send_control(ControlMessage::WhiteboardStroke(st));
            }
        }
    }

    fn print_current_screenshot(&mut self, cx: &mut Context<Self>) {
        let Some((w, h, bgra)) = self.last_bgra_frame.as_ref() else {
            self.print_status = "Esperando primer frame de pantalla…".into();
            cx.notify();
            return;
        };
        let mut rgba = Vec::with_capacity(bgra.len());
        for px in bgra.chunks_exact(4) {
            rgba.push(px[2]);
            rgba.push(px[1]);
            rgba.push(px[0]);
            rgba.push(255);
        }
        let Some(img) = image::RgbaImage::from_raw(*w, *h, rgba) else {
            self.print_status = "No se pudo armar la captura para imprimir".into();
            cx.notify();
            return;
        };
        let dir = std::env::temp_dir().join("AgentDeskPrint");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(format!("captura_{}.png", now_ms()));
        if let Err(e) = img.save(&path) {
            self.print_status = format!("Error guardando captura: {e}");
            cx.notify();
            return;
        }
        let target_printer = self
            .local_printers
            .get(self.local_printer_idx)
            .map(|p| p.name.clone());
        self.print_status = match print_file_to_printer(&path, target_printer.as_deref()) {
            Ok(msg) => format!("✓ {msg}"),
            Err(e) => format!("✗ {e}"),
        };
        self.status_line = self.print_status.clone();
        cx.notify();
    }

    fn send_remote_print_file(&mut self, cx: &mut Context<Self>) {
        let raw = self.print_file_input.read(cx).value().to_string();
        let path = PathBuf::from(raw.trim().trim_matches('"'));
        match std::fs::read(&path) {
            Ok(bytes) => {
                if bytes.len() > 64 * 1024 * 1024 {
                    self.print_status = "✗ El documento supera el límite de 64 MB".into();
                    cx.notify();
                    return;
                }
                let job_id = Uuid::new_v4();
                let filename = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "documento.pdf".into());
                let sha256 = hex::encode(Sha256::digest(&bytes));
                let printer_name = self
                    .remote_printers
                    .get(self.remote_printer_idx)
                    .map(|p| p.name.clone());
                self.send_control(ControlMessage::RemotePrintJob {
                    job_id,
                    filename: filename.clone(),
                    printer_name: printer_name.clone(),
                    sha256,
                    size_bytes: bytes.len() as u64,
                });
                let _ = self.file_tx.send((vec![path], FileDropTarget::RemotePrint));
                let dst_label = printer_name.unwrap_or_else(|| "impresora predeterminada".into());
                self.print_status = format!("Enviando {filename} para imprimir en {dst_label}…");
                self.status_line = self.print_status.clone();
            }
            Err(e) => {
                self.print_status = format!("✗ No se pudo leer el archivo: {e}");
            }
        }
        cx.notify();
    }

    fn request_ai_session_summary(&mut self, cx: &mut Context<Self>) {
        let local_notes = format!(
            "Sesión con {} · Control: {} · FPS {:.1} · RTT {} ms · Mensajes chat: {}",
            self.label,
            if self.allow_control { "completo" } else { "solo ver" },
            self.fps,
            self.rtt_ms,
            self.chat_log.len()
        );
        let Some(token) = self.auth_token.clone() else {
            self.ai_summary_text = format!(
                "{local_notes}\n\n(Iniciá sesión en el cliente para resumir con AgentDesk AI / ChatGPT OAuth; las contraseñas se redactan automáticamente.)"
            );
            cx.notify();
            return;
        };
        let base = self.server_url.trim_end_matches('/').to_string();
        let device_id = match &self.target {
            Some(ReconnectTarget::Managed { device_id, .. }) => Some(*device_id),
            _ => None,
        };
        let prompt = format!(
            "Generá un resumen breve de auditoría y soporte para la sesión remota actual (anonimizando datos sensibles).\nContexto: {local_notes}"
        );
        self.ai_summary_busy = true;
        self.ai_summary_text.clear();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move {
                    let r = reqwest::blocking::Client::builder()
                        .timeout(Duration::from_secs(30))
                        .build()
                        .ok()?
                        .post(format!("{base}/api/v1/ai/chat"))
                        .bearer_auth(token)
                        .json(&agentdesk_protocol::AiChatRequest {
                            device_id,
                            ticket_id: None,
                            prompt,
                            include_diagnostics: device_id.is_some(),
                            include_screenshot: false,
                            chat_session_id: None,
                            model: None,
                            reasoning_effort: None,
                            diagnostic_kind: None,
                        })
                        .send()
                        .ok()?;
                    let body: agentdesk_protocol::AiChatResponse = r.json().ok()?;
                    Some(body.reply)
                })
                .await;
            this.update(cx, |this, cx| {
                this.ai_summary_busy = false;
                this.ai_summary_text = reply.unwrap_or_else(|| format!("{local_notes}\n\nNo se pudo obtener respuesta de IA desde el servidor."));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn tool_btn(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        active: bool,
        p: Palette,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .px_2()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .border_1()
            .border_color(rgb(if active { p.accent } else { p.border }))
            .bg(rgb(if active { p.active } else { p.raised }))
            .text_color(rgb(if active { p.accent } else { p.text }))
            .text_xs()
            .child(label.into())
    }
}

fn mods_of(m: &Modifiers) -> remote_keys::Mods {
    remote_keys::Mods { control: m.control, alt: m.alt, shift: m.shift, platform: m.platform }
}

impl RemoteSession {
    fn send_inputs(&self, events: Vec<InputEvent>) {
        for e in events {
            let _ = self.out_tx.send(DataPacket::Input(e));
        }
    }

    /// Suelta en el remoto todo lo que quedó apretado y recuerda si el visor tiene el teclado.
    fn update_keyboard_focus(&mut self, window: &Window) {
        let active = self.allow_control
            && !self.closed
            && window.is_window_active()
            && self.focus_handle.is_focused(window);
        if self.kb_active && !active {
            self.layout_sent = None;
            let events = self.kb.release_all();
            self.send_inputs(events);
        }
        // Por defecto se respeta la distribución del equipo remoto; sólo con el tilde de
        // Ajustes se le pone la del técnico.
        if active
            && crate::local_layout::send_my_layout()
            && (self.layout_sent.is_none() || self.layout_checked.elapsed() >= Duration::from_secs(2))
        {
            // El remoto usa la misma distribución de teclado que el técnico (y vuelve a la suya
            // al terminar la sesión).
            self.layout_checked = Instant::now();
            if let Some(klid) = crate::local_layout::current_klid() {
                // También se repite cada tanto por si la sesión se reconectó (el host la
                // restaura al cortar y no hace nada si ya está puesta).
                if self.layout_sent.as_deref() != Some(klid.as_str())
                    || self.layout_sent_at.elapsed() >= Duration::from_secs(30)
                {
                    self.send_control(ControlMessage::SpecialKey { combo: format!("Layout:{klid}") });
                    self.layout_sent = Some(klid);
                    self.layout_sent_at = Instant::now();
                }
            }
        }
        if active != self.kb_active {
            self.kb_active = active;
            #[cfg(target_os = "linux")]
            crate::keyboard_grab::set_window_grab(window, active);
            if active {
                crate::keyboard_grab::set_target(Some(crate::keyboard_grab::GrabTarget {
                    session_id: self.session_id,
                    tx: self.out_tx.clone(),
                    swap_ctrl_cmd: self.kb.swap_ctrl_cmd,
                }));
            } else {
                crate::keyboard_grab::clear_target(self.session_id);
            }
        }
    }

    fn set_swap_ctrl_cmd(&mut self, on: bool) {
        let events = self.kb.release_all();
        self.send_inputs(events);
        self.kb.swap_ctrl_cmd = on;
        SWAP_CTRL_CMD.store(on, std::sync::atomic::Ordering::Relaxed);
        // Que el capturador de atajos del sistema tome el cambio.
        if self.kb_active {
            self.kb_active = false;
            crate::keyboard_grab::clear_target(self.session_id);
        }
    }

    /// Escribe el texto del portapapeles local en el remoto como si se tipeara (pantallas de
    /// inicio de sesión, BIOS, consolas donde pegar no anda).
    fn type_clipboard(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) else {
            self.status_line = "El portapapeles no tiene texto".into();
            return;
        };
        const MAX: usize = 4000;
        let n = text.chars().count();
        let text: String = text.chars().take(MAX).collect();
        let events = self.kb.text(&text);
        self.send_inputs(events);
        self.status_line = if n > MAX {
            format!("Se escribieron los primeros {MAX} caracteres del portapapeles")
        } else {
            format!("Se escribieron {n} caracteres del portapapeles")
        };
    }

    fn send_chord(&mut self, vks: &[u16]) {
        self.send_inputs(remote_keys::RemoteKeyboard::chord(vks));
    }
}

/// Recordar "Intercambiar Ctrl ⇄ Cmd" para las próximas sesiones de esta ejecución.
static SWAP_CTRL_CMD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

impl EntityInputHandler for RemoteSession {
    fn text_for_range(
        &mut self,
        _range: std::ops::Range<usize>,
        _adjusted_range: &mut Option<std::ops::Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: 0..0, reversed: false })
    }

    fn marked_text_range(&self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<std::ops::Range<usize>> {
        None
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {}

    fn replace_text_in_range(
        &mut self,
        _range: Option<std::ops::Range<usize>>,
        text: &str,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        if !self.allow_control || text.is_empty() {
            return;
        }
        let events = self.kb.text(text);
        self.send_inputs(events);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<std::ops::Range<usize>>,
        _new_text: &str,
        _new_selected_range: Option<std::ops::Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        // Composición en curso (tecla muerta o IME): se manda recién el texto final.
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: std::ops::Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(element_bounds)
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Render for RemoteSession {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette();
        self.arm_bar_hide(cx);
        let toolbar = self.render_floating_toolbar(p, cx);
        let popover = self.render_toolbar_popover(p, cx);
        let toast = self.render_status_toast(p);
        let transfer_toast = self.render_transfer_toast(p, cx);
        // Si se cortó la conexión manda ese aviso; si no, el de la inversión.
        let logon_button = self.render_logon_button(p, cx);
        let logon_dialog = self.render_logon_dialog(p, cx);
        let lag_overlay = match self.render_lag_overlay(p, cx) {
            Some(o) => Some(o),
            None => self.render_switched_overlay(p, cx),
        };
        if self.close_file_browser {
            self.close_file_browser = false;
            if let Some(h) = self.files_win.take() {
                let _ = h.update(cx, |_, window, _| window.remove_window());
            }
        }

        div()
            .flex()
            .flex_col()
            .size_full()
            .relative()
            .bg(rgb(0x090B0E))
            .text_color(rgb(p.text))
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                // La barra ya no aparece sola al acercar el mouse arriba (tapaba la
                // pantalla remota): se abre con la pestaña. Mientras está abierta y el
                // mouse anda por la barra, no se esconde.
                let y: f32 = ev.position.y.into();
                if y < 56.0 && this.toolbar_visible() && !this.ui.pinned {
                    this.ui.last_activity = Instant::now();
                }
                let _ = cx;
            }))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("remote-viewport")
                            .track_focus(&self.focus_handle)
                            .relative()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .items_center()
                            .justify_center()
                            .bg(rgb(0x090B0E))
                            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                                if this.whiteboard_active {
                                    let (nx, ny) = this.norm_coords(ev.position);
                                    if let Some(st) = this.wb_drawing.as_mut() {
                                        match st.tool {
                                            WhiteboardTool::Pen | WhiteboardTool::Highlighter => {
                                                let push = st.points.last().is_none_or(|p| {
                                                    (p.0 - nx).abs() > 0.003 || (p.1 - ny).abs() > 0.003
                                                });
                                                if push {
                                                    st.points.push((nx, ny));
                                                    cx.notify();
                                                }
                                            }
                                            WhiteboardTool::Arrow | WhiteboardTool::Rect => {
                                                if st.points.len() >= 2 {
                                                    st.points[1] = (nx, ny);
                                                } else {
                                                    st.points.push((nx, ny));
                                                }
                                                cx.notify();
                                            }
                                        }
                                    }
                                    return;
                                }
                                if !this.allow_control {
                                    return;
                                }
                                let (nx, ny) = this.norm_coords(ev.position);
                                if this.last_mouse_sent.elapsed() < Duration::from_millis(16) {
                                    this.pending_mouse = Some((nx, ny));
                                    return;
                                }
                                this.pending_mouse = None;
                                if (nx - this.last_mouse_norm.0).abs() > 0.002
                                    || (ny - this.last_mouse_norm.1).abs() > 0.002
                                {
                                    this.last_mouse_norm = (nx, ny);
                                    this.last_mouse_sent = Instant::now();
                                    let _ = this.out_tx.send(DataPacket::Input(
                                        InputEvent::MouseMoveNorm { x: nx, y: ny },
                                    ));
                                }
                            }))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                                    window.focus(&this.focus_handle, cx);
                                    if this.whiteboard_active {
                                        let (nx, ny) = this.norm_coords(ev.position);
                                        let id = this.wb_next_id;
                                        this.wb_next_id = this.wb_next_id.wrapping_add(1);
                                        this.wb_drawing = Some(WhiteboardStroke {
                                            id,
                                            tool: this.wb_tool,
                                            color_rgba: this.wb_color,
                                            thickness: this.wb_thickness,
                                            points: vec![(nx, ny)],
                                        });
                                        cx.notify();
                                        return;
                                    }
                                    if !this.allow_control {
                                        return;
                                    }
                                    let (nx, ny) = this.norm_coords(ev.position);
                                    this.pending_mouse = None;
                                    this.last_mouse_norm = (nx, ny);
                                    let _ = this.out_tx.send(DataPacket::Input(
                                        InputEvent::MouseMoveNorm { x: nx, y: ny },
                                    ));
                                    let _ = this.out_tx.send(DataPacket::Input(
                                        InputEvent::MouseButton {
                                            button: MouseBtn::Left,
                                            pressed: true,
                                        },
                                    ));
                                    this.start_drag_watch();
                                }),
                            )
                            .on_mouse_up(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    if this.whiteboard_active {
                                        this.finish_whiteboard_stroke();
                                        cx.notify();
                                        return;
                                    }
                                    if this.allow_control {
                                        this.flush_pending_mouse();
                                        let _ = this.out_tx.send(DataPacket::Input(
                                            InputEvent::MouseButton {
                                                button: MouseBtn::Left,
                                                pressed: false,
                                            },
                                        ));
                                    }
                                }),
                            )
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                                    window.focus(&this.focus_handle, cx);
                                    if !this.allow_control {
                                        return;
                                    }
                                    let (nx, ny) = this.norm_coords(ev.position);
                                    this.pending_mouse = None;
                                    this.last_mouse_norm = (nx, ny);
                                    let _ = this.out_tx.send(DataPacket::Input(
                                        InputEvent::MouseMoveNorm { x: nx, y: ny },
                                    ));
                                    let _ = this.out_tx.send(DataPacket::Input(
                                        InputEvent::MouseButton {
                                            button: MouseBtn::Right,
                                            pressed: true,
                                        },
                                    ));
                                }),
                            )
                            .on_mouse_up(
                                MouseButton::Right,
                                cx.listener(|this, _, _, _| {
                                    if this.allow_control {
                                        this.flush_pending_mouse();
                                        let _ = this.out_tx.send(DataPacket::Input(
                                            InputEvent::MouseButton {
                                                button: MouseBtn::Right,
                                                pressed: false,
                                            },
                                        ));
                                    }
                                }),
                            )
                            .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, _| {
                                if !this.allow_control {
                                    return;
                                }
                                let dy = match ev.delta {
                                    ScrollDelta::Lines(pt) => (pt.y * 40.0) as i32,
                                    ScrollDelta::Pixels(pt) => {
                                        let y: f32 = pt.y.into();
                                        y as i32
                                    }
                                };
                                if dy != 0 {
                                    let _ = this.out_tx.send(DataPacket::Input(
                                        InputEvent::MouseWheel { delta_y: dy },
                                    ));
                                }
                            }))
                            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                                if !this.allow_control {
                                    return;
                                }
                                let k = &ev.keystroke;
                                // Ctrl+Alt+Fin = Ctrl+Alt+Supr en el remoto (como en Escritorio
                                // remoto): el Ctrl+Alt+Supr de este teclado no sale de esta PC.
                                if k.key == "end" && k.modifiers.control && k.modifiers.alt && !k.modifiers.platform {
                                    this.send_control(ControlMessage::SpecialKey { combo: "Ctrl+Alt+Del".into() });
                                    cx.stop_propagation();
                                    return;
                                }
                                let (events, handled) = this.kb.key_down(
                                    &k.key,
                                    mods_of(&k.modifiers),
                                    k.key_char.as_deref(),
                                    ev.prefer_character_input,
                                );
                                this.send_inputs(events);
                                // Texto: sigue hasta el canal de escritura de la ventana (acentos,
                                // AltGr, IME) y llega por `replace_text_in_range`. El resto fue al
                                // remoto y no tiene que actuar también acá (F10 abría el menú del
                                // sistema, Alt+F4 cerraba el visor...).
                                if handled {
                                    cx.stop_propagation();
                                }
                            }))
                            .on_key_up(cx.listener(|this, ev: &KeyUpEvent, _, _| {
                                if !this.allow_control {
                                    return;
                                }
                                let events = this.kb.key_up(&ev.keystroke.key);
                                this.send_inputs(events);
                            }))
                            .on_modifiers_changed(cx.listener(|this, ev: &ModifiersChangedEvent, window, _| {
                                if !this.allow_control || !this.focus_handle.is_focused(window) {
                                    return;
                                }
                                let events = this.kb.modifiers_changed(mods_of(&ev.modifiers));
                                this.send_inputs(events);
                            }))
                            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                                this.send_dropped_files(paths.paths(), cx);
                            }))
                            .when_some(self.current_frame.clone(), |this, frame| {
                                this.child(
                                    img(ImageSource::Render(frame))
                                        .size_full()
                                        .object_fit(ObjectFit::Contain),
                                )
                            })
                            .child({
                                let mut all_strokes = self.wb_strokes.clone();
                                if let Some(cur) = self.wb_drawing.clone() {
                                    all_strokes.push(cur);
                                }
                                let fdims = self.frame_dims;
                                let bounds_paint = self.viewport_bounds.clone();
                                let input_focus = self.focus_handle.clone();
                                let input_entity = cx.entity();
                                canvas(
                                    move |bounds, _, _| {
                                        bounds_paint.set(bounds);
                                    },
                                    move |bounds, (), window, cx| {
                                        // Canal de escritura: el texto (con acentos, AltGr o IME)
                                        // llega a `replace_text_in_range` y se manda al remoto.
                                        window.handle_input(
                                            &input_focus,
                                            ElementInputHandler::new(bounds, input_entity.clone()),
                                            cx,
                                        );
                                        if all_strokes.is_empty() {
                                            return;
                                        }
                                        let bx: f32 = bounds.origin.x.into();
                                        let by: f32 = bounds.origin.y.into();
                                        let bw: f32 = bounds.size.width.into();
                                        let bh: f32 = bounds.size.height.into();
                                        if bw <= 1.0 || bh <= 1.0 {
                                            return;
                                        }
                                        let fw = fdims.0.max(1) as f32;
                                        let fh = fdims.1.max(1) as f32;
                                        let scale = (bw / fw).min(bh / fh);
                                        let dw = fw * scale;
                                        let dh = fh * scale;
                                        let ox = bx + (bw - dw) * 0.5;
                                        let oy = by + (bh - dh) * 0.5;
                                        let to_pt = |nx: f32, ny: f32| {
                                            point(
                                                px(ox + nx.clamp(0.0, 1.0) * dw),
                                                px(oy + ny.clamp(0.0, 1.0) * dh),
                                            )
                                        };
                                        for st in &all_strokes {
                                            let width_px = match st.tool {
                                                WhiteboardTool::Highlighter => (st.thickness * 2.8).max(12.0),
                                                _ => st.thickness.max(2.5),
                                            };
                                            let color = match st.tool {
                                                WhiteboardTool::Highlighter => (st.color_rgba & 0xFFFF_FF00) | 0x6E,
                                                _ => st.color_rgba,
                                            };
                                            let mut pb = PathBuilder::stroke(px(width_px));
                                            match st.tool {
                                                WhiteboardTool::Pen | WhiteboardTool::Highlighter => {
                                                    if let Some(&(x0, y0)) = st.points.first() {
                                                        pb.move_to(to_pt(x0, y0));
                                                        if st.points.len() == 1 {
                                                            pb.line_to(to_pt(x0 + 0.001, y0 + 0.001));
                                                        } else {
                                                            for &(nx, ny) in &st.points[1..] {
                                                                pb.line_to(to_pt(nx, ny));
                                                            }
                                                        }
                                                    }
                                                }
                                                WhiteboardTool::Arrow => {
                                                    if let (Some(&a), Some(&b)) = (st.points.first(), st.points.last()) {
                                                        let p0 = to_pt(a.0, a.1);
                                                        let p1 = to_pt(b.0, b.1);
                                                        pb.move_to(p0);
                                                        pb.line_to(p1);
                                                        let x0: f32 = p0.x.into();
                                                        let y0: f32 = p0.y.into();
                                                        let x1: f32 = p1.x.into();
                                                        let y1: f32 = p1.y.into();
                                                        let ang = (y1 - y0).atan2(x1 - x0);
                                                        let head = (width_px * 4.5).max(16.0);
                                                        for sgn in [-1.0f32, 1.0f32] {
                                                            let ha = ang + std::f32::consts::PI - sgn * 0.52;
                                                            pb.move_to(p1);
                                                            pb.line_to(point(
                                                                px(x1 + ha.cos() * head),
                                                                px(y1 + ha.sin() * head),
                                                            ));
                                                        }
                                                    }
                                                }
                                                WhiteboardTool::Rect => {
                                                    if let (Some(&a), Some(&b)) = (st.points.first(), st.points.last()) {
                                                        let min_x = a.0.min(b.0);
                                                        let max_x = a.0.max(b.0);
                                                        let min_y = a.1.min(b.1);
                                                        let max_y = a.1.max(b.1);
                                                        pb.move_to(to_pt(min_x, min_y));
                                                        pb.line_to(to_pt(max_x, min_y));
                                                        pb.line_to(to_pt(max_x, max_y));
                                                        pb.line_to(to_pt(min_x, max_y));
                                                        pb.close();
                                                    }
                                                }
                                            }
                                            if let Ok(path) = pb.build() {
                                                window.paint_path(path, rgba(color));
                                            }
                                        }
                                    },
                                )
                                .absolute()
                                .inset_0()
                            })
                            .when(self.whiteboard_active, |this| {
                                this.child(self.render_whiteboard_palette(p, cx).occlude())
                            })
                            .when(self.current_frame.is_none(), |this| {
                                this.child(
                                    div()
                                        .text_sm()
                                        .text_color(rgb(p.muted))
                                        .child(self.status_line.clone()),
                                )
                            })
                            .when_some(logon_button, |this, b| this.child(b))
                            .when_some(lag_overlay, |this, o| this.child(o.occlude()))
                    )
            )
            .when(self.side_panel != SidePanel::None, |this| {
                this.child(
                    div()
                        .absolute()
                        .top(px(64.))
                        .right(px(12.))
                        .bottom(px(16.))
                        .flex()
                        .rounded(px(14.))
                        .overflow_hidden()
                        .border_1()
                        .border_color(rgb(p.border))
                        .shadow_lg()
                        .occlude()
                        .child(self.render_side_panel(p, cx)),
                )
            })
            .when_some(toast, |this, t| this.child(t.occlude()))
            .when_some(transfer_toast, |this, t| this.child(t.occlude()))
            .when(popover.is_some(), |this| {
                this.child(
                    div()
                        .id("tb-pop-backdrop")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.ui.pop = None;
                                cx.notify();
                            }),
                        ),
                )
            })
            .child(toolbar)
            .when_some(popover, |this, pop| this.child(pop.occlude()))
            .when(self.confirm_reboot, |this| {
                this.child(self.render_reboot_modal(p, cx).occlude())
            })
            .when_some(logon_dialog, |this, d| this.child(d.occlude()))
            .when(self.users_popup, |this| {
                this.child(self.render_users_modal(p, cx).occlude())
            })
            .when(self.ai_summary_open, |this| {
                this.child(self.render_ai_summary_popover(p, cx).occlude())
            })
            .when_some(self.copilot.clone(), |this, c| this.child(c))
    }
}

impl RemoteSession {
    /// Abre o cierra el copiloto IA flotante de esta sesión.
    fn toggle_copilot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(c) = &self.copilot {
            c.update(cx, |c, cx| c.toggle(cx));
            cx.notify();
            return;
        }
        let target = match &self.target {
            Some(ReconnectTarget::Managed { device_id, .. }) => crate::ai_copilot::CopilotTarget::Device(*device_id),
            Some(ReconnectTarget::Direct { connection_id, .. }) => {
                crate::ai_copilot::CopilotTarget::ConnectionId(connection_id.clone())
            }
            None => crate::ai_copilot::CopilotTarget::ConnectionId(String::new()),
        };
        let (server, token, label, dark) =
            (self.server_url.clone(), self.auth_token.clone(), self.label.to_string(), self.dark);
        self.copilot = Some(cx.new(|cx| {
            crate::ai_copilot::Copilot::new(server, token, target, label, false, dark, window, cx)
        }));
        cx.notify();
    }
}

impl RemoteSession {
    fn render_side_panel(&mut self, p: Palette, cx: &mut Context<Self>) -> Div {
        let mut box_div = div()
            .flex()
            .flex_col()
            .w(px(330.))
            .h_full()
            .p_3()
            .gap_3()
            .border_l_1()
            .border_color(rgb(p.border))
            .bg(rgb(p.panel));

        match self.side_panel {
            SidePanel::Resources => {
                box_div = box_div
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().font_semibold().text_sm().child("Recursos del PC remoto"))
                            .child(Self::tool_btn("refresh-rem-hw", "↻", false, p).on_click(
                                cx.listener(|this, _, _, _| {
                                    this.send_control(ControlMessage::RequestHardwareResources);
                                }),
                            )),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scrollbar()
                            .when_some(self.hw_resources.clone(), |this, hw| {
                                this.child(render_hardware_resources(&hw, p))
                            })
                            .when(self.hw_resources.is_none(), |this| {
                                this.child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(p.muted))
                                        .child("Consultando CPU, RAM, discos y GPU…"),
                                )
                            }),
                    );
            }
            SidePanel::Chat => {
                let messages = self.chat_log.clone();
                box_div = box_div
                    .child(div().font_semibold().text_sm().child("Chat de sesión"))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scrollbar()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .children(messages.into_iter().map(|m| {
                                div()
                                    .p_2()
                                    .rounded_md()
                                    .bg(rgb(p.raised))
                                    .text_xs()
                                    .child(m)
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                gpui_kit::component::input::Input::new(&self.chat_input)
                                    .flex_1(),
                            )
                            .child(
                                div()
                                    .id("send-rem-chat")
                                    .px_3()
                                    .py_1()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .bg(rgb(p.accent))
                                    .text_color(rgb(0xFFFFFF))
                                    .text_xs()
                                    .child("Enviar")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let msg = this.chat_input.read(cx).value().to_string();
                                        if !msg.trim().is_empty() {
                                            this.chat_log.push(format!("Yo: {}", msg.trim()));
                                            this.send_control(ControlMessage::Chat {
                                                sender: "Cliente AgentDesk".into(),
                                                text: msg.trim().to_string(),
                                            });
                                            cx.notify();
                                        }
                                    })),
                            ),
                    );
            }
            SidePanel::Files => {
                box_div = box_div
                    .child(div().font_semibold().text_sm().child("Transferencia E2EE (SHA-256)"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(p.muted))
                            .child("Ruta local del archivo a enviar al destino:"),
                    )
                    .child(gpui_kit::component::input::Input::new(&self.file_path_input))
                    .child(
                        div()
                            .id("send-rem-file")
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .cursor_pointer()
                            .bg(rgb(p.accent))
                            .text_color(rgb(0xFFFFFF))
                            .text_xs()
                            .child("Enviar archivo")
                            .on_click(cx.listener(|this, _, _, cx| this.send_file(cx))),
                    )
                    .when(!self.file_status.is_empty(), |this| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(rgb(p.muted))
                                .child(self.file_status.clone()),
                        )
                    });
            }
            SidePanel::Print => {
                let locals = self.local_printers.clone();
                let l_idx = self.local_printer_idx;
                let remotes = self.remote_printers.clone();
                let r_idx = self.remote_printer_idx;
                box_div = box_div
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().font_semibold().text_sm().child("Impresión remota"))
                            .child(Self::tool_btn("ref-printers", "↻", false, p).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.local_printers = enumerate_printers();
                                    this.send_control(ControlMessage::RequestPrinters);
                                    cx.notify();
                                }),
                            )),
                    )
                    .child(div().text_xs().font_semibold().child("1. Imprimir pantalla remota en MI impresora"))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .when(locals.is_empty(), |this| {
                                this.child(div().text_xs().text_color(rgb(p.muted)).child("Sin impresoras locales detectadas"))
                            })
                            .children(locals.into_iter().enumerate().map(|(i, pr)| {
                                Self::tool_btn(
                                    SharedString::from(format!("loc-pr-{i}")),
                                    format!("{}{}", if pr.is_default { "★ " } else { "" }, pr.name),
                                    i == l_idx,
                                    p,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.local_printer_idx = i;
                                    cx.notify();
                                }))
                            })),
                    )
                    .child(
                        div()
                            .id("print-shot-local")
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .cursor_pointer()
                            .bg(rgb(p.accent))
                            .text_color(rgb(0xFFFFFF))
                            .text_xs()
                            .font_semibold()
                            .child("🖨 Imprimir captura actual")
                            .on_click(cx.listener(|this, _, _, cx| this.print_current_screenshot(cx))),
                    )
                    .child(div().h(px(1.)).bg(rgb(p.border)))
                    .child(div().text_xs().font_semibold().child("2. Imprimir documento en el PC remoto"))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .when(remotes.is_empty(), |this| {
                                this.child(div().text_xs().text_color(rgb(p.muted)).child("Consultando impresoras del equipo remoto…"))
                            })
                            .children(remotes.into_iter().enumerate().map(|(i, pr)| {
                                Self::tool_btn(
                                    SharedString::from(format!("rem-pr-{i}")),
                                    format!("{}{} ({})", if pr.is_default { "★ " } else { "" }, pr.name, pr.status),
                                    i == r_idx,
                                    p,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.remote_printer_idx = i;
                                    cx.notify();
                                }))
                            })),
                    )
                    .child(gpui_kit::component::input::Input::new(&self.print_file_input))
                    .child(
                        div()
                            .id("send-remote-print")
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .cursor_pointer()
                            .bg(rgb(p.accent))
                            .text_color(rgb(0xFFFFFF))
                            .text_xs()
                            .font_semibold()
                            .child("🖨 Imprimir en PC remoto")
                            .on_click(cx.listener(|this, _, _, cx| this.send_remote_print_file(cx))),
                    )
                    .when(!self.print_status.is_empty(), |this| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(rgb(p.muted))
                                .child(self.print_status.clone()),
                        )
                    });
            }
            SidePanel::None => {}
        }
        box_div
    }

    fn render_whiteboard_palette(&mut self, p: Palette, cx: &mut Context<Self>) -> Div {
        let swatch = |col: u32, active: bool, id: &'static str| {
            div()
                .id(id)
                .size(px(18.))
                .rounded_full()
                .cursor_pointer()
                .border_2()
                .border_color(rgb(if active { 0xFFFFFF } else { p.border }))
                .bg(rgba(col))
        };
        // Bottom-center: the session toolbar owns the top edge and was painting over this.
        div()
            .absolute()
            .bottom(px(18.))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .id("wb-toolbar")
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_3()
                    .py_2()
                    .rounded_xl()
                    .border_1()
                    .border_color(rgb(p.sidebar_active))
                    .bg(rgb(p.sidebar_bg))
                    .text_color(rgb(p.sidebar_text))
                    .shadow_lg()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        Self::tool_btn("wb-pen", "Lápiz", self.wb_tool == WhiteboardTool::Pen, p)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.wb_tool = WhiteboardTool::Pen;
                                cx.notify();
                            })),
                    )
                    .child(
                        Self::tool_btn("wb-hl", "Resaltador", self.wb_tool == WhiteboardTool::Highlighter, p)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.wb_tool = WhiteboardTool::Highlighter;
                                cx.notify();
                            })),
                    )
                    .child(
                        Self::tool_btn("wb-arr", "Flecha", self.wb_tool == WhiteboardTool::Arrow, p)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.wb_tool = WhiteboardTool::Arrow;
                                cx.notify();
                            })),
                    )
                    .child(
                        Self::tool_btn("wb-rect", "Rect", self.wb_tool == WhiteboardTool::Rect, p)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.wb_tool = WhiteboardTool::Rect;
                                cx.notify();
                            })),
                    )
                    .child(swatch(0xEF44_44FF, self.wb_color == 0xEF44_44FF, "wb-c-red").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.wb_color = 0xEF44_44FF;
                            cx.notify();
                        }),
                    ))
                    .child(swatch(0xFACC_15FF, self.wb_color == 0xFACC_15FF, "wb-c-yel").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.wb_color = 0xFACC_15FF;
                            cx.notify();
                        }),
                    ))
                    .child(swatch(0x22C5_5EFF, self.wb_color == 0x22C5_5EFF, "wb-c-grn").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.wb_color = 0x22C5_5EFF;
                            cx.notify();
                        }),
                    ))
                    .child(swatch(0x38BD_F8FF, self.wb_color == 0x38BD_F8FF, "wb-c-blu").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.wb_color = 0x38BD_F8FF;
                            cx.notify();
                        }),
                    ))
                    .child(swatch(0xFFFF_FFFF, self.wb_color == 0xFFFF_FFFF, "wb-c-wht").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.wb_color = 0xFFFF_FFFF;
                            cx.notify();
                        }),
                    ))
                    .child(Self::tool_btn("wb-undo", "Deshacer", false, p).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.wb_strokes.pop();
                            this.send_control(ControlMessage::WhiteboardUndo);
                            cx.notify();
                        }),
                    ))
                    .child(Self::tool_btn("wb-clear", "Limpiar", false, p).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.wb_strokes.clear();
                            this.wb_drawing = None;
                            this.send_control(ControlMessage::WhiteboardClear);
                            cx.notify();
                        }),
                    ))
                    .child(Self::tool_btn("wb-done", "Cerrar", false, p).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.whiteboard_active = false;
                            this.send_control(ControlMessage::WhiteboardToggle {
                                active: !this.wb_strokes.is_empty(),
                            });
                            cx.notify();
                        }),
                    )),
            )
    }

    fn render_reboot_modal(&mut self, p: Palette, cx: &mut Context<Self>) -> Div {
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000088))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .w(px(420.))
                    .p_5()
                    .rounded_lg()
                    .border_1()
                    .border_color(rgb(p.border))
                    .bg(rgb(p.panel))
                    .child(div().font_semibold().child("Reiniciar equipo remoto"))
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(p.muted))
                            .child(format!(
                                "¿Reiniciar {} y activar la auto-reconexión cuando vuelva a iniciar?",
                                self.label
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                Self::tool_btn("cancel-reboot", "Cancelar", false, p)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.confirm_reboot = false;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("confirm-reboot-go")
                                    .px_3()
                                    .py_1()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .bg(rgb(p.danger))
                                    .text_color(rgb(0xFFFFFF))
                                    .text_xs()
                                    .font_semibold()
                                    .child("Reiniciar y auto-reconectar")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.confirm_reboot = false;
                                        this.send_control(ControlMessage::SessionAction {
                                            action: "reboot".into(),
                                            target_user: None,
                                            delay_secs: Some(5),
                                        });
                                        this.terminate_and_close(true, window);
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
    }

    fn render_ai_summary_popover(&mut self, p: Palette, cx: &mut Context<Self>) -> Div {
        div()
            .absolute()
            .top_12()
            .right_4()
            .w(px(360.))
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .rounded_xl()
            .border_1()
            .border_color(rgb(p.border))
            .bg(rgb(p.panel))
            .shadow_lg()
            .text_color(rgb(p.text))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .px_2()
                                    .py(px(2.))
                                    .rounded_full()
                                    .bg(rgb(p.badge_ok_bg))
                                    .text_color(rgb(p.badge_ok_fg))
                                    .text_xs()
                                    .font_semibold()
                                    .child("Nuevo"),
                            )
                            .child(div().font_semibold().text_sm().child("Iniciar resumen de sesión")),
                    )
                    .child(
                        Self::tool_btn("close-ai-sum", "×", false, p).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.ai_summary_open = false;
                                cx.notify();
                            }),
                        ),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(p.muted))
                    .child("Resumir esta sesión con IA. Las contraseñas y los datos confidenciales están anonimizados."),
            )
            .when(!self.ai_summary_text.is_empty(), |this| {
                this.child(
                    div()
                        .id("ai-sum-txt")
                        .max_h(px(160.))
                        .overflow_y_scrollbar()
                        .p_2()
                        .rounded_md()
                        .bg(rgb(p.raised))
                        .text_xs()
                        .child(self.ai_summary_text.clone()),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(
                        Self::tool_btn("dismiss-ai-sum", "De acuerdo", false, p).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.ai_summary_open = false;
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        div()
                            .id("run-ai-sum")
                            .px_3()
                            .py_1()
                            .rounded_md()
                            .cursor_pointer()
                            .bg(rgb(p.accent))
                            .text_color(rgb(0xFFFFFF))
                            .text_xs()
                            .font_semibold()
                            .child(if self.ai_summary_busy {
                                "Generando…"
                            } else {
                                "Iniciar resumen"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                if !this.ai_summary_busy {
                                    this.request_ai_session_summary(cx);
                                }
                            })),
                    ),
            )
    }

    fn render_users_modal(&mut self, p: Palette, cx: &mut Context<Self>) -> Div {
        let users: Vec<String> = self
            .hw_resources
            .as_ref()
            .and_then(|hw| hw.get("windows_users")?.as_array())
            .map(|arr| {
                arr.iter()
                    .map(|u| {
                        u.get("name")
                            .and_then(|x| x.as_str())
                            .unwrap_or("?")
                            .to_string()
                    })
                    .collect()
            })
            .unwrap_or_default();

        let sessions: Vec<(String, String, String)> = self
            .hw_resources
            .as_ref()
            .and_then(|hw| hw.get("windows_sessions")?.as_array())
            .map(|arr| {
                arr.iter()
                    .map(|s| {
                        (
                            s.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                            s.get("username")
                                .and_then(|x| x.as_str())
                                .unwrap_or("?")
                                .to_string(),
                            s.get("state")
                                .and_then(|x| x.as_str())
                                .unwrap_or("?")
                                .to_string(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        // Límite de Windows para sesiones RDP desconectadas (None: sin límite / no informado).
        let rdp_limit: Option<u64> = self
            .hw_resources
            .as_ref()
            .and_then(|hw| hw.get("rdp_disconnect_limit_min")?.as_u64())
            .filter(|m| *m > 0);
        let is_windows = self.os_name().to_ascii_lowercase().contains("windows");

        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000088))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .w(px(440.))
                    .p_5()
                    .rounded_lg()
                    .border_1()
                    .border_color(rgb(p.border))
                    .bg(rgb(p.panel))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().font_semibold().child("Usuarios de Windows"))
                            .child(
                                Self::tool_btn("close-users-pop", "Cerrar", false, p).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.users_popup = false;
                                        cx.notify();
                                    }),
                                ),
                            ),
                    )
                    .child(div().text_xs().font_semibold().child("Cuentas locales"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(p.muted))
                            .child(if users.is_empty() {
                                "Consultando…".into()
                            } else {
                                users.join(", ")
                            }),
                    )
                    .when(!sessions.is_empty(), |this| {
                        this.child(div().text_xs().font_semibold().child("Sesiones de Windows"))
                            .children(sessions.into_iter().map(|(id, uname, st)| {
                                let id_send = id.clone();
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .text_xs()
                                    .child(format!("#{id} {uname} ({st})"))
                                    .child(
                                        Self::tool_btn(
                                            SharedString::from(format!("logoff-{id}")),
                                            "Cerrar sesión",
                                            false,
                                            p,
                                        )
                                        .on_click(cx.listener(move |this, _, _, _| {
                                            this.send_control(ControlMessage::SessionAction {
                                                action: "signout".into(),
                                                target_user: Some(id_send.clone()),
                                                delay_secs: None,
                                            });
                                        })),
                                    )
                            }))
                    })
                    .when(is_windows, |this| {
                        // Cerrar solas las sesiones RDP que quedan desconectadas (por ejemplo al
                        // cerrar Escritorio remoto con la X) y una sola sesión por usuario.
                        let (text, btn, minutes) = match rdp_limit {
                            Some(m) => (format!("Las sesiones RDP desconectadas se cierran solas a los {m} min."), "Desactivar", 0u64),
                            None => ("Las sesiones RDP desconectadas quedan abiertas hasta que alguien las cierre.".to_string(), "Cerrar solas a los 30 min", 30),
                        };
                        this.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(div().flex_1().text_xs().text_color(rgb(p.muted)).child(text))
                                .child(Self::tool_btn("rdp-cleanup", btn, rdp_limit.is_some(), p).on_click(cx.listener(
                                    move |this, _, _, _| {
                                        this.send_control(ControlMessage::SessionAction {
                                            action: "rdp_cleanup".into(),
                                            target_user: None,
                                            delay_secs: Some(minutes),
                                        });
                                    },
                                ))),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .pt_2()
                            .border_t_1()
                            .border_color(rgb(p.border))
                            .child(
                                Self::tool_btn("ref-users", "↻ Refrescar", false, p).on_click(
                                    cx.listener(|this, _, _, _| {
                                        this.send_control(ControlMessage::RequestHardwareResources);
                                    }),
                                ),
                            )
                            .child(
                                div()
                                    .id("switch-win-user")
                                    .px_3()
                                    .py_1()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .bg(rgb(p.danger))
                                    .text_color(rgb(0xFFFFFF))
                                    .text_xs()
                                    .child("Cerrar sesión actual / cambiar usuario")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.send_control(ControlMessage::SessionAction {
                                            action: "switch_user".into(),
                                            target_user: None,
                                            delay_secs: None,
                                        });
                                        this.users_popup = false;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
    }
}

// ---------------------------------------------------------------------------
// Barra flotante del visor (rediseño): solo presentación. Reutiliza los mismos
// mensajes de control que la barra anterior; no toca captura/decodificación.
// ---------------------------------------------------------------------------
impl RemoteSession {
    fn toolbar_visible(&self) -> bool {
        self.ui.pop.is_some()
            || self.ui.pinned
            || self.current_frame.is_none()
            || self.ui.last_activity.elapsed() < BAR_IDLE
            || self.chat_attention_active()
    }

    /// Si la barra está a la vista sólo por uso reciente, programa un redibujo para cuando se
    /// cumplan los 3 s sin tocarla: así se esconde aunque la pantalla remota esté quieta.
    fn arm_bar_hide(&mut self, cx: &mut Context<Self>) {
        // Con un popup abierto la barra sigue; el conteo arranca al cerrarlo.
        if self.ui.pop.is_some() {
            self.ui.last_activity = Instant::now();
        }
        let idle = self.ui.last_activity.elapsed();
        if self.bar_hide_armed || idle >= BAR_IDLE || self.ui.pop.is_some() || self.ui.pinned {
            return;
        }
        self.bar_hide_armed = true;
        let wait = BAR_IDLE - idle + Duration::from_millis(60);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |this, cx| {
                this.bar_hide_armed = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn chat_attention_active(&self) -> bool {
        self.chat_attention_until.is_some_and(|t| Instant::now() < t)
    }

    fn apply_quality_preset(&mut self, preset: u8) {
        self.quality_preset = preset;
        let (mw, jq, fps, auto) = match preset {
            0 => (0u16, 72u8, 60u8, true),
            1 => (1280u16, 55u8, 30u8, false),
            2 => (1600u16, 70u8, 45u8, false),
            _ => (0u16, 90u8, 60u8, false),
        };
        self.jpeg_quality = jq;
        self.max_fps = fps;
        self.send_control(ControlMessage::StreamPolicy {
            max_width: mw,
            jpeg_quality: jq,
            max_fps: fps,
            auto_adapt: auto,
        });
        self.send_control(ControlMessage::RequestKeyframe);
    }

    fn apply_codec_pref(&mut self, pref: VideoCodecPreference) {
        self.codec_pref = pref;
        self.send_control(ControlMessage::VideoCodecPolicy { preference: pref });
        self.send_control(ControlMessage::RequestKeyframe);
    }

    fn toggle_side(&mut self, panel: SidePanel) {
        self.ui.pop = None;
        if panel == SidePanel::Chat {
            self.chat_unread = 0;
            self.chat_attention_until = None;
        }
        self.side_panel = if self.side_panel == panel {
            SidePanel::None
        } else {
            match panel {
                SidePanel::Resources => self.send_control(ControlMessage::RequestHardwareResources),
                SidePanel::Print => {
                    self.local_printers = enumerate_printers();
                    self.send_control(ControlMessage::RequestPrinters);
                }
                _ => {}
            }
            panel
        };
    }

    fn render_toolbar_popover(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        use crate::ui::{floating, ghost_btn, icon_btn_sm, menu_head, menu_item, MONO};
        use gpui_kit::assets::IconName;
        use gpui_kit::component::Icon;
        let pop = self.ui.pop?;
        let wrap = |card: Stateful<Div>| {
            div()
                .absolute()
                .top(px(52.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(card.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()))
        };
        if pop == "info" {
            let card = self.render_info_card(p, cx);
            return Some(wrap(card));
        }
        if pop == "svcadd" {
            let form = self.add_svc.as_ref()?;
            let body = crate::session_info::add_service_card(
                form,
                p,
                Box::new(cx.listener(|this, _, _, cx| this.save_added_service(cx))),
                Box::new(cx.listener(|this, _, _, cx| {
                    this.ui.pop = None;
                    cx.notify();
                })),
            );
            return Some(wrap(floating(p).id("tb-pop").occlude().w(px(400.)).p(px(14.)).child(body)));
        }
        if pop == "switch" {
            let body = div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(div().text_sm().font_semibold().text_color(rgb(p.text)).child("Invertir la conexión"))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(p.muted))
                        .child(format!("{} va a ver la pantalla de esta PC. Podés volver cuando quieras.", self.label)),
                )
                .child(crate::ui::primary_btn("tb-sw-ctl", Some(IconName::MousePointer2), "Que vea y controle esta PC", p).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.ui.pop = None;
                        this.switch_request = Some(SwitchRequest::Start { allow_control: true });
                        cx.notify();
                    }),
                ))
                .child(ghost_btn("tb-sw-view", Some(IconName::Eye), "Que solo la vea", p).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.ui.pop = None;
                        this.switch_request = Some(SwitchRequest::Start { allow_control: false });
                        cx.notify();
                    },
                )));
            return Some(wrap(floating(p).id("tb-pop").occlude().w(px(300.)).p(px(14.)).child(body)));
        }
        let is_svc = pop == "svc";
        let mut card = floating(p)
            .id("tb-pop")
            .w(px(if is_svc { 330. } else { 260. }))
            .p(px(if is_svc { 10. } else { 6. }))
            .flex()
            .flex_col();
        match pop {
            "mon" => {
                card = card.child(menu_head("Monitor", p));
                if self.monitors.is_empty() {
                    card = card.child(menu_item("tb-mon-none", IconName::Monitor, "Monitor principal", None, true, p));
                }
                for m in self.monitors.clone() {
                    let idx = m.index;
                    card = card.child(
                        menu_item(
                            SharedString::from(format!("tb-mon-{idx}")),
                            IconName::Monitor,
                            format!("Monitor {} · {}×{}", idx + 1, m.width, m.height),
                            Some(SharedString::from(format!("{}", idx + 1))),
                            idx == self.active_monitor,
                            p,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.active_monitor = idx;
                            this.send_control(ControlMessage::SelectMonitor { index: idx });
                            this.ui.pop = None;
                            cx.notify();
                        })),
                    );
                }
                card = card.child(menu_head("Calidad", p));
                for (preset, icon, text) in [
                    (0u8, IconName::WandSparkles, "Auto"),
                    (3u8, IconName::Gem, "Alta (nativa)"),
                    (2u8, IconName::Gauge, "Media (900p)"),
                    (1u8, IconName::Rabbit, "Rápida (720p)"),
                ] {
                    card = card.child(
                        menu_item(
                            SharedString::from(format!("tb-q-{preset}")),
                            icon,
                            text,
                            None,
                            self.quality_preset == preset,
                            p,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.apply_quality_preset(preset);
                            this.ui.pop = None;
                            cx.notify();
                        })),
                    );
                }
                card = card.child(menu_head("Códec", p));
                for (pref, icon, text, key) in [
                    (VideoCodecPreference::Auto, IconName::WandSparkles, "Automático", "auto"),
                    (VideoCodecPreference::HardwareH264, IconName::Cpu, "H.264 por hardware", "hw"),
                    (VideoCodecPreference::HybridTiles, IconName::Grid2x2, "Tiles", "tiles"),
                ] {
                    card = card.child(
                        menu_item(
                            SharedString::from(format!("tb-codec-{key}")),
                            icon,
                            text,
                            None,
                            self.codec_pref == pref,
                            p,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.apply_codec_pref(pref);
                            this.ui.pop = None;
                            cx.notify();
                        })),
                    );
                }
            }
            "kbd" => {
                card = card.child(menu_head("Enviar atajo", p));
                // Atajos que el equipo local se queda (o que no existen en este teclado).
                // `Special` los resuelve el host según su sistema; `Chord` son teclas
                // virtuales (Win = Cmd en Mac).
                enum Shortcut {
                    Special(&'static str),
                    Chord(&'static [u16]),
                    TypeClipboard,
                }
                let remote_mac = remote_keys::is_mac_os_name(&self.os_name);
                let remote_linux = remote_keys::is_linux_os_name(&self.os_name);
                let items: Vec<(&'static str, IconName, &'static str, &'static str, Shortcut)> = if remote_linux {
                    // Linux: Super = tecla Windows. Los atajos son los de GNOME y KDE.
                    vec![
                        ("super", IconName::AppWindow, "Tecla Super (actividades)", "Super", Shortcut::Special("Win")),
                        ("lock", IconName::Lock, "Bloquear sesión", "Super L", Shortcut::Special("Lock")),
                        ("term", IconName::SquareTerminal, "Abrir terminal", "Ctrl Alt T", Shortcut::Chord(&[0x11, 0x12, 0x54])),
                        ("run", IconName::Search, "Ejecutar comando", "Alt F2", Shortcut::Chord(&[0x12, 0x71])),
                        ("tab", IconName::Layers, "Cambiar de ventana", "Alt Tab", Shortcut::Special("Alt+Tab")),
                        ("cad", IconName::Activity, "Ctrl+Alt+Supr (cerrar sesión)", "Ctrl Alt Supr", Shortcut::Special("Ctrl+Alt+Del")),
                        ("prt", IconName::Camera, "Captura de pantalla", "Impr Pant", Shortcut::Chord(&[0x2C])),
                        ("clip", IconName::ClipboardType, "Escribir el portapapeles", "texto", Shortcut::TypeClipboard),
                    ]
                } else if remote_mac {
                    vec![
                        ("cad", IconName::Activity, "Forzar salida de apps", "⌘ ⌥ Esc", Shortcut::Special("Ctrl+Alt+Del")),
                        ("lock", IconName::Lock, "Bloquear pantalla", "⌃ ⌘ Q", Shortcut::Special("Lock")),
                        ("spot", IconName::Search, "Spotlight", "⌘ Espacio", Shortcut::Chord(&[0x5B, 0x20])),
                        ("tab", IconName::Layers, "Cambiar de app", "⌘ Tab", Shortcut::Special("Alt+Tab")),
                        ("shot", IconName::Camera, "Captura de pantalla", "⌘ ⇧ 4", Shortcut::Chord(&[0x5B, 0x10, 0x34])),
                        ("clip", IconName::ClipboardType, "Escribir el portapapeles", "texto", Shortcut::TypeClipboard),
                    ]
                } else {
                    vec![
                        ("cad", IconName::Activity, "Ctrl+Alt+Supr", "Ctrl Alt Supr", Shortcut::Special("Ctrl+Alt+Del")),
                        ("lock", IconName::Lock, "Bloquear equipo", "Win L", Shortcut::Special("Lock")),
                        ("taskmgr", IconName::Activity, "Administrador de tareas", "Ctrl Shift Esc", Shortcut::Special("Ctrl+Shift+Esc")),
                        ("win", IconName::AppWindow, "Tecla Windows", "Win", Shortcut::Special("Win")),
                        ("run", IconName::SquareTerminal, "Ejecutar", "Win R", Shortcut::Chord(&[0x5B, 0x52])),
                        ("desk", IconName::Frame, "Mostrar escritorio", "Win D", Shortcut::Chord(&[0x5B, 0x44])),
                        ("explorer", IconName::Folder, "Explorador", "Win E", Shortcut::Chord(&[0x5B, 0x45])),
                        ("tab", IconName::Layers, "Alt+Tab", "Alt Tab", Shortcut::Special("Alt+Tab")),
                        ("ctab", IconName::Layers, "Ctrl + Alt + Tab", "Ctrl Alt Tab", Shortcut::Special("Ctrl+Alt+Tab")),
                        ("prt", IconName::Camera, "Impr Pant", "Impr Pant", Shortcut::Chord(&[0x2C])),
                        ("clip", IconName::ClipboardType, "Escribir el portapapeles", "texto", Shortcut::TypeClipboard),
                    ]
                };
                for (key, icon, text, hint, action) in items {
                    let action = std::rc::Rc::new(action);
                    card = card.child(
                        menu_item(
                            SharedString::from(format!("tb-key-{key}")),
                            icon,
                            text,
                            Some(hint.into()),
                            false,
                            p,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.allow_control {
                                match &*action {
                                    Shortcut::Special(combo) => {
                                        this.send_control(ControlMessage::SpecialKey { combo: (*combo).into() })
                                    }
                                    Shortcut::Chord(vks) => this.send_chord(vks),
                                    Shortcut::TypeClipboard => this.type_clipboard(cx),
                                }
                            } else {
                                this.status_line = "Activá el modo control para enviar atajos".into();
                            }
                            this.ui.pop = None;
                            cx.notify();
                        })),
                    );
                }
                card = card.child(menu_head("Teclado", p));
                let swap = self.kb.swap_ctrl_cmd;
                card = card.child(
                    menu_item(
                        "tb-kbd-swap",
                        IconName::ArrowLeftRight,
                        "Intercambiar Ctrl ⇄ Cmd",
                        Some(if cfg!(target_os = "macos") { "Cmd = Ctrl" } else { "Ctrl = Cmd" }.into()),
                        swap,
                        p,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_swap_ctrl_cmd(!swap);
                        this.ui.pop = None;
                        cx.notify();
                    })),
                );
                card = card.child(menu_head("Modo", p));
                let granted = self.ui.granted_control;
                card = card
                    .child(
                        menu_item("tb-mode-control", IconName::MousePointer2, "Control completo", None, self.allow_control, p)
                            .when(!granted, |d| d.opacity(0.5))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if granted {
                                    this.allow_control = true;
                                } else {
                                    this.status_line = "La sesión se abrió en modo solo ver".into();
                                }
                                this.ui.pop = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        menu_item("tb-mode-view", IconName::Eye, "Solo ver", None, !self.allow_control, p).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.allow_control = false;
                                this.ui.pop = None;
                                cx.notify();
                            }),
                        ),
                    );
            }
            "clip" => {
                card = card
                    .child(menu_head("Portapapeles", p))
                    .child(
                        menu_item("tb-clip-send", IconName::ClipboardCopy, "Enviar mi portapapeles al equipo", None, false, p)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.ui.pop = None;
                                if !this.allow_control {
                                    this.status_line = "Modo solo ver: el portapapeles está deshabilitado".into();
                                } else if let Some(txt) = read_clipboard_text() {
                                    this.send_control(ControlMessage::ClipboardText { text: txt });
                                    this.status_line = "Portapapeles enviado".into();
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        menu_item("tb-clip-type", IconName::ClipboardType, "Escribir el texto copiado", Some("teclea".into()), false, p)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.ui.pop = None;
                                if this.allow_control {
                                    this.type_clipboard(cx);
                                } else {
                                    this.status_line = "Activá el modo control para escribir".into();
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .px(px(10.))
                            .py(px(6.))
                            .text_xs()
                            .text_color(rgb(p.faint))
                            .child("Ctrl+C / Ctrl+V entre las dos PCs funciona solo; los archivos copiados también."),
                    );
            }
            "svc" => {
                let resolved = self.resolved_device_id();
                let client_opt = self.client.clone();
                let active_list = resolved
                    .as_ref()
                    .map(|(did, _)| crate::service_proxy::active_tunnels_for_key(&format!("dev:{did}")))
                    .unwrap_or_default();
                let mut rows = div()
                    .id("tb-svc-list")
                    .max_h(px(260.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(5.));
                if self.services_loading && self.services.is_empty() {
                    rows = rows.child(div().text_xs().text_color(rgb(p.muted)).py(px(6.)).child("Cargando servicios…"));
                } else if self.services.is_empty() {
                    rows = rows.child(
                        div()
                            .text_xs()
                            .text_color(rgb(p.muted))
                            .py(px(6.))
                            .child("Este equipo todavía no tiene servicios."),
                    );
                } else {
                    for (idx, svc) in self.services.clone().into_iter().enumerate() {
                        let active = active_list
                            .iter()
                            .find(|(_, rh, rp, _)| *rh == svc.remote_host && *rp == svc.remote_port)
                            .cloned();
                        let addr = if svc.scheme == "tcp" {
                            format!("tcp://{}:{}", svc.remote_host, svc.remote_port)
                        } else {
                            format!("{}://{}:{}{}", svc.scheme, svc.remote_host, svc.remote_port, svc.path)
                        };
                        let sub = if let Some((_, _, _, ref url)) = active {
                            format!("Activo · {url}")
                        } else {
                            addr
                        };
                        let is_on = active.is_some();
                        let svc_click = svc.clone();
                        let client_stop = client_opt.clone();
                        rows = rows.child(
                            div()
                                .id(SharedString::from(format!("tb-px-{idx}")))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .px(px(9.))
                                .py(px(6.))
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(if is_on { p.success } else { p.border }))
                                .bg(rgb(p.canvas))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(p.raised)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.launch_proxy_service(svc_click.clone(), cx);
                                }))
                                .child(if is_on {
                                    div().flex_none().size(px(8.)).rounded_full().bg(rgb(p.success)).into_any_element()
                                } else {
                                    Icon::new(IconName::Globe).size(px(14.)).text_color(rgb(p.accent)).into_any_element()
                                })
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .child(div().text_xs().font_semibold().truncate().text_color(rgb(p.text)).child(svc.name))
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .font_family(MONO)
                                                .truncate()
                                                .text_color(rgb(if is_on { p.success } else { p.muted }))
                                                .child(sub),
                                        ),
                                )
                                .when_some(active, |d, (tid, _, _, _)| {
                                    d.child(
                                        icon_btn_sm(
                                            SharedString::from(format!("tb-px-stop-{idx}")),
                                            IconName::X,
                                            "Cortar túnel",
                                            false,
                                            p,
                                        )
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            cx.stop_propagation();
                                            let stop_w = client_stop.clone();
                                            cx.spawn(async move |_, cx| {
                                                let _ = cx.update(|cx| {
                                                    if let Some(c) = stop_w.as_ref().and_then(|w| w.upgrade()) {
                                                        c.update(cx, |c, cx| c.close_service_tunnel(tid, cx));
                                                    }
                                                });
                                            })
                                            .detach();
                                            cx.notify();
                                        })),
                                    )
                                }),
                        );
                    }
                }
                card = card
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(Icon::new(IconName::Globe).size(px(14.)).text_color(rgb(p.accent)))
                            .child(div().flex_1().text_xs().font_semibold().child("Servicios de este equipo"))
                            .child(
                                icon_btn_sm("tb-svc-ref", IconName::RefreshCw, "Actualizar lista", false, p).on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.services_status.clear();
                                        this.load_services(cx);
                                    },
                                )),
                            )
                            .child(
                                icon_btn_sm("tb-svc-x", IconName::X, "Cerrar", false, p).on_click(cx.listener(|this, _, _, cx| {
                                    this.ui.pop = None;
                                    cx.notify();
                                })),
                            ),
                    )
                    .child(rows)
                    .when(!self.services_status.is_empty(), |d| {
                        d.child(div().text_xs().text_color(rgb(p.warning)).child(self.services_status.clone()))
                    })
                    .when(self.services_needs_pw, |d| {
                        if let (Some((did, host)), Some(w)) = (resolved.clone(), client_opt.clone()) {
                            let target = crate::service_proxy::ServicePopupTarget::Device {
                                device_id: did,
                                hostname: host,
                                online: true,
                            };
                            d.child(
                                ghost_btn("tb-svc-pw", Some(IconName::KeyRound), "Ingresar contraseña en AgentDesk", p).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.ui.pop = None;
                                        let cw = w.clone();
                                        let tg = target.clone();
                                        cx.spawn(async move |_, cx| {
                                            let _ = cx.update(|cx| {
                                                crate::service_proxy::focus_main_and_open_service_popup(&cw, tg, true, cx);
                                            });
                                        })
                                        .detach();
                                        cx.notify();
                                    }),
                                ),
                            )
                        } else {
                            d
                        }
                    })
                    .child(div().h(px(1.)).bg(rgb(p.border)))
                    .child(
                        ghost_btn("tb-svc-add", Some(IconName::Plus), "Agregar servicio", p).on_click(cx.listener(
                            |this, _, window, cx| {
                                this.open_add_service(window, cx);
                                cx.notify();
                            },
                        )),
                    )
                    .when_some(resolved.zip(client_opt), |d, ((did, host), w)| {
                        let target = crate::service_proxy::ServicePopupTarget::Device {
                            device_id: did,
                            hostname: host,
                            online: true,
                        };
                        d.child(
                            ghost_btn("tb-svc-cfg", Some(IconName::Settings2), "Probar puerto / configurar…", p).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.ui.pop = None;
                                    let cw = w.clone();
                                    let tg = target.clone();
                                    cx.spawn(async move |_, cx| {
                                        let _ = cx.update(|cx| {
                                            crate::service_proxy::focus_main_and_open_service_popup(&cw, tg, false, cx);
                                        });
                                    })
                                    .detach();
                                    cx.notify();
                                }),
                            ),
                        )
                    });
            }
            _ => {
                let ctl = self.allow_control;
                let (rec_icon, rec_txt, rec_on) = match &self.rec {
                    RecState::Off => (IconName::Video, "Grabar la sesión".to_string(), false),
                    RecState::Asking(_) => (IconName::LoaderCircle, "Esperando permiso para grabar…".to_string(), true),
                    RecState::On(since, _) => {
                        let s = since.elapsed().as_secs();
                        (IconName::CircleStop, format!("Detener la grabación ({}:{:02})", s / 60, s % 60), true)
                    }
                };
                card = card
                    .child(
                        menu_item("tb-wb", IconName::PenTool, "Pizarra", None, self.whiteboard_active, p).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.ui.pop = None;
                                this.toggle_whiteboard();
                                cx.notify();
                            },
                        )),
                    )
                    .child(menu_item("tb-rec", rec_icon, rec_txt, None, rec_on, p).on_click(cx.listener(|this, _, _, cx| {
                        this.ui.pop = None;
                        this.toggle_recording();
                        this.ui.last_activity = Instant::now();
                        cx.notify();
                    })))
                    .child(
                        menu_item("tb-res", IconName::Cpu, "Recursos del equipo", None, self.side_panel == SidePanel::Resources, p)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_side(SidePanel::Resources);
                                cx.notify();
                            })),
                    )
                    .child(div().h(px(1.)).my(px(4.)).bg(rgb(p.border)))
                    .child(
                        menu_item("tb-lock", IconName::Lock, "Bloquear equipo remoto", None, false, p)
                            .when(!ctl, |d| d.opacity(0.5))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if ctl {
                                    this.send_control(ControlMessage::SessionAction {
                                        action: "lock".into(),
                                        target_user: None,
                                        delay_secs: None,
                                    });
                                }
                                this.ui.pop = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        menu_item("tb-signout", IconName::LogOut, "Cerrar sesión de Windows", None, false, p)
                            .when(!ctl, |d| d.opacity(0.5))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if ctl {
                                    this.send_control(ControlMessage::SessionAction {
                                        action: "signout".into(),
                                        target_user: None,
                                        delay_secs: None,
                                    });
                                }
                                this.ui.pop = None;
                                cx.notify();
                            })),
                    )
                    .when(self.logon.available() && ctl, |d| {
                        d.child(
                            menu_item("tb-logon", IconName::KeyRound, "Usuario de Windows guardado…", None, false, p)
                                .on_click(cx.listener(|this, _, window, cx| this.open_logon_editor(window, cx))),
                        )
                    })
                    .child(
                        menu_item("tb-users", IconName::Users, "Usuarios de Windows", None, self.users_popup, p).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.users_popup = !this.users_popup;
                                if this.users_popup {
                                    this.send_control(ControlMessage::RequestHardwareResources);
                                }
                                this.ui.pop = None;
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        menu_item("tb-reboot", IconName::RotateCcw, "Reiniciar y reconectar", None, false, p)
                            .when(!ctl, |d| d.opacity(0.5))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if ctl {
                                    this.confirm_reboot = true;
                                }
                                this.ui.pop = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        menu_item(
                            "tb-print",
                            IconName::Printer,
                            "Impresión remota",
                            None,
                            self.side_panel == SidePanel::Print,
                            p,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_side(SidePanel::Print);
                            cx.notify();
                        })),
                    )
                    .child(
                        menu_item("tb-shot", IconName::Camera, "Imprimir captura de pantalla", None, false, p).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.ui.pop = None;
                                this.print_current_screenshot(cx);
                                cx.notify();
                            }),
                        ),
                    );
            }
        }
        Some(wrap(card))
    }

    fn render_floating_toolbar(&mut self, p: Palette, cx: &mut Context<Self>) -> Div {
        use crate::ui::{icon_btn, tip, vsep};
        use gpui_kit::assets::IconName;
        use gpui_kit::component::Icon;

        if !self.toolbar_visible() {
            // Minimizada: pestañita pegada al borde superior; un clic despliega la barra.
            let unread = self.chat_unread;
            return div().absolute().top_0().left_0().right_0().flex().justify_center().child(
                div()
                    .id("toolbar-tab")
                    .occlude()
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(6.))
                    .w(px(64.))
                    .h(px(18.))
                    .rounded_b(px(9.))
                    .bg(rgb(p.accent))
                    .text_color(rgb(0xFFFFFF))
                    .shadow_md()
                    .cursor_pointer()
                    .hover(|s| s.h(px(22.)))
                    .tooltip(tip("Mostrar la barra de herramientas"))
                    .child(Icon::new(IconName::ChevronDown).size(px(14.)))
                    .when(unread > 0, |d| {
                        d.child(
                            div()
                                .absolute()
                                .top(px(2.))
                                .right(px(-6.))
                                .size(px(9.))
                                .rounded_full()
                                .border_1()
                                .border_color(rgb(0xFFFFFF))
                                .bg(rgb(0xEF4444)),
                        )
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.ui.last_activity = Instant::now();
                        cx.notify();
                    })),
            );
        }

        let pop = self.ui.pop;
        let side = self.side_panel;
        let (q_col, q_name) = crate::session_info::quality(self.rtt_ms, p);
        let route = if self.transport_p2p { "P2P" } else { "Relay" };
        let stat_tip = format!(
            "{q_name} · {route} · {} ms · {:.0} fps · tocá Info para ver el detalle",
            self.rtt_ms, self.fps
        );
        let pop_btn = |id: &'static str, icon: IconName, label: &'static str, key: &'static str| {
            icon_btn(id, icon, label, pop == Some(key), p)
        };
        let side_btn = |id: &'static str, icon: IconName, label: &'static str, panel: SidePanel| {
            icon_btn(id, icon, label, side == panel, p)
        };
        let recording = !matches!(self.rec, RecState::Off);

        let bar = crate::session_info::bar_shell("session-toolbar", p)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(crate::session_info::ident(
                crate::os_icons::os_logo(&self.os_name).size(px(16.)).text_color(rgb(p.muted)).into_any_element(),
                self.label.clone(),
                q_col,
                stat_tip,
                recording,
                p,
            ))
            .child(vsep(p))
            // Pantalla y teclado
            .child(
                pop_btn("tb-mon", IconName::Monitor, "Pantalla: monitor, calidad y códec", "mon").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.ui.pop = if this.ui.pop == Some("mon") { None } else { Some("mon") };
                        cx.notify();
                    },
                )),
            )
            .child(
                icon_btn("tb-full", IconName::Maximize, "Pantalla completa", false, p).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.ui.pop = None;
                        window.toggle_fullscreen();
                        cx.notify();
                    },
                )),
            )
            .child(
                pop_btn("tb-kbd", IconName::Keyboard, "Teclado: atajos, Ctrl+Alt+Supr y modo de control", "kbd").on_click(
                    cx.listener(|this, _, _, cx| {
                        this.ui.pop = if this.ui.pop == Some("kbd") { None } else { Some("kbd") };
                        cx.notify();
                    }),
                ),
            )
            .when(!self.reverse, |bar| {
                let ready = self.switch_ready && self.switched.is_none();
                bar.child(
                    pop_btn(
                        "tb-switch",
                        IconName::ArrowLeftRight,
                        if self.switched.is_some() {
                            "La conexión ya está invertida"
                        } else if self.switch_ready {
                            "Invertir la conexión: que el otro equipo vea esta PC"
                        } else {
                            "No se puede invertir: el otro equipo usa QuickSupport o una versión anterior de AgentDesk"
                        },
                        "switch",
                    )
                    .when(!ready, |b| b.opacity(0.4))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if ready {
                            this.ui.pop = if this.ui.pop == Some("switch") { None } else { Some("switch") };
                        }
                        cx.notify();
                    })),
                )
            })
            .child(vsep(p))
            // Datos: archivos, portapapeles, chat, audio y micrófono
            .child(
                side_btn("tb-files", IconName::FolderUp, "Archivos", SidePanel::Files).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.ui.pop = None;
                        this.open_file_browser(cx);
                        cx.notify();
                    },
                )),
            )
            .child(
                pop_btn("tb-clip", IconName::Clipboard, "Portapapeles: enviar o escribir el texto copiado", "clip").on_click(
                    cx.listener(|this, _, _, cx| {
                        this.ui.pop = if this.ui.pop == Some("clip") { None } else { Some("clip") };
                        cx.notify();
                    }),
                ),
            )
            .child(
                side_btn("tb-chat", IconName::MessageSquare, "Chat", SidePanel::Chat)
                    .relative()
                    .when(self.chat_unread > 0, |b| {
                        b.child(
                            div()
                                .absolute()
                                .top(px(1.))
                                .right(px(1.))
                                .min_w(px(15.))
                                .h(px(15.))
                                .px(px(3.))
                                .rounded_full()
                                .bg(rgb(0xEF4444))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(9.))
                                .font_semibold()
                                .text_color(rgb(0xFFFFFF))
                                .child(self.chat_unread.min(99).to_string()),
                        )
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_side(SidePanel::Chat);
                        cx.notify();
                    })),
            )
            .child(
                icon_btn(
                    "tb-audio",
                    if self.audio_enabled { IconName::Volume2 } else { IconName::VolumeX },
                    if self.audio_enabled { "Silenciar audio remoto" } else { "Activar audio remoto" },
                    false,
                    p,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.ui.pop = None;
                    this.audio_enabled = !this.audio_enabled;
                    this.audio_mute_flag
                        .store(!this.audio_enabled, std::sync::atomic::Ordering::Relaxed);
                    this.send_control(ControlMessage::AudioControl { enabled: this.audio_enabled });
                    cx.notify();
                })),
            )
            .child(
                icon_btn(
                    "tb-mic",
                    if self.mic_on { IconName::Mic } else { IconName::MicOff },
                    if self.mic_on { "Cerrar micrófono" } else { "Hablar (abrir micrófono)" },
                    self.mic_on,
                    p,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.ui.pop = None;
                    this.mic_on = !this.mic_on;
                    this.mic_flag.store(this.mic_on, std::sync::atomic::Ordering::Relaxed);
                    this.send_control(ControlMessage::SessionAction {
                        action: if this.mic_on { "voice_on" } else { "voice_off" }.into(),
                        target_user: None,
                        delay_secs: None,
                    });
                    this.status_line = if this.mic_on {
                        "Micrófono abierto: el usuario te escucha (mejor con auriculares)".into()
                    } else {
                        "Micrófono cerrado".into()
                    };
                    this.ui.last_activity = Instant::now();
                    cx.notify();
                })),
            )
            // Pizarra activa: queda a mano para apagarla (si no, vive en «Más»).
            .when(self.whiteboard_active, |bar| {
                bar.child(icon_btn("tb-wb", IconName::PenTool, "Apagar la pizarra", true, p).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.toggle_whiteboard();
                        cx.notify();
                    },
                )))
            })
            .child(vsep(p))
            // Servicio + IA
            .when_some(
                self.resolved_device_id()
                    .filter(|_| self.client.is_some() && self.auth_token.as_ref().is_some_and(|t| !t.is_empty())),
                |bar, (did, _)| {
                    let active = crate::service_proxy::active_tunnels_for_key(&format!("dev:{did}"));
                    let chip = crate::session_info::chip_service(&self.services, &active);
                    let first = chip.as_ref().map(|(s, a)| (s.name.clone(), *a));
                    let svc_open = matches!(pop, Some("svc") | Some("svcadd"));
                    let launch = chip.map(|(s, _)| s);
                    bar.child(crate::session_info::service_chip(
                        first,
                        svc_open,
                        self.services.len(),
                        p,
                        Box::new(cx.listener(move |this, _, _, cx| {
                            if let Some(s) = launch.clone() {
                                this.ui.pop = None;
                                this.launch_proxy_service(s, cx);
                            }
                            cx.notify();
                        })),
                        Box::new(cx.listener(|this, _, window, cx| {
                            let opening = !matches!(this.ui.pop, Some("svc") | Some("svcadd"));
                            if !opening {
                                this.ui.pop = None;
                            } else if this.services.is_empty() && !this.services_loading {
                                this.open_add_service(window, cx);
                            } else {
                                this.ui.pop = Some("svc");
                                this.services_status.clear();
                                this.load_services(cx);
                            }
                            cx.notify();
                        })),
                    ))
                },
            )
            .child(
                icon_btn(
                    "tb-ai",
                    IconName::Bot,
                    "Copiloto IA: pregunta, mira la pantalla y ejecuta en este equipo",
                    self.copilot.as_ref().is_some_and(|c| c.read(cx).visible),
                    p,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.ui.pop = None;
                    this.ai_summary_open = false;
                    this.toggle_copilot(window, cx);
                })),
            )
            .child(vsep(p))
            // Info, Más, barra y cortar
            .child(
                pop_btn("tb-info", IconName::Info, "Info de la conexión: IP, ID, tiempo y datos consumidos", "info").on_click(
                    cx.listener(|this, _, _, cx| {
                        this.ui.pop = if this.ui.pop == Some("info") { None } else { Some("info") };
                        cx.notify();
                    }),
                ),
            )
            .child(
                pop_btn("tb-more", IconName::Ellipsis, "Más: pizarra, grabar, recursos, bloquear, reiniciar…", "more").on_click(
                    cx.listener(|this, _, _, cx| {
                        this.ui.pop = if this.ui.pop == Some("more") { None } else { Some("more") };
                        cx.notify();
                    }),
                ),
            )
            .child(
                icon_btn(
                    "tb-pin",
                    if self.ui.pinned { IconName::PinOff } else { IconName::Pin },
                    if self.ui.pinned { "Desfijar la barra" } else { "Fijar la barra" },
                    self.ui.pinned,
                    p,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.ui.pinned = !this.ui.pinned;
                    this.ui.last_activity = Instant::now();
                    cx.notify();
                })),
            )
            .child(
                icon_btn("tb-min", IconName::ChevronUp, "Minimizar la barra", false, p).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.ui.pinned = false;
                        this.ui.pop = None;
                        this.chat_attention_until = None;
                        this.ui.last_activity = Instant::now() - Duration::from_secs(10);
                        cx.notify();
                    },
                )),
            )
            .child(
                crate::session_info::end_btn(
                    "end-session",
                    if self.reverse { "Terminar y devolver el control" } else { "Terminar sesión" },
                    p,
                ).on_click(cx.listener(
                    |this, _, window, _| {
                        this.terminate_and_close(false, window);
                    },
                )),
            );

        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(bar)
    }

    /// Abre (o trae al frente) la ventana del explorador de dos paneles.
    fn open_file_browser(&mut self, cx: &mut Context<Self>) {
        if let Some(h) = self.files_win.as_ref() {
            if h.update(cx, |_, window, _| window.activate_window()).is_ok() {
                return;
            }
        }
        let (dark, label, cmd, ready, book) = (
            self.dark,
            self.label.to_string(),
            self.fs_cmd_tx.clone(),
            self.fs_ready,
            self.fs_book.clone(),
        );
        let title = format!("Archivos · {label} — AgentDesk");
        let handle = cx.open_window(
            WindowOptions {
                icon: crate::ui::window_icon(),
                app_id: crate::ui::window_app_id(),
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: point(px(160.), px(110.)),
                    size: size(px(1180.), px(720.)),
                })),
                titlebar: Some(TitlebarOptions { title: Some(title.into()), ..Default::default() }),
                ..Default::default()
            },
            move |window, cx| cx.new(|cx| FileBrowser::new(dark, label, cmd, ready, book, window, cx)),
        );
        if let Ok(h) = handle {
            self.files_view = h.update(cx, |_, _, cx| cx.entity().downgrade()).ok();
            self.files_win = Some(h);
        }
    }

    /// Ventana del explorador abierta (las copias se ven ahí y no hace falta el aviso).
    fn file_browser_open(&self, cx: &mut App) -> bool {
        self.files_view.as_ref().is_some_and(|w| w.upgrade().is_some())
            && self.files_win.as_ref().is_some_and(|h| h.update(cx, |_, _, _| ()).is_ok())
    }

    /// Aviso de progreso abajo a la derecha (junto a la bandeja cuando el visor está maximizado),
    /// como el "Recibiendo portapapeles - 58%": copias del portapapeles siempre, y las del
    /// explorador cuando su ventana está cerrada.
    fn render_transfer_toast(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        use gpui_kit::assets::IconName;
        use gpui_kit::component::Icon;
        let browser_open = self.file_browser_open(cx);
        let items: Vec<_> = self
            .fs_book
            .items
            .iter()
            .filter(|t| t.clipboard || !browser_open)
            .filter(|t| t.finished_at.map_or(true, |at| at.elapsed() < Duration::from_secs(4)))
            .take(3)
            .cloned()
            .collect();
        if items.is_empty() {
            return None;
        }
        Some(
            div()
                .absolute()
                .right(px(14.))
                .bottom(px(16.))
                .w(px(320.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .children(items.into_iter().enumerate().map(|(i, t)| {
                    let running = t.state == TransferState::Running;
                    let pct = t.pct();
                    let verb = if t.incoming { "Recibiendo" } else { "Enviando" };
                    let title = match (&t.state, t.clipboard) {
                        (TransferState::Running, true) => format!("{verb} portapapeles · {pct:.0}%"),
                        (TransferState::Running, false) => format!("{verb} {} · {pct:.0}%", t.label),
                        (TransferState::Done(_), true) => "Portapapeles listo para pegar".to_string(),
                        (TransferState::Done(_), false) => format!("{} copiado", t.label),
                        (TransferState::Failed(_), _) => "No se pudo copiar".to_string(),
                    };
                    let (icon, color) = match &t.state {
                        TransferState::Running => (IconName::ClipboardCopy, p.accent),
                        TransferState::Done(_) => (IconName::CircleCheck, p.success),
                        TransferState::Failed(_) => (IconName::CircleX, p.danger),
                    };
                    let icon = if running && !t.clipboard {
                        if t.incoming { IconName::Download } else { IconName::Upload }
                    } else {
                        icon
                    };
                    let sub = if running && !t.current.is_empty() { format!("{} · {}", t.current, t.detail()) } else { t.detail() };
                    let job = t.job;
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .px(px(12.))
                        .py(px(10.))
                        .rounded(px(12.))
                        .border_1()
                        .border_color(rgb(p.border))
                        .bg(rgba((p.panel << 8) | 0xF2))
                        .shadow_lg()
                        .child(Icon::new(icon).size(px(18.)).text_color(rgb(color)))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .gap(px(5.))
                                .child(div().text_xs().font_semibold().text_color(rgb(p.text)).truncate().child(title))
                                .when(running, |d| d.child(progress_bar(pct, p.accent, p)))
                                .child(div().text_xs().text_color(rgb(p.muted)).truncate().child(sub)),
                        )
                        .when(running, |d| {
                            d.child(
                                div()
                                    .id(("tt-cancel", i))
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .justify_center()
                                    .size(px(24.))
                                    .rounded(px(6.))
                                    .cursor_pointer()
                                    .text_color(rgb(p.muted))
                                    .hover(|s| s.bg(rgb(p.raised)).text_color(rgb(p.text)))
                                    .child(Icon::new(IconName::X).size(px(14.)))
                                    .tooltip(crate::ui::tip("Cancelar"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let _ = this.fs_cmd_tx.send(FsCmd::Cancel(job));
                                        cx.notify();
                                    })),
                            )
                        })
                })),
        )
    }

    /// Aviso pequeño abajo a la izquierda (transferencias y estado).
    /// Aviso corto sobre la imagen (mismo toast que los avisos del equipo remoto).
    pub fn show_notice(&mut self, text: String) {
        self.status_line = text;
        self.ui.last_activity = Instant::now();
    }

    fn render_status_toast(&self, p: Palette) -> Option<Div> {
        use gpui_kit::assets::IconName;
        use gpui_kit::component::Icon;
        let (icon, text) = if !self.file_status.is_empty() && self.side_panel != SidePanel::Files {
            (IconName::FileArchive, self.file_status.clone())
        } else if self.chat_attention_active() && !self.status_line.is_empty() {
            (IconName::MessageSquare, self.status_line.clone())
        } else if self.current_frame.is_some() && !self.status_line.is_empty() && self.ui.last_activity.elapsed() < Duration::from_secs(6) {
            (IconName::Info, self.status_line.clone())
        } else {
            return None;
        };
        Some(
            div()
                .absolute()
                .left(px(12.))
                .bottom(px(16.))
                .max_w(px(360.))
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(12.))
                .py(px(10.))
                .rounded(px(12.))
                .border_1()
                .border_color(rgb(p.border))
                .bg(rgba((p.panel << 8) | 0xEB))
                .shadow_lg()
                .text_xs()
                .text_color(rgb(p.text))
                .child(Icon::new(icon).size(px(16.)).text_color(rgb(p.accent)))
                .child(div().flex_1().min_w_0().child(text)),
        )
    }
}

impl Drop for RemoteSession {
    fn drop(&mut self) {
        self.finish_session(false);
    }
}

/// Hace titilar la ventana del visor en la barra de tareas (mensaje entrante).
#[cfg(windows)]
fn flash_window(window: &mut Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{FlashWindowEx, FLASHWINFO, FLASHW_ALL, FLASHW_TIMERNOFG};
    let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
    let RawWindowHandle::Win32(h) = handle.as_raw() else { return };
    let info = FLASHWINFO {
        cbSize: std::mem::size_of::<FLASHWINFO>() as u32,
        hwnd: HWND(h.hwnd.get() as *mut _),
        dwFlags: FLASHW_ALL | FLASHW_TIMERNOFG,
        uCount: 0,
        dwTimeout: 0,
    };
    unsafe {
        let _ = FlashWindowEx(&info);
    }
}

#[cfg(not(windows))]
fn flash_window(_window: &mut Window) {
    let _ = std::process::Command::new("notify-send")
        .args(["AgentDesk", "Nuevo mensaje en la sesión remota"])
        .spawn();
}

#[cfg(windows)]
fn drag_watch_loop(tx: &tokio_mpsc::UnboundedSender<DragOut>, out: &tokio_mpsc::UnboundedSender<DataPacket>) {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, GetSystemMetrics, GetWindowThreadProcessId, WindowFromPoint, SM_SWAPBUTTON,
    };
    let vk = if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0 { VK_RBUTTON } else { VK_LBUTTON };
    let me = std::process::id();
    let started = Instant::now();
    let mut left = false;
    loop {
        std::thread::sleep(Duration::from_millis(25));
        let down = unsafe { GetAsyncKeyState(vk.0 as i32) } as u16 & 0x8000 != 0;
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_err() {
            continue;
        }
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(WindowFromPoint(pt), Some(&mut pid));
        }
        let inside = pid == me;
        if !down {
            if !inside {
                // Soltado fuera del visor: su on_mouse_up no se entera y el botón quedaría
                // apretado en el remoto.
                let _ = out.send(DataPacket::Input(InputEvent::MouseButton { button: MouseBtn::Left, pressed: false }));
            }
            if left {
                let _ = tx.send(DragOut::Dropped(agentdesk_capture::shell_drag::folder_at_point(pt.x, pt.y)));
            }
            return;
        }
        // Afuera con el botón apretado: arrastre hacia el equipo local.
        if !inside && !left && started.elapsed() > Duration::from_millis(150) {
            left = true;
            let _ = tx.send(DragOut::Left);
        }
        if started.elapsed() > Duration::from_secs(600) {
            return;
        }
    }
}
