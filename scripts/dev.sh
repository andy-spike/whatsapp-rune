#!/usr/bin/env bash
set -euo pipefail

root_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
manifest="$root_dir/Cargo.toml"

if ! command -v b3sum >/dev/null 2>&1; then
  echo "scripts/dev.sh: b3sum is required; install it with 'cargo install b3sum' or your distro's blake3/b3sum package." >&2
  exit 1
fi

hash="$(printf '%s' "$manifest" | b3sum --no-names | cut -c1-12)"
cache_root="${XDG_CACHE_HOME:-$HOME/.cache}/rune-dev"
mirror_external="$cache_root/mirror-$hash/external"
target_dir="$mirror_external/target"

if [ ! -e "$target_dir" ]; then
  mkdir -p "$mirror_external"
  if [ -d "$root_dir/target" ]; then
    echo "scripts/dev.sh: seeding $target_dir from $root_dir/target" >&2
    cp -a --reflink=auto "$root_dir/target" "$target_dir"
  fi
fi

export GLIBC_TUNABLES="glibc.rtld.optional_static_tls=65536"
export RUNE_DEV_JOBS="${RUNE_DEV_JOBS:-10}"

if [ -z "${WAYLAND_DISPLAY:-}" ] && [ -z "${DISPLAY:-}" ]; then
  runtime_dir="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
  for socket in "$runtime_dir"/wayland-*; do
    if [ -S "$socket" ]; then
      WAYLAND_DISPLAY="$(basename "$socket")"
      export WAYLAND_DISPLAY
      export DISPLAY=:0
      break
    fi
  done
fi

args=()
for arg in "$@"; do
  if [ "$arg" = "--restart" ]; then
    args+=(--mode restart)
  else
    args+=("$arg")
  fi
done

exec rune dev --target-dir "$target_dir" "${args[@]}"
