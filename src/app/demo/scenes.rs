use super::*;
pub fn link_notice_dark(s: &mut AppUiState) {
    s.settings.theme = ThemePreference::Dark;
    s.session_step(SessionEvent::ConnectionChanged(ConnectionState::Linking));
}

pub fn link_notice_light(s: &mut AppUiState) {
    link_notice_dark(s);
    s.settings.theme = ThemePreference::Light;
}

pub fn settings_about_dark(s: &mut AppUiState) {
    chat_dark(s);
    let _ = s.settings_step(SettingsEvent::Open);
    let _ = s.settings_step(SettingsEvent::SelectTab(crate::ui::state::SettingsTab::About));
}

pub fn settings_about_light(s: &mut AppUiState) {
    settings_about_dark(s);
    s.settings.theme = ThemePreference::Light;
}

pub fn update_available_dark(s: &mut AppUiState) {
    chat_dark(s);
    s.updates_step(crate::ui::state::UpdateEvent::Found("0.2.0".into()));
}

pub fn update_available_light(s: &mut AppUiState) {
    update_available_dark(s);
    s.settings.theme = ThemePreference::Light;
}

pub fn settings_update_dark(s: &mut AppUiState) {
    settings_about_dark(s);
    s.updates_step(crate::ui::state::UpdateEvent::Found("0.2.0".into()));
}

pub fn linking_qr(s: &mut AppUiState) {
    s.session_step(SessionEvent::AcceptLinkNotice);
    s.session_step(SessionEvent::ConnectionChanged(ConnectionState::Linking));
    s.session_step(SessionEvent::AuthUpdated(AuthPrompt::QrCode {
        data: DEMO_QR.into(),
        expires_at: Some(now_ts() + 20),
    }));
}

pub fn linking_phone(s: &mut AppUiState) {
    s.session_step(SessionEvent::AcceptLinkNotice);
    s.session_step(SessionEvent::ConnectionChanged(ConnectionState::Linking));
    s.session.pairing = PairingPhase::Phone;
    s.session.phone_input = rune::TextEdit::new("+1 555 123 4567");
    s.session_step(SessionEvent::AuthUpdated(AuthPrompt::PairingCode {
        code: "ABCD1234".into(),
    }));
}

pub fn syncing(s: &mut AppUiState) {
    s.settings.theme = ThemePreference::Light;
    s.chat_list.chats.clear();
    s.session_step(SessionEvent::ConnectionChanged(ConnectionState::Syncing {
        progress: None,
    }));
}

pub fn syncing_dark(s: &mut AppUiState) {
    s.settings.theme = ThemePreference::Dark;
    s.chat_list.chats.clear();
    s.session_step(SessionEvent::ConnectionChanged(ConnectionState::Syncing {
        progress: Some(0.42),
    }));
}

pub fn home(s: &mut AppUiState) {
    workspace(s);
    s.settings.theme = ThemePreference::Light;
    let _ = s.chat.active_chat.step(ActiveChatEvent::Close);
}

pub fn chat_dark(s: &mut AppUiState) {
    workspace(s);
    s.settings.theme = ThemePreference::Dark;
}

pub fn chat_light(s: &mut AppUiState) {
    workspace(s);
    s.settings.theme = ThemePreference::Light;
}

pub fn chat_info(s: &mut AppUiState) {
    chat_dark(s);
    let _ = s.info_drawer_step(InfoDrawerEvent::Open);
}

pub fn direct_chat(s: &mut AppUiState) {
    chat_dark(s);
    s.settings.theme = ThemePreference::System;
    let _ = s.chat.active_chat.step(ActiveChatEvent::Open(ChatId::new(ADA)));
}

pub fn new_chat(s: &mut AppUiState) {
    chat_dark(s);
    s.session.own_user_id = Some(UserId::new(ME));
    for (id, name, phone) in [
        (BOB, "Bob Martínez", "15551230002"),
        (MIA, "Mia Chen", "15551230003"),
        ("15551230009@s.whatsapp.net", "Landlord", "15551230009"),
        (
            "573001234567@s.whatsapp.net",
            "Camilo Rojas",
            "573001234567",
        ),
    ] {
        s.contacts.items.insert(
            UserId::new(id),
            ContactInfo {
                id: UserId::new(id),
                name: Some(name.into()),
                push_name: None,
                phone: Some(phone.into()),
                about: None,
                avatar_path: None,
                username: None,
            },
        );
    }
    let mut directory: Vec<ContactInfo> = s.contacts.items.values().cloned().collect();
    directory.sort_by(|a, b| {
        let (a_name, b_name) = (a.display_name(), b.display_name());
        a_name
            .starts_with('+')
            .cmp(&b_name.starts_with('+'))
            .then_with(|| a_name.to_lowercase().cmp(&b_name.to_lowercase()))
    });
    s.contacts.contact_directory = directory;
    let _ = s.contacts.new_chat_phase.step(NewChatEvent::Open);
    s.contacts.new_chat_query = rune::TextEdit::new("");
    s.contacts.new_chat_query.focused = true;
}

