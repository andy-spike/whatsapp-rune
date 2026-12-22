use std::cmp::Reverse;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::ids::{ChatId, MessageId};
use super::media::MediaPreview;
use super::message_parts::{Mention, ReceiptState};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatKind {
    Direct,
    Group,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatFilter {
    #[default]
    All,
    Unread,
    Groups,
    Archived,
    Favorites,
    Locked,
    Label(String),
}

impl ChatFilter {
    pub fn matches(&self, chat: &ChatSummary) -> bool {
        match self {
            Self::All => !chat.archived && !chat.locked,
            Self::Unread => !chat.archived && !chat.locked && chat.unread_count > 0,
            Self::Groups => !chat.archived && !chat.locked && chat.kind == ChatKind::Group,
            Self::Archived => chat.archived && !chat.locked,
            Self::Favorites => chat.favorite && !chat.archived && !chat.locked,
            Self::Locked => chat.locked,
            Self::Label(id) => {
                !chat.archived && !chat.locked && chat.label_ids.iter().any(|label| label == id)
            }
        }
    }

    pub fn discriminant(&self) -> u8 {
        match self {
            Self::All => 0,
            Self::Unread => 1,
            Self::Groups => 2,
            Self::Archived => 3,
            Self::Favorites => 4,
            Self::Locked => 5,
            Self::Label(_) => 6,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatLabel {
    pub id: String,
    pub name: String,
    pub color: i32,
    pub order_index: i32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatNotify {
    #[default]
    All,
    Highlights,
}

impl ChatNotify {
    pub const ALL: [Self; 2] = [Self::All, Self::Highlights];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All messages",
            Self::Highlights => "Highlights",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatPin {
    pub message_id: MessageId,
    #[serde(default)]
    pub pinned_at: i64,
    #[serde(default)]
    pub pinned_until: Option<i64>,
}

impl ChatPin {
    pub fn active(&self, now: i64) -> bool {
        self.pinned_until.is_none_or(|until| until > now)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChatSummary {
    pub id: ChatId,
    pub kind: ChatKind,
    pub title: String,
    pub avatar_path: Option<PathBuf>,
    pub initials: String,
    pub last_message_preview: String,
    #[serde(default)]
    pub last_mentions: Vec<Mention>,
    #[serde(default)]
    pub last_sender: Option<String>,
    #[serde(default)]
    pub last_media: Option<MediaPreview>,
    pub last_message_ts: i64,
    pub last_message_outgoing: bool,
    pub last_receipt: Option<ReceiptState>,
    pub unread_count: u32,
    pub pinned: bool,
    pub muted_until: Option<i64>,
    pub archived: bool,
    pub typing_users: Vec<String>,
    #[serde(default)]
    pub ephemeral_expiration: u32,
    #[serde(default)]
    pub pinned_message_id: Option<MessageId>,
    #[serde(default)]
    pub pinned_until: Option<i64>,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub label_ids: Vec<String>,
    #[serde(default)]
    pub notify_for: ChatNotify,
    #[serde(default)]
    pub pinned_messages: Vec<ChatPin>,
}

impl ChatSummary {
    pub fn sort_key(&self) -> (Reverse<bool>, Reverse<i64>, &ChatId) {
        (
            Reverse(self.pinned),
            Reverse(self.last_message_ts),
            &self.id,
        )
    }

    pub fn is_muted(&self, now: i64) -> bool {
        self.muted_until.is_some_and(|until| until > now)
    }

    pub fn active_pins(&self, now: i64) -> Vec<&ChatPin> {
        let mut pins: Vec<&ChatPin> = self
            .pinned_messages
            .iter()
            .filter(|pin| pin.active(now))
            .collect();
        pins.sort_by_key(|pin| (pin.pinned_at, pin.message_id.as_str()));
        pins
    }

    pub fn sync_legacy_pin(&mut self) {
        if self.pinned_messages.is_empty()
            && let Some(message_id) = &self.pinned_message_id
        {
            self.pinned_messages.push(ChatPin {
                message_id: message_id.clone(),
                pinned_at: 0,
                pinned_until: self.pinned_until,
            });
            return;
        }
        let newest = self
            .pinned_messages
            .iter()
            .max_by_key(|pin| (pin.pinned_at, pin.message_id.as_str()));
        self.pinned_message_id = newest.map(|pin| pin.message_id.clone());
        self.pinned_until = newest.and_then(|pin| pin.pinned_until);
    }

    pub fn add_pin(&mut self, pin: ChatPin, max: usize) {
        self.pinned_messages
            .retain(|existing| existing.message_id != pin.message_id);
        self.pinned_messages.push(pin);
        while self.pinned_messages.len() > max {
            self.pinned_messages.remove(0);
        }
        self.sync_legacy_pin();
    }

    pub fn remove_pin(&mut self, id: &MessageId) {
        self.pinned_messages
            .retain(|existing| &existing.message_id != id);
        if self.pinned_messages.is_empty() {
            self.pinned_message_id = None;
            self.pinned_until = None;
        } else {
            self.sync_legacy_pin();
        }
    }
}
