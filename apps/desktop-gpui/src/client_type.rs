//! Tipo de cliente de cada fila de la libreta (AgentDesk, QuickSupport, agente Linux,
//! SSH directo o RDP directo), con su icono y color, para la columna «Tipo» y el menú
//! del botón derecho.

use crate::theme::Palette;
use crate::ui::tip;
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClientType {
    /// Cliente AgentDesk instalado (escritorio, con agente).
    AgentDesk,
    /// AgentDesk QuickSupport (soporte puntual, sin instalar).
    QuickSupport,
    /// Agente de servidor Linux (instalado con `curl | sudo sh`).
    LinuxAgent,
    /// Conexión SSH directa guardada en esta PC (sin agente).
    Ssh,
    /// Escritorio remoto de Windows guardado en esta PC (sin agente).
    Rdp,
}

impl ClientType {
    /// Tipo de un equipo registrado en el servidor.
    pub fn of_device(d: &agentdesk_protocol::DeviceDto) -> Self {
        Self::from_kinds(&d.kind, "")
    }

    pub fn from_kinds(kind: &str, client_kind: &str) -> Self {
        if client_kind.eq_ignore_ascii_case("quicksupport") || kind.eq_ignore_ascii_case("quicksupport") {
            Self::QuickSupport
        } else if kind.eq_ignore_ascii_case("server") {
            Self::LinuxAgent
        } else {
            Self::AgentDesk
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::AgentDesk => "AgentDesk",
            Self::QuickSupport => "QuickSupport",
            Self::LinuxAgent => "Agente Linux",
            Self::Ssh => "SSH directo",
            Self::Rdp => "RDP directo",
        }
    }

    /// Qué es, en una línea (tooltip).
    pub fn hint(self) -> &'static str {
        match self {
            Self::AgentDesk => "Cliente AgentDesk instalado: control remoto, archivos, terminal y monitoreo",
            Self::QuickSupport => "QuickSupport: soporte puntual, sin instalar (se borra a los 7 días sin conexión)",
            Self::LinuxAgent => "Servidor Linux con el agente de AgentDesk: terminal, archivos y servicios",
            Self::Ssh => "Servidor sin agente, por SSH directo (guardado solo en esta PC)",
            Self::Rdp => "Windows sin agente, por Escritorio remoto (guardado solo en esta PC)",
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Self::AgentDesk => IconName::MonitorCheck,
            Self::QuickSupport => IconName::LifeBuoy,
            Self::LinuxAgent => IconName::Server,
            Self::Ssh => IconName::SquareTerminal,
            Self::Rdp => IconName::AppWindow,
        }
    }

    pub fn color(self, p: Palette) -> u32 {
        match self {
            Self::AgentDesk => p.accent,
            Self::QuickSupport => 0xF59E0B,
            Self::LinuxAgent => 0x14B8A6,
            Self::Ssh => 0xA855F7,
            Self::Rdp => crate::direct_rdp::RDP_COLOR,
        }
    }

    /// Las conexiones directas viven en esta PC; el resto, en el servidor.
    pub fn is_direct(self) -> bool {
        matches!(self, Self::Ssh | Self::Rdp)
    }
}

/// El servidor manda aparte el programa que registró cada equipo (`client_kind`, que no
/// está en `DeviceDto` para no atar servidor y cliente a la misma versión del protocolo).
/// Un QuickSupport queda con `kind = "quicksupport"`, que el resto de la app trata como
/// un escritorio más (solo distingue `"server"`).
pub fn quicksupport_kind(mut v: serde_json::Value) -> serde_json::Value {
    let qs = v.get("client_kind").and_then(|c| c.as_str()).is_some_and(|c| c.eq_ignore_ascii_case("quicksupport"));
    if let Some(obj) = v.as_object_mut() {
        let server = obj.get("kind").and_then(|k| k.as_str()) == Some("server");
        if qs && !server {
            obj.insert("kind".into(), "quicksupport".into());
        }
    }
    v
}

/// Lista de `/api/v1/devices` → equipos, marcando los QuickSupport. Una fila que no se
/// entiende se saltea en vez de perder la lista entera.
pub fn parse_device_list(list: Vec<serde_json::Value>) -> Vec<agentdesk_protocol::DeviceDto> {
    list.into_iter().filter_map(|v| serde_json::from_value(quicksupport_kind(v)).ok()).collect()
}

/// Chip del tipo de cliente: icono de color y, si `with_label`, el nombre. Siempre con
/// tooltip, así en la vista angosta (solo icono) igual se sabe qué es.
pub fn type_chip(id: impl Into<ElementId>, t: ClientType, with_label: bool, p: Palette) -> Stateful<Div> {
    let col = t.color(p);
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(5.))
        .h(px(20.))
        .px(px(if with_label { 7. } else { 4. }))
        .rounded(px(6.))
        .bg(rgba((col << 8) | 0x1F))
        .text_color(rgb(col))
        .child(Icon::new(t.icon()).size(px(12.)))
        .when(with_label, |d| {
            d.child(div().text_size(px(11.)).font_medium().whitespace_nowrap().child(t.label()))
        })
        .tooltip(tip(format!("{} · {}", t.label(), t.hint())))
}

#[cfg(test)]
mod tests {
    use super::ClientType;

    #[test]
    fn kinds_map_to_types() {
        assert_eq!(ClientType::from_kinds("desktop", "desktop"), ClientType::AgentDesk);
        assert_eq!(ClientType::from_kinds("host", ""), ClientType::AgentDesk);
        assert_eq!(ClientType::from_kinds("desktop", "quicksupport"), ClientType::QuickSupport);
        assert_eq!(ClientType::from_kinds("quicksupport", ""), ClientType::QuickSupport);
        assert_eq!(ClientType::from_kinds("server", ""), ClientType::LinuxAgent);
    }

    #[test]
    fn quicksupport_rows_get_their_kind() {
        let v = serde_json::json!({"kind": "desktop", "client_kind": "quicksupport"});
        assert_eq!(super::quicksupport_kind(v)["kind"], "quicksupport");
        let v = serde_json::json!({"kind": "desktop", "client_kind": "desktop"});
        assert_eq!(super::quicksupport_kind(v)["kind"], "desktop");
        // Servidores viejos no mandan client_kind.
        let v = serde_json::json!({"kind": "server"});
        assert_eq!(super::quicksupport_kind(v)["kind"], "server");
    }
}
