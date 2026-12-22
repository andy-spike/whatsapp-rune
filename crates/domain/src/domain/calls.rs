use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::ids::{ChatId, UserId};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CallPhaseUi {
    Dialing,
    Ringing,
    Connecting,
    WaitingRoom,
    Connected,
    Reconnecting,
    Ended,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallWaitingUser {
    pub user_id: UserId,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallWaitingRoom {
    pub approval_required: bool,
    pub is_admin: bool,
    pub users: Vec<CallWaitingUser>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallLinkPreviewInfo {
    pub is_video: bool,
    pub creator: UserId,
    pub creator_name: String,
    pub approval_required: bool,
    pub is_admin: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CallMuteState {
    #[default]
    Unknown,
    Muted,
    Unmuted,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveCallParticipant {
    pub user_id: UserId,
    pub name: String,
    pub muted: CallMuteState,
    #[serde(default)]
    pub hand_raised: bool,
    pub connected: bool,
    #[serde(default)]
    pub call_jid: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CallPeerVideo {
    #[default]
    Off,
    On,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CallVideoState {
    #[default]
    Off,
    Requesting,
    PeerRequesting,
    On(CallPeerVideo),
    PeerOnly,
    Failed(CallPeerVideo),
}

impl CallVideoState {
    pub fn local_camera_on(self) -> bool {
        matches!(self, Self::On(_) | Self::Requesting)
    }

    pub fn peer_camera_on(self) -> bool {
        matches!(
            self,
            Self::On(CallPeerVideo::On) | Self::PeerOnly | Self::Failed(CallPeerVideo::On)
        )
    }

    pub fn shows_video(self) -> bool {
        self.local_camera_on() || self.peer_camera_on()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallCamera {
    pub path: String,
    pub name: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CallLocalVideoRole {
    #[default]
    Off,
    Camera,
    Screen,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CallLocalVideoState {
    #[default]
    Off,
    Camera,
    Screen,
    StartingScreen {
        previous: CallLocalVideoRole,
    },
    StoppingScreen {
        returning: CallLocalVideoRole,
    },
}

impl CallLocalVideoState {
    pub fn role(self) -> CallLocalVideoRole {
        match self {
            Self::Off => CallLocalVideoRole::Off,
            Self::Camera => CallLocalVideoRole::Camera,
            Self::Screen | Self::StoppingScreen { .. } => CallLocalVideoRole::Screen,
            Self::StartingScreen { previous } => previous,
        }
    }

    pub fn is_sharing_screen(self) -> bool {
        matches!(self, Self::Screen)
    }

    pub fn is_transitioning(self) -> bool {
        matches!(self, Self::StartingScreen { .. } | Self::StoppingScreen { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallScreenSharer {
    pub user_id: UserId,
    pub name: String,
    #[serde(default)]
    pub call_jid: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveCallState {
    pub call_id: String,
    pub peer_chat: Option<ChatId>,
    pub title: String,
    pub is_group: bool,
    pub is_video: bool,
    pub phase: CallPhaseUi,
    pub connected_at: Option<i64>,
    pub muted: bool,
    pub speaker_muted: bool,
    pub participants: Vec<ActiveCallParticipant>,
    #[serde(default)]
    pub hand_raised: bool,
    #[serde(default)]
    pub waiting_room: Option<CallWaitingRoom>,
    pub call_link_url: Option<String>,
    #[serde(default)]
    pub video: CallVideoState,
    #[serde(default)]
    pub video_prompt: u64,
    #[serde(default)]
    pub local_video_state: CallLocalVideoState,
    #[serde(default)]
    pub remote_screen_share: Option<CallScreenSharer>,
}

impl ActiveCallState {
    pub fn blocks_camera(&self) -> bool {
        matches!(
            self.phase,
            CallPhaseUi::Dialing
                | CallPhaseUi::Ringing
                | CallPhaseUi::Connecting
                | CallPhaseUi::WaitingRoom
                | CallPhaseUi::Connected
                | CallPhaseUi::Reconnecting
        )
    }
}

pub fn parse_call_link_token(input: &str) -> Option<String> {
    let value = input.trim();
    if value.is_empty() {
        return None;
    }
    const PREFIX: &str = "https://call.whatsapp.com/";
    if let Some(path) = value.strip_prefix(PREFIX) {
        let path = path.split_once(['?', '#']).map_or(path, |(path, _)| path);
        let mut parts = path.split('/');
        let media = parts.next()?;
        if media != "voice" && media != "video" {
            return None;
        }
        let token = parts.next().filter(|token| !token.is_empty())?;
        if parts.next().is_some() || token.chars().any(char::is_whitespace) {
            return None;
        }
        return Some(token.to_owned());
    }
    if value.contains("://") || value.contains('/') || value.chars().any(char::is_whitespace) {
        return None;
    }
    Some(value.to_owned())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CallDirection {
    Incoming,
    Outgoing,
}

impl CallDirection {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Incoming => "incoming",
            Self::Outgoing => "outgoing",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "incoming" => Some(Self::Incoming),
            "outgoing" => Some(Self::Outgoing),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CallOutcome {
    Connected,
    Missed,
    Declined,
    Cancelled,
    Unavailable,
    Ongoing,
    AcceptedElsewhere,
    RejectedElsewhere,
    Silenced,
}

impl CallOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Connected => "connected",
            Self::Missed => "missed",
            Self::Declined => "declined",
            Self::Cancelled => "cancelled",
            Self::Unavailable => "unavailable",
            Self::Ongoing => "ongoing",
            Self::AcceptedElsewhere => "accepted_elsewhere",
            Self::RejectedElsewhere => "rejected_elsewhere",
            Self::Silenced => "silenced",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "connected" => Some(Self::Connected),
            "missed" => Some(Self::Missed),
            "declined" => Some(Self::Declined),
            "cancelled" => Some(Self::Cancelled),
            "unavailable" => Some(Self::Unavailable),
            "ongoing" => Some(Self::Ongoing),
            "accepted_elsewhere" => Some(Self::AcceptedElsewhere),
            "rejected_elsewhere" => Some(Self::RejectedElsewhere),
            "silenced" => Some(Self::Silenced),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Connected => "Connected",
            Self::Missed => "Missed",
            Self::Declined => "Declined",
            Self::Cancelled => "Cancelled",
            Self::Unavailable => "Unavailable",
            Self::Ongoing => "Ongoing",
            Self::AcceptedElsewhere => "Answered on another device",
            Self::RejectedElsewhere => "Declined on another device",
            Self::Silenced => "Silenced",
        }
    }
}

pub fn format_call_duration(secs: u32) -> String {
    if secs >= 3600 {
        format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
    } else if secs >= 60 {
        if secs.is_multiple_of(60) {
            format!("{}m", secs / 60)
        } else {
            format!("{}m {}s", secs / 60, secs % 60)
        }
    } else {
        format!("{secs}s")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallRecord {
    pub call_id: String,
    pub peer_id: UserId,
    pub peer_name: String,
    pub chat_id: Option<ChatId>,
    pub direction: CallDirection,
    pub is_video: bool,
    pub is_group: bool,
    pub outcome: CallOutcome,
    pub started_at: i64,
    pub duration_secs: Option<u32>,
    pub participants: Vec<UserId>,
}

impl CallRecord {
    pub fn chat_target(&self) -> ChatId {
        self.chat_id
            .clone()
            .unwrap_or_else(|| ChatId::new(self.peer_id.as_str()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncomingCallAlert {
    pub call_id: String,
    pub caller: UserId,
    pub caller_name: String,
    pub caller_avatar: Option<PathBuf>,
    pub group_jid: Option<ChatId>,
    pub is_video: bool,
    pub is_group: bool,
    pub received_at: i64,
}
