use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::ids::{ChatId, MessageId};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationPayload {
    pub chat_id: ChatId,
    pub message_id: MessageId,
    pub title: String,
    pub body: String,
    pub avatar_path: Option<PathBuf>,
    #[serde(default)]
    pub private: bool,
}
