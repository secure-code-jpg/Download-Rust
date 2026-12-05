#!/bin/sh
set -eu
cd "$(dirname "$0")"

if [ "$(uname -m)" != x86_64 ]; then
    echo "This bundle recipe currently supports x86_64." >&2
    exit 1
fi

app_id=io.github.secure_code_jpg.PlainDownload
flatpak remote-add --user --if-not-exists flathub https://flathub.org/repo/flathub.flatpakrepo
flatpak install --user -y flathub \
    org.freedesktop.Platform//26.08 org.freedesktop.Sdk//26.08 \
    org.freedesktop.Sdk.Extension.rust-stable//26.08

mkdir -p .cargo
config=$(mktemp .cargo/config.XXXXXX)
trap 'rm -f "$config"' EXIT
cargo vendor --locked vendor > "$config"
mv "$config" .cargo/config.toml

flatpak-builder --user --force-clean --repo=flatpak-repo flatpak-build "$app_id.yml"
flatpak build-bundle --arch=x86_64 --runtime-repo=https://flathub.org/repo/flathub.flatpakrepo \
    flatpak-repo plain-download-x86_64.flatpak "$app_id"
