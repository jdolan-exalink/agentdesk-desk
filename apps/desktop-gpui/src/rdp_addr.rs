//! Direcciones y usuarios de las conexiones RDP directas.

/// `DOMINIO\usuario` → (Some(DOMINIO), usuario). `usuario@dominio` queda entero (UPN).
pub fn split_domain(user: &str) -> (Option<&str>, &str) {
    match user.split_once('\\') {
        Some((d, u)) if !d.is_empty() && !u.is_empty() => (Some(d), u),
        _ => (None, user),
    }
}

/// Host para una dirección `host:puerto` (IPv6 entre corchetes).
fn host_for_addr(host: &str) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_string()
    }
}

/// `host` o `host:puerto` para mostrar (el puerto solo si no es 3389).
pub fn address(host: &str, port: u16) -> String {
    if port == 3389 {
        host_for_addr(host)
    } else {
        format!("{}:{port}", host_for_addr(host))
    }
}

/// Usuario válido para RDP: `usuario`, `DOMINIO\usuario` o `usuario@dominio` (con espacios
/// adentro, como «Juan Perez»), sin caracteres de control.
pub fn valid_rdp_user(user: &str) -> bool {
    !user.is_empty()
        && user.len() <= 104
        && user.matches('\\').count() <= 1
        && user.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | '@' | '\\' | '$' | ' '))
        && !user.starts_with(' ')
        && !user.ends_with(' ')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domain_split() {
        assert_eq!(split_domain("EMPRESA\\juan"), (Some("EMPRESA"), "juan"));
        assert_eq!(split_domain("juan@empresa.local"), (None, "juan@empresa.local"));
        assert_eq!(split_domain("juan"), (None, "juan"));
    }

    #[test]
    fn addresses() {
        assert_eq!(address("10.0.0.5", 3389), "10.0.0.5");
        assert_eq!(address("10.0.0.5", 3390), "10.0.0.5:3390");
        assert_eq!(address("fe80::1", 3390), "[fe80::1]:3390");
    }

    #[test]
    fn users() {
        assert!(valid_rdp_user("EMPRESA\\juan.perez"));
        assert!(valid_rdp_user("juan@empresa.local"));
        assert!(valid_rdp_user("Juan Perez"));
        assert!(!valid_rdp_user("a\\b\\c"));
        assert!(!valid_rdp_user("juan\nx"));
        assert!(!valid_rdp_user(""));
    }
}
