# Architecture

## Crates and dependency direction

    whatsapp-rune-domain  <-  whatsapp-rune-backend  <-  whatsapp-rune (root app)

- **`crates/domain` (`whatsapp-rune-domain`)** — shared, Rune-free types: chats, messages, settings, and the `UiCommand` / `BackendEvent` bridge.
- **`crates/backend` (`whatsapp-rune-backend`)** — SQLite storage, the Tokio WhatsApp worker/protocol layer, and Rune-free media processing. Depends on `domain` only; no Rune crates.
- **root `whatsapp-rune` (`src/`)** — Rune UI, app runtime wiring, desktop integration (tray, notifications, clipboard), Rune-backed media adapters, and demo scenes. The only crate with Rune dependencies.

The UI thread never touches SQLite or the network. It dispatches `UiCommand` through the bridge; the worker runs on a background Tokio thread and answers with `BackendEvent`.

## Folder map

### `src/`

- `main.rs` — Rune app entry point, tooling flags (`--snap`, `--tree`, `--scene`), runtime init.
- `app/` — `runtime.rs` (director loop: polls backend bridge, notifier, tray, playback/recording sync), `worker.rs` (open store, spawn worker, own bridge), `playback.rs`, `recording.rs`, `dev_state.rs` (hot-restart state preservation), `demo/` (demo data builders and scenes).
- `ui/` — Rune views. Top-level files: `root.rs` (shell layout and overlay composition), `widgets.rs`, `typo.rs`, `nav_rail.rs`, and standalone overlays such as `contacts.rs`, `profile.rs`, `starred.rs`, `linking.rs`, `search.rs`, `media/`, `calls/`, `chat/`, `composer/`, `settings/`, `sidebar/`, `info_drawer/`, `menus/`, `format/`, `rich_cards/`, `status/`, `channels/`, `communities/`, `gallery/`, `group_admin/`.
- `ui/state/` — UI state machines and event handlers. `mod.rs` defines `AppUiState`; `events.rs` maps incoming `BackendEvent`s to state transitions; per-feature files (`chat_view.rs`, `composer.rs`, `chat_list.rs`, `search.rs`, `calls.rs`, `audio.rs`, `media.rs`, `settings.rs`, ...) hold their state/event/step logic; `machine.rs` has `Effect`/`SideEffect` and shared machines.
- `desktop/` — XDG paths, tray, notifications, clipboard, dropped files, ScreenCast portal.
- `media/` — Rune-backed adapters (`rune_backed/` audio, video, recorder, voip) plus shared media exports.
- `theme.rs` — colors, metrics, Rune-kit theme tokens.

### `crates/backend/src/`

- `storage/` — `mod.rs` defines the `ChatStore` trait and storage errors; `sqlite/` implements it split by table/concern (chats, messages, search, receipts, status, settings, ...); `sqlite/schema.rs` holds the baseline schema and `SCHEMA_VERSION`; `sqlite/migrations/` holds ordered migration steps and their tests; `comments.rs` caches comment payloads.
- `whatsapp/` — the protocol worker. `worker/` owns the Tokio task lifecycle, `commands/` routes `UiCommand`, `events.rs` pumps `whatsapp-rust` events, plus sync/durability/session; `ingest/` converts inbound wire events into store writes and side effects; `actions/` implements command handlers against `whatsapp-rust`; `outgoing/` handles sends, uploads, retries, previews; `convert/` maps wire messages to domain types; `notification_policy.rs` is the pure notification-routing table and `notifications.rs` formats payloads; `expiry.rs` holds disappearing-message expiry rules; `core/` holds shared worker state and linking; `jid.rs` normalizes JIDs; `voip/` handles calls; `test_support/` provides test rigs.
- `media/` — Rune-free media core: `core/` has cache, audio/video/recorder state machines and decoding, stickers, waveforms; `voip_audio.rs` defines audio I/O traits; `voip_video/` handles call video capture, screen-share capture, Annex-B H.264 encode/decode and camera discovery; `error.rs`.

## Which file do I touch?

