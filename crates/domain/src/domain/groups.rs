use serde::{Deserialize, Serialize};

use super::ids::{ChatId, UserId};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupParticipant {
    pub id: UserId,
    pub name: Option<String>,
    pub is_admin: bool,
    pub is_super_admin: bool,
    #[serde(default)]
    pub wire: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupInfo {
    pub id: ChatId,
    pub subject: String,
    pub description: Option<String>,
    pub owner: Option<UserId>,
    pub created_at: Option<i64>,
    pub participants: Vec<GroupParticipant>,
    pub admins_only: bool,
    #[serde(default)]
    pub ephemeral_expiration: u32,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub membership_approval: bool,
    #[serde(default)]
    pub member_add_mode_all: bool,
    #[serde(default)]
    pub invite_link: Option<String>,
    #[serde(default)]
    pub is_community: bool,
    #[serde(default)]
    pub is_announcement_group: bool,
    #[serde(default)]
    pub linked_parent_id: Option<ChatId>,
    #[serde(default)]
    pub member_link_mode_all: bool,
    #[serde(default)]
    pub member_share_history_all: bool,
    #[serde(default)]
    pub allow_admin_reports: bool,
    #[serde(default)]
    pub limit_sharing: bool,
    #[serde(default)]
    pub has_group_history: bool,
    #[serde(default)]
    pub participant_label_enabled: bool,
    #[serde(default)]
    pub join_request_pending: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupInvitePreview {
    pub code: String,
    pub subject: String,
    pub description: Option<String>,
    pub participant_count: u32,
    pub created_at: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportedGroupMessageEntry {
    pub message_id: String,
    pub preview: Option<String>,
    pub timestamp: Option<i64>,
    pub reporters: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GroupHistoryShareState {
    Shared,
    NothingToShare,
    Skipped,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupJoinRequest {
    pub user_id: UserId,
    pub name: Option<String>,
    pub requested_at: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupParticipantAction {
    Add,
    Remove,
    Promote,
    Demote,
}
