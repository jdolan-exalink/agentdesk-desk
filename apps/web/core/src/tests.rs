//! Interoperabilidad: el visor web contra un "equipo" hecho con las mismas piezas que usa
//! agent-host (responder Noise + prueba de identidad Ed25519 + DataPacket).

use super::*;
use agentdesk_identity::DeviceIdentity;

struct FakeHost {
    hs: Option<NoiseHandshake>,
    ch: Option<NoiseChannel>,
    id: DeviceIdentity,
}

impl FakeHost {
    fn new(id: DeviceIdentity) -> Self {
        Self { hs: Some(NoiseHandshake::new_responder().unwrap()), ch: None, id }
    }
    fn answer(&mut self, m1: &[u8], proof: bool) -> Vec<u8> {
        let hs = self.hs.as_mut().unwrap();
        hs.read_message(m1).unwrap();
        let p = if proof { self.id.noise_peer_proof(hs.local_static_public()) } else { vec![] };
        hs.write_message(&p).unwrap()
    }
    fn finish(&mut self, m3: &[u8]) {
        let mut hs = self.hs.take().unwrap();
        hs.read_message(m3).unwrap();
        self.ch = Some(hs.into_transport().unwrap());
    }
    fn send(&mut self, p: &DataPacket) -> Vec<u8> {
        self.ch.as_mut().unwrap().encrypt(&p.encode().unwrap()).unwrap()
    }
    fn recv(&mut self, data: &[u8]) -> DataPacket {
        DataPacket::decode(&self.ch.as_mut().unwrap().decrypt(data).unwrap()).unwrap()
    }
}

fn connect() -> (Channel, FakeHost) {
    let id = DeviceIdentity::generate();
    let mut viewer = Channel::new(&id.public_key_hex().to_uppercase()).unwrap();
    let mut host = FakeHost::new(id);
    let m1 = viewer.hello().unwrap();
    let m2 = host.answer(&m1, true);
    let m3 = viewer.accept(&m2).unwrap();
    host.finish(&m3);
    assert!(viewer.is_ready());
    (viewer, host)
}

#[test]
fn handshake_and_input_reach_the_host() {
    let (mut viewer, mut host) = connect();
    for p in start_packets(1920, 75, 30, false) {
        let sealed = viewer.seal(&p).unwrap();
        assert!(matches!(host.recv(&sealed), DataPacket::Control(_)));
    }
    let sealed = viewer.seal(&input_packet(InputEvent::UnicodeChar { ch: 'ñ' })).unwrap();
    match host.recv(&sealed) {
        DataPacket::Input(InputEvent::UnicodeChar { ch }) => assert_eq!(ch, 'ñ'),
        other => panic!("{other:?}"),
    }
}

#[test]
fn rejects_wrong_or_missing_identity() {
    let other = DeviceIdentity::generate();
    let mut viewer = Channel::new(&other.public_key_hex()).unwrap();
    let mut host = FakeHost::new(DeviceIdentity::generate());
    let m2 = host.answer(&viewer.hello().unwrap(), true);
    assert!(matches!(viewer.accept(&m2), Err(CoreError::Identity(_))));

    let id = DeviceIdentity::generate();
    let mut viewer = Channel::new(&id.public_key_hex()).unwrap();
    let mut host = FakeHost::new(id);
    let m2 = host.answer(&viewer.hello().unwrap(), false);
    assert!(matches!(viewer.accept(&m2), Err(CoreError::Identity(_))));
    assert!(!viewer.is_ready());
}

