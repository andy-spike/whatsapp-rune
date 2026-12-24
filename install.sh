#!/bin/sh
set -eu

APP=whatsapp-rune
APP_NAME="WhatsApp Rune"
REPOSITORY=https://github.com/andy-spike/whatsapp-rune
PACKAGE=whatsapp-rune-x86_64-linux
MIN_GLIBC=2.35
RELEASE_URL=${WHATSAPP_RUNE_RELEASE_URL:-$REPOSITORY/releases/latest/download}

work_dir=

say() { printf '%s\n' "$*"; }
step() { printf '\n==> %s\n' "$*"; }
warn() { printf 'Warning: %s\n' "$*" >&2; }
fail() {
    printf 'Error: %s\n' "$*" >&2
    exit 1
}
has() { command -v "$1" >/dev/null 2>&1; }

cleanup() {
    if [ -n "$work_dir" ]; then
        rm -rf "${work_dir:?}"
    fi
}

usage() {
    cat <<EOF
Install or update $APP_NAME, an unofficial WhatsApp client for Linux.

  install.sh                             install or update the app and what it needs
  install.sh --uninstall                 remove the app and keep your chats
  install.sh --uninstall --delete-data   remove the app and the chats saved on this computer
EOF
}

absolute_or() {
    case $1 in
        /*) printf '%s' "$1" ;;
        *) printf '%s' "$2" ;;
    esac
}

set_paths() {
    case ${HOME:-} in
        /?*) ;;
        *) fail "HOME is not set to a folder." ;;
    esac
    bin_dir=$HOME/.local/bin
    data_home=$(absolute_or "${XDG_DATA_HOME:-}" "$HOME/.local/share")
    config_home=$(absolute_or "${XDG_CONFIG_HOME:-}" "$HOME/.config")
    cache_home=$(absolute_or "${XDG_CACHE_HOME:-}" "$HOME/.cache")
    state_home=$(absolute_or "${XDG_STATE_HOME:-}" "$HOME/.local/state")
    icon_dir=$data_home/icons/hicolor
    desktop_file=$data_home/applications/$APP.desktop
}

version_at_least() {
    [ "$(printf '%s\n%s\n' "$2" "$1" | sort -V | head -n 1)" = "$2" ]
}

check_system() {
    [ "$(uname -s)" = Linux ] || fail "$APP_NAME only runs on Linux for now."
    case $(uname -m) in
        x86_64 | amd64) ;;
        *) fail "$APP_NAME only supports 64-bit Intel and AMD computers for now. This one is $(uname -m)." ;;
    esac
    glibc=$(getconf GNU_LIBC_VERSION 2>/dev/null | awk '{print $2}') || glibc=
    [ -n "$glibc" ] || fail "This Linux distribution doesn't use glibc, which $APP_NAME needs."
    version_at_least "$glibc" "$MIN_GLIBC" ||
        fail "$APP_NAME needs glibc $MIN_GLIBC or newer. This system has $glibc. Try a newer release of your distribution."
}

os_release() {
    (
        ID='' ID_LIKE='' PRETTY_NAME='' VERSION_ID=''
        . /etc/os-release
        case $1 in
            id) printf '%s' "$ID" ;;
            like) printf '%s' "$ID_LIKE" ;;
            name) printf '%s' "$PRETTY_NAME" ;;
            version) printf '%s' "$VERSION_ID" ;;
        esac
    )
}

detect_distro() {
    distro_id='' distro_like='' distro_name='' distro_version=''
    if [ -r /etc/os-release ]; then
        distro_id=$(os_release id)
        distro_like=$(os_release like)
        distro_name=$(os_release name)
        distro_version=$(os_release version)
    fi
    distro_name=${distro_name:-Linux}
    family=other
    for name in $distro_id $distro_like; do
        case $name in
            arch) if has pacman; then family=arch; fi ;;
            debian | ubuntu) if has apt-get; then family=debian; fi ;;
            fedora) if has dnf; then family=fedora; fi ;;
        esac
        [ "$family" = other ] || break
    done
}

is_installed() {
    case $family in
        arch) pacman -T "$1" >/dev/null 2>&1 ;;
        debian) [ "$(dpkg-query -W -f '${db:Status-Status}' "$1" 2>/dev/null)" = installed ] ;;
        fedora) rpm -q --whatprovides "$1" >/dev/null 2>&1 ;;
        *) return 1 ;;
    esac
}

is_available() {
    case $family in
        arch) pacman -Si "$1" >/dev/null 2>&1 ;;
        debian) [ -n "$(apt-cache madison "$1" 2>/dev/null)" ] ;;
        fedora) [ -n "$(dnf -q repoquery "$1" 2>/dev/null </dev/null)" ] ;;
        *) return 1 ;;
    esac
}

need() {
    for package in "$@"; do
        is_installed "$package" || missing="$missing $package"
    done
}

arch_gpu_drivers() {
    for vendor in /sys/class/drm/card*/device/vendor; do
        [ -r "$vendor" ] || continue
        case $(cat "$vendor") in
            0x1002) say vulkan-radeon ;;
            0x8086) say vulkan-intel ;;
            0x10de) say vulkan-nouveau ;;
        esac
    done | sort -u
}

