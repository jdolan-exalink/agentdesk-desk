//! Entrar a Windows con el usuario y la contraseña guardados en la cuenta del técnico.
//!
//! Todo viaja como `SessionAction` con JSON en `target_user` (igual que invertir la conexión),
//! así un par viejo lo ignora. El equipo remoto es el que decide si está en la pantalla de
//! bloqueo o de inicio de sesión y el que escribe: los datos nunca se teclean en el escritorio.

use serde::{Deserialize, Serialize};

/// Visor → host al empezar: avisame cuando Windows esté pidiendo usuario o contraseña.
pub const WINLOGON_HELLO_ACTION: &str = "winlogon-hello";
/// Host → visor: [`LogonState`]. Solo a quien saludó, y cada vez que cambia.
pub const WINLOGON_STATE_ACTION: &str = "winlogon-state";
/// Visor → host: [`LogonCredentials`]. Solo cuando el técnico toca el botón.
pub const WINLOGON_SIGNIN_ACTION: &str = "winlogon-signin";
/// Host → visor: [`LogonResult`].
pub const WINLOGON_RESULT_ACTION: &str = "winlogon-result";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogonScreen {
    /// Hay una sesión abierta (o no es Windows): no hay dónde entrar.
    #[default]
    Desktop,
    /// Sesión bloqueada: Windows espera la contraseña de quien la abrió.
    Locked,
    /// Nadie inició sesión todavía.
    SignIn,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LogonState {
    pub screen: LogonScreen,
    /// Usuario que muestra la pantalla (`DOMINIO\usuario`); vacío si no se sabe.
    #[serde(default)]
    pub user: String,
    /// Por directiva, Windows no muestra el último usuario: hay que escribir los dos campos.
    #[serde(default)]
    pub asks_user: bool,
    /// AgentDesk puede escribir ahí (corre como servicio de Windows).
    #[serde(default)]
    pub can_type: bool,
}

/// Sin `Debug` a propósito: la contraseña no tiene que poder terminar en un log.
#[derive(Clone, Serialize, Deserialize)]
pub struct LogonCredentials {
    pub username: String,
    pub password: String,
    /// El técnico ya vio que la pantalla muestra a otro usuario y quiere seguir igual.
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogonOutcome {
    /// Windows abrió la sesión.
    Ok,
    /// La pantalla muestra a otro usuario; no se escribió nada.
    OtherUser,
    /// El equipo ya no está en la pantalla de inicio de sesión; no se escribió nada.
    NotLogon,
    /// AgentDesk no corre como servicio o la sesión es solo para ver; no se escribió nada.
    NotAllowed,
    /// Windows pide Ctrl+Alt+Supr y no se le pudo mandar; no se escribió nada.
    NoSecureAttention,
    /// Ya hay un intento en curso.
    Busy,
    /// Se escribió, pero Windows sigue pidiendo la contraseña.
    Rejected,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogonResult {
    pub outcome: LogonOutcome,
    /// Con [`LogonOutcome::OtherUser`], el usuario que muestra la pantalla.
    #[serde(default)]
    pub user: String,
}

/// Qué escribir en la pantalla de Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogonPlan {
    PasswordOnly,
    UserAndPassword,
}

/// Decide qué escribir, o por qué no se escribe nada.
pub fn plan_logon(state: &LogonState, username: &str, force: bool) -> Result<LogonPlan, LogonOutcome> {
    if state.screen == LogonScreen::Desktop {
        return Err(LogonOutcome::NotLogon);
    }
    if !state.can_type {
        return Err(LogonOutcome::NotAllowed);
    }
    if state.asks_user {
        return Ok(LogonPlan::UserAndPassword);
    }
    // Sin saber a quién muestra la pantalla no se arriesga un intento contra otra cuenta.
    if force || same_windows_user(username, &state.user) {
        Ok(LogonPlan::PasswordOnly)
    } else {
        Err(LogonOutcome::OtherUser)
    }
}

/// `DOMINIO\usuario`, `usuario@dominio` y `usuario` como (dominio NetBIOS si lo dice, usuario).
fn split_user(u: &str) -> (Option<&str>, &str) {
    let u = u.trim();
    if let Some((domain, name)) = u.split_once('\\') {
        return ((!domain.is_empty() && domain != ".").then_some(domain), name);
    }
    (None, u.split_once('@').map_or(u, |(name, _)| name))
}

/// ¿Son la misma cuenta? Sin dominio de un lado alcanza con el nombre.
pub fn same_windows_user(a: &str, b: &str) -> bool {
    let ((da, ua), (db, ub)) = (split_user(a), split_user(b));
    if ua.is_empty() || ua.to_lowercase() != ub.to_lowercase() {
        return false;
    }
    match (da, db) {
        (Some(x), Some(y)) => x.to_lowercase() == y.to_lowercase(),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(screen: LogonScreen, user: &str) -> LogonState {
        LogonState { screen, user: user.into(), asks_user: false, can_type: true }
    }

    #[test]
    fn mismos_usuarios() {
        assert!(same_windows_user("Administrador", "SRV01\\administrador"));
        assert!(same_windows_user("EMPRESA\\juan", "empresa\\Juan"));
        assert!(same_windows_user("juan@empresa.local", "EMPRESA\\juan"));
        assert!(same_windows_user(".\\juan", "SRV01\\juan"));
        assert!(!same_windows_user("EMPRESA\\juan", "SRV01\\juan"));
        assert!(!same_windows_user("juan", "SRV01\\vero"));
        assert!(!same_windows_user("", ""));
    }

    #[test]
    fn nunca_escribe_en_el_escritorio() {
        let mut s = st(LogonScreen::Desktop, "SRV01\\juan");
        assert_eq!(plan_logon(&s, "juan", true), Err(LogonOutcome::NotLogon));
        s.asks_user = true;
        assert_eq!(plan_logon(&s, "juan", true), Err(LogonOutcome::NotLogon));
    }

    #[test]
    fn plan_segun_la_pantalla() {
        let mut s = st(LogonScreen::Locked, "SRV01\\juan");
        assert_eq!(plan_logon(&s, "juan", false), Ok(LogonPlan::PasswordOnly));
        assert_eq!(plan_logon(&s, "vero", false), Err(LogonOutcome::OtherUser));
        assert_eq!(plan_logon(&s, "vero", true), Ok(LogonPlan::PasswordOnly));
        s.asks_user = true;
        assert_eq!(plan_logon(&s, "vero", false), Ok(LogonPlan::UserAndPassword));
        s.can_type = false;
        assert_eq!(plan_logon(&s, "juan", true), Err(LogonOutcome::NotAllowed));
        assert_eq!(plan_logon(&st(LogonScreen::SignIn, ""), "juan", false), Err(LogonOutcome::OtherUser));
    }

    #[test]
    fn json_estable_para_web_y_android() {
        let s = serde_json::to_string(&st(LogonScreen::SignIn, "A\\b")).unwrap();
        assert_eq!(s, r#"{"screen":"sign_in","user":"A\\b","asks_user":false,"can_type":true}"#);
        let r = serde_json::to_string(&LogonResult { outcome: LogonOutcome::OtherUser, user: "x".into() }).unwrap();
        assert_eq!(r, r#"{"outcome":"other_user","user":"x"}"#);
        let c: LogonCredentials = serde_json::from_str(r#"{"username":"a","password":"b"}"#).unwrap();
        assert!(!c.force);
    }
}
