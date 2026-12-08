#Requires -Version 7.4
[CmdletBinding()]
param(
    [ValidateSet('stable', 'beta')]
    [string]$Channel = 'stable',
    [ValidateRange(1, 9999)]
    [int]$BetaN = 1,
    [ValidatePattern('^[A-Za-z0-9_.-]+@[A-Za-z0-9_.-]+$')]
    [string]$MacHost = 'jarvis@10.1.1.78',
    [ValidatePattern('^[A-Za-z0-9_.-]+@[A-Za-z0-9_.-]+$')]
    [string]$LinuxHost = 'juan@10.1.1.79',
    [ValidatePattern('^[A-Za-z0-9_.-]+@[A-Za-z0-9_.-]+$')]
    [string]$Server = 'root@192.168.99.8',
    [switch]$ArtifactsOnly
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$root = (Resolve-Path "$PSScriptRoot\..\..").Path
$target = Join-Path $root 'target'
$versionPattern = '(?m)^version\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+)"'
$manifest = Get-Content -LiteralPath (Join-Path $root 'Cargo.toml') -Raw
$match = [regex]::Match($manifest, $versionPattern)
if (-not $match.Success) { throw 'Cargo.toml debe declarar la versión estable X.Y.Z.' }
$baseVersion = $match.Groups[1].Value
$isBeta = $Channel -eq 'beta'
$version = if ($isBeta) { "$baseVersion-beta.$BetaN" } else { $baseVersion }
$run = "$version-$([guid]::NewGuid().ToString('N').Substring(0, 12))"
$remoteRoot = ".cache/agentdesk-release/$run"
$work = Join-Path $target "release-work\$run"
$source = Join-Path $work 'src'
$packages = Join-Path $work 'packages'
$unix = Join-Path $packages "release-$version-unix"
$release = Join-Path $packages "release-$version"
$archive = Join-Path $work 'source.tar.gz'

New-Item -ItemType Directory -Force $source, $unix, $release | Out-Null
$buildLock = [IO.File]::Open((Join-Path $target 'agentdesk-release.lock'), 'OpenOrCreate', 'ReadWrite', 'None')
Push-Location $root
try {
    $fileList = Join-Path $work 'tracked-files'
    git ls-files -z > $fileList
    tar.exe -czf $archive --null -T $fileList
    tar.exe -xzf $archive -C $source
    if ($isBeta) {
        $stagedManifest = Join-Path $source 'Cargo.toml'
        [IO.File]::WriteAllText($stagedManifest, ([regex]::new($versionPattern)).Replace(
            $manifest, ('version = "{0}"' -f $version), 1
        ))
    }

    Write-Host "== Windows $version"
    $binaries = @('agentdesk-desktop-gpui', 'agentdesk-host', 'agentdesk-quicksupport', 'agentdesk-release-sign')
    $binArgs = foreach ($binary in $binaries) { '--bin'; $binary }
    Set-Location $source
    cargo build --release --target-dir $target -p agentdesk-desktop-gpui -p agentdesk-host -p agentdesk-quicksupport -p agentdesk-identity @binArgs
    $stagedBinaries = Join-Path $source 'target\release'
    New-Item -ItemType Directory -Force $stagedBinaries | Out-Null
    foreach ($binary in $binaries) {
        Copy-Item -LiteralPath (Join-Path $target "release\$binary.exe") -Destination $stagedBinaries
    }
    Set-Location $root

    # Send the same source and the lockfile resolved by the Windows build.
    tar.exe -czf $archive -C $source --null -T $fileList
    $ssh = @('-o', 'BatchMode=yes', '-o', 'ConnectTimeout=10')

    Write-Host "== macOS $version ($MacHost)"
    ssh.exe @ssh $MacHost "mkdir -p $remoteRoot/src"
    scp.exe -q @ssh $archive "${MacHost}:$remoteRoot/source.tar.gz"
    $macBuild = 'tar -xzf {0}/source.tar.gz -C {0}/src && env CARGO_TARGET_DIR="$HOME/.cache/agentdesk-release/macos-target" bash {0}/src/installers/macos/build-macos-release.sh' -f $remoteRoot
    ssh.exe @ssh $MacHost $macBuild
    foreach ($product in 'AgentDesk', 'AgentDesk-QuickSupport') {
        $name = "$product-v$version"
        $macArtifact = "$remoteRoot/src/dist/macos-arm64/$name-macos-arm64.dmg"
        ssh.exe @ssh $MacHost "hdiutil verify $macArtifact"
        scp.exe -q @ssh "${MacHost}:$macArtifact" (Join-Path $unix "$name-arm64.dmg")
    }

    Write-Host "== Linux $version ($LinuxHost)"
    ssh.exe @ssh $LinuxHost "mkdir -p $remoteRoot"
    scp.exe -q @ssh $archive "${LinuxHost}:$remoteRoot/source.tar.gz"
    scp.exe -q @ssh (Join-Path $PSScriptRoot 'build-linux-remote.sh') "${LinuxHost}:$remoteRoot/build-linux.sh"
    # TTY para que sudo pueda pedir la contraseña local de CachyOS si hace falta.
    ssh.exe -tt @ssh $LinuxHost "bash $remoteRoot/build-linux.sh"
    $appimage = "agentdesk-$version-x86_64.AppImage"
    $agent = "agentdesk-agent-v$version-linux-x64"
    scp.exe -q @ssh "${LinuxHost}:$remoteRoot/src/dist/linux/$appimage" (Join-Path $unix $appimage)
    scp.exe -q @ssh "${LinuxHost}:$remoteRoot/src/dist/linux/$agent" (Join-Path $release $agent)

    Write-Host "== Firmando $version ($Channel)"
    & (Join-Path $source 'installers\release\make-release.ps1') -SkipBuild -SkipLinux -Beta:$isBeta -BetaN $BetaN -Server $Server -OutputRoot $packages
    $manifests = @{
        desktop = "agentdesk-desktop-v$version-x64.exe"
        'desktop-macos-arm64' = "AgentDesk-v$version-arm64.dmg"
        'desktop-linux-x64' = $appimage
    }
    foreach ($product in $manifests.Keys) {
        $signed = Get-Content -LiteralPath (Join-Path $release "agentdesk-$product-update.json") -Raw | ConvertFrom-Json
        $payload = $signed.payload | ConvertFrom-Json
        $file = Get-Item -LiteralPath (Join-Path $release $manifests[$product])
        if ($payload.version -ne $version -or $payload.product -ne $product -or
            $payload.filename -ne $file.Name -or $payload.size_bytes -ne $file.Length -or
            $payload.sha256 -ne (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash) {
            throw "El manifiesto de $product no coincide con el paquete."
        }
    }

    if (-not $ArtifactsOnly) {
        Write-Host "== Publicando $version ($Channel) en $Server"
        & (Join-Path $release 'deploy.ps1')
        $suffix = if ($isBeta) { '-beta' } else { '' }
        foreach ($product in $manifests.Keys) {
            $path = "/opt/agentdesk/artifacts/agentdesk-$product-update$suffix.json"
            $local = Join-Path $release "agentdesk-$product-update.json"
            $expected = (Get-FileHash -LiteralPath $local -Algorithm SHA256).Hash
            $actual = (ssh.exe @ssh $Server "sha256sum $path").Split()[0]
            if ($actual -ne $expected) { throw "El manifiesto publicado de $product no coincide." }
        }
    }
    Write-Host "Paquetes $version en $release"
} finally {
    Pop-Location
    $buildLock.Dispose()
}
