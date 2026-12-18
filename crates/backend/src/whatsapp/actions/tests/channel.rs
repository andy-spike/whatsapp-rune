use super::*;
use crate::storage::SqliteChatStore;
use crate::whatsapp::test_support::*;
use whatsapp_rust::types::events::{
    NewsletterLiveUpdateMessage, NewsletterLiveUpdatePollVote, NewsletterLiveUpdateReaction,
};
use whatsapp_rust::waproto::protobuf::MessageField;
use whatsapp_rust::{
    NewsletterMyPollVote, NewsletterMyReaction, NewsletterPollVote, NewsletterReactionCount,
    NewsletterState,
};

pub fn core() -> (Arc<Core>, crate::bridge::AppBridge) {
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, worker) = crate::bridge::channel(None);
    let core = Arc::new(Core::new(store, worker.sink(), std::env::temp_dir()));
    (core, app)
}

pub fn channel_metadata() -> NewsletterMetadata {
    NewsletterMetadata::builder()
        .jid("120363000000000123@newsletter".parse().unwrap())
        .name("Design Weekly".to_owned())
        .maybe_description(Some("Product updates".to_owned()))
        .subscriber_count(42)
        .verification(NewsletterVerification::Verified)
        .state(NewsletterState::Active)
        .maybe_role(Some(NewsletterRole::Owner))
        .maybe_muted(Some(true))
        .maybe_invite_code(Some("AbCd1234".to_owned()))
        .build()
}

pub fn poll_message() -> wa::Message {
    let mut yes = wa::message::poll_creation_message::Option::default();
    yes.option_name = Some("Yes".to_owned());
    let mut no = wa::message::poll_creation_message::Option::default();
    no.option_name = Some("No".to_owned());
    let mut poll = wa::message::PollCreationMessage::default();
    poll.name = Some("Lunch?".to_owned());
    poll.options = vec![yes, no];
    poll.selectable_options_count = Some(1);
    let mut message = wa::Message::default();
    message.poll_creation_message_v3 = MessageField::some(poll);
    message
}

pub fn newsletter_poll_message() -> NewsletterMessage {
    NewsletterMessage::builder()
        .maybe_message_id(Some(whatsapp_rust::MessageId::new("POST1").unwrap()))
        .server_id(77)
        .timestamp(1_700_000_000)
        .message_type(NewsletterMessageType::Poll)
        .edit(EditAttribute::Empty)
        .is_sender(false)
        .is_wamo_sub(false)
        .maybe_message(Some(poll_message()))
        .reactions(vec![
            NewsletterReactionCount::builder()
                .code("👍".to_owned())
                .count(2)
                .build(),
        ])
        .votes(vec![
            NewsletterPollVote::builder()
                .option_hash(compute_option_hash("Yes"))
                .count(4)
                .build(),
        ])
        .maybe_views_count(Some(23))
        .build()
}

#[test]
pub fn channel_invite_codes_parse_from_links_queries_and_raw_codes() {
    for (input, expected) in [
        ("https://whatsapp.com/channel/AbCd1234", "AbCd1234"),
        ("http://whatsapp.com/channel/AbCd1234", "AbCd1234"),
        ("whatsapp.com/channel/AbCd1234", "AbCd1234"),
        (
            "https://www.whatsapp.com/channel/AbCd1234?mode=follow",
            "AbCd1234",
        ),
        (
            "https://web.whatsapp.com/channel/AbCd1234/?utm_source=x",
            "AbCd1234",
        ),
        ("https://whatsapp.com/channel/AbCd1234#top", "AbCd1234"),
        (
            "https://whatsapp.com/channel?code=AbCd1234&other=1",
            "AbCd1234",
        ),
        ("https://whatsapp.com/channel/?code=AbCd1234", "AbCd1234"),
        ("whatsapp://channel?code=AbCd1234", "AbCd1234"),
        ("  AbCd1234  ", "AbCd1234"),
        ("AbCd1234/", "AbCd1234"),
    ] {
        assert_eq!(
            parse_channel_invite_code(input).as_deref(),
            Some(expected),
            "{input}"
        );
    }
    for input in [
        "",
        "   ",
        "https://whatsapp.com/channel/",
        "https://whatsapp.com/channel",
        "https://example.com/channel/AbCd1234",
        "https://whatsapp.com/channel/AbCd-1234",
        "not a code",
        "AbCd/1234",
        "AbCd?mode=x",
    ] {
        assert_eq!(parse_channel_invite_code(input), None, "{input}");
    }
}

