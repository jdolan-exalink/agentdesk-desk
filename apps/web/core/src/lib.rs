//! Núcleo del cliente web de AgentDesk.
//!
//! Compila a WebAssembly y le da al navegador exactamente el mismo canal que usan el PC y
//! el teléfono: handshake Noise XX con prueba de identidad Ed25519 del equipo
//! (`agentdesk-identity`) y los mensajes bincode de `agentdesk-protocol`. La parte en
//! JavaScript solo mueve bytes por el WebSocket del relay y dibuja.
//!
//! Formato de las tiles que entrega [`decode_frame`]: `jpeg` (bytes JPEG para
//! `createImageBitmap`) o `rgba` (píxeles RGBA listos para `ImageData`).

use agentdesk_identity::{verify_noise_peer_proof, NoiseChannel, NoiseHandshake};
use agentdesk_protocol::{
    ControlMessage, CursorShape, DataPacket, FrameEncoding, InputEvent, MouseBtn,
    VideoCodecPreference, VideoFrame,
};

const HYBRID_MAGIC: u8 = 0xA1;
const TILE_JPEG: u8 = 0;
const TILE_LZ4_BGRA: u8 = 1;
/// Límite de píxeles por cuadro (8K), igual que el cliente Android.
const MAX_PIXELS: u64 = 8192 * 8192;
const MAX_TILES: usize = 4096;

#[derive(Debug, PartialEq)]
pub enum CoreError {
    State(&'static str),
    Identity(String),
    Crypto(String),
    Protocol(String),
}

impl std::fmt::Display for CoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CoreError::State(s) => write!(f, "estado inválido: {s}"),
            CoreError::Identity(s) => write!(f, "identidad: {s}"),
            CoreError::Crypto(s) => write!(f, "cifrado: {s}"),
            CoreError::Protocol(s) => write!(f, "protocolo: {s}"),
        }
    }
}

/// Una tile ya decodificada (LZ4) o lista para el decodificador JPEG del navegador.
#[derive(Debug, Clone, PartialEq)]
pub struct Tile {
    pub jpeg: bool,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Frame { seq: u64, width: u32, height: u32, tiles: Vec<Tile> },
    /// Cuadro de un códec que este cliente todavía no pidió (p. ej. H.264 en vuelo).
    Skipped { seq: u64 },
    Ping { ts_ms: u64 },
    End { reason: String },
    Monitors { names: Vec<String>, active: usize },
    Clipboard { text: String },
    Cursor { x: f32, y: f32, visible: bool, shape: &'static str },
    Codec { name: String, hardware: bool },
    /// Mensaje del explorador de archivos (todo salvo los datos), en JSON de serde.
    Fs { json: String },
    /// Chat, recursos del equipo o aviso de reinicio, en JSON de serde.
    Control { json: String },
    /// Bloque de datos de una copia que manda el equipo.
    FsData { job: String, data: Vec<u8> },
    Ignored,
}

/// Canal cifrado del visor web, de punta a punta con el equipo remoto.
pub struct Channel {
    handshake: Option<NoiseHandshake>,
    transport: Option<NoiseChannel>,
    expected_pubkey: String,
}

impl Channel {
    pub fn new(expected_pubkey_hex: &str) -> Result<Self, CoreError> {
        let expected = expected_pubkey_hex.trim().to_ascii_lowercase();
        if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(CoreError::Identity("clave pública del equipo inválida".into()));
        }
        let handshake = NoiseHandshake::new_initiator().map_err(|e| CoreError::Crypto(e.to_string()))?;
        Ok(Self { handshake: Some(handshake), transport: None, expected_pubkey: expected })
    }

    /// Primer mensaje Noise (`-> e`).
    pub fn hello(&mut self) -> Result<Vec<u8>, CoreError> {
        let hs = self.handshake.as_mut().ok_or(CoreError::State("handshake terminado"))?;
        hs.write_message(&[]).map_err(|e| CoreError::Crypto(e.to_string()))
    }

    /// Lee `<- e, ee, s, es` del equipo, exige su prueba Ed25519 y devuelve `-> s, se`.
    pub fn accept(&mut self, msg: &[u8]) -> Result<Vec<u8>, CoreError> {
        let mut hs = self.handshake.take().ok_or(CoreError::State("handshake terminado"))?;
        let payload = hs.read_message(msg).map_err(|e| CoreError::Crypto(e.to_string()))?;
        let remote = hs
            .remote_static()
            .ok_or_else(|| CoreError::Identity("el equipo no presentó clave estática".into()))?;
        let proven = verify_noise_peer_proof(&payload, &remote)
            .map_err(|e| CoreError::Identity(e.to_string()))?
            .ok_or_else(|| CoreError::Identity("el equipo no presentó su identidad; actualizalo".into()))?;
        if !proven.eq_ignore_ascii_case(&self.expected_pubkey) {
            return Err(CoreError::Identity("la identidad no coincide con el equipo elegido".into()));
        }
        let reply = hs.write_message(&[]).map_err(|e| CoreError::Crypto(e.to_string()))?;
        if !hs.is_finished() {
            return Err(CoreError::State("handshake incompleto"));
        }
        self.transport = Some(hs.into_transport().map_err(|e| CoreError::Crypto(e.to_string()))?);
        Ok(reply)
    }

