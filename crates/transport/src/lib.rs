pub mod fs;
pub mod p2p;
pub mod proxy;
pub mod trust;
pub mod wol;

pub use p2p::{
    bind_p2p_udp_socket, discover_udp_candidates, extract_stun_addr_from_ws_url, punch_udp_peer,
    send_adaptive_packet, send_adaptive_packet_reading, spawn_p2p_punch, start_host_p2p_handshake, P2pLossMonitor,
    P2pUdpChannel,
};
pub use wol::{
    build_wol_magic_packet, enumerate_local_mac_and_ips, format_mac, parse_mac,
    send_wol_magic_packets,
};

use agentdesk_identity::{
    verify_noise_peer_proof, DeviceIdentity, IdentityError, NoiseChannel, NoiseHandshake,
};
use agentdesk_protocol::{ControlMessage, DataPacket, FileDropTarget, ProtocolError};
use futures_util::{SinkExt, StreamExt};
use sha2::{Digest, Sha256};
use std::sync::Once;
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::tungstenite::handshake::client::Response;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async_with_config, MaybeTlsStream, WebSocketStream};

static TLS_PROVIDER_ONCE: Once = Once::new();

static LOCAL_IDENTITY: std::sync::RwLock<Option<DeviceIdentity>> = std::sync::RwLock::new(None);

/// Identidad Ed25519 de este equipo (la registrada en el servidor). Cada túnel E2EE la usa
/// para firmar su clave Noise, así el otro extremo puede comprobar con quién habla.
/// Llamarla una vez, apenas se carga la identidad.
pub fn set_local_identity(identity: DeviceIdentity) {
    if let Ok(mut g) = LOCAL_IDENTITY.write() {
        *g = Some(identity);
    }
}

fn local_peer_proof(noise_static_pub: &[u8]) -> Vec<u8> {
    LOCAL_IDENTITY
        .read()
        .ok()
        .and_then(|g| g.as_ref().map(|id| id.noise_peer_proof(noise_static_pub)))
        .unwrap_or_default()
}

/// Ensures a process-wide rustls CryptoProvider (`ring`) is installed before
/// `tokio-tungstenite` attempts any `wss://` handshake.
pub fn ensure_ws_tls_provider() {
    TLS_PROVIDER_ONCE.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

/// Connects a WebSocket (supporting both `ws://` and `wss://`) with `TCP_NODELAY`
/// enabled and the rustls crypto provider initialized.
pub async fn connect_ws(
    url: &str,
) -> Result<
    (WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>, Response),
    tokio_tungstenite::tungstenite::Error,
> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    ensure_ws_tls_provider();
    // 0.3.3: el token no viaja en la URL (queda en logs de proxies): va en
    // `Authorization: Bearer`. Los servidores desde la 0.3.3 lo leen de ahí.
    let (clean, token) = split_token(url);
    let mut req = clean.as_str().into_client_request()?;
    if let Some(t) = token {
        if let Ok(v) = format!("Bearer {t}").parse() {
            req.headers_mut().insert("authorization", v);
        }
    }
    connect_async_with_config(req, None, true).await
}

