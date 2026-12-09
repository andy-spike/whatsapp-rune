#!/usr/bin/env sh
set -eu

src=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
repo=$(CDPATH='' cd -- "$src/.." && pwd)
data=${XDG_DATA_HOME:-$HOME/.local/share}
bin_dir=${XDG_BIN_HOME:-$HOME/.local/bin}

install -Dm644 "$src/whatsapp-rune.svg" "$data/icons/hicolor/scalable/apps/whatsapp-rune.svg"
install -Dm644 "$src/whatsapp-rune-symbolic.svg" "$data/icons/hicolor/scalable/apps/whatsapp-rune-symbolic.svg"
install -Dm644 "$src/whatsapp-rune.png" "$data/icons/hicolor/256x256/apps/whatsapp-rune.png"

if command -v rsvg-convert >/dev/null 2>&1; then
    for sz in 16 24 32 48 64 128 512; do
        mkdir -p "$data/icons/hicolor/${sz}x${sz}/apps"
        rsvg-convert -w "$sz" -h "$sz" "$src/whatsapp-rune.svg" \
            -o "$data/icons/hicolor/${sz}x${sz}/apps/whatsapp-rune.png"
    done
fi

if [ -x "$repo/target/release/whatsapp-rune" ]; then
    install -Dm755 "$repo/target/release/whatsapp-rune" "$bin_dir/whatsapp-rune"
    echo "Installed release binary to $bin_dir/whatsapp-rune"
elif [ -x "$repo/target/debug/whatsapp-rune" ]; then
    install -Dm755 "$repo/target/debug/whatsapp-rune" "$bin_dir/whatsapp-rune"
    echo "Installed debug binary to $bin_dir/whatsapp-rune"
fi

exec_bin=$(command -v whatsapp-rune 2>/dev/null || echo "$bin_dir/whatsapp-rune")
mkdir -p "$data/applications"
sed -e "s|^Exec=.*|Exec=$exec_bin|" -e "s|^TryExec=.*|TryExec=$exec_bin|" \
    "$src/whatsapp-rune.desktop" > "$data/applications/whatsapp-rune.desktop"
chmod 644 "$data/applications/whatsapp-rune.desktop"

if command -v gtk-update-icon-cache >/dev/null 2>&1 && [ -f "$data/icons/hicolor/index.theme" ]; then
    gtk-update-icon-cache -f -t "$data/icons/hicolor" || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$data/applications" || true
fi

echo "Installed desktop entry & icons to $data"
if [ ! -x "$exec_bin" ]; then
    echo "Note: build the binary first (cargo build --release) and re-run this script."
fi
