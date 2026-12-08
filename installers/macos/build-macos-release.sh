#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/../.." && pwd)"
cd "$ROOT_DIR"

export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"

VERSION="$(grep -m1 '^version =' Cargo.toml | sed -E 's/.*"([^"]+)".*/\1/')"
if [ -z "$VERSION" ]; then
    echo "ERROR: Could not read workspace version from Cargo.toml" >&2
    exit 1
fi
# Las betas se llaman X.Y.Z-beta.N; el Info.plist y el .pkg de macOS solo aceptan números.
VERSION_CORE="${VERSION%%-*}"

ARCH="$(uname -m)"
if [ "$ARCH" = "arm64" ]; then
    ARCH_TAG="macos-arm64"
else
    ARCH_TAG="macos-${ARCH}"
fi

DIST_DIR="$ROOT_DIR/dist/$ARCH_TAG"
WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/agentdesk-pkg.XXXXXX")"
trap 'rm -rf "$WORK_DIR"' EXIT

SKIP_BUILD="${SKIP_BUILD:-0}"

# codesign/AMFI no acepta un plist de entitlements con fin de línea CRLF (checkout de Windows).
ENTITLEMENTS="$WORK_DIR/entitlements.plist"
tr -d '\r' <"$SCRIPT_DIR/entitlements.plist" >"$ENTITLEMENTS"

# Identidad de firma. Orden: SIGN_IDENTITY explícita (p. ej. un Developer ID) → certificado
# local estable creado por setup-signing-identity.sh → ad-hoc. Con ad-hoc cada compilación
# tiene otro requisito designado y macOS olvida Grabación de pantalla/Accesibilidad al actualizar.
LOCAL_SIGN_NAME="${AGENTDESK_SIGN_NAME:-AgentDesk Local Code Signing}"
LOCAL_KEYCHAIN="$HOME/Library/Keychains/agentdesk-signing.keychain-db"
LOCAL_PASS_FILE="$HOME/.agentdesk-signing/keychain-pass"
SIGN_KEYCHAIN_ARGS=()
SIGN_KIND="developer-id"
if [ -z "${SIGN_IDENTITY:-}" ]; then
    if [ -f "$LOCAL_KEYCHAIN" ] && [ -f "$LOCAL_PASS_FILE" ]; then
        security unlock-keychain -p "$(cat "$LOCAL_PASS_FILE")" "$LOCAL_KEYCHAIN"
        SIGN_IDENTITY="$(security find-certificate -c "$LOCAL_SIGN_NAME" -Z "$LOCAL_KEYCHAIN" | awk '/SHA-1 hash:/ {print $3; exit}')"
        SIGN_KEYCHAIN_ARGS=(--keychain "$LOCAL_KEYCHAIN")
        SIGN_KIND="local"
    fi
    if [ -z "${SIGN_IDENTITY:-}" ]; then
        SIGN_IDENTITY="-"
        SIGN_KIND="adhoc"
        echo "AVISO: firma ad-hoc. Los Mac perderán los permisos de Grabación de pantalla y" >&2
        echo "       Accesibilidad en cada actualización. Corré installers/macos/setup-signing-identity.sh" >&2
        echo "       una vez en este Mac para tener una firma estable." >&2
    fi
fi

echo "=== AgentDesk macOS Release Build ==="
echo "Version:       $VERSION"
echo "Arch:          $ARCH_TAG"
echo "Sign identity: $SIGN_IDENTITY ($SIGN_KIND)"
echo "Output dir:    $DIST_DIR"

if [ "$SKIP_BUILD" != "1" ]; then
    cargo build --release -p agentdesk-desktop-gpui -p agentdesk-quicksupport
fi

TARGET_DIR="${CARGO_TARGET_DIR:-"$ROOT_DIR/target"}"
DESKTOP_BIN="$TARGET_DIR/release/agentdesk-desktop-gpui"
QS_BIN="$TARGET_DIR/release/agentdesk-quicksupport"
ICON_SRC="$ROOT_DIR/logos/agentdesk-icono.png"

for req in "$DESKTOP_BIN" "$QS_BIN" "$ICON_SRC"; do
    if [ ! -f "$req" ]; then
        echo "ERROR: Missing required file: $req" >&2
        exit 1
    fi
done

# Generate .icns icon from PNG via sips + iconutil
ICONSET_DIR="$WORK_DIR/AgentDesk.iconset"
ICNS_PATH="$WORK_DIR/AgentDesk.icns"
mkdir -p "$ICONSET_DIR"

make_icon() {
    local px="$1"
    local name="$2"
    sips -z "$px" "$px" "$ICON_SRC" --out "$ICONSET_DIR/$name" >/dev/null
}

make_icon 16   "icon_16x16.png"
make_icon 32   "icon_16x16@2x.png"
make_icon 32   "icon_32x32.png"
make_icon 64   "icon_32x32@2x.png"
make_icon 128  "icon_128x128.png"
make_icon 256  "icon_128x128@2x.png"
make_icon 256  "icon_256x256.png"
make_icon 512  "icon_256x256@2x.png"
make_icon 512  "icon_512x512.png"
make_icon 1024 "icon_512x512@2x.png"
iconutil -c icns "$ICONSET_DIR" -o "$ICNS_PATH"

rm -rf "$DIST_DIR"
mkdir -p "$DIST_DIR"

assemble_app() {
    local app_name="$1"
    local exe_name="$2"
    local src_bin="$3"
    local plist_in="$4"
    local app_dir="$DIST_DIR/${app_name}.app"

    mkdir -p "$app_dir/Contents/MacOS" "$app_dir/Contents/Resources"
    cp "$src_bin" "$app_dir/Contents/MacOS/$exe_name"
    chmod 755 "$app_dir/Contents/MacOS/$exe_name"
    cp "$ICNS_PATH" "$app_dir/Contents/Resources/AgentDesk.icns"
    printf 'APPL????' > "$app_dir/Contents/PkgInfo"
    sed "s/__VERSION__/${VERSION_CORE}/g" "$plist_in" > "$app_dir/Contents/Info.plist"

    local bundle_id
    bundle_id="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$app_dir/Contents/Info.plist")"

    if [ "$SIGN_KIND" = "adhoc" ]; then
        codesign --force --deep \
            --identifier "$bundle_id" \
            --entitlements "$ENTITLEMENTS" \
            --sign - \
            "$app_dir"
    elif [ "$SIGN_KIND" = "local" ]; then
        # Sin hardened runtime ni timestamp: es un certificado propio, no de Apple.
        codesign --force --deep \
            "${SIGN_KEYCHAIN_ARGS[@]}" \
            --identifier "$bundle_id" \
            --entitlements "$ENTITLEMENTS" \
            --sign "$SIGN_IDENTITY" \
            "$app_dir"
    else
        codesign --force --deep \
            --options runtime --timestamp \
            --entitlements "$ENTITLEMENTS" \
            --sign "$SIGN_IDENTITY" \
            "$app_dir"
    fi

    codesign --verify --deep --strict --verbose=2 "$app_dir"
    echo "Requisito designado de $app_name:"
    codesign -d -r- "$app_dir" 2>&1 | grep designated || true
}

assemble_app "AgentDesk" "AgentDesk" "$DESKTOP_BIN" "$SCRIPT_DIR/Info.plist.in"
assemble_app "AgentDesk QuickSupport" "AgentDeskQuickSupport" "$QS_BIN" "$SCRIPT_DIR/QuickSupport-Info.plist.in"

create_dmg() {
    local app_bundle="$1"
    local vol_name="$2"
    local dmg_name="$3"
    local stage_dir="$WORK_DIR/dmg-$(basename "$dmg_name" .dmg)"

    mkdir -p "$stage_dir"
    cp -R "$DIST_DIR/$app_bundle" "$stage_dir/"
    ln -s /Applications "$stage_dir/Applications"
    hdiutil create \
        -volname "$vol_name" \
        -srcfolder "$stage_dir" \
        -ov \
        -format UDZO \
        "$DIST_DIR/$dmg_name" >/dev/null
}

DESKTOP_DMG="AgentDesk-v${VERSION}-${ARCH_TAG}.dmg"
QS_DMG="AgentDesk-QuickSupport-v${VERSION}-${ARCH_TAG}.dmg"
DESKTOP_PKG="AgentDesk-v${VERSION}-${ARCH_TAG}.pkg"

create_dmg "AgentDesk.app" "AgentDesk ${VERSION}" "$DESKTOP_DMG"
create_dmg "AgentDesk QuickSupport.app" "AgentDesk QuickSupport ${VERSION}" "$QS_DMG"

# Build .pkg installer targeting /Applications/AgentDesk.app
PKG_ROOT="$WORK_DIR/pkg-root"
PKG_SCRIPTS="$WORK_DIR/pkg-scripts"
mkdir -p "$PKG_ROOT/Applications" "$PKG_SCRIPTS"
cp -R "$DIST_DIR/AgentDesk.app" "$PKG_ROOT/Applications/"
cp "$SCRIPT_DIR/pkg-postinstall.sh" "$PKG_SCRIPTS/postinstall"
chmod 755 "$PKG_SCRIPTS/postinstall"

if [ -n "${INSTALLER_SIGN_IDENTITY:-}" ]; then
    pkgbuild \
        --root "$PKG_ROOT" \
        --scripts "$PKG_SCRIPTS" \
        --identifier "com.exalink.agentdesk" \
        --version "$VERSION_CORE" \
        --install-location "/" \
        --sign "$INSTALLER_SIGN_IDENTITY" \
        "$DIST_DIR/$DESKTOP_PKG"
else
    pkgbuild \
        --root "$PKG_ROOT" \
        --scripts "$PKG_SCRIPTS" \
        --identifier "com.exalink.agentdesk" \
        --version "$VERSION_CORE" \
        --install-location "/" \
        "$DIST_DIR/$DESKTOP_PKG"
fi

(
    cd "$DIST_DIR"
    shasum -a 256 "$DESKTOP_DMG" "$QS_DMG" "$DESKTOP_PKG" > SHA256SUMS.txt
)

echo "=== macOS Release Artifacts Ready ==="
ls -lh "$DIST_DIR"
cat "$DIST_DIR/SHA256SUMS.txt"
