#!/usr/bin/env sh
# Installs the launcher entry and icon for the current user. The binary must be on PATH.
set -eu

src=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
data=${XDG_DATA_HOME:-$HOME/.local/share}

install -Dm644 "$src/whatsapp-rune.svg" "$data/icons/hicolor/scalable/apps/whatsapp-rune.svg"
install -Dm644 "$src/whatsapp-rune.desktop" "$data/applications/whatsapp-rune.desktop"

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$data/applications" || true
fi
echo "Installed to $data"
command -v whatsapp-rune >/dev/null 2>&1 || echo "Note: whatsapp-rune is not on PATH yet."
