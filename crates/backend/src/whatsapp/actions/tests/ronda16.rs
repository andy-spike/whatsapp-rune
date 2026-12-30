use super::*;
use crate::bridge::{self, BackendEvent};
use crate::domain::{
    ChatSummary, GroupInfo, GroupParticipant, MessageId, MessageItem, MessageKind, QuotedMessage,
    ReceiptState, ScheduledMessageItem, ScheduledState, UserId,
};
use crate::media::test_dir::TestDir;
use crate::storage::{ChatStore, SqliteChatStore};
use crate::whatsapp::actions;
use crate::whatsapp::ingest;
use crate::whatsapp::test_support::*;
use std::sync::Arc;

fn sqlite_rig() -> (TestDir, Arc<Core>, Arc<SqliteChatStore>, bridge::AppBridge) {
    let dir = TestDir::new();
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, worker) = bridge::channel(None);
    let core = Arc::new(Core::new(
        store.clone(),
        worker.sink(),
        dir.path().join("cache"),
    ));
    core.set_own(jid::parse("15559999999@s.whatsapp.net").as_ref(), None);
    (dir, core, store, app)
}

fn text_message(
    chat: &ChatId,
    id: &str,
    sender: &str,
    outgoing: bool,
    timestamp: i64,
    receipt: ReceiptState,
    text: &str,
) -> MessageItem {
    MessageItem {
        id: MessageId::new(id),
        chat_id: chat.clone(),
        sender_id: UserId::new(sender),
        sender_name: if outgoing {
            "You".into()
        } else {
            "Peer".into()
        },
        outgoing,
        timestamp,
        seq: 0,
        kind: MessageKind::Text(text.into()),
        reply_to: None,
        reactions: Vec::new(),
        receipt,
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

fn text_history_sync(chat: &str, id: &str, ts: u64, body: &str) -> wa::HistorySync {
    let mut key = wa::MessageKey::default();
    key.remote_jid = Some(chat.into());
    key.id = Some(id.into());
    key.from_me = Some(false);
    let mut info = wa::WebMessageInfo::default();
    info.key = MessageField::some(key);
    info.message = MessageField::some(wa::Message::text(body));
    info.message_timestamp = Some(ts);
    let mut entry = wa::HistorySyncMsg::default();
    entry.message = MessageField::some(info);
    let mut conv = wa::Conversation::default();
    conv.id = chat.into();
    conv.conversation_timestamp = Some(ts);
    conv.messages = vec![entry];
    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![conv];
    sync
}

fn group_with_members(
    id: ChatId,
    subject: &str,
    linked_parent_id: Option<ChatId>,
    members: Vec<&str>,
) -> GroupInfo {
    GroupInfo {
        id,
        subject: subject.into(),
        description: None,
        owner: None,
        created_at: None,
        participants: members
            .into_iter()
            .map(|member| GroupParticipant {
                id: UserId::new(member),
                name: None,
                is_admin: false,
                is_super_admin: false,
                wire: None,
                label: None,
            })
            .collect(),
        admins_only: false,
        ephemeral_expiration: 0,
        locked: false,
        membership_approval: false,
        member_add_mode_all: false,
        invite_link: None,
        is_community: linked_parent_id.is_none() && subject == "Community",
        is_announcement_group: false,
        linked_parent_id,
        member_link_mode_all: false,
        member_share_history_all: false,
        allow_admin_reports: false,
        limit_sharing: false,
        has_group_history: false,
        participant_label_enabled: false,
        join_request_pending: false,
    }
}

#[tokio::test]
async fn clear_and_delete_chat_record_last_message_cutoff_not_local_clock() {
    let (_dir, core, store, _app) = sqlite_rig();
    assert!(core.effective_now() > 1_700_001_000);

    let ana = ChatId::new(ANA);
    let mut ana_summary = core.blank_chat(&ana);
    ana_summary.last_message_ts = 1_700_000_100;
    store.upsert_chat(&ana_summary).unwrap();
    store
        .upsert_message(&text_message(
            &ana,
            "CLR-1",
            ANA,
            false,
            1_700_000_100,
            ReceiptState::Delivered,
            "old message",
        ))
        .unwrap();

    actions::clear_chat(core.clone(), None, ana.clone(), true).await;
    assert_eq!(
        store.get_chat_history_cutoff(&ana).unwrap(),
        Some((1_700_000_100, 0))
    );
    ingest::history(&core, &text_history_sync(ANA, "CLR-2", 1_700_000_110, "new after clear"));
    assert_eq!(
        store.get_message(&ana, &MessageId::new("CLR-2")).unwrap().unwrap().kind,
        MessageKind::Text("new after clear".into())
    );

    let bob = ChatId::new(BOB);
    let mut bob_summary = core.blank_chat(&bob);
    bob_summary.last_message_ts = 1_700_000_200;
    store.upsert_chat(&bob_summary).unwrap();
    store
        .upsert_message(&text_message(
            &bob,
            "DEL-1",
            BOB,
            false,
            1_700_000_200,
            ReceiptState::Delivered,
            "deleted message",
        ))
        .unwrap();

    actions::delete_chat(core.clone(), None, bob.clone()).await;
    assert!(store.get_chat(&bob).unwrap().is_none());
    assert_eq!(
        store.get_chat_history_cutoff(&bob).unwrap(),
        Some((0, 1_700_000_200))
    );
    let (_app_restarted, worker_restarted) = bridge::channel(None);
    let restarted = Arc::new(Core::new(
        store.clone(),
        worker_restarted.sink(),
        _dir.path().join("cache"),
    ));
    ingest::history(&restarted, &text_history_sync(BOB, "DEL-2", 1_700_000_210, "new after delete"));
    assert_eq!(
        store.get_message(&bob, &MessageId::new("DEL-2")).unwrap().unwrap().kind,
        MessageKind::Text("new after delete".into())
    );

    let empty = ChatId::new("15550004444@s.whatsapp.net");
    store.upsert_chat(&core.blank_chat(&empty)).unwrap();
    actions::clear_chat(core.clone(), None, empty.clone(), true).await;
    assert_eq!(store.get_chat_history_cutoff(&empty).unwrap(), None);
    actions::delete_chat(core, None, empty.clone()).await;
    assert!(store.get_chat(&empty).unwrap().is_none());
    assert_eq!(store.get_chat_history_cutoff(&empty).unwrap(), None);
}

#[test]
fn group_history_messages_skips_unsent_and_view_once_and_uses_wire_sender() {
    let (_dir, core, store, _app) = sqlite_rig();
    let group = ChatId::new(GROUP);
    store.upsert_chat(&core.blank_chat(&group)).unwrap();

    let mut view_once = text_message(
        &group,
        "IN-VO",
        ANA,
        false,
        1_700_000_005,
        ReceiptState::Read,
        "secret once",
    );
    view_once.view_once = true;
    let items = vec![
        text_message(
            &group,
            "OUT-PENDING",
            "15559999999@s.whatsapp.net",
            true,
            1_700_000_001,
            ReceiptState::Pending,
            "pending",
        ),
        text_message(
            &group,
            "OUT-FAILED",
            "15559999999@s.whatsapp.net",
            true,
            1_700_000_002,
            ReceiptState::Failed,
            "failed",
        ),
        text_message(
            &group,
            "OUT-SENT",
            "15559999999@s.whatsapp.net",
            true,
            1_700_000_003,
            ReceiptState::Sent,
            "sent",
        ),
        text_message(
            &group,
            "OUT-DELIVERED",
            "15559999999@s.whatsapp.net",
            true,
            1_700_000_004,
            ReceiptState::Delivered,
            "delivered",
        ),
        view_once,
        text_message(
            &group,
            "OUT-READ",
            "15559999999@s.whatsapp.net",
            true,
            1_700_000_006,
            ReceiptState::Read,
            "read",
        ),
        text_message(
            &group,
            "IN-LID",
            ANA,
            false,
            1_700_000_007,
            ReceiptState::Read,
            "from lid",
        ),
        text_message(
            &group,
            "IN-PLAIN",
            BOB,
            false,
            1_700_000_008,
            ReceiptState::Read,
            "from bob",
        ),
    ];
    store.upsert_messages(&items).unwrap();
    core.remember_wire_sender(
        &group,
        &MessageId::new("IN-LID"),
        &jid::parse("777000@lid").unwrap(),
    );

    let exported = actions::group_history_messages(&core, &group);
    let summary: Vec<(&str, Option<&str>)> = exported
        .iter()
        .map(|info| {
            let key = info.key.as_option().unwrap();
            (key.id.as_deref().unwrap(), key.participant.as_deref())
        })
        .collect();
    assert_eq!(
        summary,
        vec![
            ("OUT-SENT", None),
            ("OUT-DELIVERED", None),
            ("OUT-READ", None),
            ("IN-LID", Some("777000@lid")),
            ("IN-PLAIN", Some(BOB)),
        ]
    );
    assert!(
        actions::history_message_info(&group, &items[6], Some("888000@lid"))
            .unwrap()
            .key
            .as_option()
            .unwrap()
            .participant
            .as_deref()
            == Some("888000@lid")
    );
}

#[test]
fn remove_member_from_cached_groups_scopes_to_community_and_linked_groups() {
    let (_dir, core, store, app) = sqlite_rig();
    let ana_lid = "555111@lid";
    core.learn(&jid::parse(ana_lid).unwrap(), &jid::parse(ANA).unwrap());

    let community = ChatId::new("120363000000000100@g.us");
    let linked = ChatId::new("120363000000000101@g.us");
    let unrelated = ChatId::new("120363000000000102@g.us");
    for (chat, archived) in [(&community, false), (&linked, true), (&unrelated, false)] {
        let mut summary: ChatSummary = core.blank_chat(chat);
        summary.archived = archived;
        store.upsert_chat(&summary).unwrap();
    }
    store
        .upsert_group(&group_with_members(
            community.clone(),
            "Community",
            None,
            vec![ANA, BOB],
        ))
        .unwrap();
    store
        .upsert_group(&group_with_members(
            linked.clone(),
            "Linked",
            Some(community.clone()),
            vec![ana_lid, BOB],
        ))
        .unwrap();
    store
        .upsert_group(&group_with_members(
            unrelated.clone(),
            "Unrelated",
            None,
            vec![ANA, BOB],
        ))
        .unwrap();

    let mut events = Vec::new();
    app.drain_events(&mut events);
    events.clear();

    actions::remove_member_from_cached_groups(&core, &community, &UserId::new(ana_lid));

    let participants_of = |chat: &ChatId| -> Vec<String> {
        store
            .get_group(chat)
            .unwrap()
            .unwrap()
            .participants
            .into_iter()
            .map(|p| p.id.0)
            .collect()
    };
    assert_eq!(participants_of(&community), vec![BOB.to_owned()]);
    assert_eq!(participants_of(&linked), vec![BOB.to_owned()]);
    assert_eq!(
        participants_of(&unrelated),
        vec![ANA.to_owned(), BOB.to_owned()]
    );

    app.drain_events(&mut events);
    let updated_groups: Vec<ChatId> = events
        .into_iter()
        .filter_map(|event| match event {
            BackendEvent::GroupInfoLoaded(group) => Some(group.id),
            _ => None,
        })
        .collect();
    assert_eq!(updated_groups.len(), 2);
    assert!(updated_groups.contains(&community));
    assert!(updated_groups.contains(&linked));
    assert!(!updated_groups.contains(&unrelated));
}

#[tokio::test]
async fn offline_unkeep_keeps_sqlite_true_and_emits_message_upserted() {
    let (_dir, core, store, app) = sqlite_rig();
    let chat = ChatId::new(ANA);
    let id = MessageId::new("KP-R16");
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    let mut item = text_message(
        &chat,
        id.as_str(),
        ANA,
        false,
        1_700_000_010,
        ReceiptState::Read,
        "stay kept",
    );
    item.kept = true;
    store.upsert_message(&item).unwrap();

    actions::keep_message(core, None, chat.clone(), id.clone(), false).await;
    assert!(store.get_message(&chat, &id).unwrap().unwrap().kept);
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::MessageUpserted(msg) if msg.id == id && msg.kept
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("offline")
    )));
}

