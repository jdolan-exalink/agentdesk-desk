//! Motor del cliente RDP integrado (sobre IronRDP), sin dependencias de GPUI.
//!
//! Conecta a `host:puerto` con TLS + NLA (CredSSP), decodifica la pantalla en un búfer
//! BGRA y manda cuadros a la interfaz por un canal; recibe de la interfaz el teclado y el
//! mouse como operaciones de `ironrdp_input`. El certificado del equipo se fija la primera
//! vez (TOFU, como las huellas de SSH): si cambia, no se conecta.

use std::time::{Duration, Instant};

use ironrdp_connector::{self as connector, ConnectionResult, Credentials};
use ironrdp_graphics::image_processing::PixelFormat;
use ironrdp_input::{Database, Operation};
use ironrdp_pdu::gcc::KeyboardType;
use ironrdp_pdu::rdp::capability_sets::MajorPlatformType;
use ironrdp_pdu::rdp::client_info::{PerformanceFlags, TimezoneInfo};
use ironrdp_session::image::DecodedImage;
use ironrdp_session::{ActiveStage, ActiveStageBuilder, ActiveStageOutput};
use ironrdp_tokio::{FramedWrite as _, TokioFramed};
use sha2::Digest as _;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::sync::mpsc;

#[allow(unused_imports)]
pub use ironrdp_input::{MouseButton, MousePosition, Scancode, WheelRotations};

/// Datos para abrir una sesión.
#[derive(Clone)]
pub struct RdpParams {
    pub host: String,
    pub port: u16,
    /// Usuario sin dominio.
    pub user: String,
    pub domain: Option<String>,
    pub password: String,
    pub width: u16,
    pub height: u16,
    /// Huella SHA-256 del certificado ya aceptado para este equipo (si hay).
    pub known_fingerprint: Option<String>,
    pub client_name: String,
    /// Portapapeles compartido (texto, imágenes y, en Windows, archivos).
    pub clipboard: bool,
    /// Carpeta local que se ve en el remoto como una unidad más (\\tsclient\<nombre>).
    pub shared_folder: Option<std::path::PathBuf>,
    pub share_name: String,
    /// Bytes que entran y salen (para el popup de Info).
    pub traffic: std::sync::Arc<agentdesk_transport::TrafficCounters>,
}

/// Lo que el motor le cuenta a la interfaz.
pub enum RdpEvent {
    /// Huella del certificado de un equipo nuevo, para guardarla.
    NewFingerprint(String),
    Connected { width: u16, height: u16 },
    /// Cuadro completo en BGRA.
    Frame { width: u16, height: u16, bgra: Vec<u8> },
    /// Aviso que no corta la sesión (p. ej. la carpeta compartida no está disponible).
    Notice(String),
    /// Terminó la sesión: `None` si la cerró el técnico o el equipo de forma normal.
    Closed(Option<String>),
}

/// Lo que la interfaz le pide al motor.
pub enum RdpCmd {
    Input(Vec<Operation>),
    /// Suelta todo lo apretado (la ventana perdió el foco).
    ReleaseAll,
    /// Mensaje del portapapeles del sistema para el canal CLIPRDR.
    Clipboard(ironrdp_cliprdr::backend::ClipboardMessage),
    Close,
    /// Cierra la sesión de Windows (no solo desconectar): abre Ejecutar y escribe `logoff`.
    /// RDP no tiene un mensaje de «cerrar sesión» del lado del cliente; si en 20 s el equipo
    /// no terminó la sesión, se desconecta igual.
    Logoff,
}

/// Teclas para cerrar la sesión de Windows, con el momento (desde que se pidió) de cada paso.
fn logoff_script() -> Vec<(Duration, Vec<Operation>)> {
    let sc = |vk| vk_to_scancode(vk).expect("tecla conocida");
    let (win, r, enter) = (sc(0x5B), sc(0x52), sc(0x0D));
    let mut typed = Vec::new();
    for ch in "logoff".chars() {
        typed.push(Operation::UnicodeKeyPressed(ch));
        typed.push(Operation::UnicodeKeyReleased(ch));
    }
    vec![
        (Duration::ZERO, vec![Operation::KeyPressed(win), Operation::KeyPressed(r), Operation::KeyReleased(r), Operation::KeyReleased(win)]),
        (Duration::from_millis(1200), typed),
        (Duration::from_millis(1600), vec![Operation::KeyPressed(enter), Operation::KeyReleased(enter)]),
    ]
}

