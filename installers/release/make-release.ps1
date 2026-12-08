# Arma un release del CLIENTE de AgentDesk en target\release-X.Y.Z:
#   exes versionados (cliente, instalador, host, QuickSupport) + agente Linux
#   + manifiesto firmado del actualizador
#   + deploy.ps1 / deploy-remote.sh que los publican en el servidor 192.168.99.8.
#
# El servidor se versiona y se publica aparte (repo privado agentdesk-server,
# carpeta D:\DEVs\AgentDesk-Server). Publicar el cliente no reinicia el servidor.
#
# Uso (desde la raíz del repo, con la versión ya subida en Cargo.toml y su
# sección en CHANGELOG.md):
#   powershell -ExecutionPolicy Bypass -File installers\release\make-release.ps1
#   powershell -ExecutionPolicy Bypass -File installers\release\make-release.ps1 -SkipLinux
#   powershell -ExecutionPolicy Bypass -File installers\release\make-release.ps1 -Beta -BetaN 2
#
# Versiones beta: con -Beta se compila como X.Y.Z-beta.N (N = -BetaN, 1 por defecto)
# cambiando la versión de Cargo.toml solo durante el build (después se restaura). El
# CHANGELOG necesita la sección «## X.Y.Z-beta.N» (o, si no está, se usa la de X.Y.Z).
# Para macOS y Linux, en sus máquinas, antes de compilar:
#   sed -i.bak -E '0,/^version = /s/^version = "([0-9.]+)"/version = "\1-beta.N"/' Cargo.toml
# y al terminar: git checkout Cargo.toml Cargo.lock
# Una beta «-beta.N» pasa a estable publicando X.Y.Z (sin -Beta) desde el mismo commit.
#
# Con -Beta la versión se publica en el canal beta: solo la reciben los equipos (o
# grupos) marcados en beta y los clientes con «Recibir versiones beta». La estable y la
# página de descargas no cambian. Cuando la beta anda bien, el administrador de la
# instancia la promueve a estable desde Ajustes › Versiones (o la retira).
#
# La firma usa la clave de %LOCALAPPDATA%\AgentDesk\release-signing.key (DPAPI de
# este usuario de Windows). Sin esa clave los clientes no aceptan la actualización.
param(
    [switch]$SkipBuild,
    [switch]$SkipLinux,
    [switch]$Beta,
    [int]$BetaN = 1,
    [string]$Server = 'root@192.168.99.8',
    [string]$OutputRoot
)
$ErrorActionPreference = 'Stop'
$Root = (Resolve-Path "$PSScriptRoot\..\..").Path
Set-Location $Root