#[tokio::test]
async fn delete_message_for_me_redacts_and_emits_quoting_messages() {
    let (_dir, core, store, app) = sqlite_rig();
    let ana = ChatId::new(ANA);
    let bob = ChatId::new(BOB);
    let mut ana_summary = core.blank_chat(&ana);
    ana_summary.unread_count = 1;
    store.upsert_chat(&ana_summary).unwrap();
    store.upsert_chat(&core.blank_chat(&bob)).unwrap();

    let target = text_message(
        &ana,
        "TGT-1",
        ANA,
        false,
        1_700_000_100,
        ReceiptState::Delivered,
        "secret body",
    );
    let mut q_same = text_message(
        &ana,
        "Q-SAME",
        ANA,
        false,
        1_700_000_110,
        ReceiptState::Read,
        "reply same",
    );
    q_same.reply_to = Some(QuotedMessage {
        message_id: MessageId::new("TGT-1"),
        sender_name: "Ana".into(),
        preview: "secret body".into(),
        thumbnail_path: None,
        remote_jid: None,
        from_me: false,
    });
    let mut q_cross = text_message(
        &bob,
        "Q-CROSS",
        BOB,
        false,
        1_700_000_120,
        ReceiptState::Read,
        "reply cross",
    );
    q_cross.reply_to = Some(QuotedMessage {
        message_id: MessageId::new("TGT-1"),
        sender_name: "Ana".into(),
        preview: "secret body".into(),
        thumbnail_path: None,
        remote_jid: Some(ana.clone()),
        from_me: false,
    });
    store.upsert_messages(&[target, q_same, q_cross]).unwrap();
    let mut events = Vec::new();
    app.drain_events(&mut events);
    events.clear();

    actions::delete_message(
        core,
        None,
        ana.clone(),
        MessageId::new("TGT-1"),
        false,
    )
    .await;

    assert!(store.get_message(&ana, &MessageId::new("TGT-1")).unwrap().is_none());
    assert_eq!(store.get_chat(&ana).unwrap().unwrap().unread_count, 0);
    assert_eq!(
        store
            .get_message(&ana, &MessageId::new("Q-SAME"))
            .unwrap()
            .unwrap()
            .reply_to
            .unwrap()
            .preview,
        "This message was deleted"
    );
    assert_eq!(
        store
            .get_message(&bob, &MessageId::new("Q-CROSS"))
            .unwrap()
            .unwrap()
            .reply_to
            .unwrap()
            .preview,
        "This message was deleted"
    );

    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::MessageRemoved { chat, message_id }
            if chat == &ana && message_id == &MessageId::new("TGT-1")
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::ChatUpserted(summary)
            if summary.id == ana && summary.unread_count == 0
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::MessageUpserted(msg)
            if msg.id == MessageId::new("Q-SAME")
                && msg.reply_to.as_ref().is_some_and(|r| r.preview == "This message was deleted")
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::MessageUpserted(msg)
            if msg.id == MessageId::new("Q-CROSS")
                && msg.reply_to.as_ref().is_some_and(|r| r.preview == "This message was deleted")
    )));
}

#[test]
fn scheduled_posted_preserves_item_ephemeral_after_chat_timer_disabled() {
    let (_dir, core, store, _app) = sqlite_rig();
    let chat = ChatId::new(ANA);
    let mut summary = core.blank_chat(&chat);
    summary.ephemeral_expiration = 0;
    store.upsert_chat(&summary).unwrap();
    let send_at = core.effective_now() - 120;
    store
        .save_scheduled_message(&ScheduledMessageItem {
            id: MessageId::new("S-R16"),
            chat_id: chat.clone(),
            preview: "persisted timer".into(),
            send_at,
            reveal_key_id: "rk-r16".into(),
            reveal_key: vec![7; 32],
            created_at: send_at - 600,
            state: ScheduledState::Scheduled,
            ephemeral_expiration: 86_400,
        })
        .unwrap();

    actions::scheduled_posted(&core, "rk-r16", true);
    let saved = store.get_message(&chat, &MessageId::new("S-R16")).unwrap().unwrap();
    assert_eq!(saved.timestamp, send_at);
    assert_eq!(saved.ephemeral_expiration, 86_400);
    assert_eq!(saved.ephemeral_start, send_at);
}