const LOGOFF_GIVE_UP: Duration = Duration::from_secs(20);

type ErasedStream = Box<dyn AsyncReadWrite + Unpin + Send + Sync>;
trait AsyncReadWrite: AsyncRead + AsyncWrite {}
impl<T: AsyncRead + AsyncWrite> AsyncReadWrite for T {}

/// Arranca una sesión en su propio hilo (con un runtime de tokio de un solo hilo: el
/// motor de IronRDP no es `Send`). Devuelve el canal de órdenes.
pub fn spawn(params: RdpParams, events: mpsc::UnboundedSender<RdpEvent>) -> mpsc::UnboundedSender<RdpCmd> {
    let (tx, rx) = mpsc::unbounded_channel();
    let self_tx = tx.clone();
    let _ = std::thread::Builder::new().name("agentdesk-rdp".into()).spawn(move || {
        let res = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(rt) => rt.block_on(run(params, events.clone(), rx, self_tx)),
            Err(e) => Err(format!("No se pudo iniciar el motor RDP: {e}")),
        };
        let _ = events.send(RdpEvent::Closed(res.err()));
    });
    tx
}

/// Huella legible (hex de a pares, como las de SSH) del certificado DER.
pub fn fingerprint(der: &[u8]) -> String {
    let d = sha2::Sha256::digest(der);
    d.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

fn build_config(p: &RdpParams) -> connector::Config {
    let license_cache = crate::rdp_license::FileLicenseCache::new();
    connector::Config {
        credentials: Credentials::UsernamePassword { username: p.user.clone(), password: p.password.clone() },
        domain: p.domain.clone(),
        enable_tls: true,
        enable_credssp: true,
        enable_standard_rdp_security: false,
        keyboard_type: KeyboardType::IBM_ENHANCED,
        keyboard_subtype: 0,
        keyboard_layout: 0,
        keyboard_functional_keys_count: 12,
        connection_type: ironrdp_pdu::gcc::ConnectionType::Lan,
        ime_file_name: String::new(),
        dig_product_id: String::new(),
        desktop_size: connector::DesktopSize { width: p.width, height: p.height },
        monitor_layout: None,
        bitmap: None,
        client_build: 0,
        client_name: p.client_name.clone(),
        client_dir: "C:\\Windows\\System32\\mstscax.dll".to_owned(),
        #[cfg(windows)]
        platform: MajorPlatformType::WINDOWS,
        #[cfg(target_os = "macos")]
        platform: MajorPlatformType::MACINTOSH,
        #[cfg(not(any(windows, target_os = "macos")))]
        platform: MajorPlatformType::UNIX,
        // Sin puntero del servidor: GPUI no puede ocultar el cursor local y se verían dos.
        enable_server_pointer: false,
        request_data: None,
        autologon: !p.password.is_empty(),
        enable_audio_playback: false,
        enable_audio_capture: false,
        compression_type: Some(ironrdp_pdu::rdp::client_info::CompressionType::Rdp61),
        pointer_software_rendering: false,
        multitransport_flags: None,
        support_dyn_vc_gfx_protocol: false,
        performance_flags: PerformanceFlags::default(),
        desktop_scale_factor: 0,
        desktop_physical_size: None,
        desktop_orientation: None,
        device_scale_factor: None,
        monitor_extended_layout: None,
        relative_mouse_input: false,
        // Licencias RDS guardadas en esta PC (como mstsc), con un id de equipo propio.
        hardware_id: Some(license_cache.hardware_id()),
        license_cache: Some(std::sync::Arc::new(license_cache)),
        timezone_info: TimezoneInfo::default(),
        alternate_shell: String::new(),
        work_dir: String::new(),
        remote_application_mode: false,
        rail_support_level: ironrdp_pdu::rdp::capability_sets::RailSupportLevel::empty(),
    }
}

/// Canales virtuales que se agregan a la conexión.
struct Channels {
    cliprdr: Option<Box<dyn ironrdp_cliprdr::backend::CliprdrBackendFactory + Send>>,
    rdpdr: Option<ironrdp_rdpdr::Rdpdr>,
}

async fn connect(
    p: &RdpParams,
    events: &mpsc::UnboundedSender<RdpEvent>,
    channels: Channels,
) -> Result<(ConnectionResult, TokioFramed<ErasedStream>), String> {
    let addr = if p.host.contains(':') && !p.host.starts_with('[') { format!("[{}]:{}", p.host, p.port) } else { format!("{}:{}", p.host, p.port) };
    let stream = tokio::time::timeout(Duration::from_secs(15), TcpStream::connect(&addr))
        .await
        .map_err(|_| "El equipo no responde (se agotó el tiempo).".to_string())?
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::ConnectionRefused => "El equipo no acepta conexiones en ese puerto (¿Escritorio remoto activado? ¿firewall?).".to_string(),
            _ => format!("No se pudo conectar a {addr}: {e}"),
        })?;
    let _ = stream.set_nodelay(true);
    let client_addr = stream.local_addr().map_err(|e| e.to_string())?;
    let mut framed = TokioFramed::new(stream);
    let config = build_config(p);
    let mut connector = connector::ClientConnector::new(config, client_addr);
    if let Some(rdpdr) = channels.rdpdr {
        connector = connector.with_static_channel(rdpdr);
        // Windows solo habla por RDPDR (unidades) si el cliente también anuncia RDPSND
        // ([MS-RDPEFS] Appendix A<1>). Sin esto la carpeta compartida nunca aparece.
        connector = connector.with_static_channel(ironrdp_rdpsnd::client::Rdpsnd::new(Box::new(ironrdp_rdpsnd::client::NoopRdpsndBackend)));
    }
    if let Some(factory) = channels.cliprdr {
        connector.attach_static_channel(ironrdp_cliprdr::Cliprdr::new(factory.build_cliprdr_backend()));
    }
    let should_upgrade = ironrdp_tokio::connect_begin(&mut framed, &mut connector).await.map_err(|e| explain(&e.to_string()))?;
    let (initial, leftover) = framed.into_inner();
    let (tls, cert) = ironrdp_tls::upgrade(initial, &p.host).await.map_err(|e| format!("Falló el cifrado TLS: {e}"))?;
    let der = x509_cert::der::Encode::to_der(&cert).map_err(|e| e.to_string())?;
    let fp = fingerprint(&der);
    match &p.known_fingerprint {
        Some(k) if !k.eq_ignore_ascii_case(&fp) => {
            return Err(format!(
                "El certificado del equipo cambió desde la última conexión (puede ser otro equipo o una reinstalación). Huella nueva: {fp}. Si es el equipo correcto, olvidá la huella en la ficha de la conexión."
            ));
        }
        Some(_) => {}
        None => {
            let _ = events.send(RdpEvent::NewFingerprint(fp));
        }
    }
    let upgraded = ironrdp_tokio::mark_as_upgraded(should_upgrade, &mut connector);
    let erased: ErasedStream = Box::new(tls);
    let mut framed = TokioFramed::new_with_leftover(erased, leftover);
    let server_public_key = ironrdp_tls::extract_tls_server_public_key(&cert).ok_or("No se pudo leer la clave del certificado.")?.to_owned();
    let mut net = ironrdp_tokio::reqwest::ReqwestNetworkClient::new();
    let outcome = ironrdp_tokio::connect_finalize(upgraded, connector, &mut framed, &mut net, p.host.clone().into(), server_public_key, None)
        .await
        .map_err(|e| explain(&format!("{e:?}")))?;
    let result = outcome.into_connected().map_err(|e| explain(&e.to_string()))?;
    Ok((result, framed))
}

