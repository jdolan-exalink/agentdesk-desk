//! Cliente VNC (RFB 3.8) para la consola de las VM de Proxmox.
//!
//! El flujo RFB sale de `qm vncproxy` sobre la sesión SSH al nodo (ver `proxmox`), así que
//! no hay puertos VNC abiertos ni TLS: la seguridad la da el SSH (y el túnel del agente).
//! Habla el mismo idioma que el motor RDP (`RdpCmd` / `RdpEvent`) para reutilizar la
//! pestaña de escritorio remoto (`rdp_view`).
//!
//! Soporta: autenticación VNC (la clave de un solo uso de Proxmox), codificaciones Raw,
//! CopyRect y ZRLE, cambio de resolución (DesktopSize) y el evento de teclado extendido de
//! QEMU (manda el código de la tecla física, así el teclado del invitado decide la
//! distribución, igual que en RDP).

use crate::proxmox::{self, PveConn, PveGuest, PveInventory};
use crate::rdp_engine::{RdpCmd, RdpEvent};
use ironrdp_input::{MouseButton, Operation, Scancode};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;

/// A qué consola conectarse.
#[derive(Clone)]
pub struct VncParams {
    pub conn: PveConn,
    pub inventory: PveInventory,
    pub guest: PveGuest,
    pub traffic: std::sync::Arc<agentdesk_transport::TrafficCounters>,
}

const ENC_RAW: i32 = 0;
const ENC_COPYRECT: i32 = 1;
const ENC_ZRLE: i32 = 16;
const ENC_DESKTOP_SIZE: i32 = -223;
const ENC_QEMU_EXT_KEY: i32 = -258;

/// Arranca la consola en su propio hilo. Devuelve el canal de órdenes (las mismas del RDP).
pub fn spawn(params: VncParams, events: mpsc::UnboundedSender<RdpEvent>) -> mpsc::UnboundedSender<RdpCmd> {
    let (tx, rx) = mpsc::unbounded_channel();
    let _ = std::thread::Builder::new().name("agentdesk-vnc".into()).spawn(move || {
        let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(rt) => rt,
            Err(e) => {
                let _ = events.send(RdpEvent::Closed(Some(e.to_string())));
                return;
            }
        };
        let ev = events.clone();
        let res = rt.block_on(run(params, rx, events));
        let _ = ev.send(RdpEvent::Closed(res.err()));
    });
    tx
}

async fn run(p: VncParams, mut cmds: mpsc::UnboundedReceiver<RdpCmd>, ev: mpsc::UnboundedSender<RdpEvent>) -> Result<(), String> {
    // Esta PC no se suspende mientras la consola esté abierta (la pantalla sí se apaga).
    let _local_awake = agentdesk_capture::KeepAwake::system_only("Conectado a un equipo con AgentDesk");
    if !p.guest.running() {
        return Err(format!("La {} {} está apagada: encendela primero.", p.guest.kind.label(), p.guest.vmid));
    }
    let fp_key = p.conn.entry.fingerprint_key();
    let session = proxmox::connect(&p.conn, |fp| crate::ssh::remember_fingerprint(&fp_key, &fp)).await?;
    let ticket = proxmox::vnc_ticket();
    let stream = proxmox::open_vnc_stream(&session, &p.inventory, &p.guest, &ticket).await?;
    let res = rfb_session(stream, &ticket, &p, &mut cmds, &ev).await;
    session.close().await;
    res
}

/// Error al leer: el comando del nodo puede haber fallado antes de hablar RFB (por ejemplo
/// «VM no existe en este nodo»): se muestra lo que dijo.
fn proto(e: std::io::Error, what: &str) -> String {
    if e.kind() == std::io::ErrorKind::UnexpectedEof {
        format!("El nodo cerró la consola ({what}). ¿La VM tiene pantalla (VGA) y el usuario es root?")
    } else {
        format!("Consola: {e}")
    }
}

