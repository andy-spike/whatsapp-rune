//! Channels between the Rune UI thread and the async backend worker.
//!
//! The UI never blocks: [`AppBridge::send`] queues a command and [`AppBridge::drain_events`] is
//! called from `AppSpec::poll`. The worker wakes the event loop after every event.
//!
//! Commands and events carry message text and pairing secrets: do not log them with `{:?}`.

use std::path::PathBuf;
use std::sync::mpsc as std_mpsc;

use tokio::sync::mpsc as tokio_mpsc;

use crate::domain::{
    AppSettings, AuthPrompt, ChatFilter, ChatId, ChatSummary, ConnectionState, ContactInfo,
    GroupInfo, MediaMeta, MessageCursor, MessageId, MessageItem, NotificationPayload,
    PresenceState, ReceiptState, SearchHit, UserId,
};

/// The same type as [`rune::Waker`], as handed to `AppSpec::setup`.
pub type WakeFn = rune::Waker;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutgoingMediaKind {
    Image,
    Video,
    Audio,
    Document,
    Sticker,
}

/// UI → worker. Sends report back through [`BackendEvent::MessageUpserted`]: the worker picks
/// the message id and emits the `Pending` message at once, then its receipt changes.
#[derive(Clone, Debug, PartialEq)]
pub enum UiCommand {
    /// Connect with the stored session, or start QR linking when there is none.
    Connect,
    /// Link by phone number instead of QR. Digits with country code.
    RequestPairingCode {
        phone: String,
    },
    /// Drop a pending pairing code and go back to QR.
    CancelPairingCode,
    Logout,
    Shutdown,

    LoadChats {
        filter: ChatFilter,
    },
    /// The chat became visible: the worker subscribes to its presence.
    OpenChat {
        chat: ChatId,
    },
    /// Newest page when `before` is `None`.
    LoadMessages {
        chat: ChatId,
        before: Option<MessageCursor>,
        limit: usize,
    },
    /// Page centred on one message (jump from search or a quote).
    LoadMessagesAround {
        chat: ChatId,
        message_id: MessageId,
        limit: usize,
    },
    /// `request_id` lets the UI drop stale results. `chat: None` searches everything.
    Search {
        request_id: u64,
        query: String,
        chat: Option<ChatId>,
        limit: usize,
    },

    SendText {
        chat: ChatId,
        text: String,
        reply_to: Option<MessageId>,
    },
    SendMedia {
        chat: ChatId,
        path: PathBuf,
        kind: OutgoingMediaKind,
        caption: Option<String>,
        reply_to: Option<MessageId>,
    },
    SendVoiceNote {
        chat: ChatId,
        path: PathBuf,
        duration_secs: u32,
        waveform: Vec<u8>,
        reply_to: Option<MessageId>,
    },
    RetrySend {
        chat: ChatId,
        message_id: MessageId,
    },
    /// Empty `emoji` removes the reaction.
    React {
        chat: ChatId,
        message_id: MessageId,
        emoji: String,
    },
    EditMessage {
        chat: ChatId,
        message_id: MessageId,
        text: String,
    },
    DeleteMessage {
        chat: ChatId,
        message_id: MessageId,
        for_everyone: bool,
    },
    ForwardMessages {
        from: ChatId,
        message_ids: Vec<MessageId>,
        to: Vec<ChatId>,
    },
    SetStarred {
        chat: ChatId,
        message_id: MessageId,
        starred: bool,
    },

    MarkRead {
        chat: ChatId,
    },
    MarkUnread {
        chat: ChatId,
    },
    SetPinned {
        chat: ChatId,
        pinned: bool,
    },
    /// `None` unmutes; [`MUTED_FOREVER`](crate::domain::MUTED_FOREVER) mutes indefinitely.
    SetMuted {
        chat: ChatId,
        until: Option<i64>,
    },
    SetArchived {
        chat: ChatId,
        archived: bool,
    },
    DeleteChat {
        chat: ChatId,
    },

    /// `Composing`, `Recording`, or `Available` to stop.
    SetTyping {
        chat: ChatId,
        state: PresenceState,
    },
    /// Our own online presence, driven by window focus.
    SetOnline(bool),

    DownloadMedia {
        chat: ChatId,
        message_id: MessageId,
    },
    FetchGroupInfo {
        chat: ChatId,
    },
    FetchContactInfo {
        user: UserId,
    },

    LoadSettings,
    UpdateSettings(AppSettings),
}

/// Worker → UI.
#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)] // moved once through a channel; boxing only costs ergonomics
pub enum BackendEvent {
    ConnectionChanged(ConnectionState),
    Auth(AuthPrompt),
    /// Session ended (here or from the phone) and local data was wiped.
    LoggedOut,

    /// Answer to `LoadChats`, in [`ChatSummary::sort_key`] order.
    ChatsLoaded {
        filter: ChatFilter,
        chats: Vec<ChatSummary>,
    },
    ChatUpserted(ChatSummary),
    ChatRemoved(ChatId),