#[test]
pub fn channel_metadata_maps_role_verification_mute_and_invite() {
    let summary = map_channel_summary(&channel_metadata());
    assert_eq!(summary.id, ChatId::new("120363000000000123@newsletter"));
    assert_eq!(summary.name, "Design Weekly");
    assert_eq!(summary.description.as_deref(), Some("Product updates"));
    assert_eq!(summary.invite_code.as_deref(), Some("AbCd1234"));
    assert_eq!(summary.subscriber_count, 42);
    assert!(summary.verified);
    assert!(summary.muted);
    assert_eq!(summary.role, ChannelRole::Owner);
    assert_eq!(
        summary.invite_link().as_deref(),
        Some("https://whatsapp.com/channel/AbCd1234")
    );
}

#[test]
pub fn newsletter_messages_map_to_channel_posts_with_votes_and_reactions() {
    let addon = NewsletterMyAddOns::builder()
        .server_id(77)
        .maybe_reaction(Some(
            NewsletterMyReaction::builder()
                .code("❤️".to_owned())
                .timestamp(1_700_000_010)
                .build(),
        ))
        .maybe_poll_vote(Some(
            NewsletterMyPollVote::builder()
                .timestamp(1_700_000_020)
                .option_hashes(vec![compute_option_hash("Yes")])
                .build(),
        ))
        .build();
    let posts = map_channel_posts(&[newsletter_poll_message()], &[addon]);
    assert_eq!(posts.len(), 1);
    let post = &posts[0];
    assert_eq!(post.server_id, 77);
    assert_eq!(post.message_id, "POST1");
    assert_eq!(post.timestamp, 1_700_000_000);
    assert_eq!(post.views_count, 23);
    assert_eq!(post.my_reaction.as_deref(), Some("❤️"));
    assert_eq!(
        post.reactions,
        [ChannelReactionCount {
            emoji: "👍".to_owned(),
            count: 2,
        }]
    );
    assert_eq!(
        post.kind,
        ChannelPostKind::Poll {
            question: "Lunch?".to_owned(),
            options: vec![
                ChannelPollOption {
                    name: "Yes".to_owned(),
                    vote_count: 4,
                },
                ChannelPollOption {
                    name: "No".to_owned(),
                    vote_count: 0,
                },
            ],
            my_votes: vec!["Yes".to_owned()],
        }
    );
}

#[test]
pub fn revoked_messages_map_to_revoked_posts() {
    let message = NewsletterMessage::builder()
        .server_id(78)
        .timestamp(1_700_000_100)
        .message_type(NewsletterMessageType::Text)
        .edit(EditAttribute::AdminRevoke)
        .is_sender(false)
        .is_wamo_sub(false)
        .build();
    let posts = map_channel_posts(&[message], &[]);
    assert_eq!(posts[0].kind, ChannelPostKind::Revoked);
}

#[test]
pub fn channel_live_updates_replace_reactions_and_poll_tallies() {
    let mut cached = vec![
        ChannelPost {
            server_id: 77,
            message_id: "POST1".to_owned(),
            timestamp: 1_700_000_000,
            views_count: 23,
            kind: ChannelPostKind::Poll {
                question: "Lunch?".to_owned(),
                options: vec![
                    ChannelPollOption {
                        name: "Yes".to_owned(),
                        vote_count: 4,
                    },
                    ChannelPollOption {
                        name: "No".to_owned(),
                        vote_count: 1,
                    },
                ],
                my_votes: vec!["Yes".to_owned()],
            },
            reactions: Vec::new(),
            my_reaction: None,
            edited: false,
        },
        ChannelPost {
            server_id: 78,
            message_id: "POST2".to_owned(),
            timestamp: 1_700_000_100,
            views_count: 0,
            kind: ChannelPostKind::Text("Hello".to_owned()),
            reactions: Vec::new(),
            my_reaction: None,
            edited: false,
        },
    ];
    let update = NewsletterLiveUpdateMessage::builder()
        .server_id(77)
        .reactions(vec![
            NewsletterLiveUpdateReaction::builder()
                .code("🔥".to_owned())
                .count(5)
                .build(),
        ])
        .votes(vec![
            NewsletterLiveUpdatePollVote::builder()
                .option_hash(compute_option_hash("Yes"))
                .count(9)
                .build(),
            NewsletterLiveUpdatePollVote::builder()
                .option_hash(compute_option_hash("No"))
                .count(2)
                .build(),
        ])
        .build();
    let updated = apply_channel_live_update(&mut cached, &[update]);
    assert_eq!(updated.len(), 1);
    assert_eq!(updated[0].server_id, 77);
    assert_eq!(
        updated[0].reactions,
        [ChannelReactionCount {
            emoji: "🔥".to_owned(),
            count: 5,
        }]
    );
    assert_eq!(
        updated[0].kind,
        ChannelPostKind::Poll {
            question: "Lunch?".to_owned(),
            options: vec![
                ChannelPollOption {
                    name: "Yes".to_owned(),
                    vote_count: 9,
                },
                ChannelPollOption {
                    name: "No".to_owned(),
                    vote_count: 2,
                },
            ],
            my_votes: vec!["Yes".to_owned()],
        }
    );
}