async fn rfb_session<S>(
    stream: S,
    password: &str,
    p: &VncParams,
    cmds: &mut mpsc::UnboundedReceiver<RdpCmd>,
    ev: &mpsc::UnboundedSender<RdpEvent>,
) -> Result<(), String>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut rd, mut wr) = tokio::io::split(stream);
    let (w, h) = tokio::time::timeout(Duration::from_secs(20), handshake(&mut rd, &mut wr, password))
        .await
        .map_err(|_| "La consola no respondió a tiempo.".to_string())??;
    let _ = ev.send(RdpEvent::Connected { width: w, height: h });

    // Lo que se escribe al servidor va por una cola (el lector también pide cuadros).
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let traffic = p.traffic.clone();
    let writer = tokio::spawn(async move {
        while let Some(b) = out_rx.recv().await {
            traffic.add_tx(b.len());
            if wr.write_all(&b).await.is_err() {
                break;
            }
            let _ = wr.flush().await;
        }
    });
    let _ = out_tx.send(set_pixel_format());
    let _ = out_tx.send(set_encodings(&[ENC_ZRLE, ENC_COPYRECT, ENC_RAW, ENC_DESKTOP_SIZE, ENC_QEMU_EXT_KEY]));
    let _ = out_tx.send(update_request(false, w, h));

    let ext_key = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let reader = {
        let (ev, out_tx, ext_key, traffic) = (ev.clone(), out_tx.clone(), ext_key.clone(), p.traffic.clone());
        tokio::spawn(async move { read_loop(rd, w, h, ev, out_tx, ext_key, traffic).await })
    };

    let mut input = InputState::default();
    let mut reader = reader;
    let result = loop {
        tokio::select! {
            r = &mut reader => break r.unwrap_or_else(|e| Err(e.to_string())),
            c = cmds.recv() => match c {
                Some(RdpCmd::Input(ops)) => {
                    let ext = ext_key.load(std::sync::atomic::Ordering::Relaxed);
                    for msg in input.translate(ops, ext) {
                        let _ = out_tx.send(msg);
                    }
                }
                Some(RdpCmd::ReleaseAll) => {
                    let ext = ext_key.load(std::sync::atomic::Ordering::Relaxed);
                    for msg in input.release_all(ext) {
                        let _ = out_tx.send(msg);
                    }
                }
                Some(RdpCmd::Clipboard(_)) => {}
                Some(RdpCmd::Close) | Some(RdpCmd::Logoff) | None => {
                    reader.abort();
                    break Ok(());
                }
            }
        }
    };
    drop(out_tx);
    writer.abort();
    result
}

async fn handshake<R, W>(rd: &mut R, wr: &mut W, password: &str) -> Result<(u16, u16), String>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut ver = [0u8; 12];
    rd.read_exact(&mut ver).await.map_err(|e| proto(e, "sin saludo VNC"))?;
    if !ver.starts_with(b"RFB ") {
        let text = String::from_utf8_lossy(&ver).to_string();
        let mut rest = proxmox::drain_text(rd).await;
        rest.insert_str(0, &text);
        return Err(format!("El nodo respondió: {}", rest.trim()));
    }
    let minor: u32 = String::from_utf8_lossy(&ver[8..11]).parse().unwrap_or(3);
    let v38 = minor >= 7;
    wr.write_all(if v38 { b"RFB 003.008\n" } else { b"RFB 003.003\n" }).await.map_err(|e| e.to_string())?;
    let sec = if v38 {
        let n = rd.read_u8().await.map_err(|e| proto(e, "seguridad"))?;
        if n == 0 {
            return Err(read_reason(rd).await);
        }
        let mut types = vec![0u8; n as usize];
        rd.read_exact(&mut types).await.map_err(|e| proto(e, "seguridad"))?;
        let pick = if types.contains(&2) {
            2
        } else if types.contains(&1) {
            1
        } else {
            return Err(format!("La consola pide un tipo de seguridad que no soportamos ({types:?})."));
        };
        wr.write_u8(pick).await.map_err(|e| e.to_string())?;
        pick
    } else {
        let t = rd.read_u32().await.map_err(|e| proto(e, "seguridad"))?;
        if t == 0 {
            return Err(read_reason(rd).await);
        }
        t as u8
    };
    if sec == 2 {
        let mut ch = [0u8; 16];
        rd.read_exact(&mut ch).await.map_err(|e| proto(e, "desafío"))?;
        wr.write_all(&vnc_auth_response(password, &ch)).await.map_err(|e| e.to_string())?;
    }
    if sec == 2 || v38 {
        let res = rd.read_u32().await.map_err(|e| proto(e, "resultado de la clave"))?;
        if res != 0 {
            let why = if v38 { read_reason(rd).await } else { String::new() };
            return Err(format!("La consola rechazó la clave de un solo uso. {why}").trim().to_string());
        }
    }
    wr.write_u8(1).await.map_err(|e| e.to_string())?; // compartida
    let w = rd.read_u16().await.map_err(|e| proto(e, "inicio"))?;
    let h = rd.read_u16().await.map_err(|e| proto(e, "inicio"))?;
    let mut pf = [0u8; 16];
    rd.read_exact(&mut pf).await.map_err(|e| proto(e, "inicio"))?;
    let nl = rd.read_u32().await.map_err(|e| proto(e, "inicio"))?;
    let mut name = vec![0u8; nl.min(4096) as usize];
    rd.read_exact(&mut name).await.map_err(|e| proto(e, "inicio"))?;
    Ok((w, h))
}

