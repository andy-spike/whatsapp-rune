use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::ids::{MessageId, UserId};
use super::messages::MessageItem;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LinkPreview {
    pub url: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub canonical_url: Option<String>,
    pub thumbnail_path: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mention {
    pub token: String,
    pub user: Option<UserId>,
    pub wire: Option<String>,
}

impl Mention {
    pub fn everyone(token: &str) -> Self {
        Self {
            token: token.to_owned(),
            user: None,
            wire: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PollOption {
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PollVote {
    pub voter_id: UserId,
    #[serde(default)]
    pub voter_name: Option<String>,
    #[serde(default)]
    pub selected: Vec<String>,
    pub timestamp: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EventRsvpStatus {
    Going,
    NotGoing,
    Maybe,
}

impl EventRsvpStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Going => "Going",
            Self::NotGoing => "Can't go",
            Self::Maybe => "Maybe",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventRsvp {
    pub user_id: UserId,
    #[serde(default)]
    pub user_name: Option<String>,
    pub status: EventRsvpStatus,
    #[serde(default)]
    pub extra_guests: u32,
    pub timestamp: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuotedMessage {
    pub message_id: MessageId,
    pub sender_name: String,
    pub preview: String,
    #[serde(default)]
    pub thumbnail_path: Option<PathBuf>,
    #[serde(default)]
    pub remote_jid: Option<super::ids::ChatId>,
    #[serde(default)]
    pub from_me: bool,
}

impl QuotedMessage {
    pub fn from_message(msg: &MessageItem, sender_name: impl Into<String>) -> Self {
        Self {
            message_id: msg.id.clone(),
            sender_name: sender_name.into(),
            preview: msg.preview(),
            thumbnail_path: (!msg.view_once).then(|| msg.kind.quote_thumbnail()).flatten(),
            remote_jid: None,
            from_me: msg.outgoing,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageReceiptEntry {
    pub user_id: UserId,
    pub user_name: Option<String>,
    pub delivered_at: Option<i64>,
    pub read_at: Option<i64>,
    pub played_at: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reaction {
    pub emoji: String,
    pub sender_id: UserId,
    pub sender_name: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ReceiptState {
    #[default]
    Pending,
    Sent,
    Delivered,
    Read,
    Failed,
}

impl ReceiptState {
    #[must_use]
    pub fn advance(self, next: Self) -> Self {
        let rank = |s| match s {
            Self::Failed => 0,
            Self::Pending => 1,
            Self::Sent => 2,
            Self::Delivered => 3,
            Self::Read => 4,
        };
        match (self, next) {
            (Self::Pending, Self::Failed) | (Self::Failed, _) => next,
            _ if rank(next) > rank(self) => next,
            _ => self,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PresenceState {
    #[default]
    Unavailable,
    Available,
    Composing,
    Recording,
    LastSeen(i64),
}
