//! Como en TeamViewer, el equipo queda a nombre de la cuenta que inicia sesión en la app:
//! así aparece en «Mis Dispositivos» de esa cuenta y no en la de otros usuarios. La app,
//! con la sesión iniciada, se adueña de su propio equipo con `/clients/claim` (prueba: el
//! token del equipo). Si el equipo ya es de otra cuenta, no se toca.

use std::sync::Mutex;
use uuid::Uuid;

static CLAIMED: Mutex<Option<String>> = Mutex::new(None);

/// `local`: id y token del equipo cuando el host corre dentro de la app; sin eso (servicio
/// de Windows o del sistema) se le pide al servicio, que tiene el token.
pub fn maybe_claim(base_url: String, user_token: String, user_email: &str, local: Option<(Uuid, String)>, via_service: bool) {
    if user_token.trim().is_empty() || (local.is_none() && !via_service) {
        return;
    }
    let key = format!(
        "{base_url}|{}|{}",
        user_email.trim(),
        local.as_ref().map(|(d, _)| d.to_string()).unwrap_or_else(|| "servicio".into())
    )
    .to_ascii_lowercase();
    {
        let Ok(mut g) = CLAIMED.lock() else { return };
        if g.as_deref() == Some(key.as_str()) {
            return;
        }
        *g = Some(key);
    }
    std::thread::spawn(move || {
        let res: Result<String, String> = if via_service {
            crate::winsvc::pipe_call(&crate::winsvc::PipeRequest::ClaimOwner { user_token }).and_then(|st| match st.error {
                Some(e) => Err(e),
                None => Ok(format!("servicio: {}", st.message.unwrap_or_default())),
            })
        } else if let Some((did, tok)) = local {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| e.to_string())
                .and_then(|rt| rt.block_on(crate::host::claim_own_device(&base_url, did, &tok, &user_token)))
                .map(|owned| format!("owned={owned}"))
        } else {
            return;
        };
        let msg = match &res {
            Ok(m) => format!("claim own device: {m}"),
            Err(e) => format!("claim own device failed: {e}"),
        };
        // Si falló, que se pueda reintentar en el próximo refresco.
        if res.is_err() {
            if let Ok(mut g) = CLAIMED.lock() {
                *g = None;
            }
        }
        agentdesk_protocol::telemetry::tlog("host", msg);
    });
}
