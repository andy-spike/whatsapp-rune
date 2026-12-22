# whatsapp-rune

A native desktop WhatsApp client for Linux, written in Rust. No Electron, no web view.

- UI: [Rune](https://github.com/anomalyco/rune), `rune-kit` components, `rune-notify` notifications
- Protocol: [`whatsapp-rust`](https://crates.io/crates/whatsapp-rust)
- Storage and search: `rusqlite` (bundled SQLite) with FTS5

> `whatsapp-rust` is an **unofficial** protocol client, not affiliated with or endorsed by
> WhatsApp or Meta. Using it may break WhatsApp's terms and could get an account restricted.

## Prerequisites

A recent stable Rust (edition 2024), a C compiler, and these runtime libraries: Wayland or
X11, `libxkbcommon`, fontconfig, a Vulkan loader plus your GPU's driver, and ALSA or
PulseAudio/PipeWire for voice notes.

```sh
# Arch (pick the vulkan-* driver for your GPU)
sudo pacman -S base-devel wayland libxkbcommon fontconfig vulkan-icd-loader vulkan-radeon alsa-lib libpulse
# Fedora
sudo dnf install gcc wayland-devel libxkbcommon fontconfig vulkan-loader mesa-vulkan-drivers alsa-lib pulseaudio-libs
# Debian / Ubuntu
sudo apt install build-essential libwayland-client0 libxkbcommon0 libfontconfig1 libvulkan1 mesa-vulkan-drivers libasound2 libpulse0
```

The system tray needs a StatusNotifier host. Without one, closing the window quits.

## Run

```sh
cargo run              # debug
cargo run --release    # optimised
```

Link the app from your phone (Linked devices) with the QR code or a phone-number pairing code.

Data lives in `~/.local/share/whatsapp-rune/` (messages and session keys) and
`~/.cache/whatsapp-rune/` (media), honouring `XDG_DATA_HOME` and `XDG_CACHE_HOME`.
The databases are not encrypted.

### Desktop entry and icon

```sh
cargo install --path .        # puts `whatsapp-rune` on PATH
./assets/install-desktop.sh
```

### Optional: `rune dev`

Install the CLI at the same Rune revision as the app:

```sh
cargo install --git https://github.com/anomalyco/rune --rev 88755652cd7e495d87e7ba2af0199b80e148bd85 rune-cli
rune dev
```

## Keyboard shortcuts

| Keys | Action |
|---|---|
| `Ctrl+K` | Quick chat switcher (`↑`/`↓`, `Enter`) |
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | Next / previous chat (also `Ctrl+PgDn` / `Ctrl+PgUp`, `Alt+↓` / `Alt+↑`) |
| `Ctrl+1` … `Ctrl+9` | Open the nth chat in the list |
| `Ctrl+F` | Search in the open chat |
| `Ctrl+,` | Settings |
| `Ctrl+Shift+I` | Contact or group info |
| `Enter` | Send message |
| `Shift+Enter` | New line |
| `↑` / `↓` in sidebar search | Move through results, `Enter` opens |
| `Escape` | Close the topmost overlay, or cancel a reply or edit |

## Test and preview

```sh
cargo test
cargo clippy --all-targets -- -D warnings
cargo run -- --snap preview.png --scene chat-dark
```

`--snap` renders one scene with demo data to a PNG, without connecting.
List every scene with `cargo run -- --list-scenes`.

## Architecture

| Module | Role |
|---|---|
| `domain` | Shared types: chats, messages, settings |
| `bridge` | Channels: `UiCommand` to the worker, `BackendEvent` back |
| `storage` | `ChatStore` trait and the SQLite/FTS5 implementation |
| `whatsapp` | Worker thread (Tokio) that owns the protocol client |
| `media` | Playback, voice recording, media cache, safe file opening |
| `desktop` | XDG paths, tray, notifications, clipboard, dropped files |
| `ui` | `AppUiState` and the Rune views |
| `app` | Runtime wiring, lifecycle hooks, demo scenes |

The UI thread never touches the network or database.

## Known limitations

- Calls (one-to-one, group and call links) carry video and need `ffmpeg` with `libx264` on `PATH` and a V4L2 camera (`/dev/video*`).
- Sending screen shares needs GStreamer (`gst-launch-1.0`, `gst-inspect-1.0`) with PipeWire support, `ffmpeg` with `libx264`, and the XDG ScreenCast desktop portal.
- Video playback needs `ffmpeg` on `PATH`.
- Business catalogs and collections are not shown: `whatsapp-rust` requires a visitor catalog token for other businesses that the client does not obtain (`BusinessError::CatalogVisitorTokenRequired`).

## Rune pin

Pinned to revision `88755652cd7e495d87e7ba2af0199b80e148bd85`. When bumping it, update `rune`,
`rune-kit`, `rune-notify` and every `[patch.crates-io]` entry in `Cargo.toml` together, then
check that `cargo check` reports no unused patches.
