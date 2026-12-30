# whatsapp-rune

A native desktop WhatsApp client for Linux, written in Rust. No Electron, no web view.

- UI: [Rune](https://github.com/anomalyco/rune), `rune-kit` components, `rune-notify` notifications
- Protocol: [`whatsapp-rust`](https://crates.io/crates/whatsapp-rust)
- Storage and search: `rusqlite` (bundled SQLite) with FTS5

> `whatsapp-rust` is an **unofficial** protocol client, not affiliated with or endorsed by
> WhatsApp or Meta. Using it may break WhatsApp's terms and could get an account restricted.

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/andy-spike/whatsapp-rune/main/install.sh | sh
```

You can [read the script](install.sh) first. It installs the app for your user in `~/.local`, adds
it to the app menu, and installs missing system packages, which is when it asks for your password.
Run it again to update. It needs a 64-bit Intel or AMD computer with glibc 2.35 or newer.

- **Tested on:** Ubuntu 22.04 and 24.04, Debian 12, Fedora and Arch. On other distributions it
  installs the app and lists the packages you need to add.
- **Fedora:** sending video in calls needs the full `ffmpeg` from RPM Fusion. The script asks before
  adding it.
- **Not installed:** GeoClue2, which only the "Use current location" button needs.

To remove the app, add `--uninstall`. Your chats stay unless you also add `--delete-data`:

```sh
curl -fsSL https://raw.githubusercontent.com/andy-spike/whatsapp-rune/main/install.sh | sh -s -- --uninstall
```

The app asks GitHub once a day whether a newer version exists. You can turn this off in
**Settings → About**.

## Build from source

A recent stable Rust (edition 2024), a C compiler, CMake, and these runtime libraries: Wayland or
X11, `libxkbcommon`, fontconfig, a Vulkan loader plus your GPU's driver, and ALSA or
PulseAudio/PipeWire for voice notes.

```sh
# Arch (pick the vulkan-* driver for your GPU)
sudo pacman -S base-devel cmake wayland libxkbcommon fontconfig vulkan-icd-loader vulkan-radeon alsa-lib libpulse
# Fedora
sudo dnf install gcc gcc-c++ cmake wayland-devel libxkbcommon-devel fontconfig vulkan-loader mesa-vulkan-drivers alsa-lib pulseaudio-libs
# Debian / Ubuntu
sudo apt install build-essential cmake libwayland-client0 libxkbcommon0 libfontconfig1 libvulkan1 mesa-vulkan-drivers libasound2 libpulse0
```

Optional desktop tools:

- `ffmpeg` (with `libx264`) and `ffprobe` on `PATH`: sending videos and animated GIFs,
  video calls, sending screen shares, taking photos, video playback/previews/posters, and GIF
  playback.
- GStreamer (`gst-launch-1.0`, `gst-inspect-1.0`) with PipeWire support plus the XDG ScreenCast
  portal: sending screen shares.
- GeoClue2 over D-Bus: the "Use current location" button in the location dialog.
- A Hunspell dictionary package (for example `hunspell-en-us`): spell check.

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

Before an update changes the message database, the app saves a copy next to it
(`whatsapp-app.db.backup-v<N>`). Only the latest copy is kept. It is deleted after 7 days or when
you log out.

The error log is in `~/.local/state/whatsapp-rune/logs/` (honouring `XDG_STATE_HOME`). It stays on
your computer and removes phone numbers, chat IDs, links and file paths. **Settings → About** opens
the folder and the problem report form.

### Features

- Chats and groups: direct and group chats, channels, communities, labels, stars,
  archived/locked chats, disappearing messages, drafts, scheduled messages, quick replies,
  polls, events with RSVP and extra guests, and interactive/business messages and orders.
- Media: images, GIFs, video and audio playback, voice notes, stickers, albums, view-once,
  documents, contact and location cards, a global media browser, storage management with
  per-chat media clearing and deletion, chat export to a ZIP file, and photo capture from a
  camera.
- Calls (experimental, including screen sharing): one-to-one and group voice/video calls, group grid, waiting room and admission,
  call links with preview and join, mute/speaker controls, reactions, raised hands, call
  history and favorite contacts. Sending a screen share is offered in group video calls and
  video call links; remote screen shares can be viewed.
- Status: text/photo/video statuses, viewers and reactions, audience controls, and an archive
  of your own statuses with viewers, likes, and delete-one/delete-all actions.
- Desktop: app lock with an Argon2id password, auto-lock, lockout and forgotten-password
  logout wiping local data; notification privacy; tray and start-at-login (optionally hidden);
  local Hunspell spell check; light/dark/system themes.

### Optional: `rune dev`

Install the CLI at the same Rune revision as the app:

```sh
cargo install --git https://github.com/anomalyco/rune --rev 88755652cd7e495d87e7ba2af0199b80e148bd85 rune-cli
rune dev
```

### Desktop entry and icon

```sh
cargo install --path .        # puts `whatsapp-rune` on PATH
./assets/install-desktop.sh
```

## Keyboard shortcuts

Every shortcut is listed in **Settings → Shortcuts**; `src/ui/shortcuts.rs` is the only
shortcut table. Defaults include `Ctrl+K` quick switcher, `Ctrl+Tab` / `Ctrl+Shift+Tab` next
and previous chat, `Ctrl+F` search in chat, `Ctrl+,` settings, `Ctrl+Alt+L` lock, `Enter` send,
`Shift+Enter` new line, and `Escape` close the topmost overlay.

## Test and preview

```sh
cargo test
cargo clippy --all-targets -- -D warnings
cargo run -- --snap preview.png --scene chat-dark
scripts/a11y_check.sh      # checks every scene for unnamed/unfocusable actions
```

`--snap` renders one scene with demo data to a PNG, without connecting.
List every scene with `cargo run -- --list-scenes`.

## Release

1. Set the new version in `Cargo.toml`, run `cargo check` to update `Cargo.lock`, and commit.
2. Push a matching tag, for example `v0.1.0-beta.1`.
3. GitHub builds the package on Ubuntu 22.04, tests `install.sh` on every supported distribution and
   creates a draft release.
4. Review the draft and publish it as the latest release, not as a pre-release: the install command
   and the update notice only see the latest release.

`scripts/build-release.sh` makes the same package locally, and
`scripts/test-install.sh ubuntu:24.04 dist` tests it in a container.

## Architecture

See [ARCHITECTURE.md](ARCHITECTURE.md) for the crate map, folder map and state-machine rules.
The UI thread never touches the network or database.

## Known limitations

- Sending a screen share is only offered in group video calls and video call links; one-to-one
  calls and voice calls do not offer it. Receiving remote screen shares is supported.
- Sending videos and animated GIFs, video calls, screen sharing and photo capture need `ffmpeg`
  on `PATH`; sending animated GIFs, calls and screen sharing also need `libx264`. Video playback,
  previews and posters need `ffmpeg` and `ffprobe`; GIF playback needs `ffmpeg`. Video calls and
  photo capture need a V4L2 camera (`/dev/video*`).
- Sending screen shares needs GStreamer (`gst-launch-1.0`, `gst-inspect-1.0`) with PipeWire
  support, `ffmpeg` with `libx264`, and the XDG ScreenCast desktop portal.
- "Use current location" needs GeoClue2 over D-Bus. Sending live location is not supported:
  the app sends static locations (typed coordinates, a map link, or the current position) and
  displays incoming live-location updates and cancellations.
- Spell check needs a Hunspell dictionary installed; without one the setting shows the missing
  package to install.
- Business catalogs and collections are not shown: `whatsapp-rust` requires a visitor catalog
  token for other businesses that the client does not obtain
  (`BusinessError::CatalogVisitorTokenRequired`).
- Call transfer is not offered: `whatsapp-rust` 0.9 exposes no call-transfer API.

## License

[MIT](LICENSE)

## Rune pin

Pinned to revision `88755652cd7e495d87e7ba2af0199b80e148bd85`. When bumping it, update `rune`,
`rune-kit`, `rune-notify` and every `[patch.crates-io]` entry in `Cargo.toml` together, then
check that `cargo check` reports no unused patches.
