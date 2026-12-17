//! API para JavaScript (wasm-bindgen). Cada método que manda algo devuelve los bytes ya
//! cifrados, listos para `WebSocket.send`.

use crate::{input_packet, mouse_button, start_packets, Channel, CoreError, Event};
use agentdesk_protocol::{ControlMessage, DataPacket, InputEvent};
use js_sys::{Array, Object, Reflect, Uint8Array};
use wasm_bindgen::prelude::*;

impl From<CoreError> for JsValue {
    fn from(e: CoreError) -> Self {
        JsError::new(&e.to_string()).into()
    }
}

fn set(obj: &Object, key: &str, value: impl Into<JsValue>) {
    let _ = Reflect::set(obj, &JsValue::from_str(key), &value.into());
}

fn bytes(data: &[u8]) -> Uint8Array {
    Uint8Array::from(data)
}

#[wasm_bindgen]
pub struct WebSession {
    channel: Channel,
}

#[wasm_bindgen]
impl WebSession {
    /// `device_pubkey`: clave Ed25519 (hex) que el servidor dio para el equipo.
    #[wasm_bindgen(constructor)]
    pub fn new(device_pubkey: &str) -> Result<WebSession, JsValue> {
        Ok(WebSession { channel: Channel::new(device_pubkey)? })
    }

    pub fn hello(&mut self) -> Result<Uint8Array, JsValue> {
        Ok(bytes(&self.channel.hello()?))
    }

    /// Recibe el segundo mensaje Noise y devuelve el tercero. Falla si el equipo no prueba
    /// ser el esperado: la conexión se corta antes de mandar nada.
    pub fn accept(&mut self, msg: &[u8]) -> Result<Uint8Array, JsValue> {
        Ok(bytes(&self.channel.accept(msg)?))
    }

    #[wasm_bindgen(getter)]
    pub fn ready(&self) -> bool {
        self.channel.is_ready()
    }

    fn seal(&mut self, p: DataPacket) -> Result<Uint8Array, JsValue> {
        Ok(bytes(&self.channel.seal(&p)?))
    }

    /// Mensajes iniciales (tiles híbridas, política y cuadro completo).
    /// `h264`: el navegador decodifica H.264 (WebCodecs) y se le ofrece al equipo.
    pub fn start(&mut self, max_width: u16, jpeg_quality: u8, max_fps: u8, h264: bool) -> Result<Array, JsValue> {
        let out = Array::new();
        for p in start_packets(max_width, jpeg_quality, max_fps, h264) {
            out.push(&self.seal(p)?.into());
        }
        Ok(out)
    }

    /// Cambia de códec (p. ej. vuelve a tiles si el decodificador H.264 falló).
    pub fn codec_policy(&mut self, h264: bool) -> Result<Uint8Array, JsValue> {
        self.seal(crate::codec_policy(h264))
    }

    pub fn keyframe(&mut self) -> Result<Uint8Array, JsValue> {
        self.seal(DataPacket::Control(ControlMessage::RequestKeyframe))
    }

    pub fn stream_policy(&mut self, max_width: u16, jpeg_quality: u8, max_fps: u8) -> Result<Uint8Array, JsValue> {
        self.seal(DataPacket::Control(ControlMessage::StreamPolicy { max_width, jpeg_quality, max_fps, auto_adapt: true }))
    }

    pub fn mouse_move(&mut self, x: f32, y: f32) -> Result<Uint8Array, JsValue> {
        self.seal(input_packet(InputEvent::MouseMoveNorm { x: x.clamp(0.0, 1.0), y: y.clamp(0.0, 1.0) }))
    }

    /// `button`: 0 izquierdo, 1 medio, 2 derecho (igual que `MouseEvent.button`).
    pub fn mouse_button(&mut self, button: u8, pressed: bool) -> Result<Uint8Array, JsValue> {
        self.seal(input_packet(InputEvent::MouseButton { button: mouse_button(button), pressed }))
    }

    pub fn wheel(&mut self, delta_y: i32) -> Result<Uint8Array, JsValue> {
        self.seal(input_packet(InputEvent::MouseWheel { delta_y }))
    }

    /// Tecla virtual de Windows (VK_*), que el equipo traduce a su sistema.
    pub fn key(&mut self, vk: u16, pressed: bool) -> Result<Uint8Array, JsValue> {
        self.seal(input_packet(InputEvent::Key { vk, pressed }))
    }

    /// Texto (un carácter Unicode por mensaje).
    pub fn text(&mut self, text: &str) -> Result<Array, JsValue> {
        let out = Array::new();
        for ch in text.chars().take(4096) {
            out.push(&self.seal(input_packet(InputEvent::UnicodeChar { ch }))?.into());
        }
        Ok(out)
    }

    /// Combinaciones especiales del equipo, p. ej. `"ctrl+alt+del"`.
    pub fn special_key(&mut self, combo: &str) -> Result<Uint8Array, JsValue> {
        self.seal(DataPacket::Control(ControlMessage::SpecialKey { combo: combo.to_string() }))
    }

    pub fn select_monitor(&mut self, index: usize) -> Result<Uint8Array, JsValue> {
        self.seal(DataPacket::Control(ControlMessage::SelectMonitor { index }))
    }

    pub fn frame_ack(&mut self, seq: u64, decode_ms: u16) -> Result<Uint8Array, JsValue> {
        self.seal(DataPacket::Control(ControlMessage::FrameAck { seq, decode_ms }))
    }