has_file() {
    for file in "$@"; do
        [ ! -e "$file" ] || return 0
    done
    return 1
}

has_vulkan_driver() {
    has_file /usr/share/vulkan/icd.d/*.json /etc/vulkan/icd.d/*.json
}

has_emoji_font() {
    has fc-list && [ -n "$(fc-list ':lang=und-zsye' family 2>/dev/null)" ]
}

has_dictionary() {
    has_file /usr/share/hunspell/*.dic /usr/share/myspell/*.dic /usr/share/myspell/dicts/*.dic
}

dictionary_packages() {
    locale=${LC_ALL:-${LC_MESSAGES:-${LANG:-en_US}}}
    locale=${locale%%[.@]*}
    language=$(printf '%s' "${locale%%_*}" | tr '[:upper:]' '[:lower:]')
    region=$(printf '%s' "${locale#*_}" | tr '[:upper:]' '[:lower:]')
    case $language in
        c | posix | '') language=en region=us ;;
    esac
    case $family in
        arch) say "hunspell-${language}_${region}" "hunspell-${language}_any" "hunspell-$language" ;;
        debian) say "hunspell-$language-$region" "hunspell-$language" ;;
        fedora) say "hunspell-$language-$(printf '%s' "$region" | tr '[:lower:]' '[:upper:]')" "hunspell-$language" ;;
    esac
}

find_missing() {
    missing=
    case $family in
        arch)
            need wayland libxkbcommon libxkbcommon-x11 libx11 libxcb fontconfig vulkan-icd-loader \
                libpulse alsa-lib ffmpeg gstreamer gst-plugins-base gst-plugin-pipewire
            if ! has_vulkan_driver; then
                drivers=$(arch_gpu_drivers)
                need ${drivers:-vulkan-swrast}
            fi
            has_emoji_font || need noto-fonts-emoji
            ;;
        debian)
            need libwayland-client0 libxkbcommon0 libxkbcommon-x11-0 libx11-6 libxcb1 libfontconfig1 \
                fontconfig libvulkan1 mesa-vulkan-drivers libpulse0 ffmpeg gstreamer1.0-tools \
                gstreamer1.0-plugins-base gstreamer1.0-pipewire
            if ! is_installed libasound2t64 && ! is_installed libasound2; then
                missing="$missing alsa"
            fi
            has_emoji_font || need fonts-noto-color-emoji
            ;;
        fedora)
            need libwayland-client libxkbcommon libxkbcommon-x11 libX11 libxcb fontconfig vulkan-loader \
                mesa-vulkan-drivers pulseaudio-libs alsa-lib gstreamer1 gstreamer1-plugins-base \
                pipewire-gstreamer
            has ffmpeg || missing="$missing ffmpeg-free"
            has_emoji_font || need google-noto-color-emoji-fonts
            ;;
    esac
}

as_root() {
    if has sudo; then
        sudo "$@" </dev/null
    elif has doas; then
        doas "$@" </dev/null
    else
        fail "Installing system packages needs sudo. Install these yourself and run this command again:$missing"
    fi
}

install_packages() {
    case $family in
        arch)
            as_root pacman -S --needed --noconfirm "$@" ||
                fail "pacman couldn't install the packages. Update your system with 'sudo pacman -Syu' and run this command again."
            ;;
        debian)
            as_root env DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends "$@" ||
                fail "apt couldn't install the packages. Fix the problem above and run this command again."
            ;;
        fedora)
            as_root dnf install -y "$@" ||
                fail "dnf couldn't install the packages. Fix the problem above and run this command again."
            ;;
    esac
}

refresh_debian_packages() {
    if [ -z "$missing" ] && has_dictionary; then
        return 0
    fi
    say "Refreshing the package list. You may be asked for your password."
    as_root apt-get update -qq || warn "The package list couldn't be refreshed."
    alsa=libasound2
    if is_available libasound2t64; then
        alsa=libasound2t64
    fi
    resolved=
    for package in $missing; do
        [ "$package" != alsa ] || package=$alsa
        resolved="$resolved $package"
    done
    missing=$resolved
}

add_dictionary() {
    if has_dictionary; then
        return 0
    fi
    for package in $(dictionary_packages); do
        if is_available "$package"; then
            missing="$missing $package"
            return 0
        fi
    done
}

ask() {
    if ! (: </dev/tty >/dev/tty) 2>/dev/null; then
        return 1
    fi
    printf '%s [y/N] ' "$1" >/dev/tty
    read -r answer </dev/tty || return 1
    case $answer in
        [yY] | [yY][eE][sS]) return 0 ;;
        *) return 1 ;;
    esac
}

can_send_video() {
    has ffmpeg && ffmpeg -hide_banner -encoders 2>/dev/null </dev/null | grep -q ' libx264 '
}

offer_fedora_video() {
    if [ "$distro_id" != fedora ] || [ "$family" != fedora ] || can_send_video; then
        return 0
    fi
    step "Video calls"
    say "Fedora's ffmpeg can't send video in calls. The full version comes from RPM Fusion,"
    say "a separate package source that isn't run by Fedora. Everything else works without it."
    if ! ask "Add RPM Fusion and install the full ffmpeg?"; then
        say "Skipped. Run this command again if you change your mind."
        return 0
    fi
    if as_root dnf install -y "https://mirrors.rpmfusion.org/free/fedora/rpmfusion-free-release-$distro_version.noarch.rpm" &&
        as_root dnf install -y --allowerasing ffmpeg; then
        return 0
    fi
    warn "The full ffmpeg wasn't installed. Video calls won't send your camera."
}

install_dependencies() {
    step "Checking what $APP_NAME needs on $distro_name"
    if [ "$family" = other ]; then
        warn "This installer can't add packages on $distro_name. The app will be installed, but check that you have:"
        say "  Wayland or X11, libxkbcommon, fontconfig, a Vulkan driver, PulseAudio or PipeWire,"
        say "  a color emoji font, ffmpeg with libx264, and GStreamer with its PipeWire plugin"
        return 0
    fi
    find_missing
    [ "$family" != debian ] || refresh_debian_packages
    add_dictionary
    if [ -z "$missing" ]; then
        say "Everything is already installed."
    else
        say "Installing:$missing"
        say "You may be asked for your password."
        install_packages $missing
    fi
    offer_fedora_video
}

download() {
    if has curl; then
        curl -fsSL --retry 3 -o "$2" "$1"
    elif has wget; then
        wget -q -O "$2" "$1"
    else
        fail "Downloading the app needs curl or wget."
    fi
}

fetch_app() {
    step "Downloading $APP_NAME"
    download "$RELEASE_URL/$PACKAGE.tar.gz" "$work_dir/$PACKAGE.tar.gz" ||
        fail "The download failed. Check your connection, or see $REPOSITORY/releases"
    download "$RELEASE_URL/$PACKAGE.tar.gz.sha256" "$work_dir/$PACKAGE.tar.gz.sha256" ||
        fail "The checksum couldn't be downloaded, so nothing was installed."
    (cd "$work_dir" && sha256sum -c "$PACKAGE.tar.gz.sha256" >/dev/null 2>&1) ||
        fail "The download is damaged, so nothing was installed. Run the command again."
    tar -xzf "$work_dir/$PACKAGE.tar.gz" -C "$work_dir"
    [ -f "$work_dir/$PACKAGE/$APP" ] || fail "The download is missing the app, so nothing was installed."
}

place() {
    mkdir -p "$(dirname "$3")"
    cp "$2" "$3.new"
    chmod "$1" "$3.new"
    mv -f "$3.new" "$3"
}

refresh_menus() {
    if has gtk-update-icon-cache && [ -f "$icon_dir/index.theme" ]; then
        gtk-update-icon-cache -q -f -t "$icon_dir" 2>/dev/null || true
    fi
    if has update-desktop-database; then
        update-desktop-database -q "$data_home/applications" 2>/dev/null || true
    fi
}

write_menu_entry() {
    while IFS= read -r line; do
        case $line in
            Exec=*) printf 'Exec="%s"\n' "$(printf '%s' "$bin_dir/$APP" | sed 's/%/%%/g')" ;;
            TryExec=*) printf 'TryExec=%s\n' "$bin_dir/$APP" ;;
            *) printf '%s\n' "$line" ;;
        esac
    done
}

install_app() {
    source_dir=$work_dir/$PACKAGE
    place 755 "$source_dir/$APP" "$bin_dir/$APP"
    place 644 "$source_dir/$APP.svg" "$icon_dir/scalable/apps/$APP.svg"
    place 644 "$source_dir/$APP-symbolic.svg" "$icon_dir/scalable/apps/$APP-symbolic.svg"
    place 644 "$source_dir/$APP.png" "$icon_dir/256x256/apps/$APP.png"
    place 644 "$source_dir/LICENSE" "$data_home/licenses/$APP/LICENSE"
    place 644 "$source_dir/THIRD_PARTY_LICENSES.txt" "$data_home/licenses/$APP/THIRD_PARTY_LICENSES.txt"
    write_menu_entry <"$source_dir/$APP.desktop" >"$work_dir/menu.desktop"
    place 644 "$work_dir/menu.desktop" "$desktop_file"
    refresh_menus
}

is_running() {
    user=$(id -u)
    for process in /proc/[0-9]*; do
        if [ "$(cat "$process/comm" 2>/dev/null)" = "$APP" ] &&
            [ "$(stat -c %u "$process" 2>/dev/null)" = "$user" ]; then
            return 0
        fi
    done
    return 1
}

install_all() {
    check_system
    detect_distro
    work_dir=$(mktemp -d)
    install_dependencies
    fetch_app
    result=installed
    [ ! -e "$bin_dir/$APP" ] || result="up to date"
    install_app
    step "$APP_NAME is $result"
    if is_running; then
        say "It's open right now. Quit it and open it again to use the new version."
    else
        say "Open it from your app menu, or run: $bin_dir/$APP"
    fi
}

uninstall_all() {
    if is_running; then
        fail "$APP_NAME is open. Quit it, including from the system tray, and run this again."
    fi
    rm -f "${bin_dir:?}/${APP:?}"
    rm -f "${desktop_file:?}"
    rm -f "${config_home:?}/autostart/${APP:?}.desktop"
    rm -f "${icon_dir:?}/scalable/apps/${APP:?}.svg"
    rm -f "${icon_dir:?}/scalable/apps/${APP:?}-symbolic.svg"
    rm -f "${icon_dir:?}/256x256/apps/${APP:?}.png"
    rm -rf "${data_home:?}/licenses/${APP:?}"
    refresh_menus
    say "$APP_NAME was removed. System packages were left in place because other apps may use them."
    if [ "$1" = yes ]; then
        rm -rf "${data_home:?}/${APP:?}"
        rm -rf "${cache_home:?}/${APP:?}"
        rm -rf "${state_home:?}/${APP:?}"
        say "The chats saved on this computer were deleted. Your phone keeps everything."
        say "On your phone, open Linked devices and log this computer out."
    else
        say "Your chats are still in $data_home/$APP"
    fi
}

main() {
    action=install delete_data=no
    for option in "$@"; do
        case $option in
            --uninstall) action=uninstall ;;
            --delete-data) delete_data=yes ;;
            -h | --help)
                usage
                exit 0
                ;;
            *)
                usage >&2
                fail "Unknown option: $option"
                ;;
        esac
    done
    [ "$action" = uninstall ] || [ "$delete_data" = no ] || fail "--delete-data only works with --uninstall."
    [ "$(id -u)" -ne 0 ] || fail "Run this as your normal user, not as root. It asks for your password when needed."
    set_paths
    trap cleanup EXIT
    trap 'exit 130' INT
    trap 'exit 143' TERM
    if [ "$action" = install ]; then
        install_all
    else
        uninstall_all "$delete_data"
    fi
}

main "$@"
