use super::*;
use crate::bridge;
use crate::domain::{ChatKind, ChatSummary, ReceiptState};
use crate::storage::{ChatStore, SqliteChatStore};

pub fn core_with_store() -> (Arc<Core>, Arc<SqliteChatStore>, crate::bridge::AppBridge) {
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, worker) = bridge::channel(None);
    let core = Arc::new(Core::new(
        store.clone(),
        worker.sink(),
        std::env::temp_dir().join("whatsapp-rune-moderation-tests"),
    ));
    core.set_own(jid::parse("15559999999@s.whatsapp.net").as_ref(), None);
    (core, store, app)
}

pub fn summary(id: &str, kind: ChatKind, title: &str) -> ChatSummary {
    ChatSummary {
        id: ChatId::new(id),
        kind,
        title: title.into(),
        avatar_path: None,
        initials: "T".into(),
        last_message_preview: String::new(),
        last_mentions: Vec::new(),
        last_sender: None,
        last_media: None,
        last_message_ts: 1,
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
        notify_for: Default::default(),
        pinned_messages: Vec::new(),
    }
}

pub fn item(chat: &str, id: &str, kind: MessageKind) -> MessageItem {
    MessageItem {
        id: MessageId::new(id),
        chat_id: ChatId::new(chat),
        sender_id: UserId::new("15550001111@s.whatsapp.net"),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: 1_700_000_123,
        seq: 0,
        kind,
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

#[test]
pub fn block_identity_resolution_resolves_both_namespaces_and_flags_missing() {
    let (core, _store, _app) = core_with_store();
    let pn = UserId::new("15550001111@s.whatsapp.net");
    let lid = jid::parse("123456789@lid").unwrap();
    let known = known_block_identities(&core, &pn).unwrap();
    assert_eq!(known.pn.as_deref(), Some(pn.as_str()));
    assert_eq!(known.lid, None);
    let bare = jid_of(pn.as_str()).unwrap().to_non_ad();
    assert!(missing_block_mapping(&known, &bare, true));
    assert!(missing_block_mapping(&known, &bare, false));

    core.learn(jid::parse(pn.as_str()).as_ref().unwrap(), &lid);
    let mapped = known_block_identities(&core, &pn).unwrap();
    assert_eq!(mapped.pn.as_deref(), Some(pn.as_str()));
    assert_eq!(mapped.lid.as_deref(), Some("123456789@lid"));
    assert!(!missing_block_mapping(&mapped, &bare, true));
    assert!(!missing_block_mapping(&mapped, &bare, false));

    let lid_user = UserId::new("123456789@lid");
    let mapped_from_lid = known_block_identities(&core, &lid_user).unwrap();
    assert_eq!(mapped_from_lid.pn.as_deref(), Some(pn.as_str()));
    assert_eq!(mapped_from_lid.lid.as_deref(), Some("123456789@lid"));

    let unknown_lid = jid_of("987654321@lid").unwrap().to_non_ad();
    let only_lid = known_block_identities(&core, &UserId::new("987654321@lid")).unwrap();
    assert!(only_lid.lid.is_some() && only_lid.pn.is_none());
    assert!(missing_block_mapping(&only_lid, &unknown_lid, true));
    assert!(!missing_block_mapping(&only_lid, &unknown_lid, false));
}

#[test]
pub fn spam_report_builds_direct_and_group_requests_with_raw_message() {
    let (core, store, _app) = core_with_store();
    let direct = ChatId::new("15550001111@s.whatsapp.net");
    store
        .upsert_chat(&summary(direct.as_str(), ChatKind::Direct, "Ana"))
        .unwrap();
    let mut photo = item(
        direct.as_str(),
        "M1",
        MessageKind::Image {
            media: MediaMeta::default(),
            caption: Some("caption".into()),
        },
    );
    photo.timestamp = 1_700_000_222;
    store.upsert_message(&photo).unwrap();
    store
        .set_raw_message(&direct, &photo.id, &[1, 2, 3])
        .unwrap();
    let request = build_spam_report(&core, &direct, Some(&photo.id)).unwrap();
    assert_eq!(request.spam_flow, SpamFlow::MessageMenu);
    assert_eq!(request.message_id, "M1");
    assert_eq!(request.message_timestamp, 1_700_000_222);
    assert_eq!(
        request.from_jid.as_ref().map(|j| j.to_non_ad_string()),
        Some(direct.0.clone())
    );
    assert_eq!(request.raw_message.as_deref(), Some(&[1u8, 2, 3][..]));
    assert_eq!(request.media_type.as_deref(), Some("image"));
    assert_eq!(request.local_message_type.as_deref(), Some("image"));
    assert!(request.group_jid.is_none());

    let contact_request = build_spam_report(&core, &direct, None).unwrap();
    assert_eq!(contact_request.spam_flow, SpamFlow::ContactInfo);
    assert!(contact_request.message_id.is_empty());
    assert_eq!(
        contact_request
            .from_jid
            .as_ref()
            .map(|j| j.to_non_ad_string()),
        Some(direct.0.clone())
    );
    assert!(contact_request.raw_message.is_none());

    let group = ChatId::new("120363000001@g.us");
    store
        .upsert_chat(&summary(group.as_str(), ChatKind::Group, "Team"))
        .unwrap();
    let mut doc = item(
        group.as_str(),
        "G1",
        MessageKind::Document {
            media: MediaMeta::default(),
            file_name: "a.pdf".into(),
            caption: None,
        },
    );
    doc.sender_id = UserId::new("15550002222@s.whatsapp.net");
    store.upsert_message(&doc).unwrap();
    let group_request = build_spam_report(&core, &group, Some(&doc.id)).unwrap();
    assert_eq!(group_request.spam_flow, SpamFlow::MessageMenu);
    assert_eq!(
        group_request
            .group_jid
            .as_ref()
            .map(|j| j.to_non_ad_string()),
        Some(group.0.clone())
    );
    assert_eq!(group_request.group_subject.as_deref(), Some("Team"));
    assert_eq!(
        group_request
            .participant_jid
            .as_ref()
            .map(|j| j.to_non_ad_string()),
        Some("15550002222@s.whatsapp.net".to_owned())
    );
    assert_eq!(group_request.media_type.as_deref(), Some("document"));
    assert!(build_spam_report(&core, &group, Some(&MessageId::new("missing"))).is_err());
}

#[tokio::test]
pub async fn offline_moderation_actions_emit_clear_errors_and_empty_blocklist() {
    let (core, _store, app) = core_with_store();
    let user = UserId::new("15550001111@s.whatsapp.net");
    let chat = ChatId::new(user.0.clone());

    load_blocklist(core.clone(), None).await;
    set_blocked(core.clone(), None, user.clone(), true).await;
    report_spam(core.clone(), None, chat.clone(), None, true).await;
    fetch_security_code(core.clone(), None, user.clone()).await;

    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::BlocklistLoaded(users) if users.is_empty()
    )));
    let errors: Vec<&str> = events
        .iter()
        .filter_map(|event| match event {
            BackendEvent::Error { message, .. } => Some(message.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(errors.len(), 3);
    assert!(errors.iter().all(|message| message.contains("offline")));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::SecurityCodeLoaded { user: event_user, digits, qr_data }
            if event_user == &user && digits.is_empty() && qr_data.is_none()
    )));
}

