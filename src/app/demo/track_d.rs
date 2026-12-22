use std::path::PathBuf;

use rune::TextEdit;

use super::*;
use crate::domain::{
    AccountNotices, ChannelAdminInfo, ChannelFollower, ChannelInvitePreview, GroupInvitePreview,
    GroupParticipant, PrivacyScope, PrivacySettings, ReportedGroupMessageEntry, StatusAudience,
    StatusAudienceMode, StatusAuthorGroup, StatusContent, StatusItem, StatusViewerEntry,
};
use crate::ui::state::{
    ChannelJoinPhase, JoinGroupPhase, LoadState, PrivacyExceptionsDialogState, StatusPostTab,
    StatusViewersDialogState, UsernameLookupPhase,
};

const DESIGN_CHANNEL: &str = "120363000000000901@newsletter";

fn fill_contacts(s: &mut AppUiState) {
    for (id, name, phone, username) in [
        (ADA, "Ada Lovelace", "15551230001", Some("adalovelace")),
        (BOB, "Bob Martínez", "15551230002", Some("bobm")),
        (MIA, "Mia Chen", "15551230003", None),
        ("15551230004@s.whatsapp.net", "Sam Okafor", "15551230004", None),
        (
            "573001234567@s.whatsapp.net",
            "Camilo Rojas",
            "573001234567",
            None,
        ),
        (
            "15551230005@s.whatsapp.net",
            "Zoe Park",
            "15551230005",
            Some("zoepark"),
        ),
    ] {
        let info = ContactInfo {
            id: UserId::new(id),
            name: Some(name.into()),
            push_name: None,
            phone: Some(phone.into()),
            about: None,
            avatar_path: None,
            username: username.map(str::to_owned),
        };
        s.contacts.items.insert(UserId::new(id), info);
    }
    let mut directory: Vec<ContactInfo> = s.contacts.items.values().cloned().collect();
    directory.sort_by(|a, b| {
        let (a_name, b_name) = (a.display_name(), b.display_name());
        a_name
            .to_lowercase()
            .cmp(&b_name.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    s.contacts.contact_directory = directory;
}

fn privacy_exceptions(s: &mut AppUiState) {
    settings(s);
    fill_contacts(s);
    let mut privacy = PrivacySettings {
        loaded: true,
        default_disappearing_secs: 86_400,
        ..PrivacySettings::default()
    };
    privacy.set_scope(
        crate::domain::PrivacySettingKind::LastSeen,
        Some(PrivacyScope::ContactsExcept),
    );
    privacy.set_scope(
        crate::domain::PrivacySettingKind::ProfilePhoto,
        Some(PrivacyScope::ContactsExcept),
    );
    privacy.set_exceptions(
        crate::domain::PrivacySettingKind::LastSeen,
        vec![UserId::new(BOB)],
    );
    privacy.set_exceptions(
        crate::domain::PrivacySettingKind::ProfilePhoto,
        vec![UserId::new(BOB)],
    );
    privacy.set_exception_load(
        crate::domain::PrivacySettingKind::LastSeen,
        crate::domain::PrivacyListLoadState::Loaded,
    );
    privacy.set_exception_load(
        crate::domain::PrivacySettingKind::ProfilePhoto,
        crate::domain::PrivacyListLoadState::Loaded,
    );
    s.settings_ui.settings_tab = crate::ui::state::SettingsTab::Privacy;
    s.settings_ui.privacy = privacy;
    s.settings_ui.privacy_load = LoadState::Loaded;
    s.settings_ui
        .privacy_exceptions_dialog
        .open(PrivacyExceptionsDialogState {
            kind: crate::domain::PrivacySettingKind::LastSeen,
            query: TextEdit::default(),
            selected: std::iter::once(UserId::new(BOB)).collect(),
        });
}

fn group_join_preview(s: &mut AppUiState) {
    workspace(s);
    crate::ui::group_admin::open_join_group_dialog(s);
    if let Some(dialog) = s.groups.join_group_dialog.as_mut() {
        dialog.input = TextEdit::new("https://chat.whatsapp.com/AbCdEfGh");
        dialog.phase = JoinGroupPhase::Preview {
            preview: GroupInvitePreview {
                code: "AbCdEfGh".into(),
                subject: "Weekend Hikers".into(),
                description: Some("Trail plans, carpooling and photos from Saturday walks.".into()),
                participant_count: 42,
                created_at: Some(now_ts() - 120 * 86_400),
            },
        };
    }
}

fn group_join_pending(s: &mut AppUiState) {
    workspace(s);
    crate::ui::group_admin::open_join_group_dialog(s);
    if let Some(dialog) = s.groups.join_group_dialog.as_mut() {
        dialog.phase = JoinGroupPhase::Pending {
            chat: ChatId::new("120363099999999999@g.us"),
            name: "Weekend Hikers".into(),
        };
    }
}

fn group_add_history(s: &mut AppUiState) {
    workspace(s);
    fill_contacts(s);
    crate::ui::group_admin::open_add_participants(s, ChatId::new(TEAM));
    if let Some(dialog) = s.groups.add_participants_dialog.as_mut() {
        dialog.share_history = true;
        dialog.selected.insert(UserId::new("15551230004@s.whatsapp.net"));
    }
}

fn group_member_label(s: &mut AppUiState) {
    chat_dark(s);
    s.session.own_user_id = Some(UserId::new(ME));
    let _ = s.info_drawer_step(InfoDrawerEvent::Open);
    crate::ui::group_admin::open_member_label_dialog(s, &ChatId::new(TEAM));
    if let Some(dialog) = s.groups.member_label_dialog.as_mut() {
        dialog.input = TextEdit::new("Design lead");
    }
}

fn group_settings_advanced(s: &mut AppUiState) {
    chat_dark(s);
    s.session.own_user_id = Some(UserId::new(ME));
    if let Some(group) = s.groups.group_info.get_mut(&ChatId::new(TEAM)) {
        group.allow_admin_reports = false;
        group.participant_label_enabled = false;
    }
    let _ = s.info_drawer_step(InfoDrawerEvent::Open);
}

fn group_reported(s: &mut AppUiState) {
    chat_dark(s);
    s.session.own_user_id = Some(UserId::new(ME));
    s.groups.reported_messages_loaded.insert(ChatId::new(TEAM));
    s.groups.reported_messages.insert(
        ChatId::new(TEAM),
        vec![
            ReportedGroupMessageEntry {
                message_id: "m7".into(),
                preview: Some("Buy cheap followers at example dot com".into()),
                timestamp: Some(now_ts() - 1_800),
                reporters: vec!["Mia Chen".into(), "Bob Martínez".into()],
            },
            ReportedGroupMessageEntry {
                message_id: "m4".into(),
                preview: Some("Voice message".into()),
                timestamp: Some(now_ts() - 2_400),
                reporters: vec!["Sam Okafor".into()],
            },
        ],
    );
    let _ = s.info_drawer_step(InfoDrawerEvent::Open);
}

fn community_members(s: &mut AppUiState) {
    communities(s);
    s.communities
        .members_dialog
        .open(crate::ui::state::CommunityMembersDialogState {
            community: ChatId::new(COMMUNITY),
            query: TextEdit::default(),
        });
    s.communities.community_members.insert(
        ChatId::new(COMMUNITY),
        vec![
            GroupParticipant {
                id: UserId::new(ME),
                name: Some("You".into()),
                is_admin: true,
                is_super_admin: true,
                wire: None,
                label: None,
            },
            GroupParticipant {
                id: UserId::new(ADA),
                name: Some("Ada Lovelace".into()),
                is_admin: true,
                is_super_admin: false,
                wire: None,
                label: None,
            },
            GroupParticipant {
                id: UserId::new(BOB),
                name: Some("Bob Martínez".into()),
                is_admin: false,
                is_super_admin: false,
                wire: None,
                label: None,
            },
            GroupParticipant {
                id: UserId::new(MIA),
                name: Some("Mia Chen".into()),
                is_admin: false,
                is_super_admin: false,
                wire: None,
                label: None,
            },
        ],
    );
    s.communities
        .community_members_load
        .insert(ChatId::new(COMMUNITY), LoadState::Loaded);
}

fn community_create_hidden(s: &mut AppUiState) {
    communities(s);
    s.open_create_subgroup(ChatId::new(COMMUNITY));
    if let Some(dialog) = s.communities.create_subgroup_dialog.as_mut() {
        dialog.name = TextEdit::new("Study circle");
        dialog.hidden = true;
    }
}

fn channel_preview(s: &mut AppUiState) {
    channels(s);
    crate::ui::channels::open_join_channel_dialog(s);
    if let Some(dialog) = s.channels.channel_join_dialog.as_mut() {
        dialog.input = TextEdit::new("https://whatsapp.com/channel/AbCd1234");
        dialog.phase = ChannelJoinPhase::Preview {
            preview: ChannelInvitePreview {
                code: "AbCd1234".into(),
                id: ChatId::new(DESIGN_CHANNEL),
                name: "Design Weekly".into(),
                description: Some("Product design stories and launches".into()),
                subscriber_count: 128_400,
                verified: true,
            },
        };
    }
}

fn sample_followers() -> Vec<ChannelFollower> {
    vec![
        ChannelFollower {
            user_id: UserId::new(ME),
            name: "You".into(),
            username: Some("alexrivera".into()),
            role: ChannelRole::Owner,
            follow_time: Some(now_ts() - 300 * 86_400),
        },
        ChannelFollower {
            user_id: UserId::new(ADA),
            name: "Ada Lovelace".into(),
            username: Some("adalovelace".into()),
            role: ChannelRole::Admin,
            follow_time: Some(now_ts() - 200 * 86_400),
        },
        ChannelFollower {
            user_id: UserId::new(BOB),
            name: "Bob Martínez".into(),
            username: None,
            role: ChannelRole::Subscriber,
            follow_time: Some(now_ts() - 40 * 86_400),
        },
        ChannelFollower {
            user_id: UserId::new(MIA),
            name: "Mia Chen".into(),
            username: Some("miachen".into()),
            role: ChannelRole::Subscriber,
            follow_time: Some(now_ts() - 2 * 86_400),
        },
    ]
}

fn channel_followers(s: &mut AppUiState) {
    channels(s);
    s.session.own_user_id = Some(UserId::new(ME));
    let channel = ChatId::new(DESIGN_CHANNEL);
    s.channels
        .channel_followers
        .insert(channel.clone(), sample_followers());
    s.channels
        .channel_followers_load
        .insert(channel.clone(), LoadState::Loaded);
    crate::ui::channels::open_channel_followers(s, channel);
}

fn channel_admins(s: &mut AppUiState) {
    channels(s);
    s.session.own_user_id = Some(UserId::new(ME));
    let channel = ChatId::new(DESIGN_CHANNEL);
    s.channels
        .channel_followers
        .insert(channel.clone(), sample_followers());
    s.channels
        .channel_followers_load
        .insert(channel.clone(), LoadState::Loaded);
    s.channels.channel_admin_info.insert(
        channel.clone(),
        ChannelAdminInfo {
            admin_count: Some(2),
            admin_profile_name: Some("Alex Rivera".into()),
            admin_profiles_enabled: Some(true),
            follower_activity_muted: Some(false),
        },
    );
    s.channels
        .channel_admin_info_load
        .insert(channel.clone(), LoadState::Loaded);
    crate::ui::channels::open_channel_admins(s, channel);
}

fn channel_transfer(s: &mut AppUiState) {
    channels(s);
    s.session.own_user_id = Some(UserId::new(ME));
    crate::ui::channels::open_transfer_channel_ownership(
        s,
        ChatId::new(DESIGN_CHANNEL),
        UserId::new(ADA),
        "Ada Lovelace".into(),
    );
}

fn channel_edit_post(s: &mut AppUiState) {
    channels(s);
    crate::ui::channels::open_edit_channel_post(
        s,
        ChatId::new(DESIGN_CHANNEL),
        100,
        "Welcome to *Design Weekly*!\nThis week we are sharing the _new onboarding flow_ and a few details from the workshop.".into(),
    );
}

fn channel_media(s: &mut AppUiState) {
    channels(s);
    crate::ui::channels::open_channel_media_dialog(s);
    if let Some(dialog) = s.channels.channel_media_dialog.as_mut() {
        dialog.path = Some(PathBuf::from("/home/user/Pictures/studio-desk.jpg"));
        dialog.caption = TextEdit::new("Early explorations for the new home screen");
    }
}

fn status_audience(s: &mut AppUiState) {
    workspace(s);
    fill_contacts(s);
    crate::ui::status::open_post_status(s);
    s.status.audience_sync = crate::ui::state::StatusAudienceSyncState::Known(StatusAudience {
        mode: StatusAudienceMode::OnlyWith,
        users: vec![UserId::new(ADA), UserId::new(BOB)],
    });
    if let Some(dialog) = s.status.status_post_dialog.as_mut() {
        dialog.tab = StatusPostTab::Text;
        dialog.text_input = TextEdit::new("Shipping a small update today");
        dialog.audience_choice = crate::domain::StatusAudienceChoice::PhoneSetting;
    }
}

fn status_viewers(s: &mut AppUiState) {
    workspace(s);
    s.session.own_user_id = Some(UserId::new(ME));
    let status_id = MessageId::new("status-demo-own");
    let item = StatusItem {
        id: status_id.clone(),
        author: UserId::new(ME),
        author_name: "You".into(),
        wire_author: Some(ME.into()),
        outgoing: true,
        timestamp: now_ts() - 600,
        content: StatusContent::Text {
            text: "Shipping a small update today".into(),
            background_argb: 0xFF1E6E4F,
            font: 0,
        },
        viewed: true,
        raw_proto: None,
        audience: None,
    };
    s.status.statuses.insert(
        0,
        StatusAuthorGroup {
            author: UserId::new(ME),
            author_name: "You".into(),
            avatar_path: None,
            is_own: true,
            muted: false,
            items: vec![item],
            latest_timestamp: now_ts() - 600,
            unviewed_count: 0,
        },
    );
    s.status.status_viewers_dialog.open(StatusViewersDialogState {
        status_id: status_id.clone(),
        viewers: vec![
            StatusViewerEntry {
                user_id: UserId::new(ADA),
                name: "Ada Lovelace".into(),
                avatar_path: None,
                viewed_at: Some(now_ts() - 420),
                reaction: Some("❤️".into()),
                reacted_at: Some(now_ts() - 400),
            },
            StatusViewerEntry {
                user_id: UserId::new(BOB),
                name: "Bob Martínez".into(),
                avatar_path: None,
                viewed_at: Some(now_ts() - 300),
                reaction: None,
                reacted_at: None,
            },
            StatusViewerEntry {
                user_id: UserId::new(MIA),
                name: "Mia Chen".into(),
                avatar_path: None,
                viewed_at: Some(now_ts() - 120),
                reaction: Some("😂".into()),
                reacted_at: Some(now_ts() - 110),
            },
        ],
        load: LoadState::Loaded,
    });
}

fn account_notices(s: &mut AppUiState) {
    settings(s);
    s.settings_ui.settings_tab = crate::ui::state::SettingsTab::Account;
    s.notices.notices = AccountNotices {
        loaded: true,
        reachout_active: true,
        reachout_ends_at: Some(now_ts() + 20 * 3_600),
        reachout_enforcement_type: Some("NEW_CHAT_MESSAGES".into()),
        capping_status: Some("FIRST_WARNING".into()),
        total_quota: Some(50),
        used_quota: Some(46),
        remaining_quota: Some(4),
        cycle_end_timestamp: Some(now_ts() + 3 * 86_400),
        ote_status: None,
        mv_status: None,
        reachout_error: None,
        capping_error: None,
    };
    s.notices.load = LoadState::Loaded;
}

fn username_lookup(s: &mut AppUiState) {
    new_chat(s);
    s.contacts.new_chat_query = TextEdit::new("@adalovelace");
    let mut key_input = TextEdit::default();
    key_input.focused = true;
    s.contacts.username_key_input = key_input;
    s.contacts.username_lookup = UsernameLookupPhase::KeyRequired {
        username: "adalovelace".into(),
        key_input: String::new(),
    };
}

fn linking_passkey(s: &mut AppUiState) {
    linking_qr(s);
    s.session_step(SessionEvent::AuthUpdated(AuthPrompt::Error(
        "This account uses a passkey, which this app can't verify yet. Link with the QR code or phone number code instead.".into(),
    )));
}

fn privacy_exceptions_failed(s: &mut AppUiState) {
    privacy_exceptions(s);
    let mut privacy = s.settings_ui.privacy.clone();
    privacy.set_exception_load(
        crate::domain::PrivacySettingKind::LastSeen,
        crate::domain::PrivacyListLoadState::Failed,
    );
    s.settings_ui.privacy = privacy;
}

fn status_audience_unknown(s: &mut AppUiState) {
    workspace(s);
    fill_contacts(s);
    crate::ui::status::open_post_status(s);
    s.status.audience_sync = crate::ui::state::StatusAudienceSyncState::Unknown;
    if let Some(dialog) = s.status.status_post_dialog.as_mut() {
        dialog.tab = StatusPostTab::Text;
        dialog.text_input = TextEdit::new("Shipping a small update today");
        dialog.audience_choice = crate::domain::StatusAudienceChoice::PhoneSetting;
    }
}

macro_rules! scene_pair {
    ($dark:ident, $light:ident, $body:ident) => {
        pub fn $dark(s: &mut AppUiState) {
            $body(s);
            s.settings.theme = ThemePreference::Dark;
        }
        pub fn $light(s: &mut AppUiState) {
            $body(s);
            s.settings.theme = ThemePreference::Light;
        }
    };
}

scene_pair!(privacy_exceptions_dark, privacy_exceptions_light, privacy_exceptions);
scene_pair!(group_join_preview_dark, group_join_preview_light, group_join_preview);
scene_pair!(group_join_pending_dark, group_join_pending_light, group_join_pending);
scene_pair!(group_add_history_dark, group_add_history_light, group_add_history);
scene_pair!(group_member_label_dark, group_member_label_light, group_member_label);
scene_pair!(group_settings_advanced_dark, group_settings_advanced_light, group_settings_advanced);
scene_pair!(group_reported_dark, group_reported_light, group_reported);
scene_pair!(community_members_dark, community_members_light, community_members);
scene_pair!(community_create_hidden_dark, community_create_hidden_light, community_create_hidden);
scene_pair!(channel_preview_dark, channel_preview_light, channel_preview);
scene_pair!(channel_followers_dark, channel_followers_light, channel_followers);
scene_pair!(channel_admins_dark, channel_admins_light, channel_admins);
scene_pair!(channel_transfer_dark, channel_transfer_light, channel_transfer);
scene_pair!(channel_edit_post_dark, channel_edit_post_light, channel_edit_post);
scene_pair!(channel_media_dark, channel_media_light, channel_media);
scene_pair!(status_audience_dark, status_audience_light, status_audience);
scene_pair!(status_viewers_dark, status_viewers_light, status_viewers);
scene_pair!(account_notices_dark, account_notices_light, account_notices);
scene_pair!(username_lookup_dark, username_lookup_light, username_lookup);
scene_pair!(linking_passkey_dark, linking_passkey_light, linking_passkey);
scene_pair!(privacy_exceptions_failed_dark, privacy_exceptions_failed_light, privacy_exceptions_failed);
scene_pair!(status_audience_unknown_dark, status_audience_unknown_light, status_audience_unknown);
