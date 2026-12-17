//! Terminal SSH en el navegador (servidores Linux con el agente de AgentDesk).
//!
//! El servidor abre una sesión de relay de tipo túnel y el agente la une a 127.0.0.1:22 del
//! servidor (igual que en la app de escritorio). El navegador recibe los bytes TCP del SSH
//! por el WebSocket del relay; acá corre el cliente SSH completo (`russh`), así el cifrado
//! sigue siendo de punta a punta: el servidor de AgentDesk solo reenvía bytes que no puede leer.
//!
//! Flujo desde JavaScript:
//! ```js
//! const ssh = new WebSsh((bytes) => ws.send(bytes));   // lo que sale hacia el relay
//! ws.onmessage = (ev) => ssh.feed(new Uint8Array(ev.data));
//! ws.onclose = () => ssh.eof();
//! const fp = await ssh.connect(user, pw, huellaConocida, cols, rows, onData, onClose);
//! ssh.input(bytes); ssh.resize(cols, rows); ssh.close();
//! ```
//! Si la conexión falla, la promesa se rechaza con un `Error` cuyo mensaje empieza con
//! `auth:` (usuario o contraseña), `hostkey:<huella recibida>` (la huella cambió) u otro texto.

use js_sys::{Function, Uint8Array};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{future_to_promise, spawn_local};

struct Handler {
    known: Option<String>,
    seen: Arc<Mutex<Option<String>>>,
}

impl russh::client::Handler for Handler {
    type Error = russh::Error;

    async fn check_server_key(&mut self, key: &russh::keys::PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        let fp = key.public_key().fingerprint(russh::keys::HashAlg::Sha256).to_string();
        *self.seen.lock().unwrap_or_else(|e| e.into_inner()) = Some(fp.clone());
        Ok(self.known.as_ref().is_none_or(|k| *k == fp))
    }
}

enum Cmd {
    Data(Vec<u8>),
    Resize(u32, u32),
    Close,
}

fn js_err(msg: impl AsRef<str>) -> JsValue {
    JsError::new(msg.as_ref()).into()
}

#[wasm_bindgen]
pub struct WebSsh {
    feed_tx: mpsc::UnboundedSender<Vec<u8>>,
    ours: Option<tokio::io::DuplexStream>,
    cmd_tx: Option<mpsc::UnboundedSender<Cmd>>,
}

#[wasm_bindgen]
impl WebSsh {
    /// `on_send(Uint8Array)`: bytes del SSH que hay que mandar por el WebSocket del relay.
    #[wasm_bindgen(constructor)]
    pub fn new(on_send: Function) -> WebSsh {
        let (ours, theirs) = tokio::io::duplex(256 * 1024);
        let (mut tr, mut tw) = tokio::io::split(theirs);
        let (feed_tx, mut feed_rx) = mpsc::unbounded_channel::<Vec<u8>>();
        // Relay -> SSH.
        spawn_local(async move {
            while let Some(b) = feed_rx.recv().await {
                if tw.write_all(&b).await.is_err() {
                    break;
                }
            }
            let _ = tw.shutdown().await;
        });
        // SSH -> relay.
        spawn_local(async move {
            let mut buf = vec![0u8; 32 * 1024];
            loop {
                match tr.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let _ = on_send.call1(&JsValue::NULL, &Uint8Array::from(&buf[..n]));
                    }
                }
            }
        });
        WebSsh { feed_tx, ours: Some(ours), cmd_tx: None }
    }

    /// Bytes que llegaron del relay.
    pub fn feed(&self, data: &[u8]) {
        let _ = self.feed_tx.send(data.to_vec());
    }

    /// El WebSocket del relay se cerró: el SSH ve fin de la conexión.
    pub fn eof(&mut self) {
        let (closed, _) = mpsc::unbounded_channel();
        self.feed_tx = closed;
    }

    /// Negocia SSH, verifica la huella (`known` vacía = primera vez), entra con usuario y
    /// contraseña y abre una consola con pty. Devuelve la huella SHA256 del servidor.
    /// `on_data(Uint8Array)` recibe la salida de la consola; `on_close(motivo)` se llama una vez.
    #[allow(clippy::too_many_arguments)]
    pub fn connect(
        &mut self,
        user: String,
        password: String,
        known: String,
        cols: u32,
        rows: u32,
        on_data: Function,
        on_close: Function,
    ) -> Result<js_sys::Promise, JsValue> {
        let ours = self.ours.take().ok_or_else(|| js_err("la conexión SSH ya se usó"))?;
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
        self.cmd_tx = Some(cmd_tx);
        Ok(future_to_promise(async move {
            let known = Some(known).filter(|k| !k.trim().is_empty());
            let seen = Arc::new(Mutex::new(None::<String>));
            let config = Arc::new(russh::client::Config::default());
            let handler = Handler { known: known.clone(), seen: seen.clone() };
            let mut session = russh::client::connect_stream(config, ours, handler).await.map_err(|e| {
                let got = seen.lock().unwrap_or_else(|e| e.into_inner()).clone();
                if known.is_some() && got.is_some() && got != known {
                    js_err(format!("hostkey:{}", got.unwrap_or_default()))
                } else {
                    js_err(format!("SSH: {e}"))
                }
            })?;
            let fp = seen.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default();
            let ok = session
                .authenticate_password(user, password)
                .await
                .map_err(|e| js_err(format!("SSH: {e}")))?
                .success();
            if !ok {
                return Err(js_err("auth:Usuario o contraseña incorrectos."));
            }
            let mut ch = session.channel_open_session().await.map_err(|e| js_err(format!("SSH: {e}")))?;
            ch.request_pty(false, "xterm-256color", cols, rows, 0, 0, &[])
                .await
                .map_err(|e| js_err(format!("SSH: {e}")))?;
            ch.request_shell(false).await.map_err(|e| js_err(format!("SSH: {e}")))?;
            spawn_local(async move {
                let _keep = session;
                let why;
                loop {
                    tokio::select! {
                        m = ch.wait() => match m {
                            Some(russh::ChannelMsg::Data { data }) | Some(russh::ChannelMsg::ExtendedData { data, .. }) => {
                                let _ = on_data.call1(&JsValue::NULL, &Uint8Array::from(&data[..]));
                            }
                            Some(russh::ChannelMsg::ExitStatus { .. }) | Some(russh::ChannelMsg::Eof) | Some(russh::ChannelMsg::Close) => {
                                why = "La sesión SSH terminó.";
                                break;
                            }
                            None => {
                                why = "Se cortó la conexión con el servidor.";
                                break;
                            }
                            _ => {}
                        },
                        c = cmd_rx.recv() => match c {
                            Some(Cmd::Data(b)) => {
                                if ch.data(&b[..]).await.is_err() {
                                    why = "Se cortó la conexión con el servidor.";
                                    break;
                                }
                            }
                            Some(Cmd::Resize(c, r)) => {
                                let _ = ch.window_change(c, r, 0, 0).await;
                            }
                            Some(Cmd::Close) | None => {
                                let _ = ch.close().await;
                                why = "Sesión cerrada.";
                                break;
                            }
                        }
                    }
                }
                let _ = on_close.call1(&JsValue::NULL, &JsValue::from_str(why));
            });
            Ok(JsValue::from_str(&fp))
        }))
    }

    /// Lo que se escribe en la terminal.
    pub fn input(&self, data: &[u8]) {
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(Cmd::Data(data.to_vec()));
        }
    }

    pub fn resize(&self, cols: u32, rows: u32) {
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(Cmd::Resize(cols, rows));
        }
    }

    pub fn close(&self) {
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(Cmd::Close);
        }
    }
}
