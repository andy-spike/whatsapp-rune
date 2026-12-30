use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::app_lock::AppLockTimeout;
use super::ids::UserId;
use super::media::MediaStatus;
use super::messages::MessageKind;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemePreference {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PrivacyScope {
    Everyone,
    Contacts,
    ContactsExcept,
    Nobody,
    MatchLastSeen,
    Known,
    Off,
    OnStandard,
    Unknown(String),
}

impl PrivacyScope {
    pub fn label(&self) -> &str {
        match self {
            Self::Everyone => "Everyone",
            Self::Contacts => "Contacts",
            Self::ContactsExcept => "My contacts except…",
            Self::Nobody => "Nobody",
            Self::MatchLastSeen => "Same as last seen",
            Self::Known => "Known numbers",
            Self::Off => "Off",
            Self::OnStandard => "On",
            Self::Unknown(value) => value.as_str(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PrivacySettingKind {
    LastSeen,
    Online,
    ProfilePhoto,
    About,
    GroupAdd,
    ReadReceipts,
    CallAdd,
    Messages,
    DefenseMode,
}

impl PrivacySettingKind {
    pub const ALL: [Self; 9] = [
        Self::LastSeen,
        Self::Online,
        Self::ProfilePhoto,
        Self::About,
        Self::GroupAdd,
        Self::ReadReceipts,
        Self::CallAdd,
        Self::Messages,
        Self::DefenseMode,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::LastSeen => "last_seen",
            Self::Online => "online",
            Self::ProfilePhoto => "profile_photo",
            Self::About => "about",
            Self::GroupAdd => "group_add",
            Self::ReadReceipts => "read_receipts",
            Self::CallAdd => "call_add",
            Self::Messages => "messages",
            Self::DefenseMode => "defense_mode",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::LastSeen => "Last seen",
            Self::Online => "Online",
            Self::ProfilePhoto => "Profile photo",
            Self::About => "About",
            Self::GroupAdd => "Groups",
            Self::ReadReceipts => "Read receipts",
            Self::CallAdd => "Calls",
            Self::Messages => "Messages",
            Self::DefenseMode => "Defense mode",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PrivacyListLoadState {
    #[default]
    NotLoaded,
    Loading,
    Loaded,
    Failed,
}

impl PrivacyListLoadState {
    pub fn is_loaded(self) -> bool {
        matches!(self, Self::Loaded)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivacySettings {
    #[serde(default)]
    pub last_seen: Option<PrivacyScope>,
    #[serde(default)]
    pub online: Option<PrivacyScope>,
    #[serde(default)]
    pub profile_photo: Option<PrivacyScope>,
    #[serde(default)]
    pub about: Option<PrivacyScope>,
    #[serde(default)]
    pub group_add: Option<PrivacyScope>,
    #[serde(default)]
    pub read_receipts: Option<PrivacyScope>,
    #[serde(default)]
    pub call_add: Option<PrivacyScope>,
    #[serde(default)]
    pub messages: Option<PrivacyScope>,
    #[serde(default)]
    pub defense_mode: Option<PrivacyScope>,
    #[serde(default)]
    pub default_disappearing_secs: u32,
    #[serde(default)]
    pub loaded: bool,
    #[serde(default)]
    pub exceptions: HashMap<PrivacySettingKind, Vec<UserId>>,
    #[serde(default)]
    pub exception_hashes: HashMap<PrivacySettingKind, String>,
    #[serde(default)]
    pub exception_loads: HashMap<PrivacySettingKind, PrivacyListLoadState>,
}

impl PrivacySettings {
    pub fn supports_exceptions(kind: PrivacySettingKind) -> bool {
        matches!(
            kind,
            PrivacySettingKind::LastSeen
                | PrivacySettingKind::ProfilePhoto
                | PrivacySettingKind::About
                | PrivacySettingKind::GroupAdd
        )
    }

    pub fn exceptions(&self, kind: PrivacySettingKind) -> &[UserId] {
        self.exceptions
            .get(&kind)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn set_exceptions(&mut self, kind: PrivacySettingKind, users: Vec<UserId>) {
        if users.is_empty() {
            self.exceptions.remove(&kind);
        } else {
            self.exceptions.insert(kind, users);
        }
    }

    pub fn exception_hash(&self, kind: PrivacySettingKind) -> Option<&str> {
        self.exception_hashes.get(&kind).map(String::as_str)
    }

    pub fn set_exception_hash(&mut self, kind: PrivacySettingKind, hash: Option<String>) {
        match hash.filter(|value| !value.is_empty()) {
            Some(hash) => {
                self.exception_hashes.insert(kind, hash);
            }
            None => {
                self.exception_hashes.remove(&kind);
            }
        }
    }

    pub fn exception_load(&self, kind: PrivacySettingKind) -> PrivacyListLoadState {
        self.exception_loads
            .get(&kind)
            .copied()
            .unwrap_or_default()
    }

    pub fn set_exception_load(&mut self, kind: PrivacySettingKind, state: PrivacyListLoadState) {
        if state == PrivacyListLoadState::NotLoaded {
            self.exception_loads.remove(&kind);
        } else {
            self.exception_loads.insert(kind, state);
        }
    }
    pub fn scope(&self, kind: PrivacySettingKind) -> Option<&PrivacyScope> {
        match kind {
            PrivacySettingKind::LastSeen => self.last_seen.as_ref(),
            PrivacySettingKind::Online => self.online.as_ref(),
            PrivacySettingKind::ProfilePhoto => self.profile_photo.as_ref(),
            PrivacySettingKind::About => self.about.as_ref(),
            PrivacySettingKind::GroupAdd => self.group_add.as_ref(),
            PrivacySettingKind::ReadReceipts => self.read_receipts.as_ref(),
            PrivacySettingKind::CallAdd => self.call_add.as_ref(),
            PrivacySettingKind::Messages => self.messages.as_ref(),
            PrivacySettingKind::DefenseMode => self.defense_mode.as_ref(),
        }
    }

    pub fn set_scope(&mut self, kind: PrivacySettingKind, scope: Option<PrivacyScope>) {
        match kind {
            PrivacySettingKind::LastSeen => self.last_seen = scope,
            PrivacySettingKind::Online => self.online = scope,
            PrivacySettingKind::ProfilePhoto => self.profile_photo = scope,
            PrivacySettingKind::About => self.about = scope,
            PrivacySettingKind::GroupAdd => self.group_add = scope,
            PrivacySettingKind::ReadReceipts => self.read_receipts = scope,
            PrivacySettingKind::CallAdd => self.call_add = scope,
            PrivacySettingKind::Messages => self.messages = scope,
            PrivacySettingKind::DefenseMode => self.defense_mode = scope,
        }
    }

    pub fn has_contacts_except(&self) -> bool {
        PrivacySettingKind::ALL
            .into_iter()
            .any(|kind| matches!(self.scope(kind), Some(PrivacyScope::ContactsExcept)))
    }
}

fn default_true() -> bool {
    true
}

fn default_false() -> bool {
    false
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub theme: ThemePreference,
    pub notifications_enabled: bool,
    pub notification_preview: bool,
    pub keep_running_in_tray: bool,
    #[serde(default)]
    pub download_dir: Option<PathBuf>,
    pub auto_download_images: bool,
    pub sidebar_width: Option<u32>,
    pub drawer_width: Option<u32>,
    #[serde(default)]
    pub disable_link_previews: bool,
    #[serde(default = "default_true")]
    pub auto_download_photos: bool,
    #[serde(default = "default_true")]
    pub auto_download_audio: bool,
    #[serde(default = "default_false")]
    pub auto_download_videos: bool,
    #[serde(default = "default_false")]
    pub auto_download_documents: bool,
    #[serde(default = "default_true")]
    pub keep_chats_archived: bool,
    #[serde(default)]
    pub chat_lock_passcode_hash: Option<String>,
    #[serde(default)]
    pub chat_lock_passcode_salt: Option<String>,
    #[serde(default)]
    pub chat_lock_failed_attempts: u32,
    #[serde(default)]
    pub chat_lock_lockout_until: i64,
    #[serde(default = "default_true")]
    pub notification_messages: bool,
    #[serde(default = "default_true")]
    pub notification_reactions: bool,
    #[serde(default = "default_true")]
    pub notification_calls: bool,
    #[serde(default = "default_false")]
    pub notification_channels: bool,
    #[serde(default = "default_true")]
    pub notification_sound: bool,
    #[serde(default)]
    pub notifications_paused_until: Option<i64>,
    #[serde(default)]
    pub channel_notifications: Vec<String>,
    #[serde(default)]
    pub video_camera: Option<String>,
    #[serde(default)]
    pub app_lock_hash: Option<String>,
    #[serde(default)]
    pub app_lock_timeout: AppLockTimeout,
    #[serde(default)]
    pub app_lock_failed_attempts: u32,
    #[serde(default)]
    pub app_lock_lockout_until: i64,
    #[serde(default = "default_true")]
    pub spell_check_enabled: bool,
    #[serde(default)]
    pub spell_check_language: Option<String>,
    #[serde(default)]
    pub start_at_login: bool,
    #[serde(default = "default_true")]
    pub status_archive_enabled: bool,
    #[serde(default)]
    pub call_favorite_contacts: Vec<String>,
    #[serde(default = "default_true")]
    pub check_for_updates: bool,
    #[serde(default)]
    pub default_disappearing_secs: u32,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: ThemePreference::System,
            notifications_enabled: true,
            notification_preview: true,
            keep_running_in_tray: true,
            download_dir: None,
            auto_download_images: true,
            sidebar_width: None,
            drawer_width: None,
            disable_link_previews: false,
            auto_download_photos: true,
            auto_download_audio: true,
            auto_download_videos: false,
            auto_download_documents: false,
            keep_chats_archived: true,
            chat_lock_passcode_hash: None,
            chat_lock_passcode_salt: None,
            chat_lock_failed_attempts: 0,
            chat_lock_lockout_until: 0,
            notification_messages: true,
            notification_reactions: true,
            notification_calls: true,
            notification_channels: false,
            notification_sound: true,
            notifications_paused_until: None,
            channel_notifications: Vec::new(),
            video_camera: None,
            app_lock_hash: None,
            app_lock_timeout: AppLockTimeout::default(),
            app_lock_failed_attempts: 0,
            app_lock_lockout_until: 0,
            spell_check_enabled: true,
            spell_check_language: None,
            start_at_login: false,
            status_archive_enabled: true,
            call_favorite_contacts: Vec::new(),
            check_for_updates: true,
            default_disappearing_secs: 0,
        }
    }
}

impl AppSettings {
    pub fn reset_account_scoped(&mut self) {
        self.app_lock_hash = None;
        self.app_lock_timeout = AppLockTimeout::default();
        self.app_lock_failed_attempts = 0;
        self.app_lock_lockout_until = 0;
        self.chat_lock_passcode_hash = None;
        self.chat_lock_passcode_salt = None;
        self.chat_lock_failed_attempts = 0;
        self.chat_lock_lockout_until = 0;
        self.channel_notifications.clear();
        self.call_favorite_contacts.clear();
        self.keep_chats_archived = true;
        self.disable_link_previews = false;
        self.default_disappearing_secs = 0;
    }

    pub fn notifications_paused(&self, now: i64) -> bool {
        self.notifications_paused_until
            .is_some_and(|until| until > now)
    }

    pub fn channel_notifications_enabled(&self, channel: &str) -> bool {
        self.notification_channels
            && self.channel_notifications.iter().any(|id| id == channel)
    }

    pub fn set_channel_notification(&mut self, channel: &str, enabled: bool) {
        self.channel_notifications.retain(|id| id != channel);
        if enabled {
            self.channel_notifications.push(channel.to_owned());
        }
    }

    pub fn is_call_favorite(&self, user_id: &str) -> bool {
        self.call_favorite_contacts.iter().any(|id| id == user_id)
    }

    pub fn toggle_call_favorite(&mut self, user_id: &str) -> bool {
        if let Some(index) = self
            .call_favorite_contacts
            .iter()
            .position(|id| id == user_id)
        {
            self.call_favorite_contacts.remove(index);
            false
        } else {
            self.call_favorite_contacts.push(user_id.to_owned());
            true
        }
    }

    pub fn should_auto_download(&self, kind: &MessageKind) -> bool {
        if !self.auto_download_images {
            return false;
        }
        if kind.media().is_some_and(|media| {
            matches!(
                media.status,
                MediaStatus::Deleted | MediaStatus::DeletedPermanently
            )
        }) {
            return false;
        }
        match kind {
            MessageKind::Image { .. } => self.auto_download_photos,
            MessageKind::Audio { .. } => self.auto_download_audio,
            MessageKind::Video { .. } => self.auto_download_videos,
            MessageKind::Document { .. } => self.auto_download_documents,
            MessageKind::Sticker { .. } => true,
            MessageKind::Interactive { .. } | MessageKind::Product(_) => {
                kind.media().is_some_and(|media| {
                    let mime = media.mime_type.as_str();
                    if mime.starts_with("image/") {
                        self.auto_download_photos
                    } else if mime.starts_with("video/") {
                        self.auto_download_videos
                    } else {
                        self.auto_download_documents
                    }
                })
            }
            _ => false,
        }
    }
}