$V = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
if (-not $V) { throw 'No encontré la versión en Cargo.toml' }
$Core = $V.Split('-')[0]
$CargoBackup = $null
if ($Beta -and $V -notmatch '-') {
    # La beta lleva su propio número (X.Y.Z-beta.N): se compila con esa versión y después
    # Cargo.toml / Cargo.lock vuelven a quedar como estaban.
    $V = "$Core-beta.$BetaN"
    $CargoBackup = @{ toml = [IO.File]::ReadAllText("$Root\Cargo.toml"); lock = [IO.File]::ReadAllText("$Root\Cargo.lock") }
    $patched = [regex]::Replace($CargoBackup.toml, '(?m)^version\s*=\s*"[^"]+"', "version = `"$V`"", 1)
    [IO.File]::WriteAllText("$Root\Cargo.toml", $patched)
}
if (-not $Beta -and $V -match '-') { throw "La versión $V es una beta: publicala con -Beta (o sacale el sufijo para la estable)." }
if (-not (Select-String -Path CHANGELOG.md -Pattern "^## ($([regex]::Escape($V))|$([regex]::Escape($Core)))\b" -Quiet)) {
    throw "CHANGELOG.md no tiene sección '## $V'. Escribila antes de publicar."
}
function Restore-Cargo {
    if ($script:CargoBackup) {
        [IO.File]::WriteAllText("$Root\Cargo.toml", $script:CargoBackup.toml)
        [IO.File]::WriteAllText("$Root\Cargo.lock", $script:CargoBackup.lock)
        $script:CargoBackup = $null
    }
}
if (-not $OutputRoot) { $OutputRoot = Join-Path $Root 'target' }
$Out = Join-Path $OutputRoot "release-$V"
New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path -LiteralPath $Out).Path
$Chan = if ($Beta) { 'beta' } else { 'estable' }
Write-Host "== AgentDesk cliente $V ($Chan) -> $Out"

if (-not $SkipBuild) {
    try {
        cargo build --release -p agentdesk-desktop-gpui -p agentdesk-host -p agentdesk-quicksupport -p agentdesk-identity --bin agentdesk-desktop-gpui --bin agentdesk-host --bin agentdesk-quicksupport --bin agentdesk-release-sign
        if ($LASTEXITCODE -ne 0) { throw 'cargo build falló' }
    } catch {
        Restore-Cargo
        throw
    }
}
Copy-Item target\release\agentdesk-desktop-gpui.exe "$Out\agentdesk-desktop-v$V-x64.exe" -Force
# Instalador: el mismo exe; con "setup" en el nombre abre el asistente de instalación.
Copy-Item target\release\agentdesk-desktop-gpui.exe "$Out\agentdesk-setup-v$V-x64.exe" -Force
Copy-Item target\release\agentdesk-host.exe "$Out\agentdesk-host-v$V-x64.exe" -Force
Copy-Item target\release\agentdesk-quicksupport.exe "$Out\agentdesk-quicksupport-v$V-x64.exe" -Force

if (-not $SkipLinux) {
    $env:MSYS_NO_PATHCONV = '1'
    # Agente para servidores Linux: binario estático (musl) para cualquier distro x86_64.
    docker run --rm -v "${Root}:/src" -v "${Out}:/out" -v agentdesk-cargo-cache:/usr/local/cargo/registry -v agentdesk-linux-target:/target -e CARGO_TARGET_DIR=/target -w /src rust:1-bookworm sh -c "apt-get update -qq >/dev/null && apt-get install -y -qq musl-tools >/dev/null && rustup target add x86_64-unknown-linux-musl >/dev/null 2>&1 && cargo build --release --target x86_64-unknown-linux-musl -p agentdesk-agent && cp /target/x86_64-unknown-linux-musl/release/agentdesk-agent /out/agentdesk-agent-v$V-linux-x64"
    $linuxExit = $LASTEXITCODE
    Restore-Cargo
    if ($linuxExit -ne 0) { throw 'build del agente Linux falló' }
}
Restore-Cargo

# Manifiesto firmado del actualizador del cliente.
& target\release\agentdesk-release-sign.exe sign --exe "$Out\agentdesk-desktop-v$V-x64.exe" --version $V --changelog CHANGELOG.md --out "$Out\agentdesk-desktop-update.json"
if ($LASTEXITCODE -ne 0) { throw 'firma del manifiesto falló' }

# macOS y Linux: los dmg/AppImage se compilan en sus máquinas y se dejan en
# target\release-V-unix (AgentDesk-vV-arm64.dmg, AgentDesk-QuickSupport-vV-arm64.dmg,
# agentdesk-V-x86_64.AppImage). Si están, se firman sus manifiestos y se publican juntos.
$Unix = Join-Path $OutputRoot "release-$V-unix"
$unixFiles = @()
$unixSigned = @(
    @{ File = "AgentDesk-v$V-arm64.dmg"; Product = 'desktop-macos-arm64' },
    @{ File = "agentdesk-$V-x86_64.AppImage"; Product = 'desktop-linux-x64' }
)
foreach ($u in $unixSigned) {
    $src = Join-Path $Unix $u.File
    if (-not (Test-Path $src)) { Write-Host "(sin $($u.File): no se publica la actualización de $($u.Product))"; continue }
    Copy-Item $src "$Out\$($u.File)" -Force
    & target\release\agentdesk-release-sign.exe sign --exe "$Out\$($u.File)" --product $u.Product --version $V --changelog CHANGELOG.md --out "$Out\agentdesk-$($u.Product)-update.json"
    if ($LASTEXITCODE -ne 0) { throw "firma del manifiesto de $($u.Product) falló" }
    $unixFiles += $u.File, "agentdesk-$($u.Product)-update.json"
}
$qsMac = "AgentDesk-QuickSupport-v$V-arm64.dmg"
if (Test-Path (Join-Path $Unix $qsMac)) { Copy-Item (Join-Path $Unix $qsMac) "$Out\$qsMac" -Force; $unixFiles += $qsMac }

# Índice firmado de descargas (solo la estable: es lo que muestra la página de descargas).
$sums = @()
if (-not $Beta) {
    & target\release\agentdesk-release-sign.exe sums --dir $Out --version $V --out "$Out\SHA256SUMS.json"
    if ($LASTEXITCODE -ne 0) { throw 'firma del índice de descargas falló' }
    $sums = @('SHA256SUMS.json')
}
$unixFiles += $sums

$agent = if (Test-Path "$Out\agentdesk-agent-v$V-linux-x64") { "`"`$D\agentdesk-agent-v$V-linux-x64`" " } else { '' }
$agent += ($unixFiles | ForEach-Object { "`"`$D\$_`" " }) -join ''
$deploy = @"
# AgentDesk cliente ${V}: sube exes + agente + manifiesto a $Server y los publica (con respaldo).
`$ErrorActionPreference = 'Stop'
`$PSNativeCommandUseErrorActionPreference = `$true
`$R = '$Server'
`$D = '$Out'
ssh.exe -o BatchMode=yes `$R 'mkdir -p /root/agentdesk-client-$V-staging'
if (`$LASTEXITCODE -ne 0) { throw 'No se pudo preparar el directorio remoto.' }
scp.exe -q -o BatchMode=yes "`$D\agentdesk-desktop-v$V-x64.exe" "`$D\agentdesk-host-v$V-x64.exe" "`$D\agentdesk-quicksupport-v$V-x64.exe" "`$D\agentdesk-setup-v$V-x64.exe" "`$D\agentdesk-desktop-update.json" $agent"`$D\deploy-remote.sh" "`${R}:/root/agentdesk-client-$V-staging/"
if (`$LASTEXITCODE -ne 0) { throw 'No se pudieron subir los paquetes.' }
ssh.exe -o BatchMode=yes `$R "sed -i 's/\r`$//' /root/agentdesk-client-$V-staging/deploy-remote.sh && bash /root/agentdesk-client-$V-staging/deploy-remote.sh"
if (`$LASTEXITCODE -ne 0) { throw 'El despliegue remoto falló.' }
"@
Set-Content -Path "$Out\deploy.ps1" -Value $deploy -Encoding UTF8

$remote = @'
#!/usr/bin/env bash
# AgentDesk cliente __V__ deploy (corre en el servidor). Staging: /root/agentdesk-client-__V__-staging
set -euo pipefail
V=__V__
BETA=__BETA__
# Canal beta: los manifiestos van a *-update-beta.json y no se toca lo estable.
SUF=""; [ "$BETA" = 1 ] && SUF="-beta"
STG=/root/agentdesk-client-$V-staging
ART=/opt/agentdesk/artifacts
BK=/root/agentdesk-backups/$(date +%Y%m%d-%H%M%S)-pre-client-$V

echo "== Respaldo en $BK"
mkdir -p "$BK"
for f in agentdesk-desktop.exe agentdesk-host.exe agentdesk-quicksupport.exe agentdesk-desktop-update.json agentdesk-desktop-update-beta.json client-version; do
  [ -f "$ART/$f" ] && cp -a "$ART/$f" "$BK/" || true
done
ls -la "$BK"

# Estable anterior: se conserva para poder volver atrás (retención: estable actual,
# estable anterior y beta vigente).
PREV=$(cat "$ART/client-version" 2>/dev/null || true)
[ "$PREV" = "$V" ] && PREV=""

echo "== Publicando cliente $V (canal ${SUF:-estable})"
for c in desktop host quicksupport setup; do
  install -m 0644 "$STG/agentdesk-$c-v$V-x64.exe" "$ART/agentdesk-$c-v$V-x64.exe"
  [ "$BETA" = 1 ] || install -m 0644 "$STG/agentdesk-$c-v$V-x64.exe" "$ART/agentdesk-$c.exe"
done
# Agente para servidores Linux (lo descarga install-agent.sh).
[ -f "$STG/agentdesk-agent-v$V-linux-x64" ] && install -m 0644 "$STG/agentdesk-agent-v$V-linux-x64" "$ART/agentdesk-agent-v$V-linux-x64"
# macOS (dmg) y Linux (AppImage), si vinieron: tienen que estar antes de cambiar client-version.
for f in "$STG"/*.dmg "$STG"/*.AppImage; do
  [ -f "$f" ] || continue
  install -m 0644 "$f" "$ART/$(basename "$f")"
done
# El servidor arma los nombres de las descargas con esta versión (no hace falta reiniciarlo).
[ "$BETA" = 1 ] || echo "$V" > "$ART/client-version"
# El manifiesto va al final: los clientes solo ven la versión nueva cuando el
# servidor ya sirve el exe que anuncia.
install -m 0644 "$STG/agentdesk-desktop-update.json" "$ART/agentdesk-desktop-update$SUF.json"
# Manifiestos de macOS y Linux (desktop-macos-arm64, desktop-linux-x64).
for m in "$STG"/agentdesk-desktop-*-update.json; do
  [ -f "$m" ] || continue
  dst="$(basename "$m" .json)$SUF.json"
  [ -f "$ART/$dst" ] && cp -a "$ART/$dst" "$BK/" || true
  install -m 0644 "$m" "$ART/$dst"
done
if [ "$BETA" = 1 ]; then
  echo "== Borrando betas anteriores"
  find "$ART" -maxdepth 1 -name '*-beta.[0-9]*' ! -name "*$V*" -print -delete
  find /root -maxdepth 1 -type d -name 'agentdesk-client-*-beta.*-staging' ! -name "agentdesk-client-$V-staging" -print -exec rm -rf {} +
  echo "== Beta publicada: la estable sigue igual. Retirala desde Ajustes > Versiones; pasa a estable publicando la versión sin sufijo."
  echo "== Listo. Volver atras: rm $ART/agentdesk-desktop*-update-beta.json"
  exit 0
fi
# Índice firmado de descargas (marca cada archivo como firmado en /downloads).
[ -f "$STG/SHA256SUMS.json" ] && install -m 0644 "$STG/SHA256SUMS.json" "$ART/SHA256SUMS.json"
# Una estable nueva reemplaza a una beta de su misma versión o anterior; una beta más
# nueva (por ejemplo 0.3.1-beta.1 sobre la 0.3.0) sigue publicada.
for m in "$ART"/agentdesk-desktop*-update-beta.json; do
  [ -f "$m" ] || continue
  bv=$(grep -o '\\"version\\":\\"[^\\]*' "$m" | head -1 | sed 's/.*:\\"//')
  bcore=${bv%%-*}
  if [ -z "$bv" ] || [ "$(printf '%s\n%s\n' "$bcore" "$V" | sort -V | tail -1)" = "$V" ]; then
    echo "retiro beta $bv ($m)"; rm -f "$m"
  fi
done

echo "== Verificacion"
for c in desktop host quicksupport; do
  echo "$c $(sha256sum "$ART/agentdesk-$c-v$V-x64.exe" | cut -c1-16)"
done
echo "manifiesto $(sha256sum "$ART/agentdesk-desktop-update$SUF.json" | cut -c1-16)"

echo "== Borrando versiones viejas del cliente (quedan $V, ${PREV:-sin anterior} y la beta vigente)"
KEEP_BETA=$(ls "$ART"/agentdesk-desktop*-update-beta.json >/dev/null 2>&1 && grep -ho '\\"version\\":\\"[^\\]*' "$ART"/agentdesk-desktop-update-beta.json 2>/dev/null | head -1 | sed 's/.*:\\"//' || true)
# Coincidencia exacta de versión: 0.3.1 no debe conservar 0.3.1-beta.1 ni 0.3.10.
has_ver() { [ -n "$2" ] || return 1; local re; re=$(printf '%s' "$2" | sed 's/\./\\./g'); printf '%s' "$1" | grep -Eq "(^|[^0-9.])${re}([^0-9.]|\.[a-zA-Z]|$)" && ! printf '%s' "$1" | grep -Eq "${re}-(beta|rc|alpha)"; }
keep() { has_ver "$1" "$V" || has_ver "$1" "$PREV" || has_ver "$1" "$KEEP_BETA"; }
for f in "$ART"/agentdesk-*-v*-x64.exe "$ART"/agentdesk-agent-v* "$ART"/*.dmg "$ART"/*.AppImage; do
  [ -f "$f" ] || continue
  keep "$(basename "$f")" && continue
  echo "borro $(basename "$f")"; rm -f "$f"
done
find /root -maxdepth 1 -type d -name 'agentdesk-client-*-staging' ! -name "agentdesk-client-$V-staging" -print -exec rm -rf {} +

echo "== Listo. Volver atras: cp -a $BK/* $ART/"
'@
$remote = $remote.Replace('__V__', $V).Replace('__BETA__', $(if ($Beta) { '1' } else { '0' }))
[IO.File]::WriteAllText("$Out\deploy-remote.sh", ($remote -replace "`r`n", "`n"))

Get-ChildItem $Out | Format-Table Name, Length
Write-Host "== Para publicar:  powershell -ExecutionPolicy Bypass -File `"$Out\deploy.ps1`""