/// Saca `token=…` del query string y lo devuelve aparte (decodificado de `%XX`).
pub fn split_token(url: &str) -> (String, Option<String>) {
    let Some((base, query)) = url.split_once('?') else { return (url.to_string(), None) };
    let mut token = None;
    let rest: Vec<&str> = query
        .split('&')
        .filter(|kv| match kv.strip_prefix("token=") {
            Some(t) if token.is_none() => {
                token = Some(percent_decode(t));
                false
            }
            _ => true,
        })
        .collect();
    let clean = if rest.is_empty() { base.to_string() } else { format!("{base}?{}", rest.join("&")) };
    (clean, token.filter(|t| !t.is_empty()))
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[derive(Debug, Error)]
pub enum TransportError {
    #[error("websocket error: {0}")]
    Ws(#[from] tokio_tungstenite::tungstenite::Error),
    #[error("noise e2ee error: {0}")]
    Identity(#[from] IdentityError),
    #[error("protocol error: {0}")]
    Protocol(#[from] ProtocolError),
    #[error("connection closed")]
    Closed,
}

/// Bytes cifrados que pasaron por un túnel (relay + P2P), para mostrar el consumo de la sesión.
#[derive(Debug, Default)]
pub struct TrafficCounters {
    rx: std::sync::atomic::AtomicU64,
    tx: std::sync::atomic::AtomicU64,
}

impl TrafficCounters {
    pub fn add_rx(&self, n: usize) {
        self.rx.fetch_add(n as u64, std::sync::atomic::Ordering::Relaxed);
    }
    pub fn add_tx(&self, n: usize) {
        self.tx.fetch_add(n as u64, std::sync::atomic::Ordering::Relaxed);
    }
    /// (recibidos, enviados) en bytes.
    pub fn totals(&self) -> (u64, u64) {
        (
            self.rx.load(std::sync::atomic::Ordering::Relaxed),
            self.tx.load(std::sync::atomic::Ordering::Relaxed),
        )
    }
}

pub struct RelayTunnel<S> {
    ws: WebSocketStream<S>,
    noise: NoiseChannel,
    peer_identity: Option<String>,
    traffic: Option<std::sync::Arc<TrafficCounters>>,
    /// El otro extremo cerró mientras se leía dentro de `send_packet_reading`.
    rx_closed: bool,
}

impl RelayTunnel<MaybeTlsStream<tokio::net::TcpStream>> {
    pub async fn connect(url: &str, is_initiator: bool) -> Result<Self, TransportError> {
        let (ws, _) = connect_ws(url).await?;
        Self::handshake_over_ws(ws, is_initiator).await
    }
}

impl<S> RelayTunnel<S>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    pub async fn handshake_over_ws(
        mut ws: WebSocketStream<S>,
        is_initiator: bool,
    ) -> Result<Self, TransportError> {
        // Noise XX: el responder (host) manda su prueba de identidad en el mensaje 2 y el
        // initiator (visor) en el 3; las dos viajan cifradas. Versiones viejas mandan payload
        // vacío y lo ignoran si lo reciben, así que el cambio es compatible en ambos sentidos.
        let (noise, peer_identity) = if is_initiator {
            let mut hs = NoiseHandshake::new_initiator()?;
            let m1 = hs.write_message(&[])?;
            ws.send(Message::Binary(m1.into())).await?;

            let m2 = recv_ws_binary(&mut ws).await?;
            let p2 = hs.read_message(&m2)?;
            let remote = hs.remote_static().unwrap_or_default();
            let peer = verify_noise_peer_proof(&p2, &remote)?;

            let proof = local_peer_proof(hs.local_static_public());
            let m3 = hs.write_message(&proof)?;
            ws.send(Message::Binary(m3.into())).await?;
            (hs.into_transport()?, peer)
        } else {
            let mut hs = NoiseHandshake::new_responder()?;
            let m1 = recv_ws_binary(&mut ws).await?;
            hs.read_message(&m1)?;

            let proof = local_peer_proof(hs.local_static_public());
            let m2 = hs.write_message(&proof)?;
            ws.send(Message::Binary(m2.into())).await?;

            let m3 = recv_ws_binary(&mut ws).await?;
            let p3 = hs.read_message(&m3)?;
            let remote = hs.remote_static().unwrap_or_default();
            let peer = verify_noise_peer_proof(&p3, &remote)?;
            (hs.into_transport()?, peer)
        };

        Ok(Self { ws, noise, peer_identity, traffic: None, rx_closed: false })
    }

    /// Clave pública Ed25519 (hex) que el otro extremo probó tener en el handshake, o `None`
    /// si es una versión que todavía no manda identidad.
    pub fn peer_identity(&self) -> Option<&str> {
        self.peer_identity.as_deref()
    }

    /// Cuenta en `t` los bytes que entran y salen por este túnel.
    pub fn set_traffic(&mut self, t: std::sync::Arc<TrafficCounters>) {
        self.traffic = Some(t);
    }

    pub async fn send_packet(&mut self, pkt: &DataPacket) -> Result<(), TransportError> {
        let raw = pkt.encode()?;
        let cipher = self.noise.encrypt(&raw)?;
        if let Some(t) = &self.traffic {
            t.add_tx(cipher.len());
        }
        self.ws.send(Message::Binary(cipher.into())).await?;
        Ok(())
    }

    /// Igual que [`send_packet`](Self::send_packet), pero mientras el socket está lento (un
    /// cuadro de video grande en una conexión con poca subida) sigue leyendo lo que manda el
    /// otro extremo y se lo pasa a `on_rx` en el orden en que llegó. Así el mouse y el teclado
    /// del técnico no esperan detrás del video: antes el host no leía nada hasta terminar de
    /// escribir el cuadro entero.
    pub async fn send_packet_reading<F>(&mut self, pkt: &DataPacket, mut on_rx: F) -> Result<(), TransportError>
    where
        F: FnMut(DataPacket),
    {
        use futures_util::Sink;
        use std::pin::Pin;
        use std::task::Poll;

        let raw = pkt.encode()?;
        let cipher = self.noise.encrypt(&raw)?;
        if let Some(t) = &self.traffic {
            t.add_tx(cipher.len());
        }
        let mut msg = Some(Message::Binary(cipher.into()));
        std::future::poll_fn(|cx| {
            if msg.is_some() {
                match Pin::new(&mut self.ws).poll_ready(cx) {
                    Poll::Ready(Ok(())) => {
                        if let Some(m) = msg.take() {
                            Pin::new(&mut self.ws).start_send(m)?;
                        }
                    }
                    Poll::Ready(Err(e)) => return Poll::Ready(Err(e.into())),
                    Poll::Pending => {}
                }
            }
            if msg.is_none() {
                match Pin::new(&mut self.ws).poll_flush(cx) {
                    Poll::Ready(Ok(())) => return Poll::Ready(Ok(())),
                    Poll::Ready(Err(e)) => return Poll::Ready(Err(e.into())),
                    Poll::Pending => {}
                }
            }
            // El envío espera al socket: mientras tanto se lee lo que llega.
            while !self.rx_closed {
                match self.ws.poll_next_unpin(cx) {
                    Poll::Ready(Some(Ok(Message::Binary(b)))) => {
                        if let Some(t) = &self.traffic {
                            t.add_rx(b.len());
                        }
                        let plain = self.noise.decrypt(&b)?;
                        on_rx(DataPacket::decode(&plain)?);
                    }
                    Poll::Ready(Some(Ok(Message::Close(_)))) | Poll::Ready(None) => {
                        // `recv_packet` lo informa como cierre en la próxima vuelta.
                        self.rx_closed = true;
                    }
                    Poll::Ready(Some(Ok(_))) => {}
                    Poll::Ready(Some(Err(e))) => return Poll::Ready(Err(e.into())),
                    Poll::Pending => break,
                }
            }
            Poll::Pending
        })
        .await
    }

    pub async fn recv_packet(&mut self) -> Result<DataPacket, TransportError> {
        if self.rx_closed {
            return Err(TransportError::Closed);
        }
        let cipher = recv_ws_binary(&mut self.ws).await?;
        if let Some(t) = &self.traffic {
            t.add_rx(cipher.len());
        }
        let plain = self.noise.decrypt(&cipher)?;
        Ok(DataPacket::decode(&plain)?)
    }

    pub async fn close(&mut self) -> Result<(), TransportError> {
        self.ws.close(None).await?;
        Ok(())
    }

    pub async fn send_files_to_target(
        &mut self,
        paths: &[std::path::PathBuf],
        target: FileDropTarget,
    ) -> Result<usize, TransportError> {
        let mut sent = 0usize;
        for path in paths {
            let Ok(bytes) = std::fs::read(path) else {
                continue;
            };
            if bytes.len() > 64 * 1024 * 1024 {
                continue;
            }
            let transfer_id = uuid::Uuid::new_v4();
            let filename = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "archivo.bin".into());
            let mut hasher = Sha256::new();
            hasher.update(&bytes);
            let sha256 = format!("{:x}", hasher.finalize());

            self.send_packet(&DataPacket::Control(ControlMessage::FileOfferEx {
                transfer_id,
                filename,
                size_bytes: bytes.len() as u64,
                sha256,
                target,
            }))
            .await?;

            const CHUNK: usize = 64 * 1024;
            let total = bytes.len();
            if total == 0 {
                self.send_packet(&DataPacket::Control(ControlMessage::FileChunk {
                    transfer_id,
                    offset: 0,
                    data: Vec::new(),
                    eof: true,
                }))
                .await?;
            } else {
                for (i, chunk) in bytes.chunks(CHUNK).enumerate() {
                    let offset = (i * CHUNK) as u64;
                    let eof = (i + 1) * CHUNK >= total;
                    self.send_packet(&DataPacket::Control(ControlMessage::FileChunk {
                        transfer_id,
                        offset,
                        data: chunk.to_vec(),
                        eof,
                    }))
                    .await?;
                }
            }
            sent += 1;
        }
        Ok(sent)
    }
}

pub fn verify_sha256_hex(expected: &str, data: &[u8]) -> bool {
    if expected.trim().is_empty() {
        return true;
    }
    let mut hasher = Sha256::new();
    hasher.update(data);
    let actual = format!("{:x}", hasher.finalize());
    actual.eq_ignore_ascii_case(expected.trim())
}

pub fn store_received_file_for_target(
    target: FileDropTarget,
    transfer_id: uuid::Uuid,
    filename: &str,
    data: &[u8],
) -> Result<std::path::PathBuf, std::io::Error> {
    let safe_name = std::path::Path::new(filename)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| format!("archivo_{transfer_id}.bin"));

    let base_home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir());

    let dest_dir = match target {
        FileDropTarget::Desktop => base_home.join("Desktop"),
        FileDropTarget::Clipboard => std::env::temp_dir()
            .join("AgentDesk")
            .join("Clipboard")
            .join(transfer_id.to_string()),
        FileDropTarget::RemotePrint => std::env::temp_dir()
            .join("AgentDeskPrint")
            .join(transfer_id.to_string()),
        FileDropTarget::Downloads => base_home.join("Downloads").join("AgentDesk"),
    };

    std::fs::create_dir_all(&dest_dir)?;
    let mut dest_path = dest_dir.join(&safe_name);
    if target == FileDropTarget::Desktop && dest_path.exists() {
        let stem = std::path::Path::new(&safe_name)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("archivo");
        let ext = std::path::Path::new(&safe_name)
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        for idx in 1..=99u32 {
            let candidate_name = if ext.is_empty() {
                format!("{stem}_{idx}")
            } else {
                format!("{stem}_{idx}.{ext}")
            };
            let cand = dest_dir.join(candidate_name);
            if !cand.exists() {
                dest_path = cand;
                break;
            }
        }
    }
    std::fs::write(&dest_path, data)?;
    Ok(dest_path)
}

