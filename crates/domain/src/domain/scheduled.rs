use serde::{Deserialize, Serialize};

use super::ids::{ChatId, MessageId};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduledState {
    Publishing,
    #[default]
    Scheduled,
    Unconfirmed,
    Rejected,
}

impl ScheduledState {
    pub fn is_unconfirmed(self) -> bool {
        matches!(self, Self::Unconfirmed)
    }

    pub fn is_publishing(self) -> bool {
        matches!(self, Self::Publishing)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScheduledSendOutcome {
    Scheduled,
    Unconfirmed,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledMessageItem {
    pub id: MessageId,
    pub chat_id: ChatId,
    pub preview: String,
    pub send_at: i64,
    pub reveal_key_id: String,
    pub reveal_key: Vec<u8>,
    pub created_at: i64,
    #[serde(default)]
    pub state: ScheduledState,
    #[serde(default)]
    pub ephemeral_expiration: u32,
}
