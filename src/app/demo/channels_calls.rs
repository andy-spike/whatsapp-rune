use super::*;

pub fn channels(s: &mut AppUiState) {
    s.session_step(SessionEvent::ConnectionChanged(ConnectionState::Connected));
    s.session_step(SessionEvent::AuthUpdated(AuthPrompt::None));
    s.settings.auto_download_images = false;
    s.chat_list.nav_section = crate::ui::state::NavSection::Channels;
    s.channels.load = LoadState::Loaded;
    let design = ChatId::new("120363000000000901@newsletter");
    let news = ChatId::new("120363000000000902@newsletter");
    let community = ChatId::new("120363000000000903@newsletter");
    s.channels.items = vec![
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
    s.channels.channel_posts.insert(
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
                from_me: false,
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
                from_me: false,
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
                from_me: false,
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
                from_me: false,
            },
        ],
    );
    s.channels.channel_posts.insert(news.clone(), Vec::new());
    s.channels.channel_posts.insert(community, Vec::new());
    s.channels.selected_channel.select(design);
    s.channels.channel_draft = rune::TextEdit::new("");
}

pub fn calls(s: &mut AppUiState) {
    chat_dark(s);
    s.chat_list.nav_section = NavSection::Calls;
    s.calls.load = LoadState::Loaded;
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
        participants: vec![UserId::new(ADA), UserId::new(BOB), UserId::new(MIA)],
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
    s.calls.records = vec![recent, bob, team, mia];
    s.calls.selected = CallSelection::Selected("demo-call-ada".into());
}

pub fn incoming_call(s: &mut AppUiState) {
    chat_dark(s);
    s.chat_list.nav_section = NavSection::Calls;
    s.calls.load = LoadState::Loaded;
    s.calls.incoming = IncomingCallPhase::Ringing(IncomingCallAlert {
        call_id: "demo-ringing".into(),
        caller: UserId::new(ADA),
        caller_name: "Ada Lovelace".into(),
        caller_avatar: None,
        group_jid: None,
        is_video: true,
        is_group: false,
        received_at: now_ts(),
    });
    let _ = CallEvent::MarkMissedSeen;
}
