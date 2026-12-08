# AgentDesk — escritorio (agentdesk-desk)

Clientes de escritorio de **AgentDesk**, la plataforma de soporte remoto
self-hosted escrita en Rust. Un solo código para **Windows, macOS y Linux**:
el cliente para técnicos, QuickSupport, el host de Windows y el agente para
servidores Linux, más los crates que comparten con el servidor. Los clientes
móviles (Android/iOS) van a vivir en un repositorio aparte.

El servidor de AgentDesk se desarrolla en un repositorio aparte.

## Qué hay acá

| Carpeta | Qué es |
|---|---|
| `apps/desktop-gpui` | Cliente AgentDesk (GPUI): libreta de equipos, sesiones remotas, archivos, chat, pizarra, SSH, RMM e IA. También es el instalador (`agentdesk-setup-*.exe`). |
| `apps/quicksupport` | QuickSupport: para quien recibe ayuda, se abre sin instalar y muestra ID y contraseña. |
| `apps/agent-host` | Host de Windows: servicio que deja el equipo accesible (captura, entrada, archivos). |
| `apps/agent-linux` | Agente para servidores Linux (`agentdesk-agent`, binario estático musl). |
| `apps/desktop` | Cliente anterior (egui); se conserva por sus recursos compartidos (fuentes). |
| `crates/protocol` | Mensajes entre cliente, host, agente y servidor. |
| `crates/identity` | Identidad de equipos (Noise) y firma de releases (`agentdesk-release-sign`). |
| `crates/transport` | Transporte: relay, P2P y Wake-on-LAN. |
| `crates/capture` | Captura de pantalla, códecs y entrada remota. |
| `crates/rmm` | Inventario y monitoreo del equipo. |
| `vendor/` | Parches de `gpui-pre-windows` y `tray-icon`. |

## Compilar

**Windows** — toolchain `stable-x86_64-pc-windows-gnu`:

```powershell
cargo build --release -p agentdesk-desktop-gpui -p agentdesk-host -p agentdesk-quicksupport
```

**Linux** — captura X11 y Wayland (portal + PipeWire), H.264 con ffmpeg, audio
con PulseAudio/PipeWire. Dependencias en Debian/Ubuntu:

```bash
sudo apt install -y build-essential cmake clang pkg-config \
  libx11-dev libxkbcommon-dev libxkbcommon-x11-dev libxcb1-dev libxrandr-dev \
  libxfixes-dev libxtst-dev libxdamage-dev libwayland-dev libvulkan-dev \
  libfontconfig1-dev libpipewire-0.3-dev libpulse-dev libavcodec-dev libavutil-dev \
  libcups2-dev libssl-dev
cargo build --release -p agentdesk-desktop-gpui -p agentdesk-agent
```

En Arch/CachyOS: `pacman -S --needed cmake clang pkgconf wayland libxkbcommon
libx11 libxcb libxrandr libxfixes libxtst libxdamage pipewire libpulse ffmpeg
vulkan-icd-loader fontconfig cups`. El cliente se instala como servicio
systemd con `agentdesk-desktop-gpui --install` (o desde Ajustes, vía Polkit).

**macOS** (en desarrollo) — ScreenCaptureKit y VideoToolbox; necesita las
Command Line Tools de Xcode. Paquete: `installers/macos/build-macos-release.sh`.

Desde Windows, PowerShell 7.4 o posterior compila y publica el cliente para
Windows x64, macOS Apple Silicon y Linux x64 con un solo comando. Lee la versión
de `Cargo.toml` y las notas de `CHANGELOG.md`.

```powershell
pwsh -File installers/release/publish-release.ps1 -Channel stable
pwsh -File installers/release/publish-release.ps1 -Channel beta -BetaN 2
```

Usa el Mac de Jarvis y CachyOS por SSH, y publica en el servidor de AgentDesk.
Podés cambiar los destinos con `-MacHost`, `-LinuxHost` y `-Server`.
CachyOS necesita Docker o Podman. Si Docker requiere privilegios, el comando
abre una terminal SSH para que ingreses la contraseña de `sudo` en CachyOS.
La firma usa la clave de publicación de AgentDesk de esta cuenta de Windows.
Con `-ArtifactsOnly` podés generar y revisar los paquetes sin publicarlos.
`installers\release\make-release.ps1` sigue disponible para empaquetar
artefactos ya compilados.

Los exes de Windows también se compilan en GitHub Actions
(`.github/workflows/build-windows.yml`) en cada tag `v*`, para firmarlos con
SignPath. Linux (cliente y agente) y macOS se compilan en
`.github/workflows/build-unix.yml`.

## Versiones

El cliente y el servidor se versionan por separado desde la 0.2.7. Las notas de
cada versión del cliente están en [CHANGELOG.md](CHANGELOG.md) y en las
[releases](https://github.com/jdolan-exalink/agentdesk-desk/releases).

## Firma de código y privacidad

Los exes de Windows se firman con SignPath: ver la
[Code signing policy](CODE_SIGNING_POLICY.md) (política de firma de código).
Free code signing provided by [SignPath.io](https://about.signpath.io),
certificate by [SignPath Foundation](https://signpath.org).

Qué datos envía AgentDesk y a dónde: [política de privacidad](PRIVACY.md).

## Licencia

MIT o Apache-2.0, a elección: [LICENSE-MIT](LICENSE-MIT), [LICENSE-APACHE](LICENSE-APACHE).