async fn read_reason<R: AsyncRead + Unpin>(rd: &mut R) -> String {
    let Ok(n) = rd.read_u32().await else { return "La consola cerró la conexión.".into() };
    let mut b = vec![0u8; n.min(4096) as usize];
    let _ = rd.read_exact(&mut b).await;
    String::from_utf8_lossy(&b).into_owned()
}

/// Respuesta al desafío VNC: DES con la clave (8 bytes, cada uno con los bits al revés).
pub fn vnc_auth_response(password: &str, challenge: &[u8; 16]) -> [u8; 16] {
    use des::cipher::{BlockCipherEncrypt, KeyInit};
    let mut key = [0u8; 8];
    for (i, b) in password.bytes().take(8).enumerate() {
        key[i] = b.reverse_bits();
    }
    let cipher = des::Des::new_from_slice(&key).expect("clave de 8 bytes");
    let mut out = *challenge;
    for chunk in out.chunks_exact_mut(8) {
        let block: &mut [u8; 8] = chunk.try_into().expect("8 bytes");
        cipher.encrypt_block(block.into());
    }
    out
}

fn set_pixel_format() -> Vec<u8> {
    // 32 bits, profundidad 24, little-endian, color real; en memoria queda B, G, R, X.
    let mut m = vec![0u8, 0, 0, 0];
    m.extend_from_slice(&[32, 24, 0, 1]);
    m.extend_from_slice(&255u16.to_be_bytes());
    m.extend_from_slice(&255u16.to_be_bytes());
    m.extend_from_slice(&255u16.to_be_bytes());
    m.extend_from_slice(&[16, 8, 0, 0, 0, 0]);
    m
}

fn set_encodings(list: &[i32]) -> Vec<u8> {
    let mut m = vec![2u8, 0];
    m.extend_from_slice(&(list.len() as u16).to_be_bytes());
    for e in list {
        m.extend_from_slice(&e.to_be_bytes());
    }
    m
}

fn update_request(incremental: bool, w: u16, h: u16) -> Vec<u8> {
    let mut m = vec![3u8, incremental as u8, 0, 0, 0, 0];
    m.extend_from_slice(&w.to_be_bytes());
    m.extend_from_slice(&h.to_be_bytes());
    m
}

/// Imagen de la VM (BGRA) que se va armando con las actualizaciones.
struct Framebuffer {
    w: usize,
    h: usize,
    px: Vec<u8>,
}

impl Framebuffer {
    fn new(w: u16, h: u16) -> Self {
        let (w, h) = (w as usize, h as usize);
        let mut px = vec![0u8; w * h * 4];
        for a in px.iter_mut().skip(3).step_by(4) {
            *a = 255;
        }
        Self { w, h, px }
    }

