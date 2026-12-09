# Contracts and API notes

Versions: `whatsapp-rust` 0.8.0, `rusqlite` 0.43.0 (`libsqlite3-sys` 0.40.0), `tokio` 1.54.1,
Rune / `rune-kit` / `rune-notify` at `4c118ea1a8c8`. Every call below type-checked against these.

## Rules

- **Do not edit `Cargo.toml`.** Every v1 dependency is declared.
- Frozen: `src/domain`, `src/bridge.rs`, `src/theme.rs`, the `ChatStore` trait and `StorageError`.
  A change there needs the coordinator.
- Ownership: `src/storage/**` (add e.g. `sqlite.rs` and its `pub mod` line), `src/whatsapp/**`,
  `src/media/**`, `src/desktop/**`, `src/ui/**`. Do not edit another subsystem's directory.
- `src/main.rs`, `src/state.rs`, `src/view.rs` are still the placeholder shell. Whoever wires the
  app replaces them with `ui`; no one else touches them.
- All `i64` timestamps are Unix **seconds**.
- Never log `UiCommand`, `BackendEvent` or `AuthPrompt` with `{:?}`: message text and pairing secrets.

## Wiring

```rust
use whatsapp_rune::bridge::{self, AppBridge, BackendEvent, UiCommand, WorkerBridge};

// AppSpec::setup runs once with the waker (a no-op headless).
fn setup(s: &mut State, wake: rune::Waker) {
    let (app, worker) = bridge::channel(Some(wake));
    // spawn a thread with a tokio multi-thread runtime that runs the worker with `worker`
}
// AppSpec::poll: app.drain_events(&mut buf); apply; return true if state changed.
// worker: while let Some(cmd) = worker.recv_command().await { .. }
//         spawned tasks use `worker.sink().emit(event)`.
```

`ChatStore` is synchronous and `Send + Sync`: a `rusqlite::Connection` impl needs a `Mutex`.
The app database and `whatsapp-rust`'s session database are **separate files**.
FTS5 works with plain `bundled`; pass user input through `storage::fts5_query`.
Pagination uses `MessageCursor { timestamp, id }`, not a bare timestamp.

## whatsapp-rust 0.8

```rust
use whatsapp_rust::prelude::*; // Bot, Client, SqliteStore, wa, MessageExt, MessageBuilderExt
use whatsapp_rust::{Jid, MessageId, MessageRef, EditRequest, SendRequest, SendOptions};
use whatsapp_rust::wacore_binary::JidExt; // needed for jid.is_group()
use whatsapp_rust::types::events::{ChannelEventHandler, Event, EventHandler, EventKind};
use whatsapp_rust::download::{DownloadLimits, MediaType};
use whatsapp_rust::upload::UploadOptions;
use whatsapp_rust::pair_code::PairCodeOptions;
use whatsapp_rust::waproto::{codec, protobuf::{Message as _, MessageField}};
```

### Start, link, stop

```rust
let bot = Bot::builder()
    .with_backend(SqliteStore::open(path_str).await?)
    .with_event_handler(handler) // impl EventHandler: fn handle_event(&self, Arc<Event>)
    .build().await?;
let client: Arc<Client> = bot.client();
let handle = bot.spawn();            // connects and auto-reconnects; QR events start if unlinked

client.pair_with_code(PairCodeOptions { phone_number, ..Default::default() }).await?; // -> String
client.cancel_pair_code().await;
client.logout().await;               // -> LogoutReport
handle.shutdown().await;             // or client.shutdown().await
```

Closure alternatives: `.on_event(|ev, client| async {})`, `.on_event_for(&[EventKind::..], ..)`,
`.on_qr_code(|code, timeout| ..)`, `.on_message(|ctx| ..)`, `.on_connected`, `.on_logged_out`.
Closure handlers run **concurrently, unordered** by default (queue 256). For storage writes use
`with_event_handler`, which runs inline: push into an unbounded channel and return.
`ChannelEventHandler::unbounded()` gives `(Arc<Self>, Receiver<Arc<Event>>)`; the `Arc` needs a
newtype implementing `EventHandler` to be registered.

### Events (`Event`, non-exhaustive in practice: always have `_ =>`)

