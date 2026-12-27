pub mod perf;
pub mod telemetry;
pub mod winlogon;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

pub const MAX_DATA_PACKET_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum ProtocolError {
    #[error("wire packet exceeds maximum allowed size ({0} bytes)")]
    PacketTooLarge(usize),
    #[error("serialization error: {0}")]
    Codec(#[from] bincode::Error),
}

// ---------------------------------------------------------------------------
// E2EE Binary Data-Plane Protocol (travels encrypted inside Noise_XX)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrameEncoding {
    Jpeg,
    Lz4Rgba,
    HybridTiles,
    H264AnnexB,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioCodec {
    ImaAdpcm,
    /// Tramas Opus de 20 ms con su largo delante (ver `agentdesk-opus`). Solo se manda a
    /// quien la anunció con `SessionAction { action: "audio-opus" }`: un par viejo no sabe
    /// decodificar esta variante y cortaría la sesión.
    Opus,
}

/// `SessionAction` con que cada lado anuncia que sabe reproducir audio Opus (un par viejo
/// ignora acciones desconocidas).
pub const AUDIO_OPUS_ACTION: &str = "audio-opus";

/// Visor → host: el camino directo (P2P) pierde video; seguir todo por el relay. Un host viejo
/// la ignora y vuelve solo al relay cuando deja de recibir datagramas.
pub const P2P_STOP_ACTION: &str = "p2p-stop";

/// Visor → host: el técnico sacó del visor un arrastre empezado en el equipo remoto. El host
/// cancela el arrastre allá y contesta `ControlMessage::DragSelection` con lo arrastrado.
pub const DRAG_OUT_ACTION: &str = "drag-out";

// Grabación consentida (todas viajan como `SessionAction`, que un par viejo ignora):
/// Visor → host: el técnico quiere grabar. El host le pregunta a la persona frente al equipo.
pub const RECORD_REQUEST_ACTION: &str = "record-request";
/// Host → visor: la persona aceptó; recién ahí el visor empieza a escribir el archivo.
pub const RECORD_ALLOW_ACTION: &str = "record-allow";
/// Host → visor: rechazó, no contestó a tiempo o no hay nadie para preguntarle.
pub const RECORD_DENY_ACTION: &str = "record-deny";
/// Host → visor: la persona retiró el permiso durante la grabación (el visor corta ya).
pub const RECORD_REVOKE_ACTION: &str = "record-revoke";
/// Visor → host: el técnico terminó de grabar.
pub const RECORD_STOP_ACTION: &str = "record-stop";

// Invertir la conexión (también como `SessionAction`):
/// Visor → host al empezar: ¿sabés abrir la pantalla de quien te controla? Solo contesta un
/// host que tiene visor (QuickSupport y los servidores sin pantalla no).
pub const SWITCH_HELLO_ACTION: &str = "switch-hello";
/// Host → visor: sí, se puede invertir.
pub const SWITCH_READY_ACTION: &str = "switch-ready";
/// Visor → host: [`SwitchOffer`] en JSON dentro de `target_user`. La sesión queda en pausa.
pub const SWITCH_START_ACTION: &str = "switch-start";
/// Host → visor: la app del equipo la tomó y está abriendo la pantalla.
pub const SWITCH_OK_ACTION: &str = "switch-ok";
/// Host → visor: nadie la abrió; la sesión sigue como estaba.
pub const SWITCH_FAIL_ACTION: &str = "switch-fail";
/// Visor → host: terminó la inversión, sigue la sesión original.
pub const SWITCH_END_ACTION: &str = "switch-end";

/// Conexión lista hacia la PC de quien controla, para que la abra el equipo controlado. Viaja
/// solo por el túnel cifrado de la sesión y por el canal local entre el servicio y la app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwitchOffer {
    pub session_id: Uuid,
    pub relay_ws_path: String,
    pub viewer_relay_token: String,
    pub device_pubkey: String,
    pub hostname: String,
    pub os_name: String,
    pub allow_control: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioPacket {
    pub seq: u64,
    pub sample_rate: u32,
    pub channels: u8,
    pub codec: AudioCodec,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VideoCodecPreference {
    Auto,
    HardwareH264,
    HybridTiles,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WhiteboardTool {
    Pen,
    Highlighter,
    Arrow,
    Rect,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WhiteboardStroke {
    pub id: u64,
    pub tool: WhiteboardTool,
    pub color_rgba: u32,
    pub thickness: f32,
    pub points: Vec<(f32, f32)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrinterInfo {
    pub name: String,
    pub is_default: bool,
    pub status: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CursorShape {
    Arrow,
    IBeam,
    Hand,
    Wait,
    SizeNS,
    SizeWE,
    SizeAll,
    Cross,
    Hidden,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileDropTarget {
    Downloads,
    Desktop,
    Clipboard,
    RemotePrint,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoFrame {
    pub seq: u64,
    pub timestamp_ms: u64,
    pub width: u32,
    pub height: u32,
    pub encoding: FrameEncoding,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitorInfo {
    pub index: usize,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub is_primary: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum InputEvent {
    MouseMoveNorm { x: f32, y: f32 },
    MouseButton { button: MouseBtn, pressed: bool },
    MouseWheel { delta_y: i32 },
    Key { vk: u16, pressed: bool },
    UnicodeChar { ch: char },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MouseBtn {
    Left,
    Right,
    Middle,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ControlMessage {
    Ping {
        ts_ms: u64,
    },
    Pong {
        ts_ms: u64,
    },
    Chat {
        sender: String,
        text: String,
    },
    SetQuality {
        jpeg_quality: u8,
        max_fps: u8,
    },
    Terminate {
        reason: String,
    },
    MonitorList {
        monitors: Vec<MonitorInfo>,
        active_index: usize,
    },
    SelectMonitor {
        index: usize,
    },
    ClipboardText {
        text: String,
    },
    SpecialKey {
        combo: String,
    },
    FileOffer {
        transfer_id: Uuid,
        filename: String,
        size_bytes: u64,
        sha256: String,
    },
    FileChunk {
        transfer_id: Uuid,
        offset: u64,
        data: Vec<u8>,
        eof: bool,
    },
    FileAck {
        transfer_id: Uuid,
        ok: bool,
        message: String,
    },
    RequestHardwareResources,
    HardwareResourcesSnapshot {
        resources_json: String,
    },
    SessionAction {
        action: String,
        target_user: Option<String>,
        delay_secs: Option<u64>,
    },
    RebootPending {
        delay_secs: u64,
        reason: String,
    },
    FrameAck {
        seq: u64,
        decode_ms: u16,
    },
    RequestKeyframe,
    StreamPolicy {
        max_width: u16,
        jpeg_quality: u8,
        max_fps: u8,
        auto_adapt: bool,
    },
    CursorUpdate {
        x_norm: f32,
        y_norm: f32,
        visible: bool,
        shape: CursorShape,
    },
    P2pOffer {
        session_nonce: [u8; 16],
        p2p_key: [u8; 32],
        endpoints: Vec<String>,
    },
    P2pReady {
        remote_addr: String,
    },
    FileOfferEx {
        transfer_id: Uuid,
        filename: String,
        size_bytes: u64,
        sha256: String,
        target: FileDropTarget,
    },
    AudioControl {
        enabled: bool,
    },
    VideoCodecPolicy {
        preference: VideoCodecPreference,
    },
    VideoCodecActive {
        codec_name: String,
        hardware: bool,
    },
    WhiteboardStroke(WhiteboardStroke),
    WhiteboardUndo,
    WhiteboardClear,
    WhiteboardToggle {
        active: bool,
    },
    RequestPrinters,
    PrinterList {
        printers: Vec<PrinterInfo>,
    },
    RemotePrintJob {
        job_id: Uuid,
        filename: String,
        printer_name: Option<String>,
        sha256: String,
        size_bytes: u64,
    },
    RemotePrintResult {
        job_id: Uuid,
        ok: bool,
        message: String,
    },
    // --- Explorador de archivos v2 (ver `FS_PROTOCOL_VERSION`). ---
    // Solo se envían después del saludo: el visor manda `SessionAction { action: "fs2" }`
    // (que un host viejo ignora) y el host responde `FsHello`. Un par que no conoce estas
    // variantes corta la sesión al no poder decodificarlas, así que nunca van sin saludo.
    FsHello {
        version: u32,
    },
    FsRequest {
        req_id: u64,
        op: FsOp,
    },
    FsResponse {
        req_id: u64,
        result: Result<FsReply, String>,
    },
    /// Inicio de un trabajo de copia (lo manda quien envía los archivos).
    FsJobStart {
        job: Uuid,
        dest: FsDest,
        conflict: FsConflict,
        total_bytes: u64,
        total_files: u32,
    },
    /// Comienzo de un elemento del trabajo; los datos de un archivo siguen en `FsData`.
    FsItem {
        job: Uuid,
        rel_path: String,
        size: u64,
        is_dir: bool,
        mtime_ms: i64,
    },
    FsData {
        job: Uuid,
        data: Vec<u8>,
    },
    /// Fin (o aborto) del envío, de parte de quien envía.
    FsJobEnd {
        job: Uuid,
        ok: bool,
        message: String,
    },
    /// Veredicto de quien recibe (también sirve para cancelar desde el receptor).
    FsJobResult {
        job: Uuid,
        ok: bool,
        message: String,
    },
    // --- Explorador v2 (solo si los dos lados saludaron con `FsHello { version >= 2 }`). ---
    /// Receptor → emisor, para archivos de `FS_RESUME_MIN_BYTES` o más: desde qué byte
    /// mandar los datos. 0 = completo; un valor intermedio = reanudar una copia cortada;
    /// `size` = el receptor ya lo tiene (no se manda nada más de ese archivo).
    FsItemAck {
        job: Uuid,
        offset: u64,
    },
    /// Emisor → receptor: fin de un archivo con el SHA-256 (hex) del archivo completo. El
    /// receptor recién lo da por bueno (y le saca el `.agentdesk-part`) si coincide.
    FsItemEnd {
        job: Uuid,
        sha256: String,
    },
    /// Igual que `FsJobStart` pero anuncia un trabajo v2 (acks y SHA-256 por archivo). El
    /// emisor lo usa solo si el otro lado saludó con versión >= 2, así el receptor sabe por
    /// trabajo qué esperar sin depender del orden de los saludos.
    FsJobStartV2 {
        job: Uuid,
        dest: FsDest,
        conflict: FsConflict,
        total_bytes: u64,
        total_files: u32,
    },
    /// Host → visor, respuesta a `SessionAction { action: DRAG_OUT_ACTION }`: lo que se estaba
    /// arrastrando en el equipo remoto (rutas remotas; vacío si no se pudo saber). Solo se
    /// manda a un visor que preguntó, así un par viejo nunca la recibe.
    DragSelection {
        paths: Vec<String>,
    },
}

/// 1: explorador v2. 2: copias reanudables y SHA-256 por archivo (`FsItemAck`/`FsItemEnd`).
pub const FS_PROTOCOL_VERSION: u32 = 2;
/// Desde este tamaño el emisor espera `FsItemAck` antes de mandar datos (un viaje de ida y
/// vuelta por archivo grande); los chicos van directo y solo se verifican.
pub const FS_RESUME_MIN_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum FsOp {
    Drives,
    List { path: String },
    Mkdir { path: String },
    Delete { paths: Vec<String> },
    Rename { from: String, to: String },
    /// Pide al otro lado que envíe `paths` como el trabajo `job` hacia `dest`.
    Get { job: Uuid, paths: Vec<String>, dest: FsDest, conflict: FsConflict },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum FsReply {
    Drives { drives: Vec<FsDrive>, places: Vec<FsDrive> },
    Listing { path: String, entries: Vec<FsEntry> },
    Done,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FsDrive {
    pub path: String,
    pub label: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
    /// "fixed", "removable", "network", "cdrom", "place".
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FsEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub mtime_ms: i64,
    pub hidden: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FsDest {
    /// Carpeta absoluta del receptor.
    Dir(String),
    /// Carpeta temporal del receptor; al terminar se pone en su portapapeles.
    Clipboard,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FsConflict {
    Overwrite,
    KeepBoth,
    Skip,
    /// v2: reanudar. Sigue las copias a medias desde donde quedaron y saltea los archivos
    /// que ya están completos (mismo tamaño y fecha); el resto se sobrescribe. Solo se manda
    /// a un par con `FS_PROTOCOL_VERSION >= 2` (el motor lo baja a `Overwrite` si no).
    Resume,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum DataPacket {
    VideoFrame(VideoFrame),
    Input(InputEvent),
    Control(ControlMessage),
    Audio(AudioPacket),
}

impl DataPacket {
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let bytes = bincode::serialize(self)?;
        if bytes.len() > MAX_DATA_PACKET_BYTES {
            return Err(ProtocolError::PacketTooLarge(bytes.len()));
        }
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        if bytes.len() > MAX_DATA_PACKET_BYTES {
            return Err(ProtocolError::PacketTooLarge(bytes.len()));
        }
        Ok(bincode::deserialize(bytes)?)
    }
}

// ---------------------------------------------------------------------------
// Agent Control WebSocket Messages (/ws/agent)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WindowsSessionKey {
    pub id: u32,
    pub logon_time: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowsSession {
    pub key: WindowsSessionKey,
    pub username: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerToAgentMessage {
    Welcome {
        device_id: Uuid,
        public_code: String,
    },
    IncomingSession {
        session_id: Uuid,
        technician_name: String,
        allow_control: bool,
        allow_clipboard: bool,
        allow_files: bool,
        relay_path: String,
        host_relay_token: String,
        /// El técnico pidió que la persona frente al equipo acepte antes de entrar (además
        /// de la contraseña). Un host que no sabe preguntar no lo anuncia en `Capabilities`
        /// y el servidor no le manda estas sesiones.
        #[serde(default)]
        require_consent: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        windows_session: Option<WindowsSessionKey>,
    },
    TerminateSession {
        session_id: Uuid,
        reason: String,
    },
    RunDiagnostic {
        request_id: Uuid,
        kind: String,
    },
    RunCommand {
        request_id: Uuid,
        shell: String,
        command: String,
        timeout_secs: u64,
    },
    /// Tarea de la biblioteca (0.2.0+): el código va firmado por un admin y el
    /// agente decide según su política local si la ejecuta. Los valores de los
    /// campos llegan como variables de entorno `AD_<NOMBRE>`. Responde con
    /// `CommandResult`.
    RunTask {
        request_id: Uuid,
        payload: TaskPayload,
        #[serde(default)]
        signature: Option<TaskSignature>,
        #[serde(default)]
        chain: Vec<SignerCert>,
        #[serde(default)]
        params: std::collections::BTreeMap<String, String>,
        timeout_secs: u64,
    },
    SendWakeOnLan {
        request_id: Uuid,
        mac_addresses: Vec<String>,
        broadcast_ips: Vec<String>,
    },
    /// Túnel TCP por el relay hacia un puerto local del equipo (hoy solo SSH,
    /// lo manda el servidor únicamente a agentes de servidor Linux). El agente
    /// se une al relay como "host" y copia bytes entre el relay y 127.0.0.1:port.
    OpenTunnel {
        session_id: Uuid,
        relay_path: String,
        host_relay_token: String,
        target_port: u16,
    },
    /// Túnel TCP multiplexado y cifrado E2EE (Noise_XX) hacia un servicio local o LAN del equipo.
    OpenProxyTunnel {
        session_id: Uuid,
        relay_path: String,
        host_relay_token: String,
        target_host: String,
        target_port: u16,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentToServerMessage {
    WindowsSessions {
        sessions: Vec<WindowsSession>,
    },
    Heartbeat {
        screen_width: i32,
        screen_height: i32,
        private_mem_mb: f64,
        #[serde(default)]
        mac_addresses: Vec<String>,
        #[serde(default)]
        lan_ips: Vec<String>,
        /// Segundos sin teclado ni mouse en la sesión del usuario (None si no se sabe,
        /// p. ej. agentes viejos o un servicio sin sesión interactiva).
        #[serde(default)]
        idle_secs: Option<u64>,
    },
    SessionConsentResult {
        session_id: Uuid,
        accepted: bool,
        reason: Option<String>,
    },
    DiagnosticResult {
        request_id: Uuid,
        ok: bool,
        data: serde_json::Value,
        screenshot_jpeg_b64: Option<String>,
        error: Option<String>,
    },
    CommandResult {
        request_id: Uuid,
        ok: bool,
        exit_code: i32,
        stdout: String,
        stderr: String,
        duration_ms: u64,
    },
    WolResult {
        request_id: Uuid,
        ok: bool,
        sent_count: usize,
        detail: String,
    },
    /// Política local de tareas del equipo (0.2.0+), al conectarse: "all" | "signed" | "off"
    /// y las claves públicas de los firmantes en los que confía.
    TaskPolicy {
        policy: String,
        #[serde(default)]
        signers: Vec<String>,
    },
    /// Lo que sabe hacer este host, al conectarse (0.2.12+). Hoy: "consent" = muestra al
    /// usuario local el pedido de conexión y espera que acepte (`require_consent`).
    /// Los servidores viejos ignoran mensajes desconocidos.
    Capabilities {
        #[serde(default)]
        features: Vec<String>,
    },
    /// Connection-quality telemetry (host and viewer lines from this app), batched. Older
    /// servers ignore unknown messages.
    Telemetry {
        role: String,
        lines: Vec<String>,
    },
}

// ---------------------------------------------------------------------------
// HTTP REST API DTOs (/api/v1/*)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BootstrapRequest {
    pub organization_name: String,
    pub organization_slug: String,
    pub admin_email: String,
    pub admin_name: String,
    pub admin_password: String,
    pub bootstrap_token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
    #[serde(default)]
    pub totp_code: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthUserInfo {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub organization_name: String,
    pub email: String,
    pub display_name: String,
    pub role: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthResponse {
    pub token: String,
    pub expires_at: DateTime<Utc>,
    pub user: AuthUserInfo,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateEnrollmentRequest {
    pub label: String,
    pub max_uses: Option<i32>,
    pub expires_hours: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnrollmentDto {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub label: String,
    pub max_uses: i32,
    pub used_count: i32,
    pub expires_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateEnrollmentResponse {
    pub enrollment: EnrollmentDto,
    pub enrollment_token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnrollDeviceRequest {
    pub enrollment_token: Option<String>,
    pub support_code: Option<String>,
    pub ed25519_pubkey: String,
    pub hostname: String,
    pub os_name: String,
    pub os_arch: String,
    pub agent_version: String,
    pub kind: String,
    pub screen_width: i32,
    pub screen_height: i32,
    pub private_mem_mb: f64,
    #[serde(default)]
    pub mac_addresses: Vec<String>,
    #[serde(default)]
    pub lan_ips: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnrollDeviceResponse {
    pub device_id: Uuid,
    pub organization_id: Uuid,
    pub public_code: String,
    pub device_token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuickRegisterRequest {
    pub ed25519_pubkey: String,
    pub hostname: String,
    pub os_name: String,
    pub os_arch: String,
    pub agent_version: String,
    pub screen_width: i32,
    pub screen_height: i32,
    pub private_mem_mb: f64,
    pub access_password: String,
    #[serde(default)]
    pub owner_email: Option<String>,
    #[serde(default)]
    pub personal_password: Option<String>,
    #[serde(default)]
    pub mac_addresses: Vec<String>,
    #[serde(default)]
    pub lan_ips: Vec<String>,
    /// Proof that the caller holds the device's ed25519 private key: unix ms when it signed.
    /// Without it anyone who learned a device's public key (every viewer gets it) could
    /// re-register that device and set its access password.
    #[serde(default)]
    pub signed_at_ms: i64,
    /// Hex ed25519 signature over [`register_proof_message`].
    #[serde(default)]
    pub signature: String,
    /// "quicksupport" para AgentDesk QuickSupport (se borra a los 7 días sin conexión);
    /// vacío o "desktop" para el cliente.
    #[serde(default)]
    pub client_kind: Option<String>,
}

/// Capacidad que un host anuncia en `AgentToServerMessage::Capabilities` cuando puede
/// pedirle al usuario local que acepte una conexión.
pub const CAP_CONSENT: &str = "consent";

/// Capacidad que un agente anuncia en `AgentToServerMessage::Capabilities` cuando soporta
/// túneles TCP multiplexados y cifrados E2EE hacia servicios locales o de su LAN.
pub const CAP_SERVICE_PROXY: &str = "service_proxy";

/// Message a host signs to prove it owns `ed25519_pubkey` when it calls `/clients/register`.
pub fn register_proof_message(ed25519_pubkey: &str, signed_at_ms: i64) -> String {
    format!("agentdesk-register-v1:{ed25519_pubkey}:{signed_at_ms}")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuickRegisterResponse {
    pub device_id: Uuid,
    pub organization_id: Uuid,
    pub connection_id: String,
    pub device_token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RotatePasswordRequest {
    pub device_id: Uuid,
    pub new_password: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SetPersonalPasswordRequest {
    pub device_id: Uuid,
    #[serde(default)]
    pub personal_password: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DirectConnectRequest {
    pub connection_id: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub reconnect_token: Option<String>,
    pub caller_name: Option<String>,
    pub allow_control: bool,
    pub allow_clipboard: bool,
    /// Además de la contraseña, la persona frente al equipo tiene que aceptar.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub require_consent: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DirectConnectResponse {
    pub session_id: Uuid,
    pub viewer_relay_token: String,
    pub relay_ws_path: String,
    pub target_hostname: String,
    pub target_connection_id: String,
    pub device_pubkey: String,
    #[serde(default)]
    pub reconnect_token: Option<String>,
    #[serde(default)]
    pub reconnect_expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeartbeatRequest {
    pub device_id: Uuid,
    pub screen_width: i32,
    pub screen_height: i32,
    pub private_mem_mb: f64,
}

fn default_icon_kind() -> String {
    "desktop".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceDto {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub public_code: String,
    pub ed25519_pubkey: String,
    pub hostname: String,
    pub os_name: String,
    pub os_arch: String,
    pub agent_version: String,
    pub kind: String,
    pub screen_width: i32,
    pub screen_height: i32,
    pub private_mem_mb: f64,
    pub status: String,
    pub last_heartbeat_at: DateTime<Utc>,
    /// Inactividad del usuario según el último latido (solo equipos en línea).
    #[serde(default)]
    pub idle_secs: Option<u64>,
    #[serde(default)]
    pub group_id: Option<Uuid>,
    #[serde(default)]
    pub owner_email: Option<String>,
    #[serde(default)]
    pub has_personal_password: bool,
    #[serde(default = "default_icon_kind")]
    pub icon_kind: String,
    #[serde(default)]
    pub accent_color: String,
    #[serde(default)]
    pub mac_addresses: Vec<String>,
    #[serde(default)]
    pub lan_ips: Vec<String>,
    /// Tareas automáticas que acepta: "signed" | "all" | "off"; `None` = agente anterior a 0.2.0.
    #[serde(default)]
    pub task_policy: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateDeviceGroupRequest {
    #[serde(default)]
    pub group_id: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateDeviceAppearanceRequest {
    pub icon_kind: String,
    #[serde(default)]
    pub accent_color: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AddressBookEntryDto {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub device_id: Option<Uuid>,
    #[serde(default)]
    pub group_id: Option<Uuid>,
    pub alias: String,
    pub client_company: String,
    pub contact_name: String,
    pub contact_email: String,
    pub group_name: String,
    pub is_favorite: bool,
    pub notes: String,
    pub scheduled_next_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub device_public_code: Option<String>,
    pub device_hostname: Option<String>,
    pub device_status: Option<String>,
    pub device_os: Option<String>,
    pub device_last_heartbeat: Option<DateTime<Utc>>,
    #[serde(default = "default_icon_kind")]
    pub icon_kind: String,
    #[serde(default)]
    pub accent_color: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpsertAddressBookRequest {
    pub device_id: Option<Uuid>,
    #[serde(default)]
    pub group_id: Option<Uuid>,
    pub alias: String,
    pub client_company: String,
    pub contact_name: String,
    pub contact_email: String,
    pub group_name: String,
    pub is_favorite: bool,
    pub notes: String,
    pub scheduled_next_at: Option<DateTime<Utc>>,
    #[serde(default = "default_icon_kind")]
    pub icon_kind: String,
    #[serde(default)]
    pub accent_color: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateSupportRequest {
    pub requester_name: String,
    pub requester_contact: String,
    pub company_name: Option<String>,
    pub category: Option<String>,
    pub description: String,
    pub consent_accepted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateSupportResponse {
    pub ticket_id: Uuid,
    pub public_code: String,
    pub tracking_token: String,
    pub deep_link: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SupportTicketDto {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub public_code: String,
    pub requester_name: String,
    pub requester_contact: String,
    pub company_name: String,
    pub category: String,
    pub description: String,
    pub status: String,
    pub device_id: Option<Uuid>,
    pub assigned_to: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolveTicketRequest {
    pub outcome: String,
    pub resolution_summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateSessionRequest {
    pub device_id: Uuid,
    pub ticket_id: Option<Uuid>,
    pub allow_control: bool,
    pub allow_clipboard: bool,
    pub allow_files: bool,
    /// Contraseña del equipo (aleatoria o personal): obligatoria salvo `reconnect_token`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_password: Option<String>,
    /// Token de reconexión de 1 hora emitido tras ingresar la contraseña.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reconnect_token: Option<String>,
    /// Además de la contraseña, la persona frente al equipo tiene que aceptar.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub require_consent: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionDto {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub device_id: Uuid,
    pub ticket_id: Option<Uuid>,
    pub technician_id: Option<Uuid>,
    pub allow_control: bool,
    pub allow_clipboard: bool,
    pub allow_files: bool,
    pub status: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateSessionResponse {
    pub session: SessionDto,
    pub viewer_relay_token: String,
    pub relay_ws_path: String,
    pub device_pubkey: String,
    #[serde(default)]
    pub reconnect_token: Option<String>,
    #[serde(default)]
    pub reconnect_expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEventDto {
    pub id: i64,
    pub organization_id: Option<Uuid>,
    pub actor_id: Option<Uuid>,
    pub actor_type: String,
    pub action: String,
    pub resource_type: String,
    pub resource_id: String,
    pub outcome: String,
    pub metadata: serde_json::Value,
    pub occurred_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadArtifactDto {
    pub id: String,
    pub name: String,
    pub filename: String,
    pub platform: String,
    pub architecture: String,
    pub version: String,
    pub available: bool,
    pub size_bytes: u64,
    pub sha256: String,
    pub download_url: String,
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerEvent {
    pub kind: String,
    pub organization_id: Uuid,
    pub resource_id: String,
    pub summary: String,
    pub at: DateTime<Utc>,
}

// ---------------------------------------------------------------------------
// RMM, AI Copilot (ChatGPT OAuth), Calendar, Users/MFA, Docs DTOs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunDiagnosticRequest {
    pub kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunCommandRequest {
    pub shell: String,
    pub command: String,
    #[serde(default = "default_cmd_timeout")]
    pub timeout_secs: u64,
    /// Contraseña del equipo para abrir la terminal (0.2.13+). La respuesta trae un
    /// `terminal_token` para los comandos siguientes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_password: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_token: Option<String>,
}

fn default_cmd_timeout() -> u64 {
    15
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RmmCommandDto {
    pub id: Uuid,
    pub device_id: Uuid,
    pub shell: String,
    pub command: String,
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: i64,
    pub created_at: DateTime<Utc>,
    /// Token de la terminal abierta con la contraseña (30 min desde el último comando).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_token: Option<String>,
}

fn default_reasoning_effort() -> String {
    "high".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiSettingsDto {
    pub provider: String,
    pub model: String,
    pub base_url: String,
    pub has_api_key: bool,
    pub oauth_client_id: String,
    pub oauth_auth_url: String,
    pub oauth_token_url: String,
    pub oauth_connected: bool,
    pub autonomy_level: String,
    pub redact_pii: bool,
    #[serde(default = "default_reasoning_effort")]
    pub reasoning_effort: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateAiSettingsRequest {
    pub provider: String,
    pub model: String,
    pub base_url: String,
    pub api_key: Option<String>,
    pub oauth_client_id: Option<String>,
    pub oauth_auth_url: Option<String>,
    pub oauth_token_url: Option<String>,
    pub oauth_manual_token: Option<String>,
    pub autonomy_level: String,
    pub redact_pii: bool,
    #[serde(default = "default_reasoning_effort")]
    pub reasoning_effort: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiChatRequest {
    pub device_id: Option<Uuid>,
    pub ticket_id: Option<Uuid>,
    pub prompt: String,
    pub include_diagnostics: bool,
    pub include_screenshot: bool,
    #[serde(default)]
    pub chat_session_id: Option<Uuid>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    /// Qué diagnóstico pedirle al equipo cuando `include_diagnostics`:
    /// "all" (por defecto) o "logs" (errores/advertencias para análisis con IA).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostic_kind: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiProposedActionDto {
    pub id: String,
    pub title: String,
    pub shell: String,
    pub command: String,
    pub risk_level: String,
    pub rationale: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiChatResponse {
    pub reply: String,
    pub proposed_actions: Vec<AiProposedActionDto>,
    pub provider_used: String,
    pub model_used: String,
    pub redacted_context_applied: bool,
    pub diagnostics_snapshot: Option<serde_json::Value>,
    #[serde(default)]
    pub chat_session_id: Option<Uuid>,
    #[serde(default = "default_reasoning_effort")]
    pub reasoning_effort: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiChatMessageDto {
    pub id: Uuid,
    pub chat_session_id: Uuid,
    pub device_id: Option<Uuid>,
    pub prompt: String,
    pub reply: String,
    pub model_used: String,
    pub reasoning_effort: String,
    pub proposed_actions: Vec<AiProposedActionDto>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiChatSessionSummaryDto {
    pub chat_session_id: Uuid,
    pub device_id: Option<Uuid>,
    pub title: String,
    pub message_count: i64,
    pub last_model: String,
    pub last_reasoning_effort: String,
    pub last_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiExecuteActionRequest {
    pub device_id: Uuid,
    pub shell: String,
    pub command: String,
    pub rationale: String,
    /// Igual que la terminal: contraseña del equipo o token de terminal abierta (0.2.13+).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_password: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_token: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalendarEventDto {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub technician_id: Uuid,
    pub technician_name: String,
    pub device_id: Option<Uuid>,
    pub title: String,
    pub client_name: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateCalendarEventRequest {
    pub device_id: Option<Uuid>,
    pub title: String,
    pub client_name: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserDto {
    pub id: Uuid,
    pub email: String,
    pub display_name: String,
    pub role: String,
    pub is_active: bool,
    pub mfa_enabled: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateUserRequest {
    pub email: String,
    pub display_name: String,
    pub password: String,
    /// Sin rol explícito, toda cuenta nueva es un usuario normal (técnico), nunca admin.
    #[serde(default = "default_new_user_role")]
    pub role: String,
}

pub fn default_new_user_role() -> String {
    "technician".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MfaSetupResponse {
    pub secret_base32: String,
    pub otpauth_uri: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MfaVerifyRequest {
    pub code: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TicketCommentDto {
    pub id: Uuid,
    pub ticket_id: Uuid,
    pub author_name: String,
    pub is_internal: bool,
    pub body: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateTicketCommentRequest {
    pub body: String,
    pub is_internal: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocPageDto {
    pub slug: String,
    pub title: String,
    pub body_markdown: String,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangePasswordRequest {
    pub current_password: String,
    pub new_password: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceGroupShareDto {
    pub id: Uuid,
    pub group_id: Uuid,
    pub user_id: Uuid,
    pub user_email: String,
    pub user_display_name: String,
    pub permission: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceGroupDto {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub name: String,
    pub description: String,
    pub owner_user_id: Option<Uuid>,
    pub owner_email: String,
    pub my_permission: String,
    pub device_count: i64,
    pub shares: Vec<DeviceGroupShareDto>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateDeviceGroupRequest {
    pub name: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateDeviceGroupMetaRequest {
    pub name: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShareDeviceGroupRequest {
    pub user_email: String,
    pub permission: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssignDeviceRequest {
    #[serde(default)]
    pub connection_id: Option<String>,
    #[serde(default)]
    pub owner_email: Option<String>,
    #[serde(default)]
    pub group_id: Option<Uuid>,
    #[serde(default)]
    pub alias: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssignDeviceResponse {
    pub device: DeviceDto,
    pub address_book_entry: Option<AddressBookEntryDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientLookupResponse {
    pub exists: bool,
    pub online: bool,
    pub connection_id: String,
    pub hostname: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WolRequest {
    #[serde(default)]
    pub mac_address: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WolResponse {
    pub ok: bool,
    pub mac_addresses: Vec<String>,
    pub server_sent: usize,
    pub relayed_agents: usize,
    pub message: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_packet_roundtrip() {
        let pkt = DataPacket::VideoFrame(VideoFrame {
            seq: 42,
            timestamp_ms: 123456,
            width: 1920,
            height: 1080,
            encoding: FrameEncoding::Jpeg,
            payload: vec![1, 2, 3, 4, 5],
        });
        let raw = pkt.encode().unwrap();
        let decoded = DataPacket::decode(&raw).unwrap();
        match decoded {
            DataPacket::VideoFrame(f) => {
                assert_eq!(f.seq, 42);
                assert_eq!(f.width, 1920);
                assert_eq!(f.payload, vec![1, 2, 3, 4, 5]);
            }
            _ => panic!("unexpected variant"),
        }
    }

    #[test]
    fn extended_streaming_and_p2p_roundtrip() {
        let samples = vec![
            DataPacket::VideoFrame(VideoFrame {
                seq: 7,
                timestamp_ms: 99,
                width: 1280,
                height: 720,
                encoding: FrameEncoding::HybridTiles,
                payload: vec![0xA1, 0x01, 0x01, 0x00],
            }),
            DataPacket::Control(ControlMessage::FrameAck {
                seq: 7,
                decode_ms: 4,
            }),
            DataPacket::Control(ControlMessage::CursorUpdate {
                x_norm: 0.5,
                y_norm: 0.25,
                visible: true,
                shape: CursorShape::IBeam,
            }),
            DataPacket::Control(ControlMessage::P2pOffer {
                session_nonce: [9u8; 16],
                p2p_key: [7u8; 32],
                endpoints: vec!["192.168.1.10:54321".into()],
            }),
        ];

        for pkt in samples {
            let raw = pkt.encode().unwrap();
            let decoded = DataPacket::decode(&raw).unwrap();
            assert_eq!(decoded.encode().unwrap(), raw);
        }
    }
}

/// Respuesta de `POST /api/v1/devices/{id}/ssh`: el visor se une al relay con
/// este token y conecta su cliente SSH al túnel.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SshTunnelResponse {
    pub session_id: Uuid,
    pub relay_path: String,
    pub viewer_relay_token: String,
    pub public_code: String,
}

/// Servicio web o TCP configurado en la agenda de un equipo para abrirlo por proxy E2EE.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeviceServiceDto {
    pub id: Uuid,
    pub device_id: Uuid,
    pub name: String,
    pub scheme: String,
    pub remote_host: String,
    pub remote_port: u16,
    pub path: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Alta o edición de un servicio en `POST/PATCH /api/v1/devices/{id}/services`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpsertDeviceServiceRequest {
    pub name: String,
    pub scheme: String,
    pub remote_host: String,
    pub remote_port: u16,
    pub path: String,
}

/// Apertura de túnel proxy en `POST /api/v1/devices/{id}/service-tunnel`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OpenServiceTunnelRequest {
    #[serde(default)]
    pub device_password: Option<String>,
    #[serde(default)]
    pub service_id: Option<Uuid>,
    #[serde(default)]
    pub remote_host: Option<String>,
    #[serde(default)]
    pub remote_port: Option<u16>,
}

/// Respuesta de `POST /api/v1/devices/{id}/service-tunnel`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceTunnelResponse {
    pub session_id: Uuid,
    pub relay_path: String,
    pub viewer_relay_token: String,
    pub public_code: String,
    pub target_host: String,
    pub target_port: u16,
}

/// `POST /api/v1/agent-install`: comando de instalación del agente Linux.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AgentInstallRequest {
    #[serde(default)]
    pub group_id: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentInstallResponse {
    /// `curl -fsSL '<base>/dist/install-agent.sh' | sudo sh -s -- '<token>'`
    pub curl: String,
    pub expires_hours: i64,
    pub max_uses: i32,
    /// false si el servidor todavía no tiene publicado el binario del agente.
    pub available: bool,
}

// ---------------------------------------------------------------------------
// Scripts y automatizaciones
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScriptDto {
    pub id: Uuid,
    pub name: String,
    pub description: String,
    /// "powershell" | "cmd" (Windows) o "bash" (Linux/macOS).
    pub shell: String,
    pub body: String,
    pub timeout_secs: i32,
    pub updated_at: DateTime<Utc>,
    /// "action" (hace algo) | "check" (mide y dice ok / aviso / crítico).
    #[serde(default = "default_task_kind")]
    pub kind: String,
    /// Campos que se completan al ejecutar (llegan como `AD_<NOMBRE>`).
    #[serde(default)]
    pub params: Vec<TaskParamDef>,
    /// Pide la aprobación de otro admin antes de ejecutarse.
    #[serde(default)]
    pub dangerous: bool,
    /// Plantilla de origen ("install", "uninstall", "disk"...), vacía si es propia.
    #[serde(default)]
    pub template: String,
    #[serde(default)]
    pub version: i32,
    /// Firma de esta versión; `None` = sin firmar.
    #[serde(default)]
    pub signature: Option<TaskSignature>,
    #[serde(default)]
    pub signer_name: Option<String>,
}

fn default_task_kind() -> String {
    "action".into()
}

/// Un campo de una tarea. Tipos: text | package | number | url | path | choice | sha256.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct TaskParamDef {
    pub name: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub default: String,
    #[serde(default)]
    pub choices: Vec<String>,
    #[serde(default)]
    pub help: String,
}

/// Lo que firma un admin: el código, sus campos y sus límites (no los valores).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskPayload {
    pub task_id: Uuid,
    pub org_id: Uuid,
    pub version: i32,
    pub name: String,
    pub kind: String,
    pub shell: String,
    pub body: String,
    pub params: Vec<TaskParamDef>,
    pub timeout_secs: i32,
    pub dangerous: bool,
}

impl TaskPayload {
    /// Bytes exactos que se firman (JSON con el orden fijo de los campos).
    pub fn signing_bytes(&self) -> Vec<u8> {
        let mut out = b"agentdesk-task:v1\n".to_vec();
        out.extend(serde_json::to_vec(self).unwrap_or_default());
        out
    }
}

/// Firma ed25519 (base64) de `TaskPayload::signing_bytes` hecha con la clave `signer` (base64).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskSignature {
    pub signer: String,
    pub signature: String,
}

/// Firmante de tareas de la organización. El primero es la raíz; a los demás los
/// autoriza (firma) uno que ya existe, así el servidor solo no puede inventar uno.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SignerCert {
    pub name: String,
    pub pubkey: String,
    #[serde(default)]
    pub endorsed_by: Option<String>,
    #[serde(default)]
    pub endorsement: Option<String>,
}

impl SignerCert {
    pub fn endorsement_bytes(org_id: Uuid, pubkey: &str, name: &str) -> Vec<u8> {
        format!("agentdesk-signer:v1\n{org_id}\n{pubkey}\n{name}").into_bytes()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskSignerDto {
    pub id: Uuid,
    pub user_id: Option<Uuid>,
    pub user_name: String,
    pub cert: SignerCert,
    /// false hasta que otro firmante lo autoriza (la raíz nace activa).
    pub active: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisterSignerRequest {
    pub name: String,
    pub pubkey: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EndorseSignerRequest {
    pub endorsed_by: String,
    pub endorsement: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignTaskRequest {
    pub version: i32,
    pub signature: TaskSignature,
}

/// Plantilla de tarea lista para completar.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskTemplateDto {
    pub id: String,
    pub name: String,
    pub description: String,
    pub icon: String,
    pub kind: String,
    /// Una variante por sistema: powershell (Windows) y bash (Linux).
    pub variants: Vec<UpsertScriptRequest>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UpsertScriptRequest {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub shell: String,
    pub body: String,
    #[serde(default)]
    pub timeout_secs: Option<i32>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub params: Option<Vec<TaskParamDef>>,
    #[serde(default)]
    pub dangerous: Option<bool>,
    #[serde(default)]
    pub template: Option<String>,
}

/// La IA escribe un script a partir de lo que querés lograr.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GenerateScriptRequest {
    pub goal: String,
    pub shell: String,
}

/// Ejecutar un script guardado (o uno suelto) en equipos y/o un grupo.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RunScriptRequest {
    #[serde(default)]
    pub script_id: Option<Uuid>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub shell: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub device_ids: Vec<Uuid>,
    #[serde(default)]
    pub group_id: Option<Uuid>,
    /// Programar en vez de correr ya: primera ejecución (UTC) y repetición.
    #[serde(default)]
    pub schedule_at: Option<DateTime<Utc>>,
    /// 0 = una vez; 1440 = diario; 10080 = semanal.
    #[serde(default)]
    pub every_minutes: Option<i32>,
    /// Valores de los campos de la tarea.
    #[serde(default)]
    pub params: std::collections::BTreeMap<String, String>,
    /// Cómo lanzar a muchos equipos (por etapas, freno, paralelismo).
    #[serde(default)]
    pub rollout: Option<RolloutOptions>,
    /// Solo programaciones: ventana de mantenimiento.
    #[serde(default)]
    pub window: Option<MaintenanceWindow>,
    /// Si un chequeo da aviso o crítico, esta tarea lo arregla en ese equipo.
    #[serde(default)]
    pub remediation_script_id: Option<Uuid>,
    /// Arreglo automático (si no, queda como botón en la alerta).
    #[serde(default)]
    pub auto_remediate: bool,
    /// Equipos apagados: horas que la tarea espera en cola (0 = no espera; por defecto 48).
    #[serde(default)]
    pub queue_hours: Option<i32>,
    /// Todos los equipos de la organización (las políticas lo resuelven en cada corrida,
    /// así los equipos nuevos entran solos).
    #[serde(default)]
    pub all_devices: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct RolloutOptions {
    /// Equipos de prueba antes del resto (0 = todos juntos).
    #[serde(default)]
    pub pilot_count: i32,
    /// Minutos a esperar después del piloto.
    #[serde(default)]
    pub pilot_wait_minutes: i32,
    /// Frenar si falla más de este % (0 = nunca).
    #[serde(default)]
    pub stop_fail_pct: i32,
    /// Equipos a la vez (por defecto 25).
    #[serde(default)]
    pub parallel: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct MaintenanceWindow {
    /// Minutos desde medianoche en la hora local de quien la creó (22:00 = 1320).
    pub start_min: i32,
    pub end_min: i32,
    /// Diferencia con UTC en minutos (Argentina = -180).
    pub tz_offset_min: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScriptRunResultDto {
    pub device_id: Uuid,
    pub hostname: String,
    /// pending | waiting | queued | running | ok | warning | critical | failed | offline |
    /// skipped | blocked | expired | cancelled
    pub status: String,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: Option<i64>,
    /// Etapa: 1 = piloto, 2 = resto.
    #[serde(default)]
    pub stage: i32,
    /// Resumen del chequeo (línea `AGENTDESK_CHECK:`).
    #[serde(default)]
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScriptRunDto {
    pub id: Uuid,
    pub script_id: Option<Uuid>,
    pub script_name: String,
    pub shell: String,
    pub target_label: String,
    pub created_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub total: i64,
    pub ok: i64,
    pub failed: i64,
    pub pending: i64,
    #[serde(default)]
    pub results: Vec<ScriptRunResultDto>,
    /// running | awaiting_approval | stopped | cancelled | done
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub queued: i64,
    #[serde(default)]
    pub warning: i64,
    #[serde(default)]
    pub created_by_name: String,
    #[serde(default)]
    pub approved_by_name: String,
    #[serde(default)]
    pub stop_reason: String,
    #[serde(default)]
    pub rollout: Option<RolloutOptions>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScriptScheduleDto {
    pub id: Uuid,
    pub script_id: Uuid,
    pub script_name: String,
    pub target_label: String,
    pub next_run_at: DateTime<Utc>,
    pub every_minutes: i32,
    pub enabled: bool,
    #[serde(default)]
    pub group_id: Option<Uuid>,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub params: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub window: Option<MaintenanceWindow>,
    #[serde(default)]
    pub remediation_script_id: Option<Uuid>,
    #[serde(default)]
    pub remediation_name: Option<String>,
    #[serde(default)]
    pub auto_remediate: bool,
    #[serde(default)]
    pub queue_hours: i32,
    #[serde(default)]
    pub last_run_id: Option<Uuid>,
    /// Cumplimiento según la última ejecución: estado → cantidad de equipos.
    #[serde(default)]
    pub counts: std::collections::BTreeMap<String, i64>,
    #[serde(default)]
    pub all_devices: bool,
    #[serde(default)]
    pub template: String,
}

/// Una actualización que le falta a un equipo (del chequeo de seguridad diario).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MissingUpdateDto {
    /// Critical | Important | Moderate | Low | Unspecified
    pub severity: String,
    #[serde(default)]
    pub kb: String,
    #[serde(default)]
    pub cves: Vec<String>,
    pub title: String,
}

/// Vulnerabilidad que se está explotando activamente (catálogo KEV de CISA).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct KevHitDto {
    pub cve: String,
    #[serde(default)]
    pub name: String,
}

/// Estado de actualizaciones de seguridad de un equipo.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DeviceSecurityDto {
    pub device_id: Uuid,
    pub hostname: String,
    #[serde(default)]
    pub os_name: String,
    pub checked_at: Option<DateTime<Utc>>,
    pub critical: i32,
    pub important: i32,
    pub other: i32,
    #[serde(default)]
    pub kev: Vec<KevHitDto>,
    #[serde(default)]
    pub updates: Vec<MissingUpdateDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SecurityOverviewDto {
    #[serde(default)]
    pub devices: Vec<DeviceSecurityDto>,
    /// Cuándo se bajó el catálogo KEV y cuántas entradas tiene (0 = no se pudo bajar).
    #[serde(default)]
    pub kev_updated_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub kev_entries: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UpdateScheduleRequest {
    #[serde(default)]
    pub enabled: Option<bool>,
}

/// Lo que el asistente propone; no se ejecuta hasta que alguien lo aprueba
/// (el cliente manda `run` tal cual a `/api/v1/scripts/run`).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AssistantPlan {
    pub summary: String,
    #[serde(default)]
    pub script_id: Option<Uuid>,
    #[serde(default)]
    pub script_name: String,
    #[serde(default)]
    pub target_label: String,
    #[serde(default)]
    pub total: i64,
    #[serde(default)]
    pub online: i64,
    #[serde(default)]
    pub schedule_label: String,
    #[serde(default)]
    pub needs_signature: bool,
    #[serde(default)]
    pub needs_second_admin: bool,
    #[serde(default)]
    pub run: Option<RunScriptRequest>,
    /// Si hay que crear la tarea primero (desde una plantilla), su borrador.
    #[serde(default)]
    pub new_task: Option<UpsertScriptRequest>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssistantRequest {
    pub message: String,
    /// Turnos anteriores: (lo que pidió, lo que respondió el asistente).
    #[serde(default)]
    pub history: Vec<(String, String)>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AssistantResponse {
    pub reply: String,
    #[serde(default)]
    pub plan: Option<AssistantPlan>,
}

/// Una línea del resumen del día.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct BriefItem {
    /// critical | warning | ok | info
    pub level: String,
    /// disk | offline | failed_run | queued | alert | policy | approval
    pub kind: String,
    pub title: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub device_ids: Vec<Uuid>,
    /// Arreglo sugerido: tarea a correr en esos equipos.
    #[serde(default)]
    pub fix_script_id: Option<Uuid>,
    #[serde(default)]
    pub fix_label: String,
    #[serde(default)]
    pub run_id: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DailyBriefDto {
    #[serde(default)]
    pub generated_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub items: Vec<BriefItem>,
    /// Párrafo de la IA (vacío si no hay IA configurada).
    #[serde(default)]
    pub ai_summary: String,
}

#[cfg(test)]
mod consent_tests {
    use super::*;

    #[test]
    fn incoming_session_without_consent_field_defaults_to_false() {
        // Lo que manda un servidor anterior a 0.2.12.
        let json = r#"{"type":"incoming_session","session_id":"00000000-0000-0000-0000-000000000001",
            "technician_name":"T","allow_control":true,"allow_clipboard":true,"allow_files":false,
            "relay_path":"/ws/relay/x","host_relay_token":"tok"}"#;
        match serde_json::from_str::<ServerToAgentMessage>(json).unwrap() {
            ServerToAgentMessage::IncomingSession { require_consent, .. } => assert!(!require_consent),
            _ => panic!("tipo equivocado"),
        }
    }

    #[test]
    fn consent_flag_roundtrips_and_is_omitted_when_false() {
        let mut req = DirectConnectRequest {
            connection_id: "123456789".into(),
            password: "x".into(),
            reconnect_token: None,
            caller_name: None,
            allow_control: true,
            allow_clipboard: true,
            require_consent: false,
        };
        let plain = serde_json::to_string(&req).unwrap();
        assert!(!plain.contains("require_consent"), "un servidor viejo no tiene por qué verlo");
        req.require_consent = true;
        let back: DirectConnectRequest = serde_json::from_str(&serde_json::to_string(&req).unwrap()).unwrap();
        assert!(back.require_consent);

        let caps = serde_json::to_string(&AgentToServerMessage::Capabilities {
            features: vec![CAP_CONSENT.into()],
        })
        .unwrap();
        assert!(caps.contains(r#""type":"capabilities""#));
        match serde_json::from_str::<AgentToServerMessage>(&caps).unwrap() {
            AgentToServerMessage::Capabilities { features } => assert_eq!(features, vec!["consent".to_string()]),
            _ => panic!("tipo equivocado"),
        }
    }

    #[test]
    fn service_proxy_protocol_roundtrip() {
        let sid = Uuid::new_v4();
        let msg = ServerToAgentMessage::OpenProxyTunnel {
            session_id: sid,
            relay_path: format!("/ws/relay/{sid}"),
            host_relay_token: "host-tok".into(),
            target_host: "127.0.0.1".into(),
            target_port: 5000,
        };
        let json = serde_json::to_string(&msg).unwrap();
        match serde_json::from_str::<ServerToAgentMessage>(&json).unwrap() {
            ServerToAgentMessage::OpenProxyTunnel {
                session_id,
                relay_path,
                host_relay_token,
                target_host,
                target_port,
            } => {
                assert_eq!(session_id, sid);
                assert_eq!(relay_path, format!("/ws/relay/{sid}"));
                assert_eq!(host_relay_token, "host-tok");
                assert_eq!(target_host, "127.0.0.1");
                assert_eq!(target_port, 5000);
            }
            _ => panic!("unexpected variant"),
        }

        let caps = serde_json::to_string(&AgentToServerMessage::Capabilities {
            features: vec![CAP_CONSENT.into(), CAP_SERVICE_PROXY.into()],
        })
        .unwrap();
        match serde_json::from_str::<AgentToServerMessage>(&caps).unwrap() {
            AgentToServerMessage::Capabilities { features } => {
                assert_eq!(features, vec!["consent".to_string(), "service_proxy".to_string()]);
            }
            _ => panic!("unexpected variant"),
        }

        let dto = DeviceServiceDto {
            id: Uuid::new_v4(),
            device_id: sid,
            name: "Frigate".into(),
            scheme: "http".into(),
            remote_host: "127.0.0.1".into(),
            remote_port: 5000,
            path: "/".into(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        let dto_back: DeviceServiceDto = serde_json::from_str(&serde_json::to_string(&dto).unwrap()).unwrap();
        assert_eq!(dto_back, dto);

        let open_req: OpenServiceTunnelRequest = serde_json::from_str("{}").unwrap();
        assert!(open_req.device_password.is_none());
        assert!(open_req.service_id.is_none());

        let resp = ServiceTunnelResponse {
            session_id: sid,
            relay_path: format!("/ws/relay/{sid}"),
            viewer_relay_token: "viewer-tok".into(),
            public_code: "123456789".into(),
            target_host: "192.168.1.50".into(),
            target_port: 80,
        };
        let resp_back: ServiceTunnelResponse = serde_json::from_str(&serde_json::to_string(&resp).unwrap()).unwrap();
        assert_eq!(resp_back.target_host, "192.168.1.50");
        assert_eq!(resp_back.target_port, 80);
    }
}
