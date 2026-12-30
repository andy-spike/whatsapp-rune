# WhatsApp Rune

A native WhatsApp desktop client for Linux, built with Rust and [Rune](https://github.com/anomalyco/rune). No Electron, no web view.

WhatsApp Rune is currently in **beta**. Daily messaging works as a companion device linked to your phone, with local SQLite + FTS5 search, native notifications, and a lightweight footprint.

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/andy-spike/whatsapp-rune/main/install.sh | sh
```

You can [read the script](install.sh) before running it. It installs the app for your user in `~/.local`, adds an entry to your application menu, and installs any missing system packages (prompting for your password only when packages need to be added).

- **Requirements:** Linux on 64-bit Intel/AMD (`x86_64`) with `glibc 2.35` or newer.
- **Tested distributions:** Ubuntu 22.04 and 24.04, Debian 12, Fedora, and Arch. On other distributions, the app still installs and prints the packages you need to add manually.
- **Fedora note:** sending video in calls requires full `ffmpeg` from RPM Fusion; the installer asks before enabling it.

### Update

Run the same install command again:

```sh
curl -fsSL https://raw.githubusercontent.com/andy-spike/whatsapp-rune/main/install.sh | sh
```

The app checks GitHub once a day for newer versions and lets you know in-app. You can turn this off in **Settings -> About**.

### Uninstall

Remove the app while keeping your local chats:

```sh
curl -fsSL https://raw.githubusercontent.com/andy-spike/whatsapp-rune/main/install.sh | sh -s -- --uninstall
```

Remove the app **and** delete local chats, cache, and logs from this computer (your phone keeps everything):

```sh
curl -fsSL https://raw.githubusercontent.com/andy-spike/whatsapp-rune/main/install.sh | sh -s -- --uninstall --delete-data
```

## Getting started

1. Open **WhatsApp Rune** from your app menu (or run `~/.local/bin/whatsapp-rune`).
2. On your phone, go to **WhatsApp -> Linked devices -> Link a device**.
3. Scan the QR code or use a phone-number pairing code.

## Features

- **Messaging:** 1:1 chats, groups, communities, channels, replies, edits, delete for everyone, reactions, stars, labels, archived/locked chats, disappearing messages, drafts, scheduled messages, polls, events (with RSVP), and quick replies.
- **Media:** photos (standard and HD, with EXIF metadata stripped on upload), videos, animated GIFs, voice notes (OGG/Opus), stickers, albums, view-once media, documents, contact/location cards, camera capture, global media browser, storage manager, and ZIP chat export.
- **Status:** view and post text, photo, and video statuses, manage audience settings, and browse your own status archive with viewers and likes.
- **Desktop integration:** system tray (StatusNotifier), native notifications with quick reply and privacy controls, start at login, App Lock (Argon2id password, auto-lock, and lockout), Chat Lock, local Hunspell spell check, and light/dark/system themes.
- **Calls (experimental):** 1:1 and group voice/video calls, call links, waiting rooms, mute/speaker controls, raised hands, reactions, and screen sharing.

## Keyboard shortcuts

Every shortcut is listed in **Settings -> Shortcuts**. Common defaults:

- `Ctrl+K` — quick switcher
- `Ctrl+Tab` / `Ctrl+Shift+Tab` — next / previous chat
- `Ctrl+F` — search in current chat
- `Ctrl+,` — settings
- `Ctrl+Alt+L` — lock app
- `Enter` / `Shift+Enter` — send / new line
- `Escape` — close the topmost overlay

## Logs and bug reports

Error logs are stored locally in `~/.local/state/whatsapp-rune/logs/` (honouring `XDG_STATE_HOME`). They never leave your machine and automatically redact phone numbers, chat IDs, URLs, and file paths.

You can open the log folder or start a pre-filled bug report directly from **Settings -> About**.

## Build from source

Requires recent stable Rust (edition 2024), a C/C++ compiler, CMake, and standard desktop runtime libraries (Wayland or X11, `libxkbcommon`, `fontconfig`, Vulkan loader + GPU driver, and ALSA or PulseAudio/PipeWire):

```sh
# Arch (pick the vulkan-* driver matching your GPU)
sudo pacman -S base-devel cmake wayland libxkbcommon fontconfig vulkan-icd-loader vulkan-radeon alsa-lib libpulse

# Fedora
sudo dnf install gcc gcc-c++ cmake wayland-devel libxkbcommon-devel fontconfig vulkan-loader mesa-vulkan-drivers alsa-lib pulseaudio-libs

# Debian / Ubuntu
sudo apt install build-essential cmake libwayland-client0 libxkbcommon0 libfontconfig1 libvulkan1 mesa-vulkan-drivers libasound2 libpulse0
```

Run from a checkout:

```sh
cargo run --release
```

Install the binary and desktop entry from source:

```sh
cargo install --path .
./assets/install-desktop.sh
```

### Development

- See [ARCHITECTURE.md](ARCHITECTURE.md) for the crate layout and design rules. The UI thread never touches the network or database.
- Verify changes locally:

```sh
scripts/guardrails.sh
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
scripts/a11y_check.sh
```

- Headless UI snapshots (no login needed): `cargo run -- --list-scenes` and `cargo run -- --snap preview.png --scene chat-dark --settle`.
- Optional live reload with `rune dev`:

```sh
cargo install --git https://github.com/anomalyco/rune --rev 88755652cd7e495d87e7ba2af0199b80e148bd85 rune-cli
rune dev
```

- **Release process:** update the version in `Cargo.toml`, run `cargo check` to refresh `Cargo.lock`, commit, and push a matching tag (e.g. `v0.1.0`). GitHub Actions builds the Ubuntu 22.04 package, runs install tests across 5 distributions, and creates a draft release. Publish it as the latest release (not a GitHub pre-release) so `install.sh` and update checks find it.
- **Rune pin:** pinned to `88755652cd7e495d87e7ba2af0199b80e148bd85` in `Cargo.toml` (`rune`, `rune-kit`, `rune-notify`, `rune-dbus`).

## Good to know

- **Unofficial client:** WhatsApp Rune uses [`whatsapp-rust`](https://crates.io/crates/whatsapp-rust) and is not affiliated with or endorsed by WhatsApp or Meta. Third-party protocol clients fall outside WhatsApp's official terms of service, which carries a risk of temporary or permanent account restrictions.
- **Beta software:** Core messaging is ready for everyday testing, while voice/video calls and screen sharing are still experimental. Expect rough edges and report issues you run into.
- **Local data on disk:** Messages and session keys are stored in `~/.local/share/whatsapp-rune/` and cached media in `~/.cache/whatsapp-rune/` (honouring `XDG_DATA_HOME` and `XDG_CACHE_HOME`). The local SQLite databases are not encrypted on disk; rely on your system's full-disk encryption and in-app App Lock if you share your computer. Before schema upgrades, a temporary backup (`whatsapp-app.db.backup-v<N>`) is kept for up to 7 days or until you log out.
- **Optional desktop tools:**
  - `ffmpeg` (with `libx264`) and `ffprobe`: video/GIF sending and playback, video calls, screen sharing, and camera capture (video calls and camera also need a V4L2 `/dev/video*` device).
  - GStreamer (`gst-launch-1.0`, `gst-inspect-1.0`) with PipeWire + XDG ScreenCast portal: sending screen shares (available in group video calls and video call links; receiving works anywhere).
  - GeoClue2 over D-Bus (not auto-installed): the "Use current location" button.
  - A Hunspell dictionary package (e.g. `hunspell-en-us`): spell check.
  - A StatusNotifier tray host: keeps the app running in the tray when closed (without one, closing the window quits).
- **Current protocol limitations:** Outgoing live location sharing (incoming live locations are displayed), third-party business catalogs, and call transfer are not supported by the underlying protocol layer.

## License

[MIT](LICENSE)
