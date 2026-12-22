use super::*;

pub(super) fn chat(id: &str, kind: ChatKind, title: &str, preview: &str, ago: i64) -> ChatSummary {
    ChatSummary {
        id: ChatId::new(id),
        kind,
        title: title.into(),
        avatar_path: None,
        initials: crate::ui::widgets::initials_of(title),
        last_message_preview: preview.into(),
        last_mentions: Vec::new(),
        last_sender: None,
        last_media: None,
        last_message_ts: now_ts() - ago,
        last_message_outgoing: false,
        last_receipt: None,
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

pub(super) struct Msg {
    pub(super) id: &'static str,
    pub(super) from: &'static str,
    pub(super) name: &'static str,
    pub(super) ago: i64,
    pub(super) kind: MessageKind,
}

pub(super) fn msg(m: Msg) -> MessageItem {
    MessageItem {
        id: MessageId::new(m.id),
        chat_id: ChatId::new(TEAM),
        sender_id: UserId::new(m.from),
        sender_name: m.name.into(),
        outgoing: m.from == ME,
        timestamp: now_ts() - m.ago,
        seq: 0,
        kind: m.kind,
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Read,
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

pub(super) fn text(body: &str) -> MessageKind {
    MessageKind::Text(body.into())
}

pub(super) fn react(emoji: &str, who: &str, name: &str) -> Reaction {
    Reaction {
        emoji: emoji.into(),
        sender_id: UserId::new(who),
        sender_name: Some(name.into()),
    }
}

pub(super) fn participant(id: &str, name: &str, admin: bool) -> GroupParticipant {
    GroupParticipant {
        id: UserId::new(id),
        name: Some(name.into()),
        is_admin: admin,
        is_super_admin: false,
        wire: None,
        label: None,
    }
}
