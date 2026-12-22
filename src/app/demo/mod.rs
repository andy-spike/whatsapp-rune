mod builders;
mod channels_calls;
mod communities;
mod interactive;
mod interactive_states;
mod scenes;
mod workspace;

use builders::*;
use channels_calls::*;
use communities::*;
use interactive::*;
use interactive_states::*;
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
    ("interactive", interactive),
    ("interactive-light", interactive_light),
    ("interactive-cards1", interactive_cards1),
    ("interactive-cards1-light", interactive_cards1_light),
    ("interactive-cards2", interactive_cards2),
    ("interactive-cards2-light", interactive_cards2_light),
    ("interactive-cards3", interactive_cards3),
    ("interactive-cards3-light", interactive_cards3_light),
    ("interactive-info", interactive_info),
    ("interactive-info-light", interactive_info_light),
    ("interactive-list-dialog", interactive_list_dialog),
    (
        "interactive-list-dialog-light",
        interactive_list_dialog_light,
    ),
    ("interactive-product-dialog", interactive_product_dialog),
    (
        "interactive-product-dialog-light",
        interactive_product_dialog_light,
    ),
    ("interactive-order-dialog", interactive_order_dialog),
    (
        "interactive-order-dialog-light",
        interactive_order_dialog_light,
    ),
    ("interactive-quick-replies", interactive_quick_replies),
    (
        "interactive-quick-replies-light",
        interactive_quick_replies_light,
    ),
    (
        "interactive-settings-quick-replies",
        interactive_settings_quick_replies,
    ),
    (
        "interactive-settings-quick-replies-light",
        interactive_settings_quick_replies_light,
    ),
    (
        "interactive-settings-quick-replies-edit",
        interactive_settings_quick_replies_edit,
    ),
    (
        "interactive-settings-quick-replies-edit-light",
        interactive_settings_quick_replies_edit_light,
    ),
    ("interactive-states", interactive_states),
    ("interactive-states-light", interactive_states_light),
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
