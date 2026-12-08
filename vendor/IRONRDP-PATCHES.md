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
