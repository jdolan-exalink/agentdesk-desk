//! Lista global de las sesiones abiertas (todas las ventanas de pestañas), para poder
//! saltar a una desde fuera de la ventana: miniaturas de la barra de tareas en Windows,
//! menú del Dock en macOS y menú de la bandeja en Linux.
//!
//! Cada ventana de pestañas publica sus pestañas en cada vuelta de su bucle; los menús del
//! sistema piden "enfocar" o "cerrar" una sesión y la ventana que la tiene lo atiende en su
//! próxima vuelta (nunca se toca la UI desde otro hilo).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

/// Una sesión abierta en alguna ventana.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Identificador estable de la sesión (no cambia al pasarla a otra ventana).
    pub key: u64,
    pub label: String,
    pub live: bool,
    pub ssh: bool,
    /// Es la pestaña visible de su ventana.
    pub active: bool,
}

/// Pedido desde un menú del sistema.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum Request {
    Focus(u64),
    /// Mostrar esa pestaña sin traer la ventana al frente (vista previa de la miniatura).
    Show(u64),
    Close(u64),
}

static WINDOWS: Mutex<BTreeMap<u64, Vec<Entry>>> = Mutex::new(BTreeMap::new());
static REQUESTS: Mutex<Vec<Request>> = Mutex::new(Vec::new());
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Publica las pestañas de la ventana `window` (sólo cuenta como cambio si difieren).
pub fn publish(window: u64, entries: Vec<Entry>) {
    let mut map = WINDOWS.lock().unwrap_or_else(|e| e.into_inner());
    if map.get(&window) == Some(&entries) {
        return;
    }
    if entries.is_empty() {
        map.remove(&window);
    } else {
        map.insert(window, entries);
    }
    GENERATION.fetch_add(1, Ordering::AcqRel);
}

/// La ventana se cerró.
pub fn remove(window: u64) {
    publish(window, Vec::new());
}

/// Sube cada vez que cambia la lista (para rearmar menús sólo cuando hace falta).
#[cfg_attr(windows, allow(dead_code))]
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

/// Todas las sesiones abiertas, en orden de ventana y de pestaña.
pub fn snapshot() -> Vec<Entry> {
    let map = WINDOWS.lock().unwrap_or_else(|e| e.into_inner());
    map.values().flatten().cloned().collect()
}

pub fn request(r: Request) {
    REQUESTS.lock().unwrap_or_else(|e| e.into_inner()).push(r);
}

/// Saca los pedidos dirigidos a alguna de estas sesiones (los demás quedan para su ventana).
pub fn take_for(keys: &[u64]) -> Vec<Request> {
    let mut q = REQUESTS.lock().unwrap_or_else(|e| e.into_inner());
    if q.is_empty() {
        return Vec::new();
    }
    let mut mine = Vec::new();
    q.retain(|r| {
        let k = match r {
            Request::Focus(k) | Request::Show(k) | Request::Close(k) => *k,
        };
        if keys.contains(&k) {
            mine.push(*r);
            false
        } else {
            true
        }
    });
    // Un pedido para una sesión que ya no existe en ninguna ventana se descarta.
    let alive: Vec<u64> = snapshot().iter().map(|e| e.key).collect();
    q.retain(|r| match r {
        Request::Focus(k) | Request::Show(k) | Request::Close(k) => alive.contains(k) || keys.contains(k),
    });
    mine
}

/// Texto para un menú: "● Nombre" si tiene imagen, "○ Nombre" si se está conectando.
#[cfg_attr(windows, allow(dead_code))]
pub fn menu_label(e: &Entry) -> String {
    let dot = if e.live { "●" } else { "○" };
    let kind = if e.ssh { " (SSH)" } else { "" };
    format!("{dot} {}{kind}", e.label)
}

