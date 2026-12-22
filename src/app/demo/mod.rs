mod builders;
mod channels_calls;
mod communities;
mod scenes;
mod workspace;

use builders::*;
use channels_calls::*;
use communities::*;
use scenes::*;

use crate::domain::{
    AuthPrompt, CallDirection, CallOutcome, CallRecord, ChannelPollOption, ChannelPost,
    ChannelPostKind, ChannelReactionCount, ChannelRole, ChannelSummary, ChatId, ChatKind,
    ChatSummary, CommentItem, CommunitySubgroup, CommunitySummary, ConnectionState, ContactInfo,
    GroupInfo, GroupParticipant, IncomingCallAlert, LinkPreview, MediaMeta, MediaPreview,
    MediaStatus, Mention, MessageId, MessageItem, MessageKind, OwnProfile, PresenceState,
    QuotedMessage, Reaction, ReceiptState, StickerSound, TextStatusDuration, ThemePreference,
    UserId,
};
use crate::ui::AppUiState;
use crate::ui::format::now_ts;
use crate::ui::state::{
    ActiveChatEvent, CallEvent, CallSelection, CommentsPhase, IncomingCallPhase, InfoDrawerEvent,
    LoadState, MessageInfoPhase, NavSection, NewChatEvent, PairingPhase, SessionEvent,
    SettingsEvent, StarredPhase,
};

pub const ME: &str = "15550000000@s.whatsapp.net";
pub const TEAM: &str = "120363025@g.us";
pub const ADA: &str = "15551230001@s.whatsapp.net";
pub const BOB: &str = "15551230002@s.whatsapp.net";
pub const MIA: &str = "15551230003@s.whatsapp.net";

const DEMO_QR: &str = "2@Xk9vQ2lB7tR4mN1pZ8wJ6sH3dF5gA0cE,pR7tU2vW9xY4zB1nM6kL3jH8gF5dS0aQ,\
                       c2VjcmV0LWlkZW50aXR5LWtleS0xMjM0NTY3ODkw,AQIDBAUGBwgJCgsMDQ4PEA==";

pub type Scene = (&'static str, fn(&mut AppUiState));

pub const SCENES: &[Scene] = &[
    ("default", |_| {}),
    ("linking-qr", linking_qr),
    ("linking-phone", linking_phone),
    ("syncing", syncing),
    ("syncing-dark", syncing_dark),
    ("home", home),
    ("chat-dark", chat_dark),
    ("chat-light", chat_light),
    ("chat-info", chat_info),
    ("direct-chat", direct_chat),
    ("new-chat", new_chat),
    ("starred", starred),
    ("clear-chat", clear_chat),
    ("settings", settings),
    ("profile", profile),
    ("multi-select", multi_select),
    ("message-info", message_info),
    ("communities", communities),
    ("comments", comments),
    ("channels", channels),
    ("calls", calls),
    ("incoming-call", incoming_call),
    ("incoming-video-call", incoming_video_call),
    ("active-video-call", active_video_call),
    ("active-video-call-peer-off", active_video_call_peer_off),
    ("active-video-call-compact", active_video_call_compact),
    ("active-video-call-fullscreen", active_video_call_fullscreen),
    ("active-video-call-failed", active_video_call_failed),
    ("active-call-upgrade", active_call_upgrade),
    ("settings-media", settings_media),
];

pub const COMMUNITY: &str = "120363200000000001@g.us";
pub const ANNOUNCEMENT: &str = "120363200000000002@g.us";
pub const COMMUNITY_GENERAL: &str = "120363200000000003@g.us";
pub const COMMUNITY_GUILD: &str = "120363200000000004@g.us";
pub const COMMUNITY_EVENTS: &str = "120363200000000005@g.us";

pub use channels_calls::incoming_call;
pub use communities::comments;
pub use scenes::{syncing, syncing_dark};
pub use workspace::workspace;