| Variant | Useful fields |
| --- | --- |
| `PairingQrCode` | `code: String`, `timeout: Duration` |
| `PairingCode`, `PairingCodeError`, `PairingQrCodesExhausted` | code / failure |
| `PairSuccess`, `PairError` | `id`, `lid` |
| `Connected`, `Disconnected { reason }`, `LoggedOut`, `StreamReplaced`, `ConnectFailure`, `TemporaryBan`, `ClientOutdated` | |
| `Messages(MessageBatch)` | `messages: Arc<[InboundMessage { message: Arc<wa::Message>, info: Arc<MessageInfo>, .. }]>` |
| `Receipt` | `source`, `message_ids`, `timestamp`, `r#type: ReceiptType` (`Delivered`, `Read`, `ReadSelf`, `Played`, ..) |
| `ServerAck` | server accepted our send (`Sent`) |
| `ChatPresence` | `source`, `state: ChatActivity::{Typing, RecordingAudio, Idle}` |
| `Presence` | `from`, `status`, `last_seen: Option<Timestamp>` |
| `HistorySync(Box<LazyHistorySync>)` | `.get() -> Option<&wa::HistorySync>`, `.progress()`, `.stream()` for low memory |
| `OfflineSyncPreview`, `OfflineSyncCompleted` | sync progress |
| `PinUpdate` / `MuteUpdate` / `ArchiveUpdate` | `jid`, `action.pinned` / `action.muted`, `action.mute_end_timestamp` / `action.archived` |
| `StarUpdate`, `DeleteMessageForMeUpdate` | `chat_jid`, `message_id`, `from_me`, `action` |
| `MarkChatAsReadUpdate`, `DeleteChatUpdate`, `ClearChatUpdate` | `jid`, `action` |
| `ContactUpdate`, `GroupUpdate`, `PictureUpdate`, `SelfPushNameUpdated` | |

`MessageInfo`: `source { chat, sender, is_from_me, is_group, sender_alt, recipient_alt }`,
`id` (`.as_str()`), `timestamp` (`.as_secs()`, `.as_millis()`), `push_name`, `edit: EditAttribute`.

History: `hs.conversations[..]` has `id: String`, `name`, `unread_count`, `archived`, `pinned`,
`mute_end_time`, `conversation_timestamp`, `messages[].message.as_option()` →
`{ key, message_timestamp, message, push_name }`.

Reading content: `msg.get_base_message()` first (unwraps ephemeral / view-once), then
`.text_content()`, `.get_caption()`, `.context_info()`, `image_message.as_option()` etc.
Edits, revokes and reactions arrive as messages too (`protocol_message`, `reaction_message`).

### Sending and actions

```rust
let r = client.send_text(jid.clone(), "hi").await?;          // r.message_id.as_str()
client.send(SendRequest::new(&jid, msg)                      // pick the id up front
    .with_options(SendOptions::default().with_message_id(MessageId::new(id)?))).await?;
client.forward_message(to, &original_wa_message).await?;

let target = MessageRef::new(&chat, MessageId::new(id)?, Some(&sender), from_me)?;
// or MessageRef::from_info(&info). Sender is required for incoming group messages.
client.send_reaction(&target, "👍").await?;                   // "" removes
client.edit_message(EditRequest::new(target, wa::Message::text("new"))).await?;
client.revoke_message(&target).await?;                        // delete for everyone
client.mark_as_read(&chat, group_sender_or_none, &["ID"]).await?;

let a = client.chat_actions();
a.delete_message_for_me(&target, true /*media*/, None).await?;
a.star_message(&target).await?;       a.unstar_message(&target).await?;
a.pin_chat(&jid).await?;              a.unpin_chat(&jid).await?;
a.mute_chat(&jid).await?;             a.mute_chat_until(&jid, end_ms).await?;  a.unmute_chat(&jid).await?;
a.archive_chat(&jid, None).await?;    a.unarchive_chat(&jid, None).await?;
a.mark_chat_as_read(&jid, false, None).await?;
a.delete_chat(&jid, true, None).await?;

client.chatstate().send_composing(&jid).await?;   // send_recording, send_paused
client.presence().set_available().await?;         // set_unavailable
client.presence().subscribe(jid).await?;
let meta = client.groups().fetch_metadata(&jid).await?;
// meta.subject, .description, .creator, .creation_time, .is_announcement, .participants[].jid / .is_admin()
client.contacts().get_user_info(..);              // read signature before use
```

Profile pictures: `features::{ProfilePictureRequest, ProfilePictureTarget, ProfilePictureType}`
(in `features/pictures.rs`; read the file before use).

### Media

```rust
let up = client.upload(bytes, MediaType::Image, UploadOptions::new()).await?;
// up: url, direct_path, media_key [u8;32], file_enc_sha256, file_sha256, file_length,
//     media_key_timestamp, streaming_sidecar
let mut image = wa::message::ImageMessage::default();
image.url = Some(up.url);  image.direct_path = Some(up.direct_path);  // ... remaining fields
let mut msg = wa::Message::default();
msg.image_message = MessageField::some(image);

let bytes = client.download(img /* &ImageMessage etc. */, DownloadLimits::default()).await?;
// also client.download_to_writer(..); DownloadLimits::new(max_wire, max_plaintext) to bound it
let raw = msg.encode_to_vec();                    // for ChatStore::set_raw_message
let msg: wa::Message = codec::message_decode(&raw)?;
```

`MediaType::Ptt` for voice notes. Expired media: `client.media_reupload()`.

### Quirks

