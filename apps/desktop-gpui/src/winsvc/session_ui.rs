//! `AgentDesk.exe --session-helper`: lo lanza el servicio en la sesión de consola con un token
//! de SYSTEM. Corre la sesión entrante (captura, input, pizarra, archivos) y muestra el panel
//! flotante al usuario del equipo. Termina cuando termina la sesión, cuando el servicio le
//! escribe "stop" o cuando el servicio cierra el pipe (EOF).

use super::helper::HelperLaunch;
use crate::host::HostEvent;
use crate::session_panel::{FloatingPanelLaunch, FloatingSessionPanel, PanelCommand, PanelEvent};
use gpui_kit::*;
use std::borrow::Cow;
use std::io::BufRead;
use std::time::Duration;

fn helper_log(msg: &str) {
    super::service::svc_log(&format!("[helper {}] {msg}", std::process::id()));
}

/// Espera el pedido de cierre: `true` si alguien colgó, `false` si el servicio se fue.
fn stop_requested(lines: impl Iterator<Item = std::io::Result<String>>) -> bool {
    for line in lines {
        match line.as_deref().map(str::trim) {
            Ok("stop") => return true,
            Ok("drop") | Err(_) => return false,
            Ok(_) => {}
        }
    }
    false
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_stop_hangs_up() {
        let ask = |l: &[&str]| super::stop_requested(l.iter().map(|s| Ok(s.to_string())));
        assert!(ask(&["", "stop"]));
        assert!(!ask(&["drop"]));
        assert!(!ask(&[]), "el servicio murió: no es un cuelgue");
    }
}

pub fn run() {
    super::drag_probe::IN_SESSION_HELPER.store(true, std::sync::atomic::Ordering::Relaxed);
    let stdin = std::io::stdin();
    let mut first = String::new();
    if stdin.lock().read_line(&mut first).unwrap_or(0) == 0 {
        helper_log("no launch data on stdin");
        return;
    }
    let launch: HelperLaunch = match serde_json::from_str(first.trim()) {
        Ok(l) => l,
        Err(e) => {
            helper_log(&format!("bad launch data: {e}"));
            return;
        }
    };
    if !launch.key.is_empty() {
        let _ = super::HELPER_KEY.set(launch.key.clone());
    }
    helper_log(&format!("session for {} (control: {})", launch.caller_name, launch.allow_control));

    // This is a separate SYSTEM process. The service's process-local Noise identity
    // is not inherited. Never create a second identity for the same registration.
    match agentdesk_identity::DeviceIdentity::load_existing(&super::service_identity_path()) {
        Ok(identity) => agentdesk_transport::set_local_identity(identity),
        Err(_) => {
            helper_log("cannot load service identity for Noise handshake");
            return;
        }
    }

    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    // "stop" → colgar. "drop" o EOF (el servicio se reinicia o murió) → cortar sin colgar,
    // para que el técnico se reconecte solo.
    {
        let stop_tx = stop_tx.clone();
        std::thread::spawn(move || {
            let hung_up = stop_requested(std::io::stdin().lock().lines());
            crate::host::set_dropping(!hung_up);
            let _ = stop_tx.send(true);
        });
    }

    // Este proceso no habla con el servidor: el servicio manda sus registros.
    agentdesk_protocol::telemetry::enable_forwarding();
    std::thread::spawn(|| loop {
        std::thread::sleep(Duration::from_secs(15));
        super::forward_telemetry();
    });

    let (host_tx, host_rx) = std::sync::mpsc::channel::<HostEvent>();
    let (chat_tx, chat_rx) = tokio::sync::mpsc::unbounded_channel::<PanelCommand>();
    let (ptx, prx) = std::sync::mpsc::channel::<PanelEvent>();

    // Eventos de la sesión → panel.
    {
        let ptx = ptx.clone();
        std::thread::spawn(move || {
            while let Ok(ev) = host_rx.recv() {
                let pe = match ev {
                    HostEvent::IncomingChat { sender, text } => PanelEvent::Chat { sender, text },
                    HostEvent::IncomingToast(t) => PanelEvent::Toast(t),
                    HostEvent::RemoteVoice(on) => PanelEvent::RemoteVoice(on),
                    HostEvent::Recording(on) => PanelEvent::Recording(on),
                    HostEvent::IncomingEnded => PanelEvent::Close,
                    _ => continue,
                };
                let _ = ptx.send(pe);
            }
        });
    }

    {
        let (relay, allow, label, srx) =
            (launch.relay_url.clone(), launch.allow_control, launch.local_label.clone(), stop_rx.clone());
        let ptx = ptx.clone();
        crate::host::runtime().spawn(async move {
            let res = crate::host::run_incoming_host_session(relay, allow, label, host_tx, srx, chat_rx).await;
            if let Err(e) = res {
                helper_log(&format!("session error: {e}"));
            }
            let _ = ptx.send(PanelEvent::Close);
            let flush = tokio::task::spawn_blocking(super::forward_telemetry);
            let _ = tokio::time::timeout(Duration::from_secs(2), flush).await;
            tokio::time::sleep(Duration::from_millis(400)).await;
            helper_log("session finished");
            std::process::exit(0);
        });
    }

    let (cfg, _) = crate::config::DesktopConfig::load();
    let dark = cfg.is_dark();
    application().with_assets(crate::os_icons::AppAssets).run(move |cx| {
        gpui_kit::init(cx);
        let _ = cx.text_system().add_fonts(vec![Cow::Borrowed(
            include_bytes!("../../../desktop/assets/fonts/Inter.ttf").as_slice(),
        ), Cow::Borrowed(crate::ui::MONO_FONT_BYTES)]);
        crate::apply_theme(
            cx,
            if dark { gpui_kit::component::ThemeMode::Dark } else { gpui_kit::component::ThemeMode::Light },
        );
        FloatingSessionPanel::open(
            FloatingPanelLaunch {
                caller_name: launch.caller_name.clone(),
                allow_control: launch.allow_control,
                connection_id: launch.connection_id.clone(),
                dark,
                logo: crate::load_brand_logo_image(include_bytes!("../../../../logos/agentdesk-icono.png")),
                stop_tx: stop_tx.clone(),
                stop_rx: stop_rx.clone(),
                chat_tx: chat_tx.clone(),
                incoming_rx: prx,
            },
            cx,
        );
    });
}