#[tokio::test]
pub async fn offline_channel_actions_emit_errors_and_events() {
    let (core, app) = core();
    let channel = ChatId::new("120363000000000123@newsletter");
    load_channels(core.clone(), None).await;
    load_channel_posts(core.clone(), None, channel.clone(), None).await;
    join_channel_by_invite(
        core.clone(),
        None,
        "https://whatsapp.com/channel/AbCd1234".to_owned(),
    )
    .await;
    react_to_channel_post(core.clone(), None, channel.clone(), 77, "👍".to_owned()).await;
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. }
            if message.contains("load channels") && message.contains("Not connected")
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::ChannelsLoaded(channels) if channels.is_empty()
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. }
            if message.contains("load channel posts") && message.contains("Not connected")
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::ChannelPostsLoaded { channel: loaded, posts, append_older: false }
            if loaded == &channel && posts.is_empty()
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. }
            if message.contains("follow the channel") && message.contains("Not connected")
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. }
            if message.contains("react to the post") && message.contains("Not connected")
    )));
}

#[test]
fn newsletter_live_updates_merge_into_cached_channel_posts() {
    use whatsapp_rust::types::events::{
        NewsletterLiveUpdate, NewsletterLiveUpdateMessage, NewsletterLiveUpdatePollVote,
        NewsletterLiveUpdateReaction,
    };

    let rig = Rig::new();
    let channel = "120363000000000001@newsletter";
    let channel_id = ChatId::new(channel);
    rig.core.set_channel_posts(
        &channel_id,
        vec![ChannelPost {
            server_id: 77,
            message_id: "POST1".to_owned(),
            timestamp: 1_700_000_000,
            views_count: 10,
            kind: ChannelPostKind::Poll {
                question: "Lunch?".to_owned(),
                options: vec![
                    ChannelPollOption {
                        name: "Yes".to_owned(),
                        vote_count: 4,
                    },
                    ChannelPollOption {
                        name: "No".to_owned(),
                        vote_count: 1,
                    },
                ],
                my_votes: vec!["Yes".to_owned()],
            },
            reactions: Vec::new(),
            my_reaction: Some("❤️".to_owned()),
            edited: false,
        }],
    );
    let update = NewsletterLiveUpdate::builder()
        .newsletter_jid(jid::parse(channel).unwrap())
        .messages(vec![
            NewsletterLiveUpdateMessage::builder()
                .server_id(77)
                .reactions(vec![
                    NewsletterLiveUpdateReaction::builder()
                        .code("👍".to_owned())
                        .count(3)
                        .build(),
                ])
                .votes(vec![
                    NewsletterLiveUpdatePollVote::builder()
                        .option_hash(whatsapp_rust::wacore::poll::compute_option_hash("Yes"))
                        .count(9)
                        .build(),
                    NewsletterLiveUpdatePollVote::builder()
                        .option_hash(whatsapp_rust::wacore::poll::compute_option_hash("No"))
                        .count(2)
                        .build(),
                ])
                .build(),
        ])
        .build();
    ingest::handle(&rig.core, &Event::NewsletterLiveUpdate(update));
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::ChannelLiveUpdated { channel: updated_channel, posts }
            if updated_channel == &channel_id
                && posts.len() == 1
                && posts[0].reactions
                    == [ChannelReactionCount {
                        emoji: "👍".to_owned(),
                        count: 3,
                    }]
                && posts[0].my_reaction.as_deref() == Some("❤️")
                && matches!(
                    &posts[0].kind,
                    ChannelPostKind::Poll { options, .. }
                        if options[0].vote_count == 9 && options[1].vote_count == 2
                )
    )));
    let cached = rig.core.channel_posts(&channel_id);
    assert_eq!(cached[0].reactions[0].count, 3);
    assert!(matches!(
        &cached[0].kind,
        ChannelPostKind::Poll { options, .. }
            if options[0].vote_count == 9 && options[1].vote_count == 2
    ));
}

#[test]
fn newsletter_messages_never_enter_regular_chats() {
    let rig = Rig::new();
    rig.events();
    rig.receive(
        Incoming {
            id: "N1",
            chat: "120363000000000001@newsletter",
            sender: "120363000000000001@newsletter",
            sender_alt: None,
            from_me: false,
        },
        wa::Message::text("Channel update"),
    );
    assert!(rig.store.data().chats.is_empty());
    assert!(rig.events().is_empty());
}