- Protobuf structs are `#[non_exhaustive]` (buffa, not prost): no struct literals, even with
  `..Default::default()`. Build with `default()` and assign fields. Nested messages are
  `MessageField<T>`: `MessageField::some(x)`, `.as_option()`.
- `SendRequest::new(&jid, msg)`; `from_owned` is private. There is no `disconnect()`.
- Chats and senders may be addressed by **LID** (`@lid`) instead of phone number. Canonicalize
  using `sender_alt` / `recipient_alt` so one person doesn't become two chats.
- Strip device suffixes with `jid.to_non_ad_string()` before making a `ChatId` / `UserId`.
- App-state mute times are **milliseconds**, `-1` means forever; convert to seconds / `MUTED_FOREVER`.
- It logs through the `log` crate (its `tracing` feature is off). `tracing_subscriber::fmt().init()`
  captures those records.
- Unofficial protocol: using it can get an account suspended.

## Theme and rune-kit

```rust
use whatsapp_rune::theme::WhatsAppTheme;
let t = WhatsAppTheme::resolve(settings.theme, cx.system_dark());
let k = &t.kit;   // every widget ends in .build(k)
```

State is typed by the closure argument (`|s: &mut State|`). Text values are `rune::TextEdit`
fields in state.

```rust
Button::new("Send").variant(ButtonVariant::Neutral).icon(&ICON).on_press(f).on_press_tx(f).build(k)
IconButton::new(&glyphs::PLUS).label("Attach").on_press(f).build(k)
TextInput::new(&s.q).placeholder("Search").leading_icon(&glyphs::SEARCH).clear_button()
    .on_edit(|s: &mut State| &mut s.q).on_submit(|s: &mut State, tx| {}).build(k)
TextArea::new(&s.draft).placeholder("Message").plain().auto_grow(1, 6)
    .on_edit(|s: &mut State| &mut s.draft).on_submit(|s: &mut State, tx| {}).build(k)
SegmentedControl::new(&["All","Unread","Groups"], Some(i)).on_pick(|s: &mut State, i, tx| {}).build(k)
Switch::new(on).label("Notifications").on_toggle(|s: &mut State| {}).build(k)
ListRow::new(title).description(d).leading(el).trailing(el).selected(b).on_press(f).build(k)
Badge::new("3").build(k);  Spinner::new().build(k);  Progress::new(Some(0.4)).build(k)
```

Overlays push into a `Vec<El>` layer that you append to the root:

```rust
let mut layer = Vec::new();
Dialog::new("key", "Title").open(b).child(body).footer(el).build(k, &mut layer);
context_menu("key", trigger_el, s.menu_at /* Option<PointerPress> */)
    .item(MenuItem::new("Reply").on_select(|s: &mut State| {}))   // on_select, not on_press
    .separator()
    .on_close(|s: &mut State| s.menu_at = None)
    .build(k, &mut layer);
// root.children(layer)
```

Also: `Popover`, `Tooltip`, `Toast` / `ToastStack`, `ImageZoom`, `ScrollBar`, `SplitView`,
`Sidebar`. Icons: `rune_kit::glyphs::{SEARCH, CLOSE, CHECK, PLUS, MIC, STAR, CLOCK, ..}`
(no send, paperclip or double-tick glyph: define `rune::Icon`s). `default-features = false`, so
`Markdown` and syntax highlighting are not available.

Rune core: `rune::{El, Cx, Tx, col, row, el, text, ScrollSpec, TextEdit, Image, ImageCache}`.
Long lists: `.scroll(ScrollSpec::stick_bottom())` with an inner keyed `.virtualize(row_height)`.
Images: `ImageCache::new(waker).load(bytes) -> Image` (decodes off-thread, wakes when ready).
File dialogs: `Tx::open_file / open_files / save_file(FileDialogOptions, |s, result, tx| ..)`.
Hide to tray: `rune::App::new(spec)`, `app.handle()` → `AppHandle { wake, open, hide, quit }`,
`app.run()`. Tray: `rune::{Tray, TraySpec, TrayItem, TrayIcon, TrayEvent}`;
`Tray::new(spec, on_event)`.

## rune-notify

```rust
use rune_notify::{Identity, Notification};
rune_notify::register(&Identity::new("whatsapp-rune", "WhatsApp"))?;   // once at startup
rune_notify::on_click(|click| { click.get("chat"); click.input("reply"); });
rune_notify::post(&Notification::new(id, title).body(body).info("chat", jid)
    .reply("reply", "Message", "Send").sound(true));                   // -> bool
rune_notify::remove(&[id]);  rune_notify::set_badge(n);
rune_notify::app_focused();  rune_notify::bring_to_front();
```

`on_click` runs off the UI thread: forward through a channel and wake. Reusing an `id` replaces
the notification.

## Open item

`rune.toml` hot-patches `src/ui/**`, but `ui` lives in the library crate and Rune's hot patcher
may only patch the binary crate. Unverified: check with `rune dev` when building the UI.
