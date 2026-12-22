use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::ids::ChatId;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommunitySubgroup {
    pub id: ChatId,
    pub subject: String,
    pub description: Option<String>,
    pub is_announcement: bool,
    pub is_general: bool,
    pub is_member: bool,
    pub participant_count: Option<u32>,
    #[serde(default)]
    pub is_hidden: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommunitySummary {
    pub id: ChatId,
    pub subject: String,
    pub description: Option<String>,
    pub avatar_path: Option<PathBuf>,
    pub announcement_chat_id: Option<ChatId>,
    pub is_admin: bool,
    pub subgroups: Vec<CommunitySubgroup>,
}
