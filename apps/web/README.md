# AgentDesk Web (PWA)

Cliente de AgentDesk que corre en el navegador y se instala como app. El servidor lo sirve
en `https://<servidor>/app/cliente/`.

- `core/`: núcleo en Rust que compila a WebAssembly. Usa los mismos crates que el PC y el
  teléfono (`agentdesk-identity` para Noise XX + prueba Ed25519 del equipo, y
  `agentdesk-protocol` para los mensajes), así el navegador habla exactamente el mismo
  protocolo. Tiene su propio `Cargo.lock` y está fuera del workspace principal.
- `www/`: la app (HTML, CSS, JS sin dependencias, service worker y manifest).
- `e2e/`: prueba de punta a punta con Chrome contra `core/examples/fake_host.rs`.

## Fase 0 (esta versión)

Conectar por ID + contraseña (con o sin aceptación en el equipo), ver la pantalla
(HybridTiles: JPEG decodificado por el navegador + LZ4 en WASM), mouse, rueda, teclado
(texto como Unicode, combinaciones como teclas VK), Ctrl+Alt+Supr, monitores, calidad,
pantalla completa con Keyboard Lock (Chrome/Edge) y escribir el portapapeles en el remoto.
Todo por el relay WSS del servidor, cifrado de punta a punta.

Desde la consola (`/app`), **Conectar** abre `/app/cliente/?device=<uuid>&name=<alias>` en una
ventana emergente propia (una por equipo). Conecta con la sesión de la cuenta y la contraseña
guardada en la cuenta; si no hay, la pide y ofrece guardarla. Con la PWA instalada, la ventana
no tiene barra de direcciones; como ventana emergente común, Chrome/Edge muestran una barra
mínima. Con sesión iniciada, el inicio de la PWA también lista "Mis equipos" (la libreta).
Usa la misma paleta y el mismo tema claro/oscuro que la consola.

Pendiente (ver el plan): H.264 por WebCodecs, audio, portapapeles bidireccional, libreta
con cuenta y MFA, archivos, SSH, RDP.

## Compilar

```bash
apps/web/build.sh            # deja la app en dist/web/
```

Requiere `rustup target add wasm32-unknown-unknown`; instala `wasm-bindgen-cli 0.2.100`
si falta. En Windows usar Git Bash. Si está `wasm-opt` (binaryen) achica el `.wasm`.

## Probar

```bash
(cd apps/web/core && cargo test)                    # handshake, identidad, tiles
node apps/web/e2e/smoke.mjs dist/web                # Chrome + equipo de prueba
node apps/web/e2e/touch.mjs dist/web                # celular: teclado, gestos, equipo bloqueado
node apps/web/e2e/install.mjs dist/web              # iPad y iPhone: agregar a la pantalla de inicio
cargo run --manifest-path apps/web/core/Cargo.toml --example fake_host -- dist/web 8787
# y abrir http://127.0.0.1:8787/app/cliente/ (cualquier ID; contraseña "mala" = rechazo)
```

`smoke.mjs` necesita el paquete `playwright` y Chrome (`CHROME=/ruta` para otro binario).

## Publicar

Copiar el contenido de `dist/web/` a `/opt/agentdesk/web/` en el servidor (o a la carpeta
de `AGENTDESK_WEB_CLIENT_DIR`). El servidor (0.3.18 o posterior) la sirve con CSP estricta;
no hace falta reiniciarlo. `dist/web/SHA256SUMS` lista los hashes de lo publicado.