async fn recv_ws_binary<S>(ws: &mut WebSocketStream<S>) -> Result<Vec<u8>, TransportError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    while let Some(msg) = ws.next().await {
        match msg? {
            Message::Binary(b) => return Ok(b.to_vec()),
            Message::Close(_) => return Err(TransportError::Closed),
            Message::Ping(_) | Message::Pong(_) => continue,
            _ => continue,
        }
    }
    Err(TransportError::Closed)
}

#[cfg(test)]
mod tests {
    use agentdesk_protocol::{DataPacket, FrameEncoding, InputEvent, VideoFrame};

    /// Un cuadro grande que no entra en el socket no frena el mouse que manda el visor.
    #[tokio::test]
    async fn input_arrives_while_a_big_frame_is_still_being_written() {
        let (a, b) = tokio::io::duplex(4096);
        let ws_host = tokio_tungstenite::WebSocketStream::from_raw_socket(
            a,
            tokio_tungstenite::tungstenite::protocol::Role::Server,
            None,
        )
        .await;
        let ws_viewer = tokio_tungstenite::WebSocketStream::from_raw_socket(
            b,
            tokio_tungstenite::tungstenite::protocol::Role::Client,
            None,
        )
        .await;
        let (host, viewer) = tokio::join!(
            super::RelayTunnel::handshake_over_ws(ws_host, false),
            super::RelayTunnel::handshake_over_ws(ws_viewer, true)
        );
        let (mut host, mut viewer) = (host.unwrap(), viewer.unwrap());

        for i in 0..3 {
            viewer
                .send_packet(&DataPacket::Input(InputEvent::MouseMoveNorm { x: i as f32 / 10.0, y: 0.5 }))
                .await
                .unwrap();
        }
        let frame = DataPacket::VideoFrame(VideoFrame {
            seq: 1,
            timestamp_ms: 0,
            width: 1,
            height: 1,
            encoding: FrameEncoding::H264AnnexB,
            payload: vec![7u8; 1_000_000],
        });
        let mut got = Vec::new();
        // El visor no lee: el envío queda trabado, pero el mouse tiene que llegar igual.
        let res = tokio::time::timeout(
            std::time::Duration::from_millis(300),
            host.send_packet_reading(&frame, |p| got.push(p)),
        )
        .await;
        assert!(res.is_err(), "the frame cannot fit while the viewer does not read");
        assert_eq!(got.len(), 3);
        assert!(got.iter().all(|p| matches!(p, DataPacket::Input(InputEvent::MouseMoveNorm { .. }))));
    }