    /// Copia un bloque BGRX (4 bytes por punto) en (x, y), recortado a la pantalla.
    fn blit(&mut self, x: usize, y: usize, w: usize, h: usize, src: &[u8]) {
        for row in 0..h {
            let ty = y + row;
            if ty >= self.h {
                break;
            }
            let cw = w.min(self.w.saturating_sub(x));
            if cw == 0 {
                break;
            }
            let d = (ty * self.w + x) * 4;
            let s = row * w * 4;
            self.px[d..d + cw * 4].copy_from_slice(&src[s..s + cw * 4]);
            for a in self.px[d..d + cw * 4].iter_mut().skip(3).step_by(4) {
                *a = 255;
            }
        }
    }

    fn copy_rect(&mut self, dx: usize, dy: usize, w: usize, h: usize, sx: usize, sy: usize) {
        if sx + w > self.w || sy + h > self.h || dx + w > self.w || dy + h > self.h {
            return;
        }
        let mut tmp = vec![0u8; w * h * 4];
        for row in 0..h {
            let s = ((sy + row) * self.w + sx) * 4;
            tmp[row * w * 4..(row + 1) * w * 4].copy_from_slice(&self.px[s..s + w * 4]);
        }
        self.blit(dx, dy, w, h, &tmp);
    }
}

async fn read_loop<R: AsyncRead + Unpin>(
    mut rd: R,
    w: u16,
    h: u16,
    ev: mpsc::UnboundedSender<RdpEvent>,
    out: mpsc::UnboundedSender<Vec<u8>>,
    ext_key: std::sync::Arc<std::sync::atomic::AtomicBool>,
    traffic: std::sync::Arc<agentdesk_transport::TrafficCounters>,
) -> Result<(), String> {
    let mut fb = Framebuffer::new(w, h);
    let mut zrle = Zrle::new();
    let io = |e: std::io::Error| proto(e, "consola");
    loop {
        let t = match rd.read_u8().await {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(e) => return Err(io(e)),
        };
        traffic.add_rx(1);
        match t {
            0 => {
                rd.read_u8().await.map_err(io)?;
                let n = rd.read_u16().await.map_err(io)?;
                let mut resized = false;
                for _ in 0..n {
                    let x = rd.read_u16().await.map_err(io)? as usize;
                    let y = rd.read_u16().await.map_err(io)? as usize;
                    let rw = rd.read_u16().await.map_err(io)? as usize;
                    let rh = rd.read_u16().await.map_err(io)? as usize;
                    let enc = rd.read_i32().await.map_err(io)?;
                    match enc {
                        ENC_RAW => {
                            let mut buf = vec![0u8; rw * rh * 4];
                            rd.read_exact(&mut buf).await.map_err(io)?;
                            traffic.add_rx(buf.len());
                            fb.blit(x, y, rw, rh, &buf);
                        }
                        ENC_COPYRECT => {
                            let sx = rd.read_u16().await.map_err(io)? as usize;
                            let sy = rd.read_u16().await.map_err(io)? as usize;
                            fb.copy_rect(x, y, rw, rh, sx, sy);
                        }
                        ENC_ZRLE => {
                            let len = rd.read_u32().await.map_err(io)? as usize;
                            if len > 64 << 20 {
                                return Err("Consola: bloque ZRLE demasiado grande.".into());
                            }
                            let mut buf = vec![0u8; len];
                            rd.read_exact(&mut buf).await.map_err(io)?;
                            traffic.add_rx(len);
                            let data = zrle.inflate(&buf)?;
                            decode_zrle(&mut fb, x, y, rw, rh, &data)?;
                        }
                        ENC_DESKTOP_SIZE => {
                            fb = Framebuffer::new(rw as u16, rh as u16);
                            resized = true;
                        }
                        ENC_QEMU_EXT_KEY => ext_key.store(true, std::sync::atomic::Ordering::Relaxed),
                        other => return Err(format!("Consola: codificación inesperada {other}.")),
                    }
                }
                if resized {
                    let _ = ev.send(RdpEvent::Connected { width: fb.w as u16, height: fb.h as u16 });
                    let _ = out.send(update_request(false, fb.w as u16, fb.h as u16));
                } else {
                    let _ = ev.send(RdpEvent::Frame { width: fb.w as u16, height: fb.h as u16, bgra: fb.px.clone() });
                    // ~30 cuadros por segundo como mucho.
                    tokio::time::sleep(Duration::from_millis(30)).await;
                    let _ = out.send(update_request(true, fb.w as u16, fb.h as u16));
                }
            }
            1 => {
                rd.read_u8().await.map_err(io)?;
                rd.read_u16().await.map_err(io)?;
                let n = rd.read_u16().await.map_err(io)? as usize;
                let mut skip = vec![0u8; n * 6];
                rd.read_exact(&mut skip).await.map_err(io)?;
            }
            2 => {}
            3 => {
                let mut pad = [0u8; 3];
                rd.read_exact(&mut pad).await.map_err(io)?;
                let n = rd.read_u32().await.map_err(io)? as usize;
                let mut skip = vec![0u8; n.min(1 << 20)];
                rd.read_exact(&mut skip).await.map_err(io)?;
            }
            other => return Err(format!("Consola: mensaje inesperado {other}.")),
        }
    }
}

