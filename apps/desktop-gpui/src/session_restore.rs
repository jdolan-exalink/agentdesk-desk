//! Volver a abrir las sesiones al reiniciar el cliente (después de actualizar, de un cierre
//! inesperado o de reiniciar la PC). Cada ventana de pestañas anota lo que tiene abierto y el
//! total se guarda en `open_sessions.json`, al lado de la configuración. Cerrar una pestaña o
//! la ventana a propósito la saca de la lista; salir del programa (o actualizarlo) no.
//!
//! No se guardan contraseñas: al volver se usan las guardadas (cifradas) como en cualquier
//! conexión, y si no hay, la pestaña las pide.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Mutex;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SavedTab {
    /// Terminal SSH por el agente de AgentDesk (servidor Linux).
    Ssh {
        device_id: Uuid,
        user: String,
        persist_key: String,
        /// Usuario de AgentDesk que la abrió: a otro no se le reabre.
        #[serde(default)]
        owner: String,
    },
    /// SSH directo guardado (host:puerto, sin agente).
    DirectSsh {
        entry_id: Uuid,
        user: String,
        persist_key: String,
        #[serde(default)]
        owner: String,
    },
    /// RDP directo guardado (Escritorio remoto integrado, sin agente).
    DirectRdp { entry_id: Uuid },
    /// Escritorio remoto: equipo gestionado (`device_id`) o por ID de conexión.
    Remote {
        #[serde(default)]
        device_id: Option<Uuid>,
        #[serde(default)]
        connection_id: String,
        allow_control: bool,
    },
}

#[derive(Default)]
struct State {
    /// Pestañas de cada ventana (por id de su entidad).
    windows: HashMap<u64, Vec<SavedTab>>,
    /// Último contenido escrito (para no escribir si no cambió).
    written: Option<Vec<SavedTab>>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn path() -> std::path::PathBuf {
    crate::config::DesktopConfig::config_path().with_file_name("open_sessions.json")
}

/// Cuántas pestañas de sesión (escritorio remoto o SSH) hay abiertas ahora en todas las
/// ventanas. La instalación automática de actualizaciones espera a que sea 0.
pub fn open_tab_count() -> usize {
    STATE
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|st| st.windows.values().map(Vec::len).sum()))
        .unwrap_or(0)
}

/// Claves de las sesiones persistentes que ya tienen pestaña en este cliente.
pub fn open_persist_keys() -> std::collections::HashSet<String> {
    let g = STATE.lock().unwrap();
    g.iter()
        .flat_map(|st| st.windows.values().flatten())
        .filter_map(|t| match t {
            SavedTab::Ssh { persist_key, .. } | SavedTab::DirectSsh { persist_key, .. } => Some(persist_key),
            _ => None,
        })
        .flat_map(|k| k.split(',').map(str::to_string))
        .collect()
}

/// Lo que quedó abierto la última vez (y lo borra: se reabre una sola vez).
pub fn take() -> Vec<SavedTab> {
    let p = path();
    let list: Vec<SavedTab> = std::fs::read_to_string(&p)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    if !list.is_empty() {
        let _ = std::fs::write(&p, "[]");
    }
    list
}

/// Anota las pestañas de una ventana (`tabs` vacío = la ventana se cerró) y guarda el total
/// si cambió.
pub fn report(window: u64, tabs: Vec<SavedTab>) {
    let mut g = STATE.lock().unwrap();
    let st = g.get_or_insert_with(State::default);
    if tabs.is_empty() {
        if st.windows.remove(&window).is_none() {
            return;
        }
    } else if st.windows.get(&window) == Some(&tabs) {
        return;
    } else {
        st.windows.insert(window, tabs);
    }
    let mut keys: Vec<u64> = st.windows.keys().copied().collect();
    keys.sort_unstable();
    let mut all: Vec<SavedTab> = Vec::new();
    for k in keys {
        for t in &st.windows[&k] {
            if !all.contains(t) {
                all.push(t.clone());
            }
        }
    }
    if st.written.as_ref() == Some(&all) {
        return;
    }
    if let Ok(txt) = serde_json::to_string_pretty(&all) {
        if std::fs::write(path(), txt).is_ok() {
            st.written = Some(all);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_tab_roundtrip() {
        let v = vec![
            SavedTab::Ssh { device_id: Uuid::nil(), user: "root".into(), persist_key: "abc".into(), owner: "o".into() },
            SavedTab::Remote { device_id: None, connection_id: "123456789".into(), allow_control: true },
        ];
        let t = serde_json::to_string(&v).unwrap();
        assert!(t.contains("\"kind\":\"ssh\""));
        let back: Vec<SavedTab> = serde_json::from_str(&t).unwrap();
        assert_eq!(back, v);
        // Archivos de versiones anteriores: sin dueño.
        let old = r#"[{"kind":"ssh","device_id":"00000000-0000-0000-0000-000000000000","user":"root","persist_key":"a"}]"#;
        let back: Vec<SavedTab> = serde_json::from_str(old).unwrap();
        assert!(matches!(&back[0], SavedTab::Ssh { owner, .. } if owner.is_empty()));
    }
}

impl crate::Client {
    /// Reabre (una vez, cuando ya llegó la lista de equipos) las sesiones que estaban abiertas
    /// al cerrar el cliente. Las terminales SSH vuelven a su sesión de tmux, en el mismo lugar.
    pub fn restore_sessions(&mut self, cx: &mut gpui_kit::Context<Self>) {
        if self.sessions_restored || self.auth.is_none() {
            return;
        }
        self.sessions_restored = true;
        let list = take();
        if list.is_empty() {
            return;
        }
        let me = self.auth.as_ref().map(|a| a.user.id.to_string()).unwrap_or_default();
        let mut n = 0;
        self.restoring_sessions = true;
        for t in list {
            match t {
                // Entró otro usuario de AgentDesk en esta PC: esas terminales no son suyas. Siguen
                // abiertas en el servidor y su dueño vuelve a ellas al conectarse.
                SavedTab::Ssh { ref owner, .. } | SavedTab::DirectSsh { ref owner, .. } if !owner.is_empty() && *owner != me => {}
                SavedTab::Ssh { device_id, user, persist_key, .. } => {
                    if self.open_agent_ssh(device_id, user, Some(persist_key), cx) {
                        n += 1;
                    }
                }
                SavedTab::DirectSsh { entry_id, persist_key, .. } => {
                    if self.cfg.direct_ssh.iter().any(|e| e.id == entry_id) {
                        self.open_direct_ssh_with(entry_id, Some(persist_key), cx);
                        n += 1;
                    }
                }
                SavedTab::DirectRdp { entry_id } => {
                    if self.cfg.direct_rdp.iter().any(|e| e.id == entry_id) {
                        self.open_direct_rdp(entry_id, cx);
                        n += 1;
                    }
                }
                SavedTab::Remote { device_id, connection_id, allow_control } => {
                    let code = match device_id {
                        Some(id) => match self.devices.iter().find(|d| d.id == id) {
                            Some(d) => d.public_code.clone(),
                            None => continue,
                        },
                        None => connection_id,
                    };
                    if code.trim().is_empty() {
                        continue;
                    }
                    // Igual que conectarse por ID: usa la contraseña guardada o la pide.
                    self.initiate_connect_by_id_opts(code, allow_control, false, None, cx);
                    n += 1;
                }
            }
        }
        self.restoring_sessions = false;
        if n > 0 {
            self.server_status = if n == 1 {
                "Se reabrió la sesión que estaba abierta.".into()
            } else {
                format!("Se reabrieron las {n} sesiones que estaban abiertas.")
            };
            cx.notify();
        }
    }
}
