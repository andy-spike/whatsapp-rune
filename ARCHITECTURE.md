# Architecture

## Crates and dependency direction

    whatsapp-rune-domain  <-  whatsapp-rune-backend  <-  whatsapp-rune (root app)

- **`crates/domain` (`whatsapp-rune-domain`)** — shared, Rune-free types: chats, messages, settings, app-lock crypto, and the `UiCommand` / `BackendEvent` bridge.
- **`crates/backend` (`whatsapp-rune-backend`)** — SQLite storage, the Tokio WhatsApp worker/protocol layer, Rune-free media processing, and chat ZIP export. Depends on `domain` only; no Rune crates.
- **root `whatsapp-rune` (`src/`)** — Rune UI, app runtime wiring, desktop integration (tray, notifications, clipboard, dropped files, autostart, GeoClue2 location, ScreenCast portal), Rune-backed media adapters, and demo scenes. The only crate with Rune dependencies.

The UI thread never touches SQLite or the network. It dispatches `UiCommand` through the bridge; the worker runs on a background Tokio thread and answers with `BackendEvent`.

## Folder map

### `src/`

- `main.rs` — Rune app entry point, tooling flags (`--snap`, `--tree`, `--scene`), runtime init.
- `app/` — `runtime.rs` (director loop: polls backend bridge, notifier, tray, playback/recording and camera sync), `worker.rs` (open store, spawn worker, own bridge), `camera.rs` (photo-camera lifecycle against `PhotoCamera`), `playback.rs`, `recording.rs`, `dev_state.rs` (hot-restart state preservation), `logging.rs` (console and private file logging, crash records), `demo/` (demo data builders and scenes).
- `ui/` — Rune views. Top-level files: `root.rs` (shell layout and overlay composition), `widgets.rs`, `typo.rs`, `nav_rail.rs`, `shortcuts.rs` (single keyboard shortcut table and global routing), and standalone overlays such as `app_lock.rs`, `contacts.rs`, `profile.rs`, `starred.rs`, `linking.rs`, `search.rs`, `camera.rs`, `export.rs`, `global_media.rs`, `storage.rs`, `media/`, `calls/`, `chat/`, `composer/`, `settings/`, `sidebar/`, `info_drawer/`, `menus/`, `format/`, `rich_cards/`, `status/`, `channels/`, `communities/`, `gallery/`, `group_admin/`.
- `ui/state/` — UI state machines and event handlers. `mod.rs` defines `AppUiState`; `events.rs` maps incoming `BackendEvent`s to state transitions; per-feature files (`chat_view.rs`, `composer.rs`, `chat_list.rs`, `search.rs`, `calls.rs`, `call/` link dialog and reactions, `audio.rs`, `media.rs`, `settings.rs`, ...) hold their state/event/step logic; `app_lock/` holds lock state, crypto requests and password setup; `media_ops/` holds camera, global media view, export and storage state machines; `machine.rs` has `Effect`/`SideEffect` and shared machines.
- `desktop/` — XDG paths, app identity and problem reports (`support.rs`), tray, notifications, clipboard, dropped files, autostart desktop entry, GeoClue2 location lookup, ScreenCast portal.
- `media/` — Rune-backed adapters (`rune_backed/` audio, video, recorder, voip audio/video), Rune-free media re-exports, video/GIF/image helpers.
- `theme.rs` — colors, metrics, Rune-kit theme tokens.

### `crates/backend/src/`