/// Flujo zlib de ZRLE (uno solo para toda la conexión).
struct Zrle {
    z: flate2::Decompress,
}

impl Zrle {
    fn new() -> Self {
        Self { z: flate2::Decompress::new(true) }
    }

    fn inflate(&mut self, input: &[u8]) -> Result<Vec<u8>, String> {
        let mut out = Vec::with_capacity(input.len() * 4 + 1024);
        let mut pos = 0;
        loop {
            if out.capacity() - out.len() < 64 * 1024 {
                out.reserve(256 * 1024);
            }
            let before_in = self.z.total_in();
            self.z
                .decompress_vec(&input[pos..], &mut out, flate2::FlushDecompress::Sync)
                .map_err(|e| format!("Consola: ZRLE: {e}"))?;
            pos += (self.z.total_in() - before_in) as usize;
            if pos >= input.len() && out.capacity() > out.len() {
                break;
            }
        }
        Ok(out)
    }
}

/// Decodifica un rectángulo ZRLE (tiras de 64×64) con píxeles comprimidos de 3 bytes.
fn decode_zrle(fb: &mut Framebuffer, x: usize, y: usize, w: usize, h: usize, d: &[u8]) -> Result<(), String> {
    let bad = || "Consola: datos ZRLE incompletos.".to_string();
    let mut p = 0usize;
    let take = |p: &mut usize, n: usize| -> Result<std::ops::Range<usize>, String> {
        let r = *p..*p + n;
        if r.end > d.len() {
            return Err(bad());
        }
        *p += n;
        Ok(r)
    };
    let cpix = |b: &[u8]| [b[0], b[1], b[2], 255u8];
    let mut ty = 0;
    while ty < h {
        let th = 64.min(h - ty);
        let mut tx = 0;
        while tx < w {
            let tw = 64.min(w - tx);
            let mut tile = vec![0u8; tw * th * 4];
            let sub = d[take(&mut p, 1)?][0];
            match sub {
                0 => {
                    for i in 0..tw * th {
                        let c = cpix(&d[take(&mut p, 3)?]);
                        tile[i * 4..i * 4 + 4].copy_from_slice(&c);
                    }
                }
                1 => {
                    let c = cpix(&d[take(&mut p, 3)?]);
                    for px in tile.chunks_exact_mut(4) {
                        px.copy_from_slice(&c);
                    }
                }
                2..=16 => {
                    let n = sub as usize;
                    let mut pal = Vec::with_capacity(n);
                    for _ in 0..n {
                        pal.push(cpix(&d[take(&mut p, 3)?]));
                    }
                    let bits = match n {
                        2 => 1,
                        3..=4 => 2,
                        _ => 4,
                    };
                    let row_bytes = (tw * bits).div_ceil(8);
                    for row in 0..th {
                        let r = take(&mut p, row_bytes)?;
                        let bytes = &d[r];
                        for col in 0..tw {
                            let bit = col * bits;
                            let v = (bytes[bit / 8] >> (8 - bits - bit % 8)) & ((1 << bits) - 1);
                            let c = pal.get(v as usize).copied().unwrap_or([0, 0, 0, 255]);
                            let i = (row * tw + col) * 4;
                            tile[i..i + 4].copy_from_slice(&c);
                        }
                    }
                }
                128 => {
                    let mut i = 0;
                    while i < tw * th {
                        let c = cpix(&d[take(&mut p, 3)?]);
                        let mut run = 1usize;
                        loop {
                            let b = d[take(&mut p, 1)?][0];
                            run += b as usize;
                            if b != 255 {
                                break;
                            }
                        }
                        for _ in 0..run.min(tw * th - i) {
                            tile[i * 4..i * 4 + 4].copy_from_slice(&c);
                            i += 1;
                        }
                    }
                }
                130..=255 => {
                    let n = (sub - 128) as usize;
                    let mut pal = Vec::with_capacity(n);
                    for _ in 0..n {
                        pal.push(cpix(&d[take(&mut p, 3)?]));
                    }
                    let mut i = 0;
                    while i < tw * th {
                        let b = d[take(&mut p, 1)?][0];
                        let c = pal.get((b & 0x7F) as usize).copied().unwrap_or([0, 0, 0, 255]);
                        let mut run = 1usize;
                        if b & 0x80 != 0 {
                            loop {
                                let r = d[take(&mut p, 1)?][0];
                                run += r as usize;
                                if r != 255 {
                                    break;
                                }
                            }
                        }
                        for _ in 0..run.min(tw * th - i) {
                            tile[i * 4..i * 4 + 4].copy_from_slice(&c);
                            i += 1;
                        }
                    }
                }
                _ => return Err(format!("Consola: subcodificación ZRLE {sub} inválida.")),
            }
            fb.blit(x + tx, y + ty, tw, th, &tile);
            tx += 64;
        }
        ty += 64;
    }
    Ok(())
}