| Change | Main files to touch |
|---|---|
| New UI screen or dialog | View in `src/ui/<area>/`, state/events in `src/ui/state/<area>.rs` (or `state/dialogs.rs`), compose in `src/ui/root.rs`, add to `has_blocking_modal` in `src/ui/state/dialogs.rs` if modal. Add a demo scene in `src/app/demo/scenes.rs` for visual checks. |
| New user action sent to WhatsApp | Add a `UiCommand` variant in `crates/domain/src/bridge/commands.rs`; dispatch it from UI/state; route it in `crates/backend/src/whatsapp/worker/commands/`; implement the protocol call in `crates/backend/src/whatsapp/actions/` (or `outgoing/` for sends); emit confirming `BackendEvent`s. |
| New backend event | Add a `BackendEvent` variant in `crates/domain/src/bridge/events.rs`; emit it from `crates/backend/src/whatsapp/worker/` or `actions/`/`ingest/`; handle it in `src/ui/state/events.rs` and the relevant state machine; update `src/app/runtime.rs` if it needs desktop side effects. |
| New DB column or migration | Update `crates/backend/src/storage/sqlite/schema.rs` and bump `SCHEMA_VERSION`; add a step in `crates/backend/src/storage/sqlite/migrations/mod.rs` plus SQL in `steps_early.rs`/`steps_late.rs` and a migration test; update queries in `crates/backend/src/storage/sqlite/*.rs` and the `ChatStore` trait in `crates/backend/src/storage/mod.rs`. |
| New protocol behaviour | Inbound: `crates/backend/src/whatsapp/ingest/` and `convert/mod.rs`; worker pump/lifecycle: `whatsapp/worker/`; outbound: `whatsapp/outgoing/`; protocol calls: `whatsapp/actions/`; keep JID rules in `whatsapp/jid.rs`. |
| New setting | Add a field with a serde default to `AppSettings` in `crates/domain/src/domain/settings.rs`; persistence is the JSON blob in `storage/sqlite/settings.rs`. Add UI state/events in `src/ui/state/settings.rs` and the control in `src/ui/settings/`; if it changes protocol behaviour, add a `UiCommand` and worker action. |
| New media type | Domain kinds/classification in `crates/domain/src/domain/media.rs`; Rune-free decode/cache/state in `crates/backend/src/media/core/`; download/upload/convert in `whatsapp/actions/media.rs`, `outgoing/attachment.rs`, `outgoing/imaging.rs`, `ingest/messages.rs`; rendering in `src/ui/media/` with state in `src/ui/state/media.rs` / `video.rs`; Rune-backed decoding/playback in `src/media/rune_backed/`. |

## State machines

Every non-trivial mode lives in an explicit state machine:

- **State** is an `enum` whose variants carry the data for that mode. Do not encode modes with `bool` flags, `Option` fields, or sentinel timestamps.
- **Event** is an `enum` describing everything that can happen to that state.
- **Step/transition** is a pure decision function that takes the state and event and returns the next state plus `Effect` values. Callers execute effects (`UiCommand`, toasts, store writes, side effects); the state machine itself does not perform I/O or mutate other state.

The UI convention is `State::step(&mut self, event) -> Effect` with `Effect { changed, sides: Vec<SideEffect> }`, defined in `src/ui/state/machine.rs`. Callers apply the result through `AppUiState::apply_effect` in `src/ui/state/core.rs`, which dispatches `SideEffect::Command(UiCommand)` and toasts.

Real example: `src/ui/state/selection.rs` defines `SelectionState { Inactive, Selecting { chat, ids } }`, `SelectionEvent`, and `SelectionState::step`, returning effects such as `DeleteForEveryone` commands. `AppUiState::selection_step` calls `step` then `apply_effect`; UI handlers only send events.

Backend transitions use the same shape, usually returning state and a vector of effects, for example `step_download(phase, event) -> (DownloadPhase, Vec<DownloadEffect>)` in `crates/backend/src/whatsapp/actions/media/state.rs`. The caller (`crates/backend/src/whatsapp/actions/media.rs`) executes the download effects. Shared UI helpers (`LoadState`, `DialogSlot`, `ConfirmPhase`, `EditPhase`, `DisclosurePhase`) live in `src/ui/state/machine.rs`.

## Tests

Tests live only under `crates/backend`:

- Protocol/worker/actions/ingest/outgoing/voip tests under `crates/backend/src/whatsapp/` (`tests.rs`, `actions/tests/`, `ingest/tests/`, `test_support/`).
- Storage and SQLite migration tests under `crates/backend/src/storage/` (`sqlite/**/tests.rs`, `sqlite/migrations/tests_early.rs`, `tests_late.rs`).

The root app and UI have no automated tests; verify UI changes with the headless scene tooling (`--snap`, `--tree`, `--scene`).
