use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::ids::UserId;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnProfile {
    pub user_id: Option<UserId>,
    pub push_name: String,
    pub about: Option<String>,
    pub about_emoji: Option<String>,
    pub about_expires_at: Option<i64>,
    pub username: Option<String>,
    pub phone: Option<String>,
    pub avatar_path: Option<PathBuf>,
}