    pub fn pong(&mut self, ts_ms: u64) -> Result<Uint8Array, JsValue> {
        self.seal(DataPacket::Control(ControlMessage::Pong { ts_ms }))
    }

    /// Saludo del explorador de archivos: el equipo contesta `FsHello` si la sesión tiene control.
    pub fn fs_hello(&mut self) -> Result<Uint8Array, JsValue> {
        self.seal(DataPacket::Control(ControlMessage::SessionAction {
            action: "fs2".into(),
            target_user: None,
            delay_secs: None,
        }))
    }

    /// Mensaje del explorador en JSON de serde, p. ej. `{"FsRequest":{"req_id":1,"op":"Drives"}}`.
    pub fn fs(&mut self, json: &str) -> Result<Uint8Array, JsValue> {
        self.seal(crate::fs_packet(json)?)
    }

    /// Chat, `RequestHardwareResources` o una acción de sesión (bloquear, reiniciar...) en JSON.
    pub fn control(&mut self, json: &str) -> Result<Uint8Array, JsValue> {
        self.seal(crate::control_packet(json)?)
    }

    /// Bloque de un archivo que se sube (`job` = UUID del trabajo).
    pub fn fs_data(&mut self, job: &str, data: &[u8]) -> Result<Uint8Array, JsValue> {
        let job = job.parse().map_err(|_| JsError::new("trabajo inválido"))?;
        self.seal(DataPacket::Control(ControlMessage::FsData { job, data: data.to_vec() }))
    }

    /// Texto del portapapeles local para el equipo.
    pub fn clipboard(&mut self, text: &str) -> Result<Uint8Array, JsValue> {
        self.seal(DataPacket::Control(ControlMessage::ClipboardText { text: text.to_string() }))
    }

    pub fn terminate(&mut self) -> Result<Uint8Array, JsValue> {
        self.seal(DataPacket::Control(ControlMessage::Terminate { reason: "El técnico cerró la sesión web.".into() }))
    }

    /// Descifra un mensaje del relay y lo devuelve como objeto `{ type, ... }`.
    pub fn open(&mut self, data: &[u8]) -> Result<JsValue, JsValue> {
        let ev = self.channel.open(data)?;
        let o = Object::new();
        match ev {
            Event::Frame { seq, width, height, tiles } => {
                set(&o, "type", "frame");
                set(&o, "seq", seq as f64);
                set(&o, "width", width);
                set(&o, "height", height);
                let list = Array::new();
                for t in tiles {
                    let to = Object::new();
                    set(&to, "jpeg", t.jpeg);
                    set(&to, "x", t.x);
                    set(&to, "y", t.y);
                    set(&to, "w", t.w);
                    set(&to, "h", t.h);
                    set(&to, "data", bytes(&t.data));
                    list.push(&to);
                }
                set(&o, "tiles", list);
            }
            Event::H264 { seq, width, height, key, codec, data } => {
                set(&o, "type", "h264");
                set(&o, "seq", seq as f64);
                set(&o, "width", width);
                set(&o, "height", height);
                set(&o, "key", key);
                if let Some(c) = codec {
                    set(&o, "codec", c);
                }
                set(&o, "data", bytes(&data));
            }
            Event::Skipped { seq } => {
                set(&o, "type", "skipped");
                set(&o, "seq", seq as f64);
            }
            Event::Ping { ts_ms } => {
                set(&o, "type", "ping");
                set(&o, "ts", ts_ms as f64);
            }
            Event::End { reason } => {
                set(&o, "type", "end");
                set(&o, "reason", reason);
            }
            Event::Monitors { names, active } => {
                set(&o, "type", "monitors");
                let list = Array::new();
                for n in names {
                    list.push(&JsValue::from_str(&n));
                }
                set(&o, "names", list);
                set(&o, "active", active as u32);
            }
            Event::Clipboard { text } => {
                set(&o, "type", "clipboard");
                set(&o, "text", text);
            }
            Event::Cursor { x, y, visible, shape } => {
                set(&o, "type", "cursor");
                set(&o, "x", x);
                set(&o, "y", y);
                set(&o, "visible", visible);
                set(&o, "shape", shape);
            }
            Event::Codec { name, hardware } => {
                set(&o, "type", "codec");
                set(&o, "name", name);
                set(&o, "hardware", hardware);
            }
            Event::Fs { json } => {
                set(&o, "type", "fs");
                set(&o, "msg", js_sys::JSON::parse(&json)?);
            }
            Event::Audio { opus, seq, rate, channels, opus_data, pcm } => {
                set(&o, "type", "audio");
                set(&o, "opus", opus);
                set(&o, "seq", seq as f64);
                set(&o, "rate", rate);
                set(&o, "channels", channels);
                if opus {
                    set(&o, "data", bytes(&opus_data));
                } else {
                    set(&o, "pcm", js_sys::Float32Array::from(pcm.as_slice()));
                }
            }
            Event::Control { json } => {
                set(&o, "type", "ctrl");
                set(&o, "msg", js_sys::JSON::parse(&json)?);
            }
            Event::FsData { job, data } => {
                set(&o, "type", "fsdata");
                set(&o, "job", job);
                set(&o, "data", bytes(&data));
            }
            Event::Ignored => set(&o, "type", "ignored"),
        }
        Ok(o.into())
    }
}

/// Versión del núcleo (para mostrar en la PWA).
#[wasm_bindgen]
pub fn core_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}