- `diagnostics.rs` — the size-limited error log and its redaction of phone numbers, IDs, links and paths.
- `updates.rs` — asks GitHub for the latest release and compares versions; `whatsapp/worker/updates.rs` schedules it.
- `export.rs` — chat export to a private temporary ZIP (chat text, media, exclusions, cancellation) with `export/tests.rs`.
- `storage/` — `mod.rs` re-exports storage types and errors; `sqlite/` implements `SqliteChatStore` directly via inherent `impl SqliteChatStore` blocks split by table/concern (chats, messages, search, receipts, status, storage/media views, pending file deletes, settings, ...); `sqlite/schema.rs` holds the baseline schema and `SCHEMA_VERSION`; `sqlite/migrations/` holds ordered migration steps and their tests; `sqlite/backup.rs` copies the database before a migration and removes old copies; `comments.rs` caches comment payloads.
- `whatsapp/` — the protocol worker. `worker/` owns the Tokio task lifecycle, `commands/` routes `UiCommand`, `events.rs` pumps `whatsapp-rust` events, plus sync/durability/session; `ingest/` converts inbound wire events into store writes and side effects; `actions/` implements command handlers against `whatsapp-rust` (including `export`, `storage`, `media_view`, status archive and call-link actions); `outgoing/` handles sends, uploads, retries, previews; `convert/` maps wire messages to domain types; `notification_policy.rs` is the pure notification-routing table and `notifications.rs` formats payloads; `expiry.rs` holds disappearing-message expiry rules; `core/` holds shared worker state and linking; `jid.rs` normalizes JIDs; `voip/` handles calls, call links, waiting room, reactions and screen-share control; `test_support/` provides test rigs.
- `media/` — Rune-free media core: `core/` has cache, audio/video/recorder state machines and ffmpeg-based decoding, stickers, waveforms; `photo_camera.rs` captures photos via ffmpeg; `voip_audio.rs` defines audio I/O traits; `voip_video/` handles call video capture, screen-share capture (GStreamer/PipeWire + portal + ffmpeg), Annex-B H.264 encode/decode and camera discovery; `error.rs`.

## Which file do I touch?

| Change | Main files to touch |
|---|---|
| New UI screen or dialog | View in `src/ui/<area>/`, state/events in `src/ui/state/<area>.rs` (or `state/dialogs.rs`), compose in `src/ui/root.rs`, add to `has_blocking_modal` in `src/ui/state/dialogs.rs` if modal. Add a demo scene in `src/app/demo/scenes.rs` for visual checks. |
| New user action sent to WhatsApp | Add a `UiCommand` variant in `crates/domain/src/bridge/commands.rs`; dispatch it from UI/state; route it in `crates/backend/src/whatsapp/worker/commands/`; implement the protocol call in `crates/backend/src/whatsapp/actions/` (or `outgoing/` for sends); emit confirming `BackendEvent`s. |
| New backend event | Add a `BackendEvent` variant in `crates/domain/src/bridge/events.rs`; emit it from `crates/backend/src/whatsapp/worker/` or `actions/`/`ingest/`; handle it in `src/ui/state/events.rs` and the relevant state machine; update `src/app/runtime.rs` if it needs desktop side effects. |
| New DB column or migration | Update `crates/backend/src/storage/sqlite/schema.rs` and bump `SCHEMA_VERSION`; add a step in `crates/backend/src/storage/sqlite/migrations/mod.rs` plus SQL in `steps_early.rs`/`steps_late.rs` and a migration test; update queries and `impl SqliteChatStore` methods in `crates/backend/src/storage/sqlite/*.rs`. |
| New protocol behaviour | Inbound: `crates/backend/src/whatsapp/ingest/` and `convert/mod.rs`; worker pump/lifecycle: `whatsapp/worker/`; outbound: `whatsapp/outgoing/`; protocol calls: `whatsapp/actions/`; keep JID rules in `whatsapp/jid.rs`. |
| New setting | Add a field with a serde default to `AppSettings` in `crates/domain/src/domain/settings.rs`; persistence is the JSON blob in `storage/sqlite/settings.rs`. Add UI state/events in `src/ui/state/settings.rs` and the control in `src/ui/settings/`; if it changes protocol behaviour, add a `UiCommand` and worker action. |
| New media type | Domain kinds/classification in `crates/domain/src/domain/media.rs`; Rune-free decode/cache/state in `crates/backend/src/media/core/`; download/upload/convert in `whatsapp/actions/media.rs`, `outgoing/attachment.rs`, `outgoing/imaging.rs`, `ingest/messages.rs`; rendering in `src/ui/media/` with state in `src/ui/state/media.rs` / `video.rs`; Rune-backed decoding/playback in `src/media/rune_backed/`. |
| Storage, export or global media | Views in `src/ui/storage.rs`, `src/ui/export.rs`, `src/ui/global_media/`; state machines in `src/ui/state/media_ops/`; backend `actions/storage.rs`, `actions/export.rs`, `actions/media_view.rs`, query helpers in `export.rs` and `storage/sqlite/{storage,media_view,export,pending_files}.rs`. |
| Calls, call links or screen share | UI in `src/ui/active_call*.rs`, `src/ui/calls/`; state in `src/ui/state/calls.rs` and `state/call/`; backend `whatsapp/voip/` and `worker/commands/channels.rs`; screen capture in `media/voip_video/screen.rs`. |
| App lock, spell check or shortcuts | State in `src/ui/state/app_lock/`, views in `src/ui/app_lock.rs`, `src/ui/settings/{app_lock,spell_check,shortcuts}.rs`; shortcut table/routing in `src/ui/shortcuts.rs`; backend crypto and wipe handling in `crates/domain/src/domain/app_lock.rs` and `whatsapp/core/mod.rs`. |

