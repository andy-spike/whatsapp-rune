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
}