    pub fn is_ready(&self) -> bool {
        self.transport.is_some()
    }

    pub fn seal(&mut self, packet: &DataPacket) -> Result<Vec<u8>, CoreError> {
        let t = self.transport.as_mut().ok_or(CoreError::State("canal no listo"))?;
        let raw = packet.encode().map_err(|e| CoreError::Protocol(e.to_string()))?;
        t.encrypt(&raw).map_err(|e| CoreError::Crypto(e.to_string()))
    }

    pub fn open(&mut self, data: &[u8]) -> Result<Event, CoreError> {
        let t = self.transport.as_mut().ok_or(CoreError::State("canal no listo"))?;
        let raw = t.decrypt(data).map_err(|e| CoreError::Crypto(e.to_string()))?;
        let packet = DataPacket::decode(&raw).map_err(|e| CoreError::Protocol(e.to_string()))?;
        interpret(packet)
    }
}

/// Mensajes con los que arranca el visor: tiles híbridas (el navegador decodifica JPEG
/// nativo), política de transmisión y un cuadro completo.
pub fn start_packets(max_width: u16, jpeg_quality: u8, max_fps: u8) -> Vec<DataPacket> {
    vec![
        DataPacket::Control(ControlMessage::VideoCodecPolicy { preference: VideoCodecPreference::HybridTiles }),
        DataPacket::Control(ControlMessage::StreamPolicy { max_width, jpeg_quality, max_fps, auto_adapt: true }),
        DataPacket::Control(ControlMessage::RequestKeyframe),
    ]
}

fn interpret(packet: DataPacket) -> Result<Event, CoreError> {
    Ok(match packet {
        DataPacket::VideoFrame(frame) => decode_frame(frame)?,
        DataPacket::Control(c) => match c {
            ControlMessage::Ping { ts_ms } => Event::Ping { ts_ms },
            ControlMessage::Terminate { reason } => Event::End { reason },
            ControlMessage::MonitorList { monitors, active_index } => Event::Monitors {
                names: monitors.into_iter().map(|m| m.name).collect(),
                active: active_index,
            },
            ControlMessage::ClipboardText { text } => Event::Clipboard { text },
            ControlMessage::CursorUpdate { x_norm, y_norm, visible, shape } => Event::Cursor {
                x: x_norm,
                y: y_norm,
                visible,
                shape: cursor_css(shape),
            },
            ControlMessage::VideoCodecActive { codec_name, hardware } => Event::Codec { name: codec_name, hardware },
            ControlMessage::FsData { job, data } => Event::FsData { job: job.to_string(), data },
            msg if is_fs(&msg) => Event::Fs { json: serde_json::to_string(&msg).map_err(|e| bad(&e.to_string()))? },
            msg @ (ControlMessage::Chat { .. }
            | ControlMessage::HardwareResourcesSnapshot { .. }
            | ControlMessage::RebootPending { .. }) => {
                Event::Control { json: serde_json::to_string(&msg).map_err(|e| bad(&e.to_string()))? }
            }
            _ => Event::Ignored,
        },
        _ => Event::Ignored,
    })
}

/// Mensajes del explorador de archivos (v1: el visor web no contesta `FsHello`, así el
/// equipo no le pide acks ni SHA-256 por archivo).
pub fn is_fs(msg: &ControlMessage) -> bool {
    matches!(
        msg,
        ControlMessage::FsHello { .. }
            | ControlMessage::FsRequest { .. }
            | ControlMessage::FsResponse { .. }
            | ControlMessage::FsJobStart { .. }
            | ControlMessage::FsJobStartV2 { .. }
            | ControlMessage::FsItem { .. }
            | ControlMessage::FsJobEnd { .. }
            | ControlMessage::FsJobResult { .. }
            | ControlMessage::FsItemAck { .. }
            | ControlMessage::FsItemEnd { .. }
    )
}

/// Paquete de archivos que arma la PWA en JSON (solo se aceptan mensajes del explorador
/// que manda un visor, nunca otros controles).
pub fn fs_packet(json: &str) -> Result<DataPacket, CoreError> {
    let msg: ControlMessage = serde_json::from_str(json).map_err(|e| bad(&e.to_string()))?;
    match msg {
        ControlMessage::FsRequest { .. }
        | ControlMessage::FsJobStart { .. }
        | ControlMessage::FsItem { .. }
        | ControlMessage::FsJobEnd { .. }
        | ControlMessage::FsJobResult { .. } => Ok(DataPacket::Control(msg)),
        _ => Err(bad("mensaje de archivos no permitido")),
    }
}

/// Acciones del menú del visor que el equipo atiende (las mismas que manda el escritorio).
pub const SESSION_ACTIONS: &[&str] = &["lock", "signout", "switch_user", "reboot", "rdp_cleanup"];