## State machines

Every non-trivial mode lives in an explicit state machine:

- **State** is an `enum` whose variants carry the data for that mode. Do not encode modes with `bool` flags, `Option` fields, or sentinel timestamps.
- **Event** is an `enum` describing everything that can happen to that state.
- **Step/transition** is a pure decision function that takes the state and event and returns the next state plus `Effect` values. Callers execute effects (`UiCommand`, toasts, store writes, side effects); the state machine itself does not perform I/O or mutate other state.

The UI convention is `State::step(&mut self, event) -> Effect` with `Effect { changed, sides: Vec<SideEffect> }`, defined in `src/ui/state/machine.rs`. Callers apply the result through `AppUiState::apply_effect` in `src/ui/state/core.rs`, which dispatches `SideEffect::Command(UiCommand)` and toasts.

Real example: `src/ui/state/selection.rs` defines `SelectionState { Inactive, Selecting { chat, ids } }`, `SelectionEvent`, and `SelectionState::step`, returning effects such as `DeleteForEveryone` commands. `AppUiState::selection_step` calls `step` then `apply_effect`; UI handlers only send events.

Backend transitions use the same shape, usually returning state and a vector of effects, for example `step_download(phase, event) -> (DownloadPhase, Vec<DownloadEffect>)` in `crates/backend/src/whatsapp/actions/media/state.rs`. The caller (`crates/backend/src/whatsapp/actions/media.rs`) executes the download effects. Other examples: `AppLockState` in `src/ui/state/app_lock/mod.rs`, `ExportState` in `src/ui/state/media_ops/export.rs`, `StorageState` in `src/ui/state/media_ops/storage.rs`, call slots and local video in `crates/backend/src/whatsapp/voip/`. Shared UI helpers (`LoadState`, `DialogSlot`, `ConfirmPhase`, `EditPhase`, `DisclosurePhase`) live in `src/ui/state/machine.rs`.

## Runtime integrations and limits

- Calls, photo capture and screen sharing use `ffmpeg` on `PATH`; video calls and screen shares require `libx264`, and V4L2 cameras are discovered under `/dev/video*`. Video playback, previews and posters call `ffmpeg`/`ffprobe`; GIF playback calls `ffmpeg`.
- Sending a screen share requires GStreamer (`gst-launch-1.0`, `gst-inspect-1.0`) with `pipewiresrc` plus the XDG ScreenCast portal. The UI offers screen sharing only when `call.is_group && call.is_video` (`src/ui/active_call_view.rs`), and the backend checks the group call is a video call (`crates/backend/src/whatsapp/voip/screen_actions.rs`); received screen shares are rendered as video.
- The "Use current location" action talks to GeoClue2 over D-Bus in `src/desktop/location.rs`. Outgoing locations are static `LocationMessage`s; incoming live-location updates and cancellations are converted and shown as live-location cards, but sending live location is not implemented.
- Spell check uses `rune::spell` with system Hunspell dictionaries; missing dictionaries are detected in `src/ui/settings/spell_check.rs` and reported with the package name.
- Business catalogs/collections are not requested because `whatsapp-rust` returns `BusinessError::CatalogVisitorTokenRequired` for other businesses; call transfer is absent because `whatsapp-rust` 0.9 exposes no call-transfer API. App lock hashes use Argon2id in `crates/domain/src/domain/app_lock.rs`.

## Tests

Tests live only under `crates/backend`:

- Protocol/worker/actions/ingest/outgoing/voip tests under `crates/backend/src/whatsapp/` (`tests.rs`, `actions/tests/`, `ingest/tests/`, `test_support/`).
- Export tests under `crates/backend/src/export/tests.rs`.
- Storage and SQLite migration tests under `crates/backend/src/storage/` (`sqlite/**/tests.rs`, `sqlite/migrations/tests_early.rs`, `tests_late.rs`).

The root app and UI have no automated tests; verify UI changes with the headless scene tooling (`--snap`, `--tree`, `--scene`) and `scripts/a11y_check.sh`.
