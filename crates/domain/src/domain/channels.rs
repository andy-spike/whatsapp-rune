use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::ids::{ChatId, UserId};

pub const CHANNEL_PAGE_SIZE: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ChannelRole {
    Subscriber,
    Admin,
    Owner,
    Guest,
}

impl ChannelRole {
    pub fn label(self) -> &'static str {
        match self {
            Self::Subscriber => "Subscriber",
            Self::Admin => "Admin",
            Self::Owner => "Owner",
            Self::Guest => "Guest",
        }
    }

    pub fn can_manage(self) -> bool {
        matches!(self, Self::Owner | Self::Admin)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelSummary {
    pub id: ChatId,
    pub name: String,
    pub description: Option<String>,
    pub invite_code: Option<String>,
    pub subscriber_count: u64,
    pub verified: bool,
    pub muted: bool,
    pub role: ChannelRole,
    pub avatar_path: Option<PathBuf>,
    pub preview_text: Option<String>,
    pub last_post_at: Option<i64>,
}

impl ChannelSummary {
    pub fn invite_link(&self) -> Option<String> {
        self.invite_code
            .as_deref()
            .map(str::trim)
            .filter(|code| !code.is_empty())
            .map(|code| format!("https://whatsapp.com/channel/{code}"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelPollOption {
    pub name: String,
    pub vote_count: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChannelPostKind {
    Text(String),
    Media {
        media_type: String,
        caption: Option<String>,
    },
    Poll {
        question: String,
        options: Vec<ChannelPollOption>,
        my_votes: Vec<String>,
    },
    Revoked,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelReactionCount {
    pub emoji: String,
    pub count: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelPost {
    pub server_id: u64,
    pub message_id: String,
    pub timestamp: i64,
    pub views_count: u64,
    pub kind: ChannelPostKind,
    pub reactions: Vec<ChannelReactionCount>,
    pub my_reaction: Option<String>,
    pub edited: bool,
    #[serde(default)]
    pub from_me: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelFollower {
    pub user_id: UserId,
    pub name: String,
    pub username: Option<String>,
    pub role: ChannelRole,
    pub follow_time: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelAdminInfo {
    pub admin_count: Option<u32>,
    pub admin_profile_name: Option<String>,
    pub admin_profiles_enabled: Option<bool>,
    pub follower_activity_muted: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelInvitePreview {
    pub code: String,
    pub id: ChatId,
    pub name: String,
    pub description: Option<String>,
    pub subscriber_count: u64,
    pub verified: bool,
}