/// Otros controles que la PWA manda en JSON: chat, pedir recursos y acciones de sesión.
pub fn control_packet(json: &str) -> Result<DataPacket, CoreError> {
    let msg: ControlMessage = serde_json::from_str(json).map_err(|e| bad(&e.to_string()))?;
    match &msg {
        ControlMessage::Chat { .. } | ControlMessage::RequestHardwareResources => {}
        ControlMessage::SessionAction { action, .. } if SESSION_ACTIONS.contains(&action.as_str()) => {}
        _ => return Err(bad("control no permitido")),
    }
    Ok(DataPacket::Control(msg))
}

fn cursor_css(shape: CursorShape) -> &'static str {
    match shape {
        CursorShape::Arrow => "default",
        CursorShape::IBeam => "text",
        CursorShape::Hand => "pointer",
        CursorShape::Wait => "wait",
        CursorShape::SizeNS => "ns-resize",
        CursorShape::SizeWE => "ew-resize",
        CursorShape::SizeAll => "move",
        CursorShape::Cross => "crosshair",
        CursorShape::Hidden => "none",
    }
}

fn bad(msg: &str) -> CoreError {
    CoreError::Protocol(msg.into())
}

fn bgra_to_rgba(mut px: Vec<u8>) -> Vec<u8> {
    for p in px.chunks_exact_mut(4) {
        p.swap(0, 2);
        p[3] = 255;
    }
    px
}

fn lz4_pixels(data: &[u8], w: u32, h: u32) -> Result<Vec<u8>, CoreError> {
    let need = w as usize * h as usize * 4;
    if data.len() < 4 || u32::from_le_bytes(data[..4].try_into().unwrap()) as usize != need {
        return Err(bad("tile LZ4 con tamaño inesperado"));
    }
    let raw = lz4_flex::decompress_size_prepended(data).map_err(|e| bad(&e.to_string()))?;
    if raw.len() != need {
        return Err(bad("tile LZ4 incompleta"));
    }
    Ok(raw)
}

pub fn decode_frame(frame: VideoFrame) -> Result<Event, CoreError> {
    let VideoFrame { seq, width, height, encoding, payload, .. } = frame;
    if width == 0 || height == 0 || width > 8192 || height > 8192 || width as u64 * height as u64 > MAX_PIXELS {
        return Err(bad("dimensiones de cuadro inválidas"));
    }
    let tiles = match encoding {
        FrameEncoding::H264AnnexB => return Ok(Event::Skipped { seq }),
        FrameEncoding::Jpeg => vec![Tile { jpeg: true, x: 0, y: 0, w: width, h: height, data: payload }],
        FrameEncoding::Lz4Rgba => {
            let mut px = lz4_pixels(&payload, width, height)?;
            for p in px.chunks_exact_mut(4) {
                p[3] = 255;
            }
            vec![Tile { jpeg: false, x: 0, y: 0, w: width, h: height, data: px }]
        }
        FrameEncoding::HybridTiles => {
            let p = &payload;
            if p.len() < 4 || p[0] != HYBRID_MAGIC {
                return Err(bad("cabecera HybridTiles inválida"));
            }
            let count = u16::from_le_bytes([p[2], p[3]]) as usize;
            if count > MAX_TILES {
                return Err(bad("demasiadas tiles"));
            }
            let mut pos = 4usize;
            let mut out = Vec::with_capacity(count);
            for _ in 0..count {
                if pos + 13 > p.len() {
                    return Err(bad("cabecera de tile truncada"));
                }
                let u16at = |i: usize| u16::from_le_bytes([p[pos + i], p[pos + i + 1]]) as u32;
                let codec = p[pos];
                let (x, y, w, h) = (u16at(1), u16at(3), u16at(5), u16at(7));
                let len = u32::from_le_bytes(p[pos + 9..pos + 13].try_into().unwrap()) as usize;
                pos += 13;
                if len == 0 || pos + len > p.len() {
                    return Err(bad("datos de tile truncados"));
                }
                if w == 0 || h == 0 || x + w > width || y + h > height {
                    return Err(bad("tile fuera del cuadro"));
                }
                let data = &p[pos..pos + len];
                pos += len;
                out.push(match codec {
                    TILE_JPEG => Tile { jpeg: true, x, y, w, h, data: data.to_vec() },
                    TILE_LZ4_BGRA => Tile { jpeg: false, x, y, w, h, data: bgra_to_rgba(lz4_pixels(data, w, h)?) },
                    _ => return Err(bad("códec de tile desconocido")),
                });
            }
            out
        }
    };
    Ok(Event::Frame { seq, width, height, tiles })
}

pub fn input_packet(ev: InputEvent) -> DataPacket {
    DataPacket::Input(ev)
}

pub fn mouse_button(code: u8) -> MouseBtn {
    match code {
        1 => MouseBtn::Middle,
        2 => MouseBtn::Right,
        _ => MouseBtn::Left,
    }
}

#[cfg(target_arch = "wasm32")]
mod web;

#[cfg(target_arch = "wasm32")]
mod ssh;

#[cfg(test)]
mod tests;
