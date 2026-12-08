#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"

if command -v docker >/dev/null && docker info >/dev/null 2>&1; then
    engine=(docker)
elif command -v podman >/dev/null && podman info >/dev/null 2>&1; then
    engine=(podman)
elif command -v docker >/dev/null && command -v sudo >/dev/null; then
    engine=(sudo docker)
else
    echo "Para compilar Linux hace falta Docker o Podman en $(hostname)." >&2
    exit 1
fi

mkdir -p src
tar -xzf source.tar.gz -C src
"${engine[@]}" run --rm -v "$PWD/src:/src" -v agentdesk-release-linux-target:/target -v agentdesk-release-linux-cargo:/cargo -w /src -e RUSTUP_HOME=/cargo/rustup -e CARGO_HOME=/cargo/cargo ubuntu:22.04 bash -euc '
    export PATH="$CARGO_HOME/bin:$PATH" DEBIAN_FRONTEND=noninteractive
    bash installers/linux/package.sh appimage
    apt-get install -y -qq --no-install-recommends musl-tools
    rustup target add x86_64-unknown-linux-musl
    CARGO_TARGET_DIR=/target cargo build --locked --release --target x86_64-unknown-linux-musl -p agentdesk-agent
    version=$(sed -nE "s/^version = \"([^\"]+)\"/\1/p" Cargo.toml | head -1)
    "/src/dist/linux/agentdesk-$version-x86_64.AppImage" --appimage-offset
    install -m 0755 /target/x86_64-unknown-linux-musl/release/agentdesk-agent "/src/dist/linux/agentdesk-agent-v$version-linux-x64"
    "/src/dist/linux/agentdesk-agent-v$version-linux-x64" --version
'
