#!/usr/bin/env bash
set -euo pipefail

if [ $# -lt 2 ] || [ $# -gt 3 ]; then
    echo "usage: scripts/test-install.sh <container image> <folder with the release package> [screenshot.png]" >&2
    exit 2
fi

root_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
image="$1"
dist="$(cd "$2" && pwd)"
shots="$(mktemp -d)"
chmod 777 "$shots"
trap 'rm -rf "${shots:?}"' EXIT
engine="${CONTAINER_ENGINE:-$(command -v podman || command -v docker)}"

"$engine" run --rm -i --cap-add SYS_ADMIN -v "$shots:/shots" -v "$root_dir/install.sh:/install.sh:ro" -v "$dist:/dist:ro" "$image" bash -s <<'SETUP'
{
set -euo pipefail
if command -v pacman >/dev/null; then
    pacman -Syu --noconfirm --needed sudo curl >/dev/null 2>&1
elif command -v apt-get >/dev/null; then
    apt-get update -qq >/dev/null
    DEBIAN_FRONTEND=noninteractive apt-get install -y -qq sudo curl ca-certificates >/dev/null 2>&1
else
    dnf install -y -q sudo curl >/dev/null 2>&1
fi
useradd -m tester
echo 'tester ALL=(ALL) NOPASSWD: ALL' > /etc/sudoers.d/tester
cat > /check.sh <<'CHECK'
set -euo pipefail
cd "$HOME"
export WHATSAPP_RUNE_RELEASE_URL=file:///dist LANG=es_CO.UTF-8
app="$HOME/.local/bin/whatsapp-rune"
data="$HOME/.local/share/whatsapp-rune"

if [ "$1" = install ]; then
cat /install.sh | sh
test -x "$app"
grep -qx "Exec=\"$app\"" "$HOME/.local/share/applications/whatsapp-rune.desktop"
libraries="$(/sbin/ldconfig -p)"
for library in libwayland-client.so.0 libxkbcommon.so.0 libvulkan.so.1 libfontconfig.so.1 \
    libpulse.so.0 libasound.so.2 libX11.so.6 libxcb.so.1; do
    grep -q "$library" <<<"$libraries" || { echo "missing $library" >&2; exit 1; }
done
ls /usr/share/vulkan/icd.d/*.json >/dev/null
test -n "$(fc-list ':lang=und-zsye')"
ls /usr/share/hunspell/es*.dic >/dev/null
gst-inspect-1.0 pipewiresrc >/dev/null
ffmpeg -version >/dev/null

second="$(cat /install.sh | sh)"
grep -q "Everything is already installed" <<<"$second"
grep -q "is up to date" <<<"$second"
exit 0
fi

mkdir -p "$data" && echo kept > "$data/marker"
sh /install.sh --uninstall
test ! -e "$app" && test -e "$data/marker"
sh /install.sh --uninstall --delete-data >/dev/null
test ! -e "$data"

mkdir broken && cp /dist/* broken/ && echo damaged >> broken/whatsapp-rune-x86_64-linux.tar.gz
if WHATSAPP_RUNE_RELEASE_URL="file://$HOME/broken" sh /install.sh >/dev/null 2>&1; then
    echo "a damaged download was installed" >&2
    exit 1
fi
test ! -e "$app"
CHECK
chmod 755 /check.sh
cat > /window.sh <<'WINDOW'
set -euo pipefail
export HOME=/home/tester DISPLAY=:99 XDG_RUNTIME_DIR=/tmp/tester-runtime
mkdir -p -m 700 "$XDG_RUNTIME_DIR"
cd "$HOME"
Xvfb :99 -screen 0 1280x820x24 -nolisten tcp >/tmp/xvfb.log 2>&1 &
sleep 2
"$HOME/.local/bin/whatsapp-rune" >/tmp/app.log 2>&1 &
app=$!
sleep 12
kill -0 "$app" || { cat /tmp/app.log >&2; exit 1; }
ffmpeg -loglevel error -f x11grab -video_size 1280x820 -i :99 -frames:v 1 -y /shots/window.png
colors="$(ffmpeg -loglevel error -i /shots/window.png -vf scale=160:-1 -f rawvideo -pix_fmt gray - | od -An -v -tu1 -w1 | sort -u | wc -l)"
test "$colors" -gt 20 || { echo "the window looks blank" >&2; cat /tmp/app.log >&2; exit 1; }
grep -q ' started ' "$HOME/.local/state/whatsapp-rune/logs/whatsapp-rune.log"
if sh /install.sh --uninstall >/dev/null 2>&1; then
    echo "the app was removed while it was open" >&2
    exit 1
fi
kill "$app"
wait "$app" || true
WINDOW
chmod 755 /window.sh
sudo -u tester -H bash /check.sh install
if command -v pacman >/dev/null; then
    pacman -S --noconfirm --needed xorg-server-xvfb >/dev/null 2>&1
elif command -v apt-get >/dev/null; then
    DEBIAN_FRONTEND=noninteractive apt-get install -y -qq xvfb >/dev/null 2>&1
else
    dnf install -y -q xorg-x11-server-Xvfb >/dev/null 2>&1
fi
mkdir -p -m 1777 /tmp/.X11-unix
unshare -n sudo -u tester -H bash /window.sh
sudo -u tester -H bash /check.sh remove
exit 0
} </dev/null
SETUP
if [ $# -eq 3 ]; then
    cp "$shots/window.png" "$3"
fi
echo "test-install: $image passed"
