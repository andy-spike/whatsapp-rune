use crate::domain::{
    CallDirection, CallOutcome, CallRecord, ChatId, ChatKind, ChatSummary, MediaMeta, MessageId,
    MessageItem, MessageKind, Reaction, ReceiptState, StatusContent, StatusItem, UserId,
};

pub(super) use super::SqliteChatStore;
pub(super) use super::schema::SCHEMA_VERSION;
pub(super) use crate::storage::{ChatStore, StorageError};

pub(super) fn store() -> SqliteChatStore {
    SqliteChatStore::open_in_memory().unwrap()
}

pub(super) fn chat(id: &str, ts: i64) -> ChatSummary {
    ChatSummary {
        id: ChatId::new(id),
        kind: ChatKind::Direct,
        title: format!("Title {id}"),
        avatar_path: Some("/avatars/a.jpg".into()),
        initials: "T".into(),
        last_message_preview: "hi".into(),
        last_mentions: Vec::new(),
        last_sender: None,
        last_media: None,
        last_message_ts: ts,
        last_message_outgoing: true,
        last_receipt: Some(ReceiptState::Delivered),
        unread_count: 0,
        pinned: false,
        muted_until: None,
        archived: false,
        typing_users: Vec::new(),
        ephemeral_expiration: 0,
        pinned_message_id: None,
        pinned_until: None,
        favorite: false,
        locked: false,
        label_ids: Vec::new(),
        notify_for: Default::default(),
        pinned_messages: Vec::new(),
    }
}

pub(super) fn message(id: &str, ts: i64, kind: MessageKind) -> MessageItem {
    MessageItem {
        id: MessageId::new(id),
        chat_id: ChatId::new("c"),
        sender_id: UserId::new("u"),
        sender_name: "Ana".into(),
        outgoing: true,
        timestamp: ts,
        seq: 0,
        kind,
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Pending,
        edited: false,
        deleted: false,
        starred: false,
        forwarded: false,
        mentions: Vec::new(),
        view_once: false,
        view_once_opened: false,
        kept: false,
        ephemeral_expiration: 0,
        ephemeral_start: 0,
        link_preview: None,
        label_ids: Vec::new(),
    }
}

pub(super) fn text(id: &str, ts: i64, body: &str) -> MessageItem {
    message(id, ts, MessageKind::Text(body.into()))
}

pub(super) fn image(id: &str, caption: &str) -> MessageItem {
    message(
        id,
        1,
        MessageKind::Image {
            media: MediaMeta {
                mime_type: "image/jpeg".into(),
                size_bytes: Some(10),
                ..MediaMeta::default()
            },
            caption: Some(caption.into()),
        },
    )
}

pub(super) fn reaction(sender: &str, emoji: &str) -> Reaction {
    Reaction {
        emoji: emoji.into(),
        sender_id: UserId::new(sender),
        sender_name: Some(sender.to_uppercase()),
    }
}

pub(super) fn ids(messages: &[MessageItem]) -> Vec<&str> {
    messages.iter().map(|m| m.id.as_str()).collect()
}

pub(super) fn c() -> ChatId {
    ChatId::new("c")
}

pub(super) fn m(id: &str) -> MessageId {
    MessageId::new(id)
}

pub(super) fn hits(store: &SqliteChatStore, query: &str) -> Vec<String> {
    store
        .search_messages(query, None, 50)
        .unwrap()
        .into_iter()
        .map(|hit| hit.message_id.0)
        .collect()
}

pub(super) fn count(store: &SqliteChatStore, table: &str) -> i64 {
    store
        .conn()
        .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

pub(super) fn status_item(
    id: &str,
    author: &str,
    timestamp: i64,
    content: StatusContent,
) -> StatusItem {
    StatusItem {
        id: MessageId::new(id),
        author: UserId::new(author),
        author_name: "Author".into(),
        wire_author: Some(author.to_owned()),
        outgoing: false,
        timestamp,
        content,
        viewed: false,
        raw_proto: None,
        audience: None,
    }
}

pub(super) fn call_record(call_id: &str, peer: &str, started_at: i64) -> CallRecord {
    CallRecord {
        call_id: call_id.into(),
        peer_id: UserId::new(peer),
        peer_name: "Ana".into(),
        chat_id: Some(ChatId::new(peer)),
        direction: CallDirection::Incoming,
        is_video: true,
        is_group: false,
        outcome: CallOutcome::Connected,
        started_at,
        duration_secs: Some(60),
        participants: vec![UserId::new(peer)],
    }
}
