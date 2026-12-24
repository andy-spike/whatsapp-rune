#!/usr/bin/env bash
set -euo pipefail

root_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
out_dir="${1:-$root_dir/dist}"
target_dir="${CARGO_TARGET_DIR:-$root_dir/target}"
name="whatsapp-rune-x86_64-linux"
max_glibc="2.35"

cd "$root_dir"
cargo build --release --locked --bin whatsapp-rune
binary="$target_dir/release/whatsapp-rune"

needed_glibc="$(objdump -T "$binary" | grep -oE 'GLIBC_[0-9.]+' | sed 's/GLIBC_//' | sort -Vu | tail -1)"
if [ "$(printf '%s\n%s\n' "$needed_glibc" "$max_glibc" | sort -V | tail -1)" != "$max_glibc" ]; then
    echo "build-release: the binary needs glibc $needed_glibc; the installer promises $max_glibc" >&2
    echo "build-release: build it in an ubuntu:22.04 container" >&2
    exit 1
fi

stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/$name" "$out_dir"
install -m755 "$binary" "$stage/$name/whatsapp-rune"
install -m644 assets/whatsapp-rune.desktop assets/whatsapp-rune.svg \
    assets/whatsapp-rune-symbolic.svg assets/whatsapp-rune.png LICENSE "$stage/$name/"
python3 scripts/third_party_licenses.py > "$stage/$name/THIRD_PARTY_LICENSES.txt"

tar -C "$stage" --sort=name --owner=0 --group=0 --numeric-owner -czf "$out_dir/$name.tar.gz" "$name"
(cd "$out_dir" && sha256sum "$name.tar.gz" > "$name.tar.gz.sha256")
echo "build-release: wrote $out_dir/$name.tar.gz (glibc $needed_glibc)"