#[test]
pub fn gallery_and_common_group_actions_emit_loaded_events() {
    let (core, store, app) = core_with_store();
    let chat = ChatId::new("15550001111@s.whatsapp.net");
    store
        .upsert_chat(&summary(chat.as_str(), ChatKind::Direct, "Ana"))
        .unwrap();
    let photo = item(
        chat.as_str(),
        "M1",
        MessageKind::Image {
            media: MediaMeta::default(),
            caption: None,
        },
    );
    store.upsert_message(&photo).unwrap();
    load_gallery(&core, chat.clone(), 200);
    let mut gallery_events = Vec::new();
    app.drain_events(&mut gallery_events);
    assert!(gallery_events.iter().any(|event| matches!(
        event,
        BackendEvent::ChatGalleryLoaded { chat: event_chat, messages }
            if event_chat == &chat && messages.len() == 1
    )));

    let user = UserId::new(chat.as_str());
    let group = GroupInfo {
        id: ChatId::new("120363000001@g.us"),
        subject: "Team".into(),
        description: None,
        owner: None,
        created_at: None,
        participants: vec![GroupParticipant {
            id: user.clone(),
            name: None,
            is_admin: false,
            is_super_admin: false,
            wire: None,
            label: None,
        }],
        admins_only: false,
        ephemeral_expiration: 0,
        locked: false,
        membership_approval: false,
        member_add_mode_all: false,
        invite_link: None,
        is_community: false,
        is_announcement_group: false,
        linked_parent_id: None,
        member_link_mode_all: false,
        member_share_history_all: false,
        allow_admin_reports: false,
        limit_sharing: false,
        has_group_history: false,
        participant_label_enabled: false,
        join_request_pending: false,
    };
    store.upsert_group(&group).unwrap();
    load_common_groups(&core, user.clone());
    let mut group_events = Vec::new();
    app.drain_events(&mut group_events);
    assert!(group_events.iter().any(|event| matches!(
        event,
        BackendEvent::CommonGroupsLoaded { user: event_user, groups }
            if event_user == &user && groups.len() == 1 && groups[0].subject == "Team"
    )));
}