pub fn starred(s: &mut AppUiState) {
    chat_dark(s);
    let direct = MessageItem {
        id: MessageId::new("s-ada"),
        chat_id: ChatId::new(ADA),
        sender_id: UserId::new(ADA),
        sender_name: "Ada".into(),
        outgoing: false,
        timestamp: now_ts() - 7 * 3_600,
        seq: 0,
        kind: text("Don't forget the blueprints for tomorrow's demo"),
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Read,
        edited: false,
        deleted: false,
        starred: true,
        forwarded: false,
        mentions: Vec::new(),
        view_once: false,
        view_once_opened: false,
        kept: false,
        ephemeral_expiration: 0,
        ephemeral_start: 0,
        link_preview: None,
        label_ids: Vec::new(),
    };
    s.chat.messages.insert(ChatId::new(ADA), vec![direct]);
    let mut starred: Vec<MessageItem> = s
        .chat
        .messages
        .values()
        .flatten()
        .filter(|m| m.starred)
        .cloned()
        .collect();
    starred.sort_by_key(|m| std::cmp::Reverse(m.cursor()));
    s.starred.phase = StarredPhase::Loaded { chat: None };
    s.starred.messages = starred;
}

pub fn clear_chat(s: &mut AppUiState) {
    chat_dark(s);
    s.request_clear_chat(ChatId::new(TEAM));
}

pub fn settings(s: &mut AppUiState) {
    chat_dark(s);
    let _ = s.settings_step(SettingsEvent::Open);
    s.settings.auto_download_images = true;
    let now = now_ts();
    let latest = crate::domain::DatabaseBackupInfo {
        file_name: "whatsapp.db.backup-auto-20261229".into(),
        path: std::path::PathBuf::from("/tmp/whatsapp.db.backup-auto-20261229"),
        created_at: now - 3_600,
        size_bytes: 4_820_000,
        kind: crate::domain::DatabaseBackupKind::Automatic,
    };
    let older = crate::domain::DatabaseBackupInfo {
        file_name: "whatsapp.db.backup-auto-20261228".into(),
        path: std::path::PathBuf::from("/tmp/whatsapp.db.backup-auto-20261228"),
        created_at: now - 90_000,
        size_bytes: 4_610_000,
        kind: crate::domain::DatabaseBackupKind::Automatic,
    };
    s.settings_ui.db_recovery.health = Some(crate::domain::DatabaseHealth {
        integrity_ok: true,
        detail: None,
        last_checked_at: Some(now - 1_200),
        backups: vec![latest, older],
    });
    s.settings_ui.db_recovery.load = LoadState::Loaded;
}

pub fn db_recovery(s: &mut AppUiState) {
    workspace(s);
    s.settings.theme = ThemePreference::Dark;
    s.app_lock.state = crate::ui::state::AppLockState::Unknown;
    s.app_lock.startup_backup = Some(crate::domain::DatabaseBackupInfo {
        file_name: "whatsapp.db.backup-auto-20261229".into(),
        path: std::path::PathBuf::from("/tmp/whatsapp.db.backup-auto-20261229"),
        created_at: now_ts() - 3_600,
        size_bytes: 4_820_000,
        kind: crate::domain::DatabaseBackupKind::Automatic,
    });
    s.app_lock.settings_error = Some(
        "Couldn't open the message database (file is not a database). A verified backup (whatsapp.db.backup-auto-20261229) is available. Check disk space and permissions, or restore the backup and retry."
            .to_owned(),
    );
}

