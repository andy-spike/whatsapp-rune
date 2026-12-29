mod app_lock;
mod bubbles;
mod builders;
mod calls_favorites;
mod channels_calls;
mod communities;
mod events;
mod group_calls;
mod interactive;
mod interactive_states;
mod scenes;
mod shortcuts;
mod spell_check;
mod status_archive;
mod track_d;
mod track_h;
mod workspace;

use app_lock::*;
use bubbles::*;
use builders::*;
use calls_favorites::*;
use channels_calls::*;
use communities::*;
use events::*;
use group_calls::*;
use interactive::*;
use interactive_states::*;
use scenes::*;
use shortcuts::*;
use spell_check::*;
use status_archive::*;
use track_d::*;
use track_h::*;

use crate::domain::{
    AuthPrompt, CallDirection, CallOutcome, CallRecord, ChannelPollOption, ChannelPost,
    ChannelPostKind, ChannelReactionCount, ChannelRole, ChannelSummary, ChatId, ChatKind,
    ChatSummary, CommentItem, CommunitySubgroup, CommunitySummary, ConnectionState, ContactInfo,
    ChatDraft, ChatFilter, ChatLabel, GroupInfo, GroupParticipant, IncomingCallAlert, LinkPreview, MediaMeta, MediaPreview,
    MediaStatus, Mention, MessageId, MessageItem, MessageKind, OwnProfile, PresenceState,
    PollOption, PollVote, QuotedMessage, Reaction, ReceiptState, ScheduledMessageItem,
    StickerSound, TextStatusDuration, ThemePreference,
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
    ("linking-notice-dark", link_notice_dark),
    ("linking-notice-light", link_notice_light),
    ("settings-about-dark", settings_about_dark),
    ("settings-about-light", settings_about_light),
    ("settings-update-dark", settings_update_dark),
    ("update-available-dark", update_available_dark),
    ("update-available-light", update_available_light),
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
    ("settings-notifications-dark", settings_notifications_dark),
    ("settings-notifications-light", settings_notifications_light),
    ("quiz-voted-dark", quiz_voted_dark),
    ("quiz-voted-light", quiz_voted_light),
    ("pinned-messages-dark", pinned_messages_dark),
    ("pinned-messages-light", pinned_messages_light),
    ("bubbles-group-dark", bubbles_group_dark),
    ("bubbles-group-light", bubbles_group_light),
    ("bubbles-direct-dark", bubbles_direct_dark),
    ("bubbles-direct-light", bubbles_direct_light),
    ("unsupported-message-dark", unsupported_message_dark),
    ("unsupported-message-light", unsupported_message_light),
    ("privacy-exceptions", privacy_exceptions_dark),
    ("privacy-exceptions-light", privacy_exceptions_light),
    ("group-join-preview", group_join_preview_dark),
    ("group-join-preview-light", group_join_preview_light),
    ("group-join-pending", group_join_pending_dark),
    ("group-join-pending-light", group_join_pending_light),
    ("group-add-history", group_add_history_dark),
    ("group-add-history-light", group_add_history_light),
    ("group-member-label", group_member_label_dark),
    ("group-member-label-light", group_member_label_light),
    ("group-settings-advanced", group_settings_advanced_dark),
    ("group-settings-advanced-light", group_settings_advanced_light),
    ("group-reported", group_reported_dark),
    ("group-reported-light", group_reported_light),
    ("community-members", community_members_dark),
    ("community-members-light", community_members_light),
    ("community-create-hidden", community_create_hidden_dark),
    ("community-create-hidden-light", community_create_hidden_light),
    ("channel-preview", channel_preview_dark),
    ("channel-preview-light", channel_preview_light),
    ("channel-followers", channel_followers_dark),
    ("channel-followers-light", channel_followers_light),
    ("channel-admins", channel_admins_dark),
    ("channel-admins-light", channel_admins_light),
    ("channel-transfer", channel_transfer_dark),
    ("channel-transfer-light", channel_transfer_light),
    ("channel-edit-post", channel_edit_post_dark),
    ("channel-edit-post-light", channel_edit_post_light),
    ("channel-media", channel_media_dark),
    ("channel-media-light", channel_media_light),
    ("status-audience", status_audience_dark),
    ("status-audience-light", status_audience_light),
    ("status-viewers", status_viewers_dark),
    ("status-viewers-light", status_viewers_light),
    ("account-notices", account_notices_dark),
    ("account-notices-light", account_notices_light),
    ("username-lookup", username_lookup_dark),
    ("username-lookup-light", username_lookup_light),
    ("linking-passkey", linking_passkey_dark),
    ("linking-passkey-light", linking_passkey_light),
    ("privacy-exceptions-failed", privacy_exceptions_failed_dark),
    ("privacy-exceptions-failed-light", privacy_exceptions_failed_light),
    ("status-audience-unknown", status_audience_unknown_dark),
    ("status-audience-unknown-light", status_audience_unknown_light),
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
    ("incoming-video-call", incoming_video_call),
    ("active-video-call", active_video_call),
    ("active-video-call-peer-off", active_video_call_peer_off),
    ("active-video-call-compact", active_video_call_compact),
    ("active-video-call-fullscreen", active_video_call_fullscreen),
    ("active-video-call-failed", active_video_call_failed),
    ("active-call-upgrade", active_call_upgrade),
    ("active-group-call-dark", active_group_call_dark),
    ("active-group-call-light", active_group_call_light),
    ("call-link-preview-dark", call_link_preview_dark),
    ("call-link-preview-light", call_link_preview_light),
    ("call-waiting-dark", call_waiting_dark),
    ("call-waiting-light", call_waiting_light),
    ("call-admit-list-dark", call_admit_list_dark),
    ("call-admit-list-light", call_admit_list_light),
    ("call-sharing-screen-dark", call_sharing_screen_dark),
    ("call-sharing-screen-light", call_sharing_screen_light),
    ("call-sharing-screen-compact-dark", call_sharing_screen_compact_dark),
    ("call-sharing-screen-compact-light", call_sharing_screen_compact_light),
    ("call-receiving-screen-dark", call_receiving_screen_dark),
    ("call-receiving-screen-light", call_receiving_screen_light),
    ("group-grid-2-dark", group_grid_2_dark),
    ("group-grid-2-light", group_grid_2_light),
    ("group-grid-4-dark", group_grid_4_dark),
    ("group-grid-4-light", group_grid_4_light),
    ("group-screen-share-dark", group_screen_share_dark),
    ("group-screen-share-light", group_screen_share_light),
    ("settings-media", settings_media),
    ("location-dialog", location_dialog),
    ("location-dialog-light", location_dialog_light),
    ("scheduled-list", scheduled_list),
    ("scheduled-list-light", scheduled_list_light),
    ("message-labels", message_labels),
    ("message-labels-light", message_labels_light),
    ("schedule-dialog", schedule_dialog),
    ("schedule-dialog-light", schedule_dialog_light),
    ("labeled-messages", labeled_messages),
    ("labeled-messages-light", labeled_messages_light),
    ("labeled-messages-list", labeled_messages_list),
    ("labeled-messages-list-light", labeled_messages_list_light),
    ("camera-preview", camera_preview),
    ("camera-preview-light", camera_preview_light),
    ("camera-captured", camera_captured),
    ("camera-captured-light", camera_captured_light),
    ("camera-failed", camera_failed),
    ("camera-failed-light", camera_failed_light),
    ("settings-media-light", settings_media_light),
    ("global-media", global_media_dark),
    ("global-media-light", global_media_light),
    ("global-media-selected", global_media_selected_dark),
    ("global-media-selected-light", global_media_selected_light),
    ("media-delete-confirm", media_delete_confirm_dark),
    ("media-delete-confirm-light", media_delete_confirm_light),
    ("gallery-selection", gallery_selection_dark),
    ("gallery-selection-light", gallery_selection_light),
    ("export-scope", export_scope_dark),
    ("export-scope-light", export_scope_light),
    ("export-locked", export_locked_dark),
    ("export-locked-light", export_locked_light),
    ("export-progress", export_progress_dark),
    ("export-progress-light", export_progress_light),
    ("export-cancelling", export_cancelling_dark),
    ("export-cancelling-light", export_cancelling_light),
    ("storage", storage_manager_dark),
    ("storage-light", storage_manager_light),
    ("storage-chat", storage_chat_dark),
    ("storage-chat-light", storage_chat_light),
    ("storage-confirm-first", storage_confirm_first_dark),
    ("storage-confirm-first-light", storage_confirm_first_light),
    ("storage-confirm-second", storage_confirm_second_dark),
    ("storage-confirm-second-light", storage_confirm_second_light),
    ("clear-chat-media", clear_chat_media_dark),
    ("clear-chat-media-light", clear_chat_media_light),
    ("app-lock-dark", app_lock_dark),
    ("app-lock-light", app_lock_light),
    ("app-lock-forgot-dark", app_lock_forgot_dark),
    ("app-lock-forgot-light", app_lock_forgot_light),
    ("app-lock-call-dark", app_lock_call_dark),
    ("app-lock-call-light", app_lock_call_light),
    ("app-lock-incoming-dark", app_lock_incoming_dark),
    ("app-lock-incoming-light", app_lock_incoming_light),
    ("app-lock-screen-share-dark", app_lock_screen_share_dark),
    ("app-lock-screen-share-light", app_lock_screen_share_light),
    ("settings-privacy-app-lock-dark", settings_privacy_app_lock_dark),
    ("settings-privacy-app-lock-light", settings_privacy_app_lock_light),
    ("app-lock-setup-dark", app_lock_setup_dark),
    ("app-lock-setup-light", app_lock_setup_light),
    ("spell-check-settings-dark", spell_check_settings_dark),
    ("spell-check-settings-light", spell_check_settings_light),
    ("spell-check-composer-dark", spell_check_composer_dark),
    ("spell-check-composer-light", spell_check_composer_light),
    ("shortcuts-settings-dark", shortcuts_settings_dark),
    ("shortcuts-settings-light", shortcuts_settings_light),
    ("status-archive-dark", status_archive_dark),
    ("status-archive-light", status_archive_light),
    ("status-archive-detail-dark", status_archive_detail_dark),
    ("status-archive-detail-light", status_archive_detail_light),
    ("settings-privacy-status-dark", settings_privacy_status_dark),
    ("settings-privacy-status-light", settings_privacy_status_light),
    ("event-plus-one-dark", event_plus_one_dark),
    ("event-plus-one-light", event_plus_one_light),
    ("event-dialog-dark", event_dialog_dark),
    ("event-dialog-light", event_dialog_light),
    ("calls-favorites-dark", calls_favorites_dark),
    ("calls-favorites-light", calls_favorites_light),
    ("calls-favorites-dialog-dark", calls_favorites_dialog_dark),
    ("calls-favorites-dialog-light", calls_favorites_dialog_light),
    ("app-lock-unknown-dark", app_lock_unknown_dark),
    ("app-lock-unknown-light", app_lock_unknown_light),
    ("app-lock-load-failed-dark", app_lock_load_failed_dark),
    ("app-lock-load-failed-light", app_lock_load_failed_light),
    ("db-recovery", db_recovery),
    ("app-lock-logging-out-dark", app_lock_logging_out_dark),
    ("app-lock-logging-out-light", app_lock_logging_out_light),
];

pub const COMMUNITY: &str = "120363200000000001@g.us";
pub const ANNOUNCEMENT: &str = "120363200000000002@g.us";
pub const COMMUNITY_GENERAL: &str = "120363200000000003@g.us";
pub const COMMUNITY_GUILD: &str = "120363200000000004@g.us";
pub const COMMUNITY_EVENTS: &str = "120363200000000005@g.us";

pub use channels_calls::incoming_call;
pub use communities::comments;
pub use scenes::{
    labeled_messages, labeled_messages_light, labeled_messages_list, labeled_messages_list_light,
    location_dialog, location_dialog_light, message_labels, message_labels_light, schedule_dialog,
    schedule_dialog_light, scheduled_list, scheduled_list_light, syncing, syncing_dark,
};
pub use workspace::workspace;