    #[test]
    fn token_moves_from_url_to_header() {
        let (u, t) = super::split_token("wss://x/ws/agent?device_id=1&token=abc%2Bd&v=0.3.3");
        assert_eq!(u, "wss://x/ws/agent?device_id=1&v=0.3.3");
        assert_eq!(t.as_deref(), Some("abc+d"));
        let (u, t) = super::split_token("wss://x/ws/relay/s?role=host&token=t");
        assert_eq!((u.as_str(), t.as_deref()), ("wss://x/ws/relay/s?role=host", Some("t")));
        let (u, t) = super::split_token("wss://x/ws/relay/s");
        assert_eq!((u.as_str(), t), ("wss://x/ws/relay/s", None));
    }

    use super::*;

    #[tokio::test]
    async fn wss_connect_uses_tls_instead_of_tls_disabled_error() {
        ensure_ws_tls_provider();
        let err = connect_ws("wss://127.0.0.1:1")
            .await
            .expect_err("port 1 should fail at TCP connect");
        let dbg = format!("{err:?}");
        assert!(
            !dbg.contains("TlsFeatureNotEnabled"),
            "TLS feature must be enabled in tokio-tungstenite: {dbg}"
        );
        assert!(
            matches!(err, tokio_tungstenite::tungstenite::Error::Io(_)),
            "expected TCP Io connection refusal, got: {dbg}"
        );
    }
}
