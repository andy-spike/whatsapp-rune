use super::*;
pub fn linking_qr(s: &mut AppUiState) {
    s.session_step(SessionEvent::ConnectionChanged(ConnectionState::Linking));
    s.session_step(SessionEvent::AuthUpdated(AuthPrompt::QrCode {
        data: DEMO_QR.into(),
        expires_at: Some(now_ts() + 20),
    }));
}

pub fn linking_phone(s: &mut AppUiState) {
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
    starred.sort_by_key(|message| std::cmp::Reverse(message.timestamp));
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
    }, ScheduledMessageItem {
        id: MessageId::new("scheduled-2"),
        chat_id: chat.clone(),
        preview: "Couldn't confirm this one yet".into(),
        send_at: now_ts() + 7_200,
        reveal_key_id: "rk-demo-2".into(),
        reveal_key: vec![1; 32],
        created_at: now_ts(),
        state: crate::domain::ScheduledState::Unconfirmed,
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

fn seed_labeled_messages(s: &mut AppUiState) {
    let chat = ChatId::new(TEAM);
    s.chat_list.filter = ChatFilter::Label("launch".into());
    s.starred.phase = StarredPhase::LoadedLabel {
        label_id: "launch".into(),
    };
    s.starred.messages = s
        .chat
        .messages
        .get(&chat)
        .map(|messages| {
            messages
                .iter()
                .filter(|message| message.label_ids.iter().any(|id| id == "launch"))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
}

pub fn labeled_messages(s: &mut AppUiState) {
    chat_dark(s);
    seed_labeled_messages(s);
}

pub fn labeled_messages_light(s: &mut AppUiState) {
    chat_light(s);
    seed_labeled_messages(s);
}