pub fn profile(s: &mut AppUiState) {
    chat_dark(s);
    s.session.own_user_id = Some(UserId::new(ME));
    s.profile.own_profile = Some(OwnProfile {
        user_id: Some(UserId::new(ME)),
        push_name: "Alex Rivera".into(),
        about: Some("Building calm software".into()),
        about_emoji: Some("✨".into()),
        about_expires_at: None,
        username: Some("alexrivera".into()),
        phone: Some("15550000000".into()),
        avatar_path: None,
    });
    s.profile.panel = crate::ui::state::ProfilePanelPhase::Open { dirty: false };
    s.profile.own_profile_name_input = rune::TextEdit::new("Alex Rivera");
    s.profile.own_profile_about_input = rune::TextEdit::new("Building calm software");
    s.profile.own_profile_emoji_input = rune::TextEdit::new("✨");
    s.profile.own_profile_duration = TextStatusDuration::Never;
}

pub fn multi_select(s: &mut AppUiState) {
    chat_dark(s);
    let team = ChatId::new(TEAM);
    s.begin_message_selection(&team, &MessageId::new("m1"));
    s.toggle_message_selection(&team, &MessageId::new("m3"));
    s.toggle_message_selection(&team, &MessageId::new("m6"));
}

pub fn message_info(s: &mut AppUiState) {
    chat_dark(s);
    s.session.own_user_id = Some(UserId::new(ME));
    let team = ChatId::new(TEAM);
    let id = MessageId::new("m6");
    s.open_message_info(&team, &id);
    if let Some(info) = s.dialogs.message_info.as_mut() {
        info.phase = MessageInfoPhase::Loaded;
        info.receipts = vec![
            crate::domain::MessageReceiptEntry {
                user_id: UserId::new(ADA),
                user_name: Some("Ada Lovelace".into()),
                delivered_at: Some(now_ts() - 570),
                read_at: Some(now_ts() - 500),
                played_at: None,
            },
            crate::domain::MessageReceiptEntry {
                user_id: UserId::new(BOB),
                user_name: Some("Bob Martínez".into()),
                delivered_at: Some(now_ts() - 540),
                read_at: Some(now_ts() - 460),
                played_at: None,
            },
            crate::domain::MessageReceiptEntry {
                user_id: UserId::new(MIA),
                user_name: Some("Mia Chen".into()),
                delivered_at: Some(now_ts() - 500),
                read_at: None,
                played_at: None,
            },
        ];
    }
}

fn notification_settings_scene(s: &mut AppUiState, dark: bool) {
    chat_dark(s);
    s.settings.theme = if dark {
        ThemePreference::Dark
    } else {
        ThemePreference::Light
    };
    s.settings.notifications_enabled = true;
    s.settings.notification_messages = true;
    s.settings.notification_preview = true;
    s.settings.notification_reactions = true;
    s.settings.notification_calls = true;
    s.settings.notification_channels = true;
    s.settings.notification_sound = true;
    s.settings.notifications_paused_until = None;
    let _ = s.settings_step(SettingsEvent::Open);
    let _ = s.settings_step(SettingsEvent::SelectTab(crate::ui::state::SettingsTab::General));
}

pub fn settings_notifications_dark(s: &mut AppUiState) {
    notification_settings_scene(s, true);
}

pub fn settings_notifications_light(s: &mut AppUiState) {
    notification_settings_scene(s, false);
}

fn poll_message(chat: &ChatId, id: &str, ts: i64) -> MessageItem {
    MessageItem {
        id: MessageId::new(id),
        chat_id: chat.clone(),
        sender_id: UserId::new(BOB),
        sender_name: "Bob".into(),
        outgoing: false,
        timestamp: ts,
        seq: 0,
        kind: MessageKind::Poll {
            question: "Which release day works best?".into(),
            options: vec![
                PollOption {
                    name: "Tuesday".into(),
                },
                PollOption {
                    name: "Thursday".into(),
                },
            ],
            selectable_count: 1,
            is_quiz: true,
            correct_option: Some("Thursday".into()),
            votes: vec![PollVote {
                voter_id: UserId::new(BOB),
                voter_name: Some("Bob".into()),
                selected: vec!["Thursday".into()],
                timestamp: ts + 10,
            }],
        },
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Read,
        edited: false,
        deleted: false,
        starred: false,
        forwarded: false,
        mentions: Vec::new(),
        view_once: false,
        view_once_opened: false,
        kept: false,
        ephemeral_expiration: 0,
        ephemeral_start: 0,
        link_preview: None,
        label_ids: Vec::new(),
    }
}