    /// Answer to `LoadMessages`, oldest first. `before` echoes the request.
    MessagesLoaded {
        chat: ChatId,
        before: Option<MessageCursor>,
        messages: Vec<MessageItem>,
        has_more: bool,
    },
    /// Answer to `LoadMessagesAround`, oldest first.
    MessagesAroundLoaded {
        chat: ChatId,
        anchor: MessageId,
        messages: Vec<MessageItem>,
    },
    /// New, edited, reacted-to, starred or deleted-for-everyone message.
    MessageUpserted(MessageItem),
    /// Deleted for me.
    MessageRemoved {
        chat: ChatId,
        message_id: MessageId,
    },
    ReceiptChanged {
        chat: ChatId,
        message_ids: Vec<MessageId>,
        receipt: ReceiptState,
    },
    MediaUpdated {
        chat: ChatId,
        message_id: MessageId,
        media: MediaMeta,
    },

    SearchResults {
        request_id: u64,
        hits: Vec<SearchHit>,
    },
    PresenceChanged {
        chat: ChatId,
        user: UserId,
        name: Option<String>,
        state: PresenceState,
    },
    ContactInfoLoaded(ContactInfo),
    GroupInfoLoaded(GroupInfo),
    /// Sent after `LoadSettings` and `UpdateSettings`.
    SettingsLoaded(AppSettings),
    /// A message worth a desktop notification (settings and mutes already applied).
    Notify(NotificationPayload),

    /// A command or background task failed; `message` is safe to show.
    Error {
        chat: Option<ChatId>,
        message: String,
    },
}

/// Creates both ends. Pass the Rune waker so events reach an idle window.
pub fn channel(wake: Option<WakeFn>) -> (AppBridge, WorkerBridge) {
    let (command_tx, command_rx) = tokio_mpsc::unbounded_channel();
    let (event_tx, event_rx) = std_mpsc::channel();
    (
        AppBridge {
            commands: command_tx,
            events: event_rx,
        },
        WorkerBridge {
            commands: command_rx,
            events: EventSink {
                events: event_tx,
                wake,
            },
        },
    )
}

/// UI-side handle.
#[derive(Debug)]
pub struct AppBridge {
    commands: tokio_mpsc::UnboundedSender<UiCommand>,
    events: std_mpsc::Receiver<BackendEvent>,
}

impl AppBridge {
    /// Never blocks. Returns false once the worker is gone.
    pub fn send(&self, command: UiCommand) -> bool {
        self.commands.send(command).is_ok()
    }

    /// Appends every queued event to `out`; true when any arrived.
    pub fn drain_events(&self, out: &mut Vec<BackendEvent>) -> bool {
        let before = out.len();
        out.extend(self.events.try_iter());
        out.len() > before
    }
}

/// Cloneable event half of the worker side, for spawned tasks and event handlers.
#[derive(Clone)]
pub struct EventSink {
    events: std_mpsc::Sender<BackendEvent>,
    wake: Option<WakeFn>,
}

impl EventSink {
    /// Returns false once the UI is gone.
    pub fn emit(&self, event: BackendEvent) -> bool {
        let sent = self.events.send(event).is_ok();
        if sent && let Some(wake) = &self.wake {
            wake();
        }
        sent
    }
}

/// Async-side handle.
pub struct WorkerBridge {
    commands: tokio_mpsc::UnboundedReceiver<UiCommand>,
    events: EventSink,
}

impl WorkerBridge {
    /// `None` once the UI dropped its [`AppBridge`] and the queue is empty.
    pub async fn recv_command(&mut self) -> Option<UiCommand> {
        self.commands.recv().await
    }

    pub fn emit(&self, event: BackendEvent) -> bool {
        self.events.emit(event)
    }

    pub fn sink(&self) -> EventSink {
        self.events.clone()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[tokio::test]
    async fn commands_and_events_cross_the_bridge_and_wake_the_ui() {
        let wakes = Arc::new(AtomicUsize::new(0));
        let counter = wakes.clone();
        let (app, mut worker) = channel(Some(Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        })));

        assert!(app.send(UiCommand::Connect));
        assert_eq!(worker.recv_command().await, Some(UiCommand::Connect));

        let mut events = Vec::new();
        assert!(!app.drain_events(&mut events));
        let sink = worker.sink();
        std::thread::spawn(move || assert!(sink.emit(BackendEvent::LoggedOut)))
            .join()
            .unwrap();
        assert!(app.drain_events(&mut events));
        assert_eq!(events, [BackendEvent::LoggedOut]);
        assert_eq!(wakes.load(Ordering::SeqCst), 1);

        drop(app);
        assert_eq!(worker.recv_command().await, None);
        assert!(!worker.emit(BackendEvent::LoggedOut));
    }
}