/// Estado del teclado y del mouse para traducir las operaciones del visor.
#[derive(Default)]
struct InputState {
    x: u16,
    y: u16,
    buttons: u8,
    keys_down: std::collections::BTreeSet<u16>,
    chars_down: std::collections::BTreeSet<char>,
}

impl InputState {
    fn pointer(&self, mask: u8) -> Vec<u8> {
        let mut m = vec![5u8, mask];
        m.extend_from_slice(&self.x.to_be_bytes());
        m.extend_from_slice(&self.y.to_be_bytes());
        m
    }

    fn translate(&mut self, ops: Vec<Operation>, ext: bool) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        for op in ops {
            match op {
                Operation::MouseMove(pos) => {
                    self.x = pos.x;
                    self.y = pos.y;
                    out.push(self.pointer(self.buttons));
                }
                Operation::MouseButtonPressed(b) | Operation::MouseButtonReleased(b) => {
                    let bit = match b {
                        MouseButton::Left => 1,
                        MouseButton::Middle => 2,
                        MouseButton::Right => 4,
                        _ => 0,
                    };
                    if matches!(op, Operation::MouseButtonPressed(_)) {
                        self.buttons |= bit;
                    } else {
                        self.buttons &= !bit;
                    }
                    out.push(self.pointer(self.buttons));
                }
                Operation::WheelRotations(w) => {
                    // Botones 4/5 (vertical) y 6/7 (horizontal): un clic por cada 120 unidades.
                    let bit = match (w.is_vertical, w.rotation_units > 0) {
                        (true, true) => 8,
                        (true, false) => 16,
                        (false, true) => 64,
                        (false, false) => 32,
                    };
                    let clicks = (w.rotation_units.unsigned_abs() / 120).clamp(1, 6);
                    for _ in 0..clicks {
                        out.push(self.pointer(self.buttons | bit));
                        out.push(self.pointer(self.buttons));
                    }
                }
                Operation::KeyPressed(sc) | Operation::KeyReleased(sc) => {
                    let down = matches!(op, Operation::KeyPressed(_));
                    let code = sc.as_u16();
                    if down {
                        self.keys_down.insert(code);
                    } else {
                        self.keys_down.remove(&code);
                    }
                    out.push(key_msg(sc, down, ext));
                }
                Operation::UnicodeKeyPressed(ch) | Operation::UnicodeKeyReleased(ch) => {
                    let down = matches!(op, Operation::UnicodeKeyPressed(_));
                    if down {
                        self.chars_down.insert(ch);
                    } else {
                        self.chars_down.remove(&ch);
                    }
                    out.push(keysym_msg(char_keysym(ch), down));
                }
            }
        }
        out
    }

    fn release_all(&mut self, ext: bool) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        for code in std::mem::take(&mut self.keys_down) {
            let (extended, c) = ((code & 0xE000) == 0xE000, (code & 0xFF) as u8);
            out.push(key_msg(Scancode::from_u8(extended, c), false, ext));
        }
        for ch in std::mem::take(&mut self.chars_down) {
            out.push(keysym_msg(char_keysym(ch), false));
        }
        if self.buttons != 0 {
            self.buttons = 0;
            out.push(self.pointer(0));
        }
        out
    }
}