fn quiz_voted_scene(s: &mut AppUiState, dark: bool) {
    if dark {
        chat_dark(s);
    } else {
        chat_light(s);
    }
    s.session.own_user_id = Some(UserId::new(ME));
    let team = ChatId::new(TEAM);
    let mut poll = poll_message(&team, "demo_quiz", now_ts() - 5);
    if let MessageKind::Poll { votes, .. } = &mut poll.kind {
        votes.push(PollVote {
            voter_id: UserId::new(ME),
            voter_name: Some("You".into()),
            selected: vec!["Thursday".into()],
            timestamp: now_ts() - 2,
        });
    }
    if let Some(messages) = s.chat.messages.get_mut(&team) {
        messages.retain(|message| message.id != poll.id);
        messages.push(poll);
    }
    s.chat.timeline = Default::default();
}

pub fn quiz_voted_dark(s: &mut AppUiState) {
    quiz_voted_scene(s, true);
}

pub fn quiz_voted_light(s: &mut AppUiState) {
    quiz_voted_scene(s, false);
}

fn pinned_messages_scene(s: &mut AppUiState, dark: bool) {
    if dark {
        chat_dark(s);
    } else {
        chat_light(s);
    }
    let team = ChatId::new(TEAM);
    let now = now_ts();
    if let Some(summary) = s.chat_mut(&team) {
        summary.pinned_messages = vec![
            crate::domain::ChatPin {
                message_id: MessageId::new("m1"),
                pinned_at: now - 120,
                pinned_until: Some(now + 86_400),
            },
            crate::domain::ChatPin {
                message_id: MessageId::new("m2"),
                pinned_at: now - 60,
                pinned_until: Some(now + 604_800),
            },
            crate::domain::ChatPin {
                message_id: MessageId::new("m3"),
                pinned_at: now - 30,
                pinned_until: None,
            },
        ];
        summary.sync_legacy_pin();
    }
    s.chat.pin_banner_index = 1;
}

pub fn pinned_messages_dark(s: &mut AppUiState) {
    pinned_messages_scene(s, true);
}

pub fn pinned_messages_light(s: &mut AppUiState) {
    pinned_messages_scene(s, false);
}

fn unsupported_scene(s: &mut AppUiState, dark: bool) {
    if dark {
        chat_dark(s);
    } else {
        chat_light(s);
    }
    let team = ChatId::new(TEAM);
    let message = MessageItem {
        id: MessageId::new("demo_unsupported"),
        chat_id: team.clone(),
        sender_id: UserId::new(ADA),
        sender_name: "Ada".into(),
        outgoing: false,
        timestamp: now_ts() - 1,
        seq: 0,
        kind: MessageKind::System(
            "This message isn't supported here. Open it on your phone.".into(),
        ),
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Read,
        edited: false,
        deleted: false,
        starred: false,
        forwarded: false,
        mentions: Vec::new(),
        view_once: false,
        view_once_opened: false,
        kept: false,
        ephemeral_expiration: 0,
        ephemeral_start: 0,
        link_preview: None,
        label_ids: Vec::new(),
    };
    if let Some(messages) = s.chat.messages.get_mut(&team) {
        messages.retain(|existing| existing.id != message.id);
        for (id, outgoing) in [("demo_view_once_in", false), ("demo_view_once_out", true)] {
            messages.push(MessageItem {
                id: MessageId::new(id),
                kind: MessageKind::Unavailable,
                view_once: true,
                outgoing,
                ..message.clone()
            });
        }
        messages.push(message);
    }
    s.chat.timeline = Default::default();
}

pub fn unsupported_message_dark(s: &mut AppUiState) {
    unsupported_scene(s, true);
}

pub fn unsupported_message_light(s: &mut AppUiState) {
    unsupported_scene(s, false);
}

pub fn location_dialog(s: &mut AppUiState) {
    chat_dark(s);
    let _ = s
        .chat
        .active_chat
        .step(ActiveChatEvent::Open(ChatId::new(ADA)));
    crate::ui::rich_cards::open_location_dialog(s);
    if let Some(dialog) = s.composer.create_location_dialog.as_mut() {
        dialog.input = rune::TextEdit::new("https://www.google.com/maps/@4.711,-74.0721,17z");
    }
}