#[test]
fn hybrid_tiles_are_decoded() {
    let (mut viewer, mut host) = connect();
    // Tile LZ4 2x1 en BGRA + tile "JPEG" (los bytes pasan tal cual al navegador).
    let bgra = [1u8, 2, 3, 0, 4, 5, 6, 0];
    let lz = lz4_flex::compress_prepend_size(&bgra);
    let jpeg = vec![0xFF, 0xD8, 0xFF, 0xD9];
    let mut payload = vec![HYBRID_MAGIC, 0, 2, 0];
    for (codec, x, y, w, h, data) in [(TILE_LZ4_BGRA, 0u16, 0u16, 2u16, 1u16, &lz), (TILE_JPEG, 2, 0, 2, 2, &jpeg)] {
        payload.push(codec);
        for v in [x, y, w, h] {
            payload.extend_from_slice(&v.to_le_bytes());
        }
        payload.extend_from_slice(&(data.len() as u32).to_le_bytes());
        payload.extend_from_slice(data);
    }
    let frame = DataPacket::VideoFrame(VideoFrame {
        seq: 7,
        timestamp_ms: 0,
        width: 4,
        height: 2,
        encoding: FrameEncoding::HybridTiles,
        payload,
    });
    match viewer.open(&host.send(&frame)).unwrap() {
        Event::Frame { seq, width, height, tiles } => {
            assert_eq!((seq, width, height, tiles.len()), (7, 4, 2, 2));
            assert_eq!(tiles[0].data, vec![3, 2, 1, 255, 6, 5, 4, 255]);
            assert!(!tiles[0].jpeg && tiles[1].jpeg);
            assert_eq!(tiles[1].data, jpeg);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn out_of_bounds_tile_is_rejected() {
    let mut payload = vec![HYBRID_MAGIC, 0, 1, 0, TILE_JPEG];
    for v in [3u16, 0, 2, 2] {
        payload.extend_from_slice(&v.to_le_bytes());
    }
    payload.extend_from_slice(&1u32.to_le_bytes());
    payload.push(0);
    let f = VideoFrame { seq: 1, timestamp_ms: 0, width: 4, height: 2, encoding: FrameEncoding::HybridTiles, payload };
    assert!(decode_frame(f).is_err());
}

#[test]
fn control_messages_map_to_events() {
    let (mut viewer, mut host) = connect();
    let ping = host.send(&DataPacket::Control(ControlMessage::Ping { ts_ms: 42 }));
    assert_eq!(viewer.open(&ping).unwrap(), Event::Ping { ts_ms: 42 });
    let end = host.send(&DataPacket::Control(ControlMessage::Terminate { reason: "chau".into() }));
    assert_eq!(viewer.open(&end).unwrap(), Event::End { reason: "chau".into() });
    let big = host.send(&DataPacket::Control(ControlMessage::ClipboardText { text: "x".repeat(150_000) }));
    assert!(matches!(viewer.open(&big).unwrap(), Event::Clipboard { text } if text.len() == 150_000));
}

#[test]
fn archivos_en_json_ida_y_vuelta() {
    use agentdesk_protocol::{DataPacket, FsConflict, FsDest};
    let p = crate::fs_packet(r#"{"FsRequest":{"req_id":3,"op":{"List":{"path":"C:\\Users"}}}}"#).unwrap();
    assert!(matches!(p, DataPacket::Control(ControlMessage::FsRequest { req_id: 3, .. })));
    let job = "0b6f3f2a-6d2b-4b8e-9a51-6f7c2d0e9a16";
    let start = format!(
        r#"{{"FsJobStart":{{"job":"{job}","dest":{{"Dir":"/tmp"}},"conflict":"KeepBoth","total_bytes":5,"total_files":1}}}}"#
    );
    match crate::fs_packet(&start).unwrap() {
        DataPacket::Control(ControlMessage::FsJobStart { job: j, dest, conflict, .. }) => {
            assert_eq!(j.to_string(), job);
            assert_eq!(dest, FsDest::Dir("/tmp".into()));
            assert_eq!(conflict, FsConflict::KeepBoth);
        }
        other => panic!("{other:?}"),
    }
    // Un visor no puede mandar otros controles por esta vía.
    assert!(crate::fs_packet(r#"{"SpecialKey":{"combo":"x"}}"#).is_err());
    assert!(crate::fs_packet(r#"{"FsHello":{"version":2}}"#).is_err());
    // Lo que llega del equipo sale como JSON que la PWA entiende.
    let reply = ControlMessage::FsResponse { req_id: 1, result: Err("sin permiso".into()) };
    assert!(crate::is_fs(&reply));
    assert_eq!(serde_json::to_string(&reply).unwrap(), r#"{"FsResponse":{"req_id":1,"result":{"Err":"sin permiso"}}}"#);
}

#[test]
fn controles_permitidos_desde_la_pwa() {
    use agentdesk_protocol::DataPacket;
    assert!(crate::control_packet(r#"{"Chat":{"sender":"Juan","text":"hola"}}"#).is_ok());
    assert!(crate::control_packet(r#""RequestHardwareResources""#).is_ok());
    let p = crate::control_packet(r#"{"SessionAction":{"action":"reboot","target_user":null,"delay_secs":5}}"#).unwrap();
    assert!(matches!(p, DataPacket::Control(ControlMessage::SessionAction { delay_secs: Some(5), .. })));
    assert!(crate::control_packet(r#"{"SessionAction":{"action":"run_script","target_user":null,"delay_secs":null}}"#).is_err());
    // Entrar a Windows: el visor pide y manda; los avisos solo los manda el equipo.
    assert!(crate::control_packet(r#"{"SessionAction":{"action":"winlogon-signin","target_user":"{}","delay_secs":null}}"#).is_ok());
    assert!(crate::control_packet(r#"{"SessionAction":{"action":"winlogon-state","target_user":"{}","delay_secs":null}}"#).is_err());
    assert!(crate::control_packet(r#"{"Terminate":{"reason":"x"}}"#).is_err());
}

/// Codificador de referencia de `agentdesk-capture` (copia) para probar el decodificador.
fn ima_encode(samples: &[i16]) -> Vec<u8> {
    const IDX: [i8; 16] = [-1, -1, -1, -1, 2, 4, 6, 8, -1, -1, -1, -1, 2, 4, 6, 8];
    fn step(i: usize) -> i32 {
        let t: [i32; 89] = [
            7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66, 73, 80, 88, 97,
            107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449, 494, 544, 598, 658, 724, 796,
            876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272, 2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871,
            5358, 5894, 6484, 7132, 7845, 8630, 9493, 10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623,
            27086, 29794, 32767,
        ];
        t[i]
    }
    let enc = |s: i16, p: &mut i32, i: &mut usize| -> u8 {
        let st = step(*i);
        let mut diff = s as i32 - *p;
        let mut code = 0u8;
        if diff < 0 {
            code = 8;
            diff = -diff;
        }
        let mut delta = st >> 3;
        if diff >= st {
            code |= 4;
            diff -= st;
            delta += st;
        }
        if diff >= st >> 1 {
            code |= 2;
            diff -= st >> 1;
            delta += st >> 1;
        }
        if diff >= st >> 2 {
            code |= 1;
            delta += st >> 2;
        }
        *p = if code & 8 != 0 { *p - delta } else { *p + delta }.clamp(-32768, 32767);
        *i = (*i as i32 + IDX[code as usize] as i32).clamp(0, 88) as usize;
        code
    };
    let (mut pl, mut pr, mut il, mut ir) = (samples[0] as i32, samples[1] as i32, 0usize, 0usize);
    let mut out = vec![];
    out.extend_from_slice(&(pl as i16).to_le_bytes());
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&(pr as i16).to_le_bytes());
    out.extend_from_slice(&[0, 0]);
    for p in samples[2..].chunks_exact(2) {
        let a = enc(p[0], &mut pl, &mut il);
        let b = enc(p[1], &mut pr, &mut ir);
        out.push(a | (b << 4));
    }
    out
}

#[test]
fn audio_ima_adpcm_se_decodifica() {
    let pcm: Vec<i16> = (0..960)
        .flat_map(|n| {
            let v = ((n as f32 / 48000.0 * 440.0 * std::f32::consts::TAU).sin() * 12000.0) as i16;
            [v, -v]
        })
        .collect();
    let out = crate::decode_ima_adpcm_stereo(&ima_encode(&pcm));
    assert_eq!(out.len(), pcm.len());
    let err = out.iter().zip(&pcm).skip(200).map(|(a, b)| (*a as i32 - *b as i32).abs()).max().unwrap();
    assert!(err < 1500, "error {err}");
}

#[test]
fn pizarra_desde_la_pwa() {
    use agentdesk_protocol::{DataPacket, WhiteboardTool};
    let p = crate::control_packet(
        r#"{"WhiteboardStroke":{"id":1,"tool":"Arrow","color_rgba":4031006975,"thickness":3.5,"points":[[0.1,0.2],[0.5,0.5]]}}"#,
    )
    .unwrap();
    match p {
        DataPacket::Control(ControlMessage::WhiteboardStroke(st)) => {
            assert_eq!(st.tool, WhiteboardTool::Arrow);
            assert_eq!(st.points, vec![(0.1, 0.2), (0.5, 0.5)]);
        }
        other => panic!("{other:?}"),
    }
    assert!(crate::control_packet(r#""WhiteboardUndo""#).is_ok());
    assert!(crate::control_packet(r#"{"WhiteboardToggle":{"active":true}}"#).is_ok());
}

#[test]
fn h264_annexb_cuadro_clave_y_codec() {
    // AUD, SPS (Baseline 3.1), PPS, IDR con códigos de inicio de 4 y 3 bytes.
    let au = [
        0, 0, 0, 1, 0x09, 0xf0, 0, 0, 0, 1, 0x67, 0x42, 0xc0, 0x1f, 0xda, 0, 0, 1, 0x68, 0xce, 0x3c, 0x80, 0, 0, 1, 0x65, 0x88,
        0x84,
    ];
    assert_eq!(crate::nal_units(&au).len(), 4);
    assert_eq!(crate::h264_info(&au), (true, Some("avc1.42c01f".into())));
    assert_eq!(crate::h264_info(&[0, 0, 1, 0x41, 0x9a]), (false, None));
}
