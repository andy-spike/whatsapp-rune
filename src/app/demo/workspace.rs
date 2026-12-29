use super::*;

pub fn workspace(s: &mut AppUiState) {
    s.session_step(SessionEvent::ConnectionChanged(ConnectionState::Connected));
    s.session_step(SessionEvent::AuthUpdated(AuthPrompt::None));
    s.settings.auto_download_images = false;

    let mut team = chat(
        TEAM,
        ChatKind::Group,
        "Design Team",
        "Bob: Shipping it tonight 🚀",
        120,
    );
    team.pinned = true;
    team.ephemeral_expiration = 604_800;
    team.pinned_message_id = Some(MessageId::new("m2"));
    team.pinned_until = Some(now_ts() + 604_800);
    team.typing_users = vec!["Ada".into()];
    let mut ada = chat(ADA, ChatKind::Direct, "Ada Lovelace", "See you at 6!", 900);
    ada.unread_count = 3;
    ada.pinned = true;
    let mut bob = chat(
        BOB,
        ChatKind::Direct,
        "Bob Martínez",
        "Voice message",
        3_600,
    );
    bob.last_media = Some(MediaPreview::Voice);
    bob.last_message_outgoing = true;
    bob.last_receipt = Some(ReceiptState::Read);
    let mut family = chat(
        "120363099@g.us",
        ChatKind::Group,
        "Family ❤️",
        "Photo",
        5 * 3_600,
    );
    family.last_sender = Some("Mom".into());
    family.last_media = Some(MediaPreview::Photo);
    family.unread_count = 12;
    family.muted_until = Some(crate::domain::MUTED_FOREVER);
    let mut mia = chat(
        MIA,
        ChatKind::Direct,
        "Mia Chen",
        "quarterly-report.pdf",
        26 * 3_600,
    );
    mia.last_media = Some(MediaPreview::Document);
    mia.last_message_outgoing = true;
    mia.last_receipt = Some(ReceiptState::Delivered);
    let mut climbing = chat(
        "120363111@g.us",
        ChatKind::Group,
        "Climbing crew 🧗",
        "Saturday at the gym?",
        3 * 86_400,
    );
    climbing.last_sender = Some("Sam Okafor".into());
    let landlord = chat(
        "15551230009@s.whatsapp.net",
        ChatKind::Direct,
        "Landlord",
        "The plumber comes Tuesday",
        9 * 86_400,
    );
    let mut book_club = chat(
        "120363000000000077@g.us",
        ChatKind::Group,
        "Book club",
        "Next pick: Piranesi",
        12 * 86_400,
    );
    book_club.archived = true;
    book_club.unread_count = 2;
    let mut gym = chat(
        "15550007777@s.whatsapp.net",
        ChatKind::Direct,
        "Gym front desk",
        "Your membership renews Friday",
        20 * 86_400,
    );
    gym.archived = true;
    s.chat_list.chats = vec![
        team, ada, bob, family, mia, climbing, landlord, book_club, gym,
    ];
    s.sort_chats();

    let photo = MediaMeta {
        mime_type: "image/jpeg".into(),
        size_bytes: Some(482_113),
        width: Some(1600),
        height: Some(1000),
        status: MediaStatus::NotDownloaded,
        ..MediaMeta::default()
    };
    let pdf = MediaMeta {
        mime_type: "application/pdf".into(),
        size_bytes: Some(2_450_000),
        status: MediaStatus::NotDownloaded,
        ..MediaMeta::default()
    };
    let voice = MediaMeta {
        mime_type: "audio/ogg; codecs=opus".into(),
        size_bytes: Some(38_000),
        status: MediaStatus::NotDownloaded,
        ..MediaMeta::default()
    };

    let mut m1 = msg(Msg {
        id: "m1",
        from: ADA,
        name: "Ada",
        ago: 26 * 3_600,
        kind: text("Morning team! The *new onboarding flow* is ready for review 🎉"),
    });
    m1.starred = true;
    m1.reactions = vec![
        react("🎉", BOB, "Bob"),
        react("🎉", MIA, "Mia"),
        react("❤️", ME, "You"),
    ];
    let m2 = msg(Msg {
        id: "m2",
        from: MIA,
        name: "Mia",
        ago: 26 * 3_600 - 300,
        kind: MessageKind::Image {
            media: photo.clone(),
            caption: Some("Latest mockups from the workshop".into()),
        },
    });
    let mut m3 = msg(Msg {
        id: "m3",
        from: ME,
        name: "You",
        ago: 40 * 60,
        kind: text(
            "Looks great. Two notes:\n• the _Continue_ button needs more contrast\n• use `--radius-lg` on the cards",
        ),
    });
    m3.reply_to = Some(QuotedMessage {
        message_id: MessageId::new("m2"),
        sender_name: "Mia".into(),
        preview: "Latest mockups from the workshop".into(),
        thumbnail_path: None,
        remote_jid: None,
        from_me: false,
    });
    let mut m4 = msg(Msg {
        id: "m4",
        from: BOB,
        name: "Bob",
        ago: 30 * 60,
        kind: MessageKind::Audio {
            media: voice,
            duration_secs: Some(42),
            ptt: true,
            waveform: vec![
                12, 30, 55, 80, 64, 40, 22, 35, 70, 92, 75, 50, 28, 18, 40, 66, 88, 60, 33, 20, 45,
                72, 58, 30, 15, 25, 52, 78, 61, 38, 20, 10,
            ],
        },
    });
    m4.ephemeral_expiration = 86_400;
    m4.kept = true;
    let m5 = msg(Msg {
        id: "m5",
        from: MIA,
        name: "Mia",
        ago: 20 * 60,
        kind: MessageKind::Document {
            media: pdf,
            file_name: "onboarding-research-v3.pdf".into(),
            caption: None,
        },
    });
    let mut m6 = msg(Msg {
        id: "m6",
        from: ME,
        name: "You",
        ago: 10 * 60,
        kind: text("Merged the contrast fix ✅ https://github.com/example/app/pull/482"),
    });
    m6.receipt = ReceiptState::Delivered;
    m6.edited = true;
    m6.link_preview = Some(LinkPreview {
        url: "https://github.com/example/app/pull/482".into(),
        title: Some("Fix contrast on onboarding cards".into()),
        description: Some("Merged pull request #482 with the new colors".into()),
        canonical_url: Some("https://github.com/example/app/pull/482".into()),
        thumbnail_path: None,
    });
    let accepted_call = msg(Msg {
        id: "m_call_1",
        from: ADA,
        name: "Ada",
        ago: 90,
        kind: MessageKind::Call {
            call_id: Some("demo-call-1".into()),
            is_video: false,
            is_group: true,
            outcome: CallOutcome::AcceptedElsewhere,
            duration_secs: Some(134),
        },
    });
    let video_call = msg(Msg {
        id: "m_call_2",
        from: ME,
        name: "You",
        ago: 8 * 60,
        kind: MessageKind::Call {
            call_id: Some("demo-call-2".into()),
            is_video: true,
            is_group: true,
            outcome: CallOutcome::Connected,
            duration_secs: Some(495),
        },
    });
    let m_sticker = msg(Msg {
        id: "m6s",
        from: ADA,
        name: "Ada",
        ago: 5 * 60,
        kind: MessageKind::Sticker {
            media: MediaMeta {
                mime_type: "image/webp".into(),
                size_bytes: Some(6_600),
                width: Some(512),
                height: Some(512),
                status: MediaStatus::NotDownloaded,
                ..MediaMeta::default()
            },
            sound: Some(StickerSound {
                mime_type: "audio/ogg; codecs=opus".into(),
                duration_secs: Some(3),
            }),
        },
    });
    let mut m8 = msg(Msg {
        id: "m8",
        from: ADA,
        name: "Ada",
        ago: 60,
        kind: MessageKind::Image {
            media: photo,
            caption: Some("Quick look at the new banner".into()),
        },
    });
    m8.view_once = true;
    let mut m7 = msg(Msg {
        id: "m7",
        from: BOB,
        name: "Bob",
        ago: 2 * 60,
        kind: text("@15551230003 shipping it tonight 🚀 @all"),
    });
    m7.starred = true;
    m7.reactions = vec![react("👍", ADA, "Ada")];
    m7.mentions = vec![
        Mention {
            token: "15551230003".into(),
            user: Some(UserId::new(MIA)),
            wire: Some(MIA.into()),
        },
        Mention::everyone("all"),
    ];
    m7.label_ids = vec!["launch".into()];
    let m_location = msg(Msg {
        id: "m_location",
        from: ADA,
        name: "Ada",
        ago: 4 * 60,
        kind: MessageKind::Location {
            latitude: 4.711,
            longitude: -74.0721,
            name: Some("Botanical Garden".into()),
            address: Some("Calle 63, Bogotá".into()),
            live: false,
            live_ended: false,
            live_updated_at: None,
            live_expires_at: None,
        },
    });
    let m_live = msg(Msg {
        id: "m_live",
        from: BOB,
        name: "Bob",
        ago: 3 * 60,
        kind: MessageKind::Location {
            latitude: 4.6584,
            longitude: -74.0937,
            name: None,
            address: None,
            live: true,
            live_ended: false,
            live_updated_at: Some(now_ts() - 120),
            live_expires_at: None,
        },
    });
    s.labels.items = vec![
        ChatLabel {
            id: "launch".into(),
            name: "Launch".into(),
            color: 2,
            order_index: 0,
        },
        ChatLabel {
            id: "design".into(),
            name: "Design".into(),
            color: 6,
            order_index: 1,
        },
    ];
    s.composer.drafts.insert(
        ChatId::new(ADA),
        "Thanks! I'll review it tonight.".into(),
    );
    s.composer.draft_entries.insert(
        ChatId::new(ADA),
        ChatDraft {
            text: "Thanks! I'll review it tonight.".into(),
            reply: None,
            mentions: Vec::new(),
            updated_at: now_ts(),
        },
    );
    s.chat.messages.insert(
        ChatId::new(TEAM),
        vec![
            m1,
            m2,
            m3,
            m4,
            m5,
            m6,
            video_call,
            m_sticker,
            m7,
            m_location,
            m_live,
            accepted_call,
            m8,
        ],
    );
    s.chat.has_more.insert(ChatId::new(TEAM), false);

    s.groups.group_info.insert(
        ChatId::new(TEAM),
        GroupInfo {
            id: ChatId::new(TEAM),
            subject: "Design Team".into(),
            description: Some("Product design crit, launches and memes. Be kind ✨".into()),
            owner: Some(UserId::new(ADA)),
            created_at: Some(now_ts() - 400 * 86_400),
            participants: vec![
                participant(ME, "You", true),
                participant(ADA, "Ada Lovelace", true),
                participant(BOB, "Bob Martínez", false),
                participant(MIA, "Mia Chen", false),
                participant("15551230004@s.whatsapp.net", "Sam Okafor", false),
                participant("573001234567@s.whatsapp.net", "+573001234567", false),
                participant("447911123456@s.whatsapp.net", "+447911123456", false),
            ],
            admins_only: false,
            ephemeral_expiration: 0,
            locked: false,
            membership_approval: false,
            member_add_mode_all: true,
            invite_link: None,
            is_community: false,
            is_announcement_group: false,
            linked_parent_id: None,
            member_link_mode_all: true,
            member_share_history_all: false,
            allow_admin_reports: true,
            limit_sharing: false,
            has_group_history: true,
            participant_label_enabled: true,
            join_request_pending: false,
        },
    );
    s.contacts.items.insert(
        UserId::new(ADA),
        ContactInfo {
            id: UserId::new(ADA),
            name: Some("Ada Lovelace".into()),
            push_name: Some("Ada".into()),
            phone: Some("15551230001".into()),
            about: Some("Analytical engines & tea".into()),
            avatar_path: None,
            username: Some("adalovelace".into()),
        },
    );
    s.contacts
        .presences
        .insert(ChatId::new(TEAM), PresenceState::Composing);
    let _ = s
        .chat
        .active_chat
        .step(ActiveChatEvent::Open(ChatId::new(TEAM)));
    s.composer.composer_draft = rune::TextEdit::new("");
}
