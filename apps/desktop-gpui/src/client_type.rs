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
        Self::from_kinds(&d.kind, &d.client_kind)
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
}