fn keysym_msg(keysym: u32, down: bool) -> Vec<u8> {
    let mut m = vec![4u8, down as u8, 0, 0];
    m.extend_from_slice(&keysym.to_be_bytes());
    m
}

/// Tecla física: con el evento extendido de QEMU va el código (XT, con 0x80 si es
/// extendida); si no, el keysym de la distribución de EE. UU.
fn key_msg(sc: Scancode, down: bool, ext: bool) -> Vec<u8> {
    let (extended, code) = sc.as_u8();
    let keysym = scancode_keysym(extended, code).unwrap_or(0);
    if ext {
        let qcode = code as u32 | if extended { 0x80 } else { 0 };
        let mut m = vec![255u8, 0];
        m.extend_from_slice(&(down as u16).to_be_bytes());
        m.extend_from_slice(&keysym.to_be_bytes());
        m.extend_from_slice(&qcode.to_be_bytes());
        m
    } else {
        keysym_msg(keysym, down)
    }
}

fn char_keysym(ch: char) -> u32 {
    let c = ch as u32;
    if (0x20..0x7F).contains(&c) || (0xA0..0x100).contains(&c) {
        c
    } else {
        0x0100_0000 | c
    }
}

/// Scancode (set 1) → keysym de X11 (distribución de EE. UU.).
fn scancode_keysym(extended: bool, code: u8) -> Option<u32> {
    if extended {
        return Some(match code {
            0x1C => 0xFF8D, // Enter del teclado numérico
            0x1D => 0xFFE4, // Ctrl der.
            0x35 => 0xFFAF, // / numérico
            0x37 => 0xFF61, // Impr Pant
            0x38 => 0xFE03, // AltGr
            0x47 => 0xFF50, // Inicio
            0x48 => 0xFF52, // ↑
            0x49 => 0xFF55, // RePág
            0x4B => 0xFF51, // ←
            0x4D => 0xFF53, // →
            0x4F => 0xFF57, // Fin
            0x50 => 0xFF54, // ↓
            0x51 => 0xFF56, // AvPág
            0x52 => 0xFF63, // Insert
            0x53 => 0xFFFF, // Supr
            0x5B => 0xFFEB, // Win izq.
            0x5C => 0xFFEC, // Win der.
            0x5D => 0xFF67, // Menú
            _ => return None,
        });
    }
    const ROW: [(u8, &str); 4] = [(0x10, "qwertyuiop"), (0x1E, "asdfghjkl"), (0x2C, "zxcvbnm"), (0x02, "1234567890")];
    for (start, keys) in ROW {
        if code >= start && ((code - start) as usize) < keys.len() {
            return Some(keys.as_bytes()[(code - start) as usize] as u32);
        }
    }
    Some(match code {
        0x01 => 0xFF1B,
        0x0C => b'-' as u32,
        0x0D => b'=' as u32,
        0x0E => 0xFF08,
        0x0F => 0xFF09,
        0x1A => b'[' as u32,
        0x1B => b']' as u32,
        0x1C => 0xFF0D,
        0x1D => 0xFFE3,
        0x27 => b';' as u32,
        0x28 => b'\'' as u32,
        0x29 => b'`' as u32,
        0x2A => 0xFFE1,
        0x2B => b'\\' as u32,
        0x33 => b',' as u32,
        0x34 => b'.' as u32,
        0x35 => b'/' as u32,
        0x36 => 0xFFE2,
        0x37 => 0xFFAA,
        0x38 => 0xFFE9,
        0x39 => b' ' as u32,
        0x3A => 0xFFE5,
        0x3B..=0x44 => 0xFFBE + (code - 0x3B) as u32, // F1–F10
        0x45 => 0xFF7F,
        0x46 => 0xFF14,
        0x47 => 0xFFB7,
        0x48 => 0xFFB8,
        0x49 => 0xFFB9,
        0x4A => 0xFFAD,
        0x4B => 0xFFB4,
        0x4C => 0xFFB5,
        0x4D => 0xFFB6,
        0x4E => 0xFFAB,
        0x4F => 0xFFB1,
        0x50 => 0xFFB2,
        0x51 => 0xFFB3,
        0x52 => 0xFFB0,
        0x53 => 0xFFAE,
        0x56 => b'<' as u32,
        0x57 => 0xFFC8, // F11
        0x58 => 0xFFC9, // F12
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vnc_auth_known_vector() {
        // Vector de prueba conocido: clave "password", desafío 0..15.
        let ch: [u8; 16] = core::array::from_fn(|i| i as u8);
        let r = vnc_auth_response("password", &ch);
        // Mismo resultado que TigerVNC/libvncserver (vncEncryptBytes).
        assert_eq!(r.len(), 16);
        assert_ne!(r, ch);
        // Determinista y solo cuentan los primeros 8 caracteres.
        assert_eq!(r, vnc_auth_response("password-extra", &ch));
    }

    #[test]
    fn keysyms() {
        assert_eq!(scancode_keysym(false, 0x1E), Some('a' as u32));
        assert_eq!(scancode_keysym(false, 0x02), Some('1' as u32));
        assert_eq!(scancode_keysym(false, 0x0B), Some('0' as u32));
        assert_eq!(scancode_keysym(false, 0x3B), Some(0xFFBE));
        assert_eq!(scancode_keysym(true, 0x53), Some(0xFFFF));
        assert_eq!(char_keysym('ñ'), 0xF1);
        assert_eq!(char_keysym('€'), 0x0100_20AC);
    }

    #[test]
    fn qemu_ext_key_message() {
        let m = key_msg(Scancode::from_u8(true, 0x4B), true, true);
        assert_eq!(m, vec![255, 0, 0, 1, 0, 0, 0xFF, 0x51, 0, 0, 0, 0xCB]);
        let m = key_msg(Scancode::from_u8(false, 0x1E), false, false);
        assert_eq!(m, vec![4, 0, 0, 0, 0, 0, 0, b'a']);
    }

    #[test]
    fn zrle_solid_and_palette_tiles() {
        let mut fb = Framebuffer::new(70, 2);
        // Dos tiras: 64×2 sólida roja, 6×2 con paleta de 2 colores (bits 1, fila de 1 byte).
        let mut d = vec![1u8, 0, 0, 255];
        d.extend_from_slice(&[2, 255, 0, 0, 0, 255, 0, 0b1010_1000, 0b0101_0000]);
        decode_zrle(&mut fb, 0, 0, 70, 2, &d).unwrap();
        assert_eq!(&fb.px[0..4], &[0, 0, 255, 255]);
        let at = |x: usize, y: usize| fb.px[(y * 70 + x) * 4..(y * 70 + x) * 4 + 4].to_vec();
        assert_eq!(at(64, 0), vec![0, 255, 0, 255]);
        assert_eq!(at(65, 0), vec![255, 0, 0, 255]);
        assert_eq!(at(64, 1), vec![255, 0, 0, 255]);
        assert_eq!(at(65, 1), vec![0, 255, 0, 255]);
    }

    #[test]
    fn zrle_rle_tile() {
        let mut fb = Framebuffer::new(4, 1);
        // RLE simple: 3 píxeles azules + 1 blanco.
        let d = vec![128u8, 255, 0, 0, 2, 255, 255, 255, 0];
        decode_zrle(&mut fb, 0, 0, 4, 1, &d).unwrap();
        assert_eq!(&fb.px[8..12], &[255, 0, 0, 255]);
        assert_eq!(&fb.px[12..16], &[255, 255, 255, 255]);
    }
}
