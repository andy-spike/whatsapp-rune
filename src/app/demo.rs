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
use crate::ui::state::NavSection;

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
];

pub fn linking_qr(s: &mut AppUiState) {
    s.connection = ConnectionState::Linking;
    s.auth = AuthPrompt::QrCode {
        data: DEMO_QR.into(),
        expires_at: Some(now_ts() + 20),
    };
}

pub fn linking_phone(s: &mut AppUiState) {
    s.connection = ConnectionState::Linking;
    s.pairing_phone_mode = true;
    s.phone_input = rune::TextEdit::new("+1 555 123 4567");
    s.auth = AuthPrompt::PairingCode {
        code: "ABCD1234".into(),
    };
}

pub fn home(s: &mut AppUiState) {
    workspace(s);
    s.settings.theme = ThemePreference::Light;
    s.active_chat = None;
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
    s.info_drawer_open = true;
}

pub fn new_chat(s: &mut AppUiState) {
    chat_dark(s);
    s.own_user_id = Some(UserId::new(ME));
    for (id, name, phone) in [
        (BOB, "Bob Martínez", "15551230002"),
        (MIA, "Mia Chen", "15551230003"),
        ("15551230009@s.whatsapp.net", "Landlord", "15551230009"),
        ("573001234567@s.whatsapp.net", "Camilo Rojas", "573001234567"),
    ] {
        s.contacts.insert(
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
    let mut directory: Vec<ContactInfo> = s.contacts.values().cloned().collect();
    directory.sort_by(|a, b| {
        let (a_name, b_name) = (a.display_name(), b.display_name());
        a_name
            .starts_with('+')
            .cmp(&b_name.starts_with('+'))
            .then_with(|| a_name.to_lowercase().cmp(&b_name.to_lowercase()))
    });
    s.contact_directory = directory;
    s.new_chat_open = true;
    s.new_chat_query = rune::TextEdit::new("");
    s.new_chat_query.focused = true;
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
    };
    s.messages.insert(ChatId::new(ADA), vec![direct]);
    let mut starred: Vec<MessageItem> = s
        .messages
        .values()
        .flatten()
        .filter(|m| m.starred)
        .cloned()
        .collect();
    starred.sort_by_key(|message| std::cmp::Reverse(message.timestamp));
    s.starred_open = true;
    s.starred_chat = None;
    s.starred_loading = false;
    s.starred_messages = starred;
}

pub fn clear_chat(s: &mut AppUiState) {
    chat_dark(s);
    s.request_clear_chat(ChatId::new(TEAM));
}

pub fn settings(s: &mut AppUiState) {
    chat_dark(s);
    s.settings_open = true;
    s.settings.auto_download_images = true;
}

pub fn profile(s: &mut AppUiState) {
    chat_dark(s);
    s.own_user_id = Some(UserId::new(ME));
    s.own_profile = Some(OwnProfile {
        user_id: Some(UserId::new(ME)),
        push_name: "Alex Rivera".into(),
        about: Some("Building calm software".into()),
        about_emoji: Some("✨".into()),
        about_expires_at: None,
        username: Some("alexrivera".into()),
        phone: Some("15550000000".into()),
        avatar_path: None,
    });
    s.own_profile_open = true;
    s.own_profile_dirty = false;
    s.own_profile_name_input = rune::TextEdit::new("Alex Rivera");
    s.own_profile_about_input = rune::TextEdit::new("Building calm software");
    s.own_profile_emoji_input = rune::TextEdit::new("✨");
    s.own_profile_duration = TextStatusDuration::Never;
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
    s.own_user_id = Some(UserId::new(ME));
    let team = ChatId::new(TEAM);
    let id = MessageId::new("m6");
    s.open_message_info(&team, &id);
    if let Some(info) = s.message_info.as_mut() {
        info.loaded = true;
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

pub const COMMUNITY: &str = "120363200000000001@g.us";
pub const ANNOUNCEMENT: &str = "120363200000000002@g.us";
pub const COMMUNITY_GENERAL: &str = "120363200000000003@g.us";
pub const COMMUNITY_GUILD: &str = "120363200000000004@g.us";
pub const COMMUNITY_EVENTS: &str = "120363200000000005@g.us";

pub fn communities(s: &mut AppUiState) {
    chat_dark(s);
    s.own_user_id = Some(UserId::new(ME));
    s.nav_section = NavSection::Communities;
    s.communities_loaded = true;
    s.communities = vec![CommunitySummary {
        id: ChatId::new(COMMUNITY),
        subject: "Design Community".into(),
        description: Some("Crits, announcements and events for the design team.".into()),
        avatar_path: None,
        announcement_chat_id: Some(ChatId::new(ANNOUNCEMENT)),
        is_admin: true,
        subgroups: vec![
            CommunitySubgroup {
                id: ChatId::new(ANNOUNCEMENT),
                subject: "Announcements".into(),
                description: Some("Community news".into()),
                is_announcement: true,
                is_general: false,
                is_member: true,
                participant_count: Some(128),
            },
            CommunitySubgroup {
                id: ChatId::new(COMMUNITY_GENERAL),
                subject: "General".into(),
                description: None,
                is_announcement: false,
                is_general: true,
                is_member: true,
                participant_count: Some(96),
            },
            CommunitySubgroup {
                id: ChatId::new(COMMUNITY_GUILD),
                subject: "Portfolio reviews".into(),
                description: None,
                is_announcement: false,
                is_general: false,
                is_member: true,
                participant_count: Some(42),
            },
            CommunitySubgroup {
                id: ChatId::new(COMMUNITY_EVENTS),
                subject: "Meetups".into(),
                description: None,
                is_announcement: false,
                is_general: false,
                is_member: false,
                participant_count: Some(64),
            },
        ],
    }];
    s.selected_community = Some(ChatId::new(COMMUNITY));
    s.community_subgroups.insert(
        ChatId::new(COMMUNITY),
        s.communities[0].subgroups.clone(),
    );
    s.group_info.insert(
        ChatId::new(ANNOUNCEMENT),
        GroupInfo {
            id: ChatId::new(ANNOUNCEMENT),
            subject: "Announcements".into(),
            description: Some("Community news".into()),
            owner: Some(UserId::new(ME)),
            created_at: Some(now_ts() - 90 * 86_400),
            participants: vec![participant(ME, "You", true)],
            admins_only: true,
            ephemeral_expiration: 0,
            locked: false,
            membership_approval: false,
            member_add_mode_all: false,
            invite_link: None,
            is_community: false,
            is_announcement_group: true,
            linked_parent_id: Some(ChatId::new(COMMUNITY)),
        },
    );
    s.chats.push(chat(
        ANNOUNCEMENT,
        ChatKind::Group,
        "Announcements",
        "Welcome to the Design Community",
        15 * 60,
    ));
    s.chats.push(chat(
        COMMUNITY_GENERAL,
        ChatKind::Group,
        "General",
        "Morning everyone!",
        3 * 3_600,
    ));
    s.chats.push(chat(
        COMMUNITY_GUILD,
        ChatKind::Group,
        "Portfolio reviews",
        "Sharing my case study",
        2 * 86_400,
    ));
    s.sort_chats();
}

pub fn comments(s: &mut AppUiState) {
    communities(s);
    let chat_id = ChatId::new(ANNOUNCEMENT);
    let post = MessageItem {
        id: MessageId::new("post-1"),
        chat_id: chat_id.clone(),
        sender_id: UserId::new(ME),
        sender_name: "You".into(),
        outgoing: true,
        timestamp: now_ts() - 600,
        kind: text("Welcome to the community! Share your work in the groups below."),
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
        link_preview: None,
    };
    s.messages.insert(chat_id.clone(), vec![post]);
    s.has_more.insert(chat_id.clone(), false);
    s.nav_section = NavSection::Chats;
    s.active_chat = Some(chat_id.clone());
    s.comment_counts
        .insert((chat_id.clone(), MessageId::new("post-1")), 2);
    s.open_comments(chat_id.clone(), MessageId::new("post-1"));
    if let Some(dialog) = s.comments_dialog.as_mut() {
        dialog.loading = false;
        dialog.comments = vec![
            CommentItem {
                id: MessageId::new("comment-1"),
                chat_id: chat_id.clone(),
                parent_message_id: MessageId::new("post-1"),
                sender_id: UserId::new(ADA),
                sender_name: "Ada".into(),
                outgoing: false,
                timestamp: now_ts() - 500,
                text: "So glad to be here!".into(),
            },
            CommentItem {
                id: MessageId::new("comment-2"),
                chat_id: chat_id.clone(),
                parent_message_id: MessageId::new("post-1"),
                sender_id: UserId::new(BOB),
                sender_name: "Bob".into(),
                outgoing: false,
                timestamp: now_ts() - 320,
                text: "I'll post my portfolio in the reviews group.".into(),
            },
        ];
    }
}

fn chat(id: &str, kind: ChatKind, title: &str, preview: &str, ago: i64) -> ChatSummary {
    ChatSummary {
        id: ChatId::new(id),
        kind,
        title: title.into(),
        avatar_path: None,
        initials: crate::ui::widgets::initials_of(title),
        last_message_preview: preview.into(),
        last_sender: None,
        last_media: None,
        last_message_ts: now_ts() - ago,
        last_message_outgoing: false,
        last_receipt: None,
        unread_count: 0,
        pinned: false,
        muted_until: None,
        archived: false,
        typing_users: Vec::new(),
        ephemeral_expiration: 0,
        pinned_message_id: None,
        pinned_until: None,
        favorite: false,
        locked: false,
        label_ids: Vec::new(),
    }
}

struct Msg {
    id: &'static str,
    from: &'static str,
    name: &'static str,
    ago: i64,
    kind: MessageKind,
}

fn msg(m: Msg) -> MessageItem {
    MessageItem {
        id: MessageId::new(m.id),
        chat_id: ChatId::new(TEAM),
        sender_id: UserId::new(m.from),
        sender_name: m.name.into(),
        outgoing: m.from == ME,
        timestamp: now_ts() - m.ago,
        kind: m.kind,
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
        link_preview: None,
    }
}

fn text(body: &str) -> MessageKind {
    MessageKind::Text(body.into())
}

fn react(emoji: &str, who: &str, name: &str) -> Reaction {
    Reaction {
        emoji: emoji.into(),
        sender_id: UserId::new(who),
        sender_name: Some(name.into()),
    }
}

fn participant(id: &str, name: &str, admin: bool) -> GroupParticipant {
    GroupParticipant {
        id: UserId::new(id),
        name: Some(name.into()),
        is_admin: admin,
        is_super_admin: false,
        wire: None,
    }
}

pub fn workspace(s: &mut AppUiState) {
    s.connection = ConnectionState::Connected;
    s.auth = AuthPrompt::None;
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
    s.chats = vec![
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
    s.messages.insert(
        ChatId::new(TEAM),
        vec![m1, m2, m3, m4, m5, m6, m_sticker, m7, m8],
    );
    s.has_more.insert(ChatId::new(TEAM), false);

    s.group_info.insert(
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
        },
    );
    s.contacts.insert(
        UserId::new(ADA),
        ContactInfo {
            id: UserId::new(ADA),
            name: Some("Ada Lovelace".into()),
            push_name: Some("Ada".into()),
            phone: Some("15551230001".into()),
            about: Some("Analytical engines & tea".into()),
            avatar_path: None,
        },
    );
    s.presences
        .insert(ChatId::new(TEAM), PresenceState::Composing);
    s.active_chat = Some(ChatId::new(TEAM));
    s.composer_draft = rune::TextEdit::new("");
}


pub fn channels(s: &mut AppUiState) {
    s.connection = ConnectionState::Connected;
    s.auth = AuthPrompt::None;
    s.settings.auto_download_images = false;
    s.nav_section = crate::ui::state::NavSection::Channels;
    s.channels_loaded = true;
    let design = ChatId::new("120363000000000901@newsletter");
    let news = ChatId::new("120363000000000902@newsletter");
    let community = ChatId::new("120363000000000903@newsletter");
    s.channels = vec![
        ChannelSummary {
            id: design.clone(),
            name: "Design Weekly".into(),
            description: Some("Product design stories and launches".into()),
            invite_code: Some("AbCd1234".into()),
            subscriber_count: 128_400,
            verified: true,
            muted: false,
            role: ChannelRole::Owner,
            avatar_path: None,
            preview_text: Some("Poll: Which spacing scale should we adopt?".into()),
            last_post_at: Some(now_ts() - 18 * 60),
        },
        ChannelSummary {
            id: news.clone(),
            name: "World Brief".into(),
            description: None,
            invite_code: None,
            subscriber_count: 2_300_000,
            verified: true,
            muted: true,
            role: ChannelRole::Subscriber,
            avatar_path: None,
            preview_text: Some("Morning headlines".into()),
            last_post_at: Some(now_ts() - 3_600),
        },
        ChannelSummary {
            id: community.clone(),
            name: "Bogotá Tech".into(),
            description: None,
            invite_code: None,
            subscriber_count: 8_900,
            verified: false,
            muted: false,
            role: ChannelRole::Subscriber,
            avatar_path: None,
            preview_text: None,
            last_post_at: None,
        },
    ];
    s.channel_posts.insert(
        design.clone(),
        vec![
            ChannelPost {
                server_id: 100,
                message_id: "DEMO101".into(),
                timestamp: now_ts() - 86_400,
                views_count: 4_120,
                kind: ChannelPostKind::Text(
                    "Welcome to *Design Weekly*!\nThis week we are sharing the _new onboarding flow_ and a few details from the workshop.".into(),
                ),
                reactions: vec![
                    ChannelReactionCount {
                        emoji: "❤️".into(),
                        count: 182,
                    },
                    ChannelReactionCount {
                        emoji: "👍".into(),
                        count: 64,
                    },
                ],
                my_reaction: None,
                edited: false,
            },
            ChannelPost {
                server_id: 101,
                message_id: "DEMO102".into(),
                timestamp: now_ts() - 5_400,
                views_count: 2_908,
                kind: ChannelPostKind::Media {
                    media_type: "image".into(),
                    caption: Some("Early explorations for the new home screen".into()),
                },
                reactions: vec![ChannelReactionCount {
                    emoji: "🔥".into(),
                    count: 47,
                }],
                my_reaction: None,
                edited: false,
            },
            ChannelPost {
                server_id: 102,
                message_id: "DEMO103".into(),
                timestamp: now_ts() - 18 * 60,
                views_count: 1_204,
                kind: ChannelPostKind::Poll {
                    question: "Which spacing scale should we adopt?".into(),
                    options: vec![
                        ChannelPollOption {
                            name: "4 / 8 / 16".into(),
                            vote_count: 312,
                        },
                        ChannelPollOption {
                            name: "8 / 16 / 32".into(),
                            vote_count: 148,
                        },
                        ChannelPollOption {
                            name: "Keep current".into(),
                            vote_count: 27,
                        },
                    ],
                    my_votes: vec!["4 / 8 / 16".into()],
                },
                reactions: Vec::new(),
                my_reaction: None,
                edited: false,
            },
            ChannelPost {
                server_id: 103,
                message_id: "DEMO104".into(),
                timestamp: now_ts() - 600,
                views_count: 0,
                kind: ChannelPostKind::Revoked,
                reactions: Vec::new(),
                my_reaction: None,
                edited: false,
            },
        ],
    );
    s.channel_posts.insert(news.clone(), Vec::new());
    s.channel_posts.insert(community, Vec::new());
    s.selected_channel = Some(design);
    s.channel_draft = rune::TextEdit::new("");
}

pub fn calls(s: &mut AppUiState) {
    chat_dark(s);
    s.nav_section = NavSection::Calls;
    s.calls_loaded = true;
    let now = now_ts();
    let recent = CallRecord {
        call_id: "demo-call-ada".into(),
        peer_id: UserId::new(ADA),
        peer_name: "Ada Lovelace".into(),
        chat_id: Some(ChatId::new(ADA)),
        direction: CallDirection::Outgoing,
        is_video: true,
        is_group: false,
        outcome: CallOutcome::Connected,
        started_at: now - 15 * 60,
        duration_secs: Some(8 * 60 + 15),
        participants: vec![UserId::new(ADA), UserId::new(ME)],
    };
    let bob = CallRecord {
        call_id: "demo-call-bob".into(),
        peer_id: UserId::new(BOB),
        peer_name: "Bob Martínez".into(),
        chat_id: Some(ChatId::new(BOB)),
        direction: CallDirection::Incoming,
        is_video: false,
        is_group: false,
        outcome: CallOutcome::Missed,
        started_at: now - 2 * 3_600,
        duration_secs: None,
        participants: vec![UserId::new(BOB)],
    };
    let team = CallRecord {
        call_id: "demo-call-team".into(),
        peer_id: UserId::new(ADA),
        peer_name: "Design Team".into(),
        chat_id: Some(ChatId::new(TEAM)),
        direction: CallDirection::Incoming,
        is_video: true,
        is_group: true,
        outcome: CallOutcome::Connected,
        started_at: now - 26 * 3_600,
        duration_secs: Some(32 * 60),
        participants: vec![
            UserId::new(ADA),
            UserId::new(BOB),
            UserId::new(MIA),
        ],
    };
    let mia = CallRecord {
        call_id: "demo-call-mia".into(),
        peer_id: UserId::new(MIA),
        peer_name: "Mia Chen".into(),
        chat_id: Some(ChatId::new(MIA)),
        direction: CallDirection::Outgoing,
        is_video: false,
        is_group: false,
        outcome: CallOutcome::Cancelled,
        started_at: now - 3 * 86_400,
        duration_secs: Some(0),
        participants: vec![UserId::new(MIA)],
    };
    s.calls = vec![recent, bob, team, mia];
    s.selected_call = Some("demo-call-ada".into());
}

pub fn incoming_call(s: &mut AppUiState) {
    chat_dark(s);
    s.nav_section = NavSection::Calls;
    s.calls_loaded = true;
    s.incoming_call = Some(IncomingCallAlert {
        call_id: "demo-ringing".into(),
        caller: UserId::new(ADA),
        caller_name: "Ada Lovelace".into(),
        caller_avatar: None,
        group_jid: None,
        is_video: true,
        is_group: false,
        received_at: now_ts(),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn every_scene_renders() {
        for (name, scene) in SCENES {
            let mut s = AppUiState::default();
            scene(&mut s);
            let mut rt = Runtime::new(
                s,
                crate::ui::root_view,
                (1280.0, 800.0),
                Env::new(true, 1.0),
            );
            rt.frame(0.0);
            assert!(!rt.elements().is_empty(), "scene {name} rendered nothing");
        }
    }
}
