# Agent Development Rules (`whatsapp-rune`)

- **Workspace layout:** This is a 3-crate Cargo workspace. Edit `src/ui/**`, `src/app/**`, `src/desktop/**`, `src/theme.rs`, and `src/media/rune_backed/**` in the root `whatsapp-rune` package for UI and Rune-backed behavior. Edit `crates/backend` (`whatsapp-rune-backend`) for SQLite storage, WhatsApp protocol/worker logic, and Rune-free media core. Edit `crates/domain` (`whatsapp-rune-domain`) for shared domain types and bridge commands/events. Keep Rune dependencies in the root package only; the backend and domain crates must stay Rune-free.
- **Live watch-and-reload loop:** Whenever actively developing or iterating on this application, keep `rune dev --no-interactive` running as a background daemon (`IsDaemon: true`) so the user can see live UI/behavior updates on their desktop as changes are made.
  - Set `RUNE_DEV_JOBS=10` for faster rebuilds.
  - In headless agent shells where `WAYLAND_DISPLAY` and `DISPLAY` are unset, pass the active Wayland socket from `${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/wayland-*` (for example `WAYLAND_DISPLAY=wayland-1 DISPLAY=:0 RUNE_DEV_JOBS=10 rune dev --no-interactive`) so the window opens on the desktop.
  - Prefix `GLIBC_TUNABLES=glibc.rtld.optional_static_tls=65536`. Without it every hot patch fails with `cannot allocate memory in static TLS block` and the window silently keeps running stale code; check the log for `did not load` after edits.
  - With `dioxus-cli 0.7.10` (`dx`) installed, edits to function bodies inside `[dev] patch` globs in `rune.toml` hot-patch live without restarting or disconnecting WhatsApp; structural edits restart automatically while preserving active chat, filter, and draft state via `App::dev_state`.
- **Fast headless UI verification:** Verify UI changes quickly without a display server using Rune's built-in tooling flags on `target/debug/whatsapp-rune`:
  - `target/debug/whatsapp-rune --list-scenes`
  - `target/debug/whatsapp-rune --snap <path.png> --scene <name> --settle`
  - `target/debug/whatsapp-rune --tree <path.json> --scene <name> --settle`
- **No comments in code:** Do not write comments of any kind (`//`, `/* ... */`, `///`, or `//!`) anywhere in the codebase. Code is the documentation; keep names, types, and structure self-explanatory instead.
- **Testing philosophy:** Tests exist only for the WhatsApp protocol layer (`crates/backend/src/whatsapp/`), storage, and SQLite migrations (`crates/backend/src/storage/`). Do not add UI, app, media, desktop, formatting, or end-to-end tests. Verify visual and interactive UI behavior with Rune's `--snap` / `--tree` / `--script` tooling instead. `cargo test -p whatsapp-rune-backend` runs all tests without compiling the UI.
- **Verification before finishing changes:** Keep `rune check --pins-only`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace` green.
- **Core invariants:**
  - Never log `UiCommand`, `BackendEvent`, or `AuthPrompt` with `{:?}` (contains message text and pairing secrets).
  - All `i64` timestamps in domain/storage are Unix **seconds** (convert `whatsapp-rust` millisecond mute times to seconds / `MUTED_FOREVER`).
  - Canonicalize `@lid` JIDs using `sender_alt` / `recipient_alt` and strip device suffixes with `to_non_ad_string()` before creating `ChatId` / `UserId`.
  - Keep the app SQLite database and `whatsapp-rust`'s session database as separate files.