pub fn location_dialog_light(s: &mut AppUiState) {
    chat_light(s);
    let _ = s
        .chat
        .active_chat
        .step(ActiveChatEvent::Open(ChatId::new(ADA)));
    crate::ui::rich_cards::open_location_dialog(s);
    if let Some(dialog) = s.composer.create_location_dialog.as_mut() {
        dialog.input = rune::TextEdit::new("4.711, -74.0721");
        dialog.name = rune::TextEdit::new("Botanical Garden");
        dialog.address = rune::TextEdit::new("Calle 63, Bogotá");
    }
}

fn seed_scheduled(s: &mut AppUiState) {
    let chat = ChatId::new(TEAM);
    s.scheduled.items = vec![ScheduledMessageItem {
        id: MessageId::new("scheduled-1"),
        chat_id: chat.clone(),
        preview: "Ship it tonight 🚀".into(),
        send_at: now_ts() + 3_600,
        reveal_key_id: "rk-demo".into(),
        reveal_key: vec![0; 32],
        created_at: now_ts(),
        state: crate::domain::ScheduledState::Scheduled,
        ephemeral_expiration: 0,
    }, ScheduledMessageItem {
        id: MessageId::new("scheduled-2"),
        chat_id: chat.clone(),
        preview: "Couldn't confirm this one yet".into(),
        send_at: now_ts() + 7_200,
        reveal_key_id: "rk-demo-2".into(),
        reveal_key: vec![1; 32],
        created_at: now_ts(),
        state: crate::domain::ScheduledState::Unconfirmed,
        ephemeral_expiration: 0,
    }];
    s.scheduled.list_dialog.open(chat);
}

pub fn scheduled_list(s: &mut AppUiState) {
    chat_dark(s);
    seed_scheduled(s);
}

pub fn scheduled_list_light(s: &mut AppUiState) {
    chat_light(s);
    seed_scheduled(s);
}

fn seed_message_labels(s: &mut AppUiState) {
    crate::ui::labels::open_message_labels(
        s,
        ChatId::new(TEAM),
        MessageId::new("m7"),
    );
}

pub fn message_labels(s: &mut AppUiState) {
    chat_dark(s);
    seed_message_labels(s);
}

pub fn message_labels_light(s: &mut AppUiState) {
    chat_light(s);
    seed_message_labels(s);
}

fn seed_schedule_dialog(s: &mut AppUiState) {
    s.composer.composer_draft = rune::TextEdit::new("Shipping it tonight 🚀");
    crate::ui::rich_cards::open_schedule_dialog(s);
}

pub fn schedule_dialog(s: &mut AppUiState) {
    chat_dark(s);
    seed_schedule_dialog(s);
}

pub fn schedule_dialog_light(s: &mut AppUiState) {
    chat_light(s);
    seed_schedule_dialog(s);
}

fn labeled_demo_messages(s: &AppUiState) -> Vec<MessageItem> {
    let chat = ChatId::new(TEAM);
    s.chat
        .messages
        .get(&chat)
        .map(|messages| {
            messages
                .iter()
                .filter(|message| message.label_ids.iter().any(|id| id == "launch"))
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

fn seed_labeled_messages(s: &mut AppUiState) {
    s.chat_list.filter = ChatFilter::Label("launch".into());
    let messages = labeled_demo_messages(s);
    s.label_messages = crate::ui::state::LabelMessagesPhase::Loaded {
        label_id: "launch".into(),
        messages,
    };
}

fn seed_labeled_messages_list(s: &mut AppUiState) {
    s.chat_list.filter = ChatFilter::Label("launch".into());
    let messages = labeled_demo_messages(s);
    s.label_messages = crate::ui::state::LabelMessagesPhase::Loaded {
        label_id: "launch".into(),
        messages: messages.clone(),
    };
    s.starred.phase = StarredPhase::LoadedLabel {
        label_id: "launch".into(),
    };
    s.starred.messages = messages;
}

pub fn labeled_messages(s: &mut AppUiState) {
    chat_dark(s);
    seed_labeled_messages(s);
}

pub fn labeled_messages_light(s: &mut AppUiState) {
    chat_light(s);
    seed_labeled_messages(s);
}

pub fn labeled_messages_list(s: &mut AppUiState) {
    chat_dark(s);
    seed_labeled_messages_list(s);
}

pub fn labeled_messages_list_light(s: &mut AppUiState) {
    chat_light(s);
    seed_labeled_messages_list(s);
}