// ─────────────────────────────── macOS: menú del Dock ───────────────────────────────
//
// Clic derecho en el ícono de AgentDesk en el Dock: además de las ventanas (que macOS ya
// lista solo), aparece cada sesión abierta para ir directo a ella. Los ítems del Dock son
// acciones de GPUI sin datos, así que hay una acción fija por posición.

#[cfg(target_os = "macos")]
pub mod dock {
    use super::*;
    use gpui_kit::{App, MenuItem};

    gpui_kit::actions!(
        agentdesk_sessions,
        [Session1, Session2, Session3, Session4, Session5, Session6, Session7, Session8, Session9, Session10, Session11, Session12]
    );

    /// Sesiones en el orden en que se armó el menú (posición → sesión).
    static SHOWN: Mutex<Vec<u64>> = Mutex::new(Vec::new());

    fn focus_nth(n: usize) {
        let key = SHOWN.lock().unwrap_or_else(|e| e.into_inner()).get(n).copied();
        if let Some(k) = key {
            request(Request::Focus(k));
        }
    }

    /// Registra las acciones (una vez, al arrancar).
    pub fn install(cx: &mut App) {
        cx.on_action(|_: &Session1, _| focus_nth(0));
        cx.on_action(|_: &Session2, _| focus_nth(1));
        cx.on_action(|_: &Session3, _| focus_nth(2));
        cx.on_action(|_: &Session4, _| focus_nth(3));
        cx.on_action(|_: &Session5, _| focus_nth(4));
        cx.on_action(|_: &Session6, _| focus_nth(5));
        cx.on_action(|_: &Session7, _| focus_nth(6));
        cx.on_action(|_: &Session8, _| focus_nth(7));
        cx.on_action(|_: &Session9, _| focus_nth(8));
        cx.on_action(|_: &Session10, _| focus_nth(9));
        cx.on_action(|_: &Session11, _| focus_nth(10));
        cx.on_action(|_: &Session12, _| focus_nth(11));
    }

    /// Rearma el menú del Dock con las sesiones abiertas.
    pub fn refresh(cx: &mut App) {
        let list = snapshot();
        let mut items = Vec::new();
        let mut shown = Vec::new();
        for (i, e) in list.iter().take(12).enumerate() {
            let name = menu_label(e);
            let item = match i {
                0 => MenuItem::action(name, Session1),
                1 => MenuItem::action(name, Session2),
                2 => MenuItem::action(name, Session3),
                3 => MenuItem::action(name, Session4),
                4 => MenuItem::action(name, Session5),
                5 => MenuItem::action(name, Session6),
                6 => MenuItem::action(name, Session7),
                7 => MenuItem::action(name, Session8),
                8 => MenuItem::action(name, Session9),
                9 => MenuItem::action(name, Session10),
                10 => MenuItem::action(name, Session11),
                _ => MenuItem::action(name, Session12),
            };
            items.push(item);
            shown.push(e.key);
        }
        *SHOWN.lock().unwrap_or_else(|e| e.into_inner()) = shown;
        cx.set_dock_menu(items);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(key: u64) -> Entry {
        Entry { key, label: format!("pc{key}"), live: true, ssh: false, active: false }
    }

    #[::core::prelude::v1::test]
    fn publish_and_route_requests() {
        let g0 = generation();
        publish(9001, vec![e(1), e(2)]);
        publish(9002, vec![e(3)]);
        assert!(generation() > g0);
        let g1 = generation();
        publish(9001, vec![e(1), e(2)]); // sin cambios
        assert_eq!(generation(), g1);
        assert!(snapshot().iter().any(|x| x.key == 3));

        request(Request::Focus(3));
        request(Request::Close(2));
        assert_eq!(take_for(&[1, 2]), vec![Request::Close(2)]);
        assert_eq!(take_for(&[3]), vec![Request::Focus(3)]);

        remove(9002);
        request(Request::Focus(3)); // ya no existe: se descarta
        assert!(take_for(&[1, 2]).is_empty());
        assert!(take_for(&[3]).is_empty());
        remove(9001);
    }
}
