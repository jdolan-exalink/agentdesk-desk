#!/usr/bin/env bash
# Compila el cliente web (PWA) en dist/web/: núcleo Rust → WebAssembly + archivos de www/.
# Requisitos: rustup target add wasm32-unknown-unknown; wasm-bindgen-cli 0.2.100
# (se instala solo si falta). En Windows correr con Git Bash.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
out="${1:-$root/dist/web}"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1)"
wb_version="0.2.100"

rustup target add wasm32-unknown-unknown >/dev/null 2>&1 || true
if ! wasm-bindgen --version 2>/dev/null | grep -q "$wb_version"; then
  cargo install wasm-bindgen-cli --version "$wb_version" --locked
fi

cargo build --release --target wasm32-unknown-unknown --manifest-path "$here/core/Cargo.toml"
rm -rf "$out"
mkdir -p "$out/pkg"
wasm-bindgen --target web --no-typescript --out-dir "$out/pkg" \
  "$here/core/target/wasm32-unknown-unknown/release/agentdesk_web_core.wasm"
if command -v wasm-opt >/dev/null 2>&1; then
  wasm-opt -Os --enable-bulk-memory --enable-nontrapping-float-to-int \
    -o "$out/pkg/agentdesk_web_core_bg.wasm" "$out/pkg/agentdesk_web_core_bg.wasm"
fi
cp -r "$here/www/." "$out/"
sed -i "s/__VERSION__/$version/" "$out/sw.js" "$out/app.js"
echo "$version" > "$out/version"
# Índice de hashes para verificar lo que sirve el servidor.
(cd "$out" && find . -type f ! -name SHA256SUMS | sort | xargs sha256sum > SHA256SUMS)
echo "Cliente web $version listo en $out"
