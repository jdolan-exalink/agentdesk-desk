# Parches de picky / sspi / winscard (cliente RDP integrado)

`ironrdp-connector` 0.12 usa `sspi` 0.23, `picky` 7.0.0-rc.26 y `winscard` 0.4, que fijan
`rsa = "=0.10.0-rc.18"` y `pkcs1 = "=0.8.0-rc.4"`. `russh` 0.65.2+ (la terminal SSH) pide
`rsa = "0.10"` estable, y Cargo no deja convivir las dos: resolvía bajando `russh` a 0.65.1
(sin los arreglos de seguridad de 0.65.2–0.65.4).

Estas copias son las de crates.io sin cambios, salvo:

- `Cargo.toml` de los tres: `rsa = "0.10"` y `pkcs1 = "0.8"` en vez de las versiones rc fijas.
- `picky/src/key/mod.rs` (`generate_rsa`): `key.primes()` pasa a `Vec<BoxedUint>`, que es lo
  que cambió entre rsa 0.10.0-rc.18 y 0.10.0.

Se pueden borrar (y sacar del `[patch.crates-io]` del Cargo.toml raíz) cuando IronRDP publique
versiones que acepten rsa 0.10 estable.

# Parche de ironrdp-connector 0.12.0 (licencias RDS)

Copia de crates.io con un solo cambio en `src/connection.rs` (marcado «AgentDesk»): al
principio de `ClientConnector::step`, un PDU que llega por el canal MCS de mensajes durante
el licenciamiento, el multitransporte (si no es un pedido de multitransporte), el
intercambio de capacidades o la finalización se contesta si es un Auto-Detect Request y si
no se ignora; la fase sigue esperando su PDU en el canal de E/S.

Sin esto, los Windows Server con licencias de Escritorio remoto (RDS) cortan la conexión
con `decode during SERVER_NEW_LICENSE/LicenseExchangeState::UpgradeLicense … LicenseHeader
… securityHeaderFlags: invalid security header flags`: mandan Auto-Detect Requests
(`SEC_AUTODETECT_REQ`) en medio del licenciamiento y IronRDP los leía como PDU de licencia.

Es el arreglo de IronRDP master (issue 1629, PR 2128, `step_message_channel_pdu`), todavía
sin publicar en crates.io. Se puede borrar (y sacar del `[patch.crates-io]`) cuando salga
una versión de `ironrdp-connector` que lo traiga.