/// Traduce los errores más comunes de conexión.
pub fn explain(e: &str) -> String {
    let l = e.to_ascii_lowercase();
    if l.contains("logon_failure") || l.contains("logon failure") || l.contains("0xc000006d") || l.contains("authentication") && l.contains("fail") {
        "Usuario o contraseña incorrectos.".into()
    } else if l.contains("password_expired") || l.contains("password_must_change") || l.contains("0xc0000224") {
        "La contraseña de esa cuenta venció: hay que cambiarla en el equipo.".into()
    } else if l.contains("account_restriction") || l.contains("account_disabled") || l.contains("0xc0000072") {
        "La cuenta está deshabilitada o restringida.".into()
    } else if l.contains("hybrid_required") || l.contains("ssl_required") || l.contains("negotiation") && l.contains("fail") {
        format!("El equipo rechazó la seguridad de la conexión ({e}).")
    } else {
        format!("No se pudo iniciar la sesión RDP: {e}")
    }
}

fn to_bgra(image: &DecodedImage) -> Vec<u8> {
    let mut out = image.data().to_vec();
    for px in out.chunks_exact_mut(4) {
        px.swap(0, 2);
        px[3] = 255;
    }
    out
}

async fn run(
    p: RdpParams,
    events: mpsc::UnboundedSender<RdpEvent>,
    mut cmds: mpsc::UnboundedReceiver<RdpCmd>,
    self_tx: mpsc::UnboundedSender<RdpCmd>,
) -> Result<(), String> {
    // Esta PC no se suspende mientras la pestaña esté conectada (la pantalla sí se apaga).
    let _local_awake = agentdesk_capture::KeepAwake::system_only("Conectado a un equipo con AgentDesk");
    // El portapapeles del sistema vive lo que dura la sesión (`_clip`).
    let (cliprdr, _clip) = if p.clipboard {
        crate::rdp_channels::start_clipboard(crate::rdp_channels::Proxy(self_tx))
    } else {
        drop(self_tx);
        (None, crate::rdp_channels::ClipboardGuard::none())
    };
    let rdpdr = match &p.shared_folder {
        Some(dir) => match crate::rdp_channels::shared_drive(dir, &p.share_name, &p.client_name) {
            Ok(r) => Some(r),
            Err(e) => {
                let _ = events.send(RdpEvent::Notice(e));
                None
            }
        },
        None => None,
    };
    let (result, framed) = connect(&p, &events, Channels { cliprdr, rdpdr }).await?;
    let (mut reader, mut writer) = ironrdp_tokio::split_tokio_framed(framed);
    let mut size = result.desktop_size;
    let mut image = DecodedImage::new(PixelFormat::RgbA32, size.width, size.height);
    let activation_factory = result.activation_factory;
    let mut stage: ActiveStage = ActiveStageBuilder {
        static_channels: result.static_channels,
        user_channel_id: result.user_channel_id,
        io_channel_id: result.io_channel_id,
        message_channel_id: result.message_channel_id,
        share_id: result.share_id,
        compression_type: result.compression_type,
        enable_server_pointer: result.enable_server_pointer,
        pointer_software_rendering: result.pointer_software_rendering,
    }
    .build();
    let _ = events.send(RdpEvent::Connected { width: size.width, height: size.height });
    let mut input = Database::new();
    let mut dirty = false;
    let mut last_frame = Instant::now() - Duration::from_secs(1);
    const FRAME_EVERY: Duration = Duration::from_millis(33);
    let mut tick = tokio::time::interval(FRAME_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last_clip_sweep = Instant::now();
    // Cierre de sesión en curso: pasos pendientes y cuándo darse por vencido.
    let mut logoff_steps: std::collections::VecDeque<(Instant, Vec<Operation>)> = Default::default();
    let mut logoff_deadline: Option<Instant> = None;
    // Equipo despierto: si nadie toca nada, cada tanto una tecla F15 (no hace nada en Windows)
    // reinicia el contador de inactividad, así no se suspende ni apaga la pantalla mientras la
    // pestaña siga conectada.
    let mut last_activity = Instant::now();

    loop {
        let outputs: Vec<ActiveStageOutput> = tokio::select! {
            pdu = reader.read_pdu() => {
                let (action, payload) = pdu.map_err(|e| match e.kind() {
                    std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset => "Se cortó la conexión con el equipo.".to_string(),
                    _ => format!("Se cortó la conexión: {e}"),
                })?;
                p.traffic.add_rx(payload.len());
                stage.process(&mut image, action, &payload, reader.last_read_at()).map_err(|e| format!("Error de la sesión RDP: {e}"))?
            }
            cmd = cmds.recv() => {
                match cmd {
                    None | Some(RdpCmd::Close) => {
                        if let Ok(outs) = stage.graceful_shutdown() {
                            for o in outs {
                                if let ActiveStageOutput::ResponseFrame(f) = o {
                                    let _ = writer.write_all(&f).await;
                                }
                            }
                        }
                        return Ok(());
                    }
                    Some(RdpCmd::Input(ops)) => {
                        last_activity = Instant::now();
                        let evs = input.apply(ops);
                        if evs.is_empty() { Vec::new() } else {
                            stage.process_fastpath_input(&mut image, &evs).map_err(|e| format!("Error de la sesión RDP: {e}"))?
                        }
                    }
                    Some(RdpCmd::Logoff) => {
                        if logoff_deadline.is_none() {
                            let now = Instant::now();
                            logoff_deadline = Some(now + LOGOFF_GIVE_UP);
                            logoff_steps = logoff_script().into_iter().map(|(at, ops)| (now + at, ops)).collect();
                        }
                        // Que no quede nada apretado antes de escribir.
                        let evs = input.release_all();
                        if evs.is_empty() { Vec::new() } else {
                            stage.process_fastpath_input(&mut image, &evs).map_err(|e| format!("Error de la sesión RDP: {e}"))?
                        }
                    }
                    Some(RdpCmd::Clipboard(msg)) => clipboard_out(&mut stage, msg)?,
                    Some(RdpCmd::ReleaseAll) => {
                        let evs = input.release_all();
                        if evs.is_empty() { Vec::new() } else {
                            stage.process_fastpath_input(&mut image, &evs).map_err(|e| format!("Error de la sesión RDP: {e}"))?
                        }
                    }
                }
            }
            _ = tick.tick() => {
                if logoff_deadline.is_some_and(|d| Instant::now() >= d) {
                    if let Ok(outs) = stage.graceful_shutdown() {
                        for o in outs {
                            if let ActiveStageOutput::ResponseFrame(f) = o {
                                let _ = writer.write_all(&f).await;
                            }
                        }
                    }
                    return Err("No se pudo cerrar la sesión de Windows: quedó desconectada (abierta).".into());
                }
                let mut outs = channel_housekeeping(&mut stage, last_clip_sweep.elapsed() >= Duration::from_secs(5))?;
                while logoff_steps.front().is_some_and(|(at, _)| Instant::now() >= *at) {
                    let (_, ops) = logoff_steps.pop_front().expect("hay un paso");
                    let evs = input.apply(ops);
                    if !evs.is_empty() {
                        outs.extend(stage.process_fastpath_input(&mut image, &evs).map_err(|e| format!("Error de la sesión RDP: {e}"))?);
                    }
                }
                if last_clip_sweep.elapsed() >= Duration::from_secs(5) {
                    last_clip_sweep = Instant::now();
                }
                if logoff_deadline.is_none() && last_activity.elapsed() >= KEEP_AWAKE_EVERY {
                    last_activity = Instant::now();
                    let evs = input.apply(keep_awake_ops());
                    if !evs.is_empty() {
                        outs.extend(stage.process_fastpath_input(&mut image, &evs).map_err(|e| format!("Error de la sesión RDP: {e}"))?);
                    }
                }
                outs.retain(|o| !matches!(o, ActiveStageOutput::ResponseFrame(f) if f.is_empty()));
                outs
            }
        };

        for out in outputs {
            match out {
                ActiveStageOutput::ResponseFrame(f) => {
                    p.traffic.add_tx(f.len());
                    writer.write_all(&f).await.map_err(|e| format!("Se cortó la conexión: {e}"))?
                }
                ActiveStageOutput::GraphicsUpdate(_) => dirty = true,
                ActiveStageOutput::PointerDefault
                | ActiveStageOutput::PointerHidden
                | ActiveStageOutput::PointerPosition { .. }
                | ActiveStageOutput::PointerBitmap(_) => dirty = true,
                ActiveStageOutput::Terminate(reason) => {
                    let msg = reason.to_string();
                    let l = msg.to_ascii_lowercase();
                    // Cierre normal (el técnico cerró sesión o desconectó desde Windows).
                    if l.contains("user") || l.contains("logoff") || l.contains("logged off") || l.contains("disconnect") {
                        return Ok(());
                    }
                    return Err(format!("El equipo cerró la sesión: {msg}"));
                }
                ActiveStageOutput::DeactivateAll => {
                    // Secuencia de desactivación y reactivación (p. ej. después del inicio de sesión).
                    let mut activation = activation_factory.create();
                    let mut buf = ironrdp_core::WriteBuf::new();
                    loop {
                        let written = ironrdp_tokio::single_sequence_step_read(&mut reader, &mut activation, &mut buf)
                            .await
                            .map_err(|e| format!("Error al reactivar la sesión: {e}"))?;
                        if written.size().is_some() {
                            writer.write_all(buf.filled()).await.map_err(|e| format!("Se cortó la conexión: {e}"))?;
                        }
                        if let connector::connection_activation::ConnectionActivationState::Finalized {
                            desktop_size,
                            share_id,
                            enable_server_pointer,
                            pointer_software_rendering,
                            static_channel_chunk_size,
                            ..
                        } = activation.connection_activation_state()
                        {
                            size = desktop_size;
                            image = DecodedImage::new(PixelFormat::RgbA32, size.width, size.height);
                            if !stage.reactivate(
                                activation.io_channel_id(),
                                activation.user_channel_id(),
                                share_id,
                                enable_server_pointer,
                                pointer_software_rendering,
                                static_channel_chunk_size,
                            ) {
                                return Err("No se pudo reactivar la sesión.".into());
                            }
                            let _ = events.send(RdpEvent::Connected { width: size.width, height: size.height });
                            break;
                        }
                    }
                }
                _ => {}
            }
        }

        if dirty && last_frame.elapsed() >= FRAME_EVERY {
            dirty = false;
            last_frame = Instant::now();
            if events.send(RdpEvent::Frame { width: image.width(), height: image.height(), bgra: to_bgra(&image) }).is_err() {
                return Ok(());
            }
        }
    }
}

/// Manda al remoto lo que pide el portapapeles local.
fn clipboard_out(stage: &mut ActiveStage, msg: ironrdp_cliprdr::backend::ClipboardMessage) -> Result<Vec<ActiveStageOutput>, String> {
    use ironrdp_cliprdr::backend::ClipboardMessage as M;
    let Some(c) = stage.get_svc_processor_mut::<ironrdp_cliprdr::CliprdrClient>() else {
        return Ok(Vec::new());
    };
    let err = |e: ironrdp_pdu::PduError| format!("Error del portapapeles: {e}");
    let msgs = match msg {
        M::SendInitiateCopy(formats) => c.initiate_copy(&formats).map_err(err)?,
        M::SendInitiateFileCopy(files) => c.initiate_file_copy(files).map_err(err)?,
        M::SendFormatData(r) => c.submit_format_data(r).map_err(err)?,
        M::SendInitiatePaste(f) => c.initiate_paste(f).map_err(err)?,
        M::SendFileContentsRequest(r) => c.request_file_contents(r).map_err(err)?,
        M::SendFileContentsResponse(r) => c.submit_file_contents(r).map_err(err)?,
        M::Error(e) => {
            eprintln!("[rdp] portapapeles: {e}");
            return Ok(Vec::new());
        }
    };
    let frame = stage.process_svc_processor_messages(msgs).map_err(|e| format!("Error del portapapeles: {e}"))?;
    Ok(if frame.is_empty() { Vec::new() } else { vec![ActiveStageOutput::ResponseFrame(frame)] })
}

/// Respuestas diferidas de la carpeta compartida y vencimiento de bloqueos del portapapeles.
fn channel_housekeeping(stage: &mut ActiveStage, sweep_clipboard: bool) -> Result<Vec<ActiveStageOutput>, String> {
    let mut out = Vec::new();
    if let Some(r) = stage.get_svc_processor_mut::<ironrdp_rdpdr::Rdpdr>() {
        match r.poll_deferred_messages() {
            Ok(msgs) if !msgs.is_empty() => {
                let frame = stage
                    .process_svc_processor_messages(ironrdp_svc::SvcProcessorMessages::<ironrdp_rdpdr::Rdpdr>::new(msgs))
                    .map_err(|e| format!("Error de la carpeta compartida: {e}"))?;
                out.push(ActiveStageOutput::ResponseFrame(frame));
            }
            Ok(_) => {}
            Err(e) => eprintln!("[rdp] carpeta compartida: {e}"),
        }
    }
    if sweep_clipboard {
        if let Some(c) = stage.get_svc_processor_mut::<ironrdp_cliprdr::CliprdrClient>() {
            match c.drive_timeouts() {
                Ok(msgs) => {
                    let frame = stage.process_svc_processor_messages(msgs).map_err(|e| format!("Error del portapapeles: {e}"))?;
                    out.push(ActiveStageOutput::ResponseFrame(frame));
                }
                Err(e) => eprintln!("[rdp] portapapeles: {e}"),
            }
        }
    }
    Ok(out)
}

/// Cada cuánto, sin actividad del técnico, se manda la tecla que mantiene despierto al equipo.
/// Menos que el mínimo de suspensión/apagado de pantalla que ofrece Windows (1 minuto).
const KEEP_AWAKE_EVERY: Duration = Duration::from_secs(50);

/// F15 (scancode 0x66): existe para Windows (cuenta como actividad) pero ninguna app la usa.
fn keep_awake_ops() -> Vec<Operation> {
    let f15 = Scancode::from_u8(false, 0x66);
    vec![Operation::KeyPressed(f15), Operation::KeyReleased(f15)]
}

/// Mouse en coordenadas del escritorio remoto.
pub fn mouse_move(x: u16, y: u16) -> Operation {
    Operation::MouseMove(MousePosition { x, y })
}

/// Tecla virtual de Windows (VK) → scancode del teclado (set 1), con el bit de extendida.
pub fn vk_to_scancode(vk: u16) -> Option<Scancode> {
    let (ext, code): (bool, u8) = match vk {
        0x08 => (false, 0x0E), // Backspace
        0x09 => (false, 0x0F), // Tab
        0x0D => (false, 0x1C), // Enter
        0x10 | 0xA0 => (false, 0x2A), // Shift izq.
        0xA1 => (false, 0x36),
        0x11 | 0xA2 => (false, 0x1D), // Ctrl izq.
        0xA3 => (true, 0x1D),
        0x12 | 0xA4 => (false, 0x38), // Alt izq.
        0xA5 => (true, 0x38),         // AltGr
        0x13 => (false, 0x45),        // Pausa (aprox.)
        0x14 => (false, 0x3A),        // Bloq Mayús
        0x1B => (false, 0x01),        // Esc
        0x20 => (false, 0x39),        // Espacio
        0x21 => (true, 0x49),         // RePág
        0x22 => (true, 0x51),         // AvPág
        0x23 => (true, 0x4F),         // Fin
        0x24 => (true, 0x47),         // Inicio
        0x25 => (true, 0x4B),         // ←
        0x26 => (true, 0x48),         // ↑
        0x27 => (true, 0x4D),         // →
        0x28 => (true, 0x50),         // ↓
        0x2C => (true, 0x37),         // Impr Pant
        0x2D => (true, 0x52),         // Insert
        0x2E => (true, 0x53),         // Supr
        0x30 => (false, 0x0B),
        0x31..=0x39 => (false, (vk - 0x31) as u8 + 0x02),
        0x41..=0x5A => (false, [0x1E, 0x30, 0x2E, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, 0x31, 0x18, 0x19, 0x10, 0x13, 0x1F, 0x14, 0x16, 0x2F, 0x11, 0x2D, 0x15, 0x2C][(vk - 0x41) as usize]),
        0x5B => (true, 0x5B), // Win izq.
        0x5C => (true, 0x5C), // Win der.
        0x5D => (true, 0x5D), // Menú
        0x60 => (false, 0x52),
        0x61 => (false, 0x4F),
        0x62 => (false, 0x50),
        0x63 => (false, 0x51),
        0x64 => (false, 0x4B),
        0x65 => (false, 0x4C),
        0x66 => (false, 0x4D),
        0x67 => (false, 0x47),
        0x68 => (false, 0x48),
        0x69 => (false, 0x49),
        0x6A => (false, 0x37),
        0x6B => (false, 0x4E),
        0x6D => (false, 0x4A),
        0x6E => (false, 0x53),
        0x6F => (true, 0x35),
        0x70..=0x79 => (false, (vk - 0x70) as u8 + 0x3B), // F1–F10
        0x7A => (false, 0x57),                             // F11
        0x7B => (false, 0x58),                             // F12
        0x90 => (false, 0x45),                             // Bloq Num
        0x91 => (false, 0x46),                             // Bloq Despl
        0xBA => (false, 0x27),                             // ;
        0xBB => (false, 0x0D),                             // =
        0xBC => (false, 0x33),                             // ,
        0xBD => (false, 0x0C),                             // -
        0xBE => (false, 0x34),                             // .
        0xBF => (false, 0x35),                             // /
        0xC0 => (false, 0x29),                             // `
        0xDB => (false, 0x1A),                             // [
        0xDC => (false, 0x2B),                             // \
        0xDD => (false, 0x1B),                             // ]
        0xDE => (false, 0x28),                             // '
        _ => return None,
    };
    Some(Scancode::from_u8(ext, code))
}

#[cfg(test)]
mod tests {
    #[test]
    fn keep_awake_is_f15_press_release() {
        let ops = super::keep_awake_ops();
        assert_eq!(ops.len(), 2);
        assert!(matches!(ops[0], super::Operation::KeyPressed(_)));
        assert!(matches!(ops[1], super::Operation::KeyReleased(_)));
        assert!(super::KEEP_AWAKE_EVERY < std::time::Duration::from_secs(60));
    }

    use super::*;

    #[test]
    fn logoff_types_logoff_then_enter() {
        let steps = logoff_script();
        assert_eq!(steps.len(), 3);
        let typed: String = steps[1].1.iter().filter_map(|o| match o { Operation::UnicodeKeyPressed(c) => Some(*c), _ => None }).collect();
        assert_eq!(typed, "logoff");
        assert!(steps.windows(2).all(|w| w[0].0 < w[1].0));
    }

    #[test]
    fn scancodes() {
        assert_eq!(vk_to_scancode(0x41).unwrap().as_u8(), (false, 0x1E)); // A
        assert_eq!(vk_to_scancode(0x5A).unwrap().as_u8(), (false, 0x2C)); // Z
        assert_eq!(vk_to_scancode(0x31).unwrap().as_u8(), (false, 0x02)); // 1
        assert_eq!(vk_to_scancode(0x30).unwrap().as_u8(), (false, 0x0B)); // 0
        assert_eq!(vk_to_scancode(0x70).unwrap().as_u8(), (false, 0x3B)); // F1
        assert_eq!(vk_to_scancode(0x79).unwrap().as_u8(), (false, 0x44)); // F10
        assert_eq!(vk_to_scancode(0x2E).unwrap().as_u8(), (true, 0x53)); // Supr
        assert_eq!(vk_to_scancode(0x5B).unwrap().as_u8(), (true, 0x5B)); // Win
    }

    #[test]
    fn fp_format() {
        let f = fingerprint(b"abc");
        assert_eq!(f.len(), 32 * 3 - 1);
        assert!(f.starts_with("BA:78:16"));
    }
}
