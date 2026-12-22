use serde::{Deserialize, Serialize};

use super::ids::{ChatId, MessageId};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledMessageItem {
    pub id: MessageId,
    pub chat_id: ChatId,
    pub preview: String,
    pub send_at: i64,
    pub reveal_key_id: String,
    pub reveal_key: Vec<u8>,
    pub created_at: i64,
}
