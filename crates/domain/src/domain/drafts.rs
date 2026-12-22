use serde::{Deserialize, Serialize};

use super::ids::ChatId;
use super::message_parts::{Mention, QuotedMessage};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftMention {
    pub label: String,
    pub token: String,
    pub mention: Mention,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ChatDraft {
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub reply: Option<QuotedMessage>,
    #[serde(default)]
    pub mentions: Vec<DraftMention>,
    #[serde(default)]
    pub updated_at: i64,
}

impl ChatDraft {
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.reply.is_none() && self.mentions.is_empty()
    }

    pub fn has_text(&self) -> bool {
        !self.text.trim().is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DraftEntry {
    pub chat_id: ChatId,
    pub draft: ChatDraft,
}
