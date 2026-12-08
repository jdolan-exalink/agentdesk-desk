//! Bandeja del sistema en Linux mediante StatusNotifierItem (`ksni` / D-Bus puro, sin GTK3).

use ksni::blocking::TrayMethods;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    Show,
    Quit,
}

struct AgentDeskTray {
    icon_pixmap: Vec<ksni::Icon>,
    tx: Sender<TrayCommand>,
    allow_quit: Arc<AtomicBool>,
}

impl ksni::Tray for AgentDeskTray {
    fn id(&self) -> String {
        "agentdesk".into()
    }

    fn title(&self) -> String {
        "AgentDesk — Cliente remoto".into()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        self.icon_pixmap.clone()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: "AgentDesk".into(),
            description: "Cliente de escritorio remoto".into(),
            ..Default::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        let _ = self.tx.send(TrayCommand::Show);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::*;
        // Sesiones abiertas: un clic lleva directo a esa máquina.
        let sessions = crate::session_switcher::snapshot();
        let mut items: Vec<ksni::MenuItem<Self>> = Vec::new();
        for e in &sessions {
            let key = e.key;
            items.push(
                StandardItem {
                    label: crate::session_switcher::menu_label(e),
                    activate: Box::new(move |_: &mut Self| {
                        crate::session_switcher::request(crate::session_switcher::Request::Focus(key));
                    }),
                    ..Default::default()
                }
                .into(),
            );
        }
        if !items.is_empty() {
            items.push(MenuItem::Separator);
        }
        items.extend(vec![
            StandardItem {
                label: "Abrir AgentDesk".into(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.tx.send(TrayCommand::Show);
                }),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Salir completamente".into(),
                activate: Box::new(|this: &mut Self| {
                    this.allow_quit.store(true, Ordering::Relaxed);
                    let _ = this.tx.send(TrayCommand::Quit);
                }),
                ..Default::default()
            }
            .into(),
        ]);
        items
    }
}

fn rgba_to_argb_icon(mut rgba: Vec<u8>, width: i32, height: i32) -> ksni::Icon {
    // StatusNotifierItem espera ARGB32 en big-endian (bytes [A, R, G, B]).
    for px in rgba.chunks_exact_mut(4) {
        px.rotate_right(1);
    }
    ksni::Icon {
        width,
        height,
        data: rgba,
    }
}

pub fn spawn_linux_tray(
    rgba_32x32: Vec<u8>,
    tx: Sender<TrayCommand>,
    ready: Arc<AtomicBool>,
    allow_quit: Arc<AtomicBool>,
) {
    std::thread::spawn(move || {
        let tray = AgentDeskTray {
            icon_pixmap: vec![rgba_to_argb_icon(rgba_32x32, 32, 32)],
            tx,
            allow_quit,
        };
        match tray.assume_sni_available(true).spawn() {
            Ok(handle) => {
                ready.store(true, Ordering::Relaxed);
                crate::startup_log("tray: StatusNotifierItem registered");
                // Mantener vivo el handle durante la vida del proceso y rearmar el menú
                // cuando cambian las sesiones abiertas.
                let mut gen = crate::session_switcher::generation();
                loop {
                    if handle.is_closed() {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_secs(1));
                    let now = crate::session_switcher::generation();
                    if now != gen {
                        gen = now;
                        let _ = handle.update(|_| {});
                    }
                }
            }
            Err(e) => {
                crate::startup_log(&format!("tray: StatusNotifierItem unavailable: {e}"));
            }
        }
    });
}
