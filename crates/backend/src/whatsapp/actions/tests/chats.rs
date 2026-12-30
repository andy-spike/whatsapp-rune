use super::*;
use crate::whatsapp::test_support::*;
use crate::whatsapp::{actions, ingest, outgoing};

#[test]
fn paging_around_a_message() {
    let rig = Rig::new();
    for i in 0..450 {
        rig.receive(dm(&format!("M{i:03}")), wa::Message::text("x"));
    }
    rig.events();
    actions::load_around(&rig.core, ChatId::new(ANA), MessageId::new("M100"), 11);
    let Some(BackendEvent::MessagesAroundLoaded { messages, .. }) = rig.events().pop() else {
        panic!("no page");
    };
    let ids: Vec<_> = messages.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids.first(), Some(&"M095"));
    assert_eq!(ids.last(), Some(&"M105"));
    assert_eq!(ids.len(), 11);

    actions::load_messages(&rig.core, ChatId::new(ANA), None, 20);
    assert!(matches!(
        rig.events().pop(),
        Some(BackendEvent::MessagesLoaded { messages, has_more: true, .. }) if messages.len() == 20
    ));
}

#[tokio::test]
async fn sending_while_offline_queues_as_pending_and_can_be_deleted() {
    let rig = Rig::new();
    let chat = ChatId::new(ANA);
    let delivery = outgoing::text(&rig.core, &chat, "hello".into(), None, Vec::new()).unwrap();
    let id = delivery.id.clone();
    assert_eq!(
        rig.stored(ANA, id.as_str()).unwrap().receipt,
        ReceiptState::Pending
    );
    outgoing::deliver(rig.core.clone(), None, delivery).await;
    assert_eq!(
        rig.stored(ANA, id.as_str()).unwrap().receipt,
        ReceiptState::Pending
    );
    assert_eq!(rig.chat(ANA).last_receipt, Some(ReceiptState::Pending));
    assert!(rig.store.has_queued_offline_send(&chat, &id).unwrap());
    assert!(rig.events().iter().any(|event| matches!(
        event,
        BackendEvent::Toast { message, is_error: false }
            if message.contains("queued")
    )));
    actions::delete_message(rig.core.clone(), None, chat.clone(), id.clone(), true).await;
    assert!(rig.stored(ANA, id.as_str()).is_none());
    assert!(rig.store.list_offline_actions().unwrap().is_empty());
}

#[test]
fn set_avatar_persists_on_chat_and_contact() {
    let rig = Rig::new();
    let chat = ChatId::new(ANA);
    let mut summary = rig.core.blank_chat(&chat);
    summary.title = "Ana".into();
    summary.initials = "A".into();
    rig.core.store.upsert_chat(&summary).unwrap();
    let _ = rig.events();

    let path = rig.core.avatar_path(&chat, "pic-1");
    rig.core.set_avatar(&chat, Some(path.clone()));
    assert_eq!(rig.chat(ANA).avatar_path, Some(path.clone()));
    assert_eq!(
        rig.core.contact(ANA).and_then(|c| c.avatar_path),
        Some(path.clone())
    );
    let events = rig.events();
    assert!(events.iter().any(
        |e| matches!(e, BackendEvent::ChatUpserted(c) if c.avatar_path == Some(path.clone()))
    ));
    assert!(events.iter().any(
        |e| matches!(e, BackendEvent::ContactInfoLoaded(c) if c.avatar_path == Some(path.clone()))
    ));

    assert_ne!(rig.core.avatar_path(&chat, "pic-2"), path);

    rig.core.set_avatar(&chat, None);
    assert_eq!(rig.chat(ANA).avatar_path, None);
    assert_eq!(rig.core.contact(ANA).and_then(|c| c.avatar_path), None);
}

#[tokio::test]
async fn clear_chat_keeps_row_and_respects_starred_policy() {
    let rig = Rig::new();
    let chat_id = ChatId::new(ANA);
    let now = crate::whatsapp::core::now();
    let mut summary = rig.core.blank_chat(&chat_id);
    summary.title = "Ana".into();
    summary.last_message_ts = now - 10;
    summary.last_message_preview = "newer".into();
    summary.unread_count = 2;
    rig.store.upsert_chat(&summary).unwrap();
    let make = |id: &str, ts: i64, starred: bool| MessageItem {
        id: MessageId::new(id),
        chat_id: chat_id.clone(),
        sender_id: UserId::new(ANA),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: ts,
        seq: 0,
        kind: MessageKind::Text(id.into()),
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Delivered,
        edited: false,
        deleted: false,
        starred,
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
    rig.store
        .upsert_messages(&[make("keep", now - 20, true), make("plain", now - 10, false)])
        .unwrap();

    actions::clear_chat(rig.core.clone(), None, chat_id.clone(), false).await;
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::MessagesLoaded { chat, messages, .. }
            if chat == &chat_id
                && messages.iter().map(|m| m.id.as_str()).collect::<Vec<_>>() == ["keep"]
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::ChatUpserted(chat)
            if chat.id == chat_id && chat.last_message_preview == "keep" && chat.unread_count == 1
    )));
    assert!(rig.stored(ANA, "plain").is_none());
    assert!(rig.stored(ANA, "keep").is_some());
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Toast { message, is_error: false }
            if message == "Chat cleared locally — will sync when connected"
    )));
    let queued_clear = rig.store.list_offline_actions().unwrap();
    assert_eq!(
        queued_clear
            .iter()
            .map(|item| item.kind.clone())
            .collect::<Vec<_>>(),
        vec![crate::storage::OfflineActionKind::ClearChat {
            delete_starred: false
        }]
    );
    let clear_range = queued_clear[0].message_range.as_ref().expect("clear range");
    assert_eq!(clear_range.last_message_timestamp, now - 10);
    assert_eq!(clear_range.messages.len(), 1);
    assert_eq!(clear_range.messages[0].message_id, MessageId::new("plain"));
    assert!(!clear_range.messages[0].from_me);

    actions::clear_chat(rig.core.clone(), None, chat_id.clone(), true).await;
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::MessagesLoaded { chat, messages, .. }
            if chat == &chat_id && messages.is_empty()
    )));
    let chat = rig.chat(ANA);
    assert_eq!(chat.last_message_preview, "");
    assert_eq!(chat.last_message_ts, 0);
    assert_eq!(chat.unread_count, 0);
    assert!(rig.store.get_chat(&chat_id).unwrap().is_some());
    assert_eq!(
        rig.store
            .list_offline_actions()
            .unwrap()
            .into_iter()
            .map(|item| item.kind)
            .collect::<Vec<_>>(),
        vec![
            crate::storage::OfflineActionKind::ClearChat {
                delete_starred: false
            },
            crate::storage::OfflineActionKind::ClearChat {
                delete_starred: true
            },
        ]
    );
}

#[test]
fn cached_participant_avatars_reach_the_ui_without_refetching() {
    let rig = Rig::new();
    let cached = ChatId::new(ANA);
    let missing = ChatId::new("15550009999@s.whatsapp.net");
    let path = rig.core.avatar_path(&cached, "pic-1");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"jpeg").unwrap();
    rig.core.set_avatar(&cached, Some(path.clone()));
    let _ = rig.events();

    let to_fetch = rig
        .core
        .emit_cached_avatars(vec![cached.clone(), missing.clone()]);

    assert_eq!(to_fetch, [missing]);
    assert!(rig.events().iter().any(|e| matches!(
        e,
        BackendEvent::ContactInfoLoaded(c) if c.id.as_str() == ANA && c.avatar_path == Some(path.clone())
    )));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn outgoing_messages_inherit_chat_disappearing_timer() {
    let rig = Rig::new();
    let chat = ChatId::new(ANA);
    rig.core.set_chat_ephemeral(&chat, 604_800);
    let delivery = outgoing::text(&rig.core, &chat, "hi".into(), None, Vec::new()).unwrap();
    assert_eq!(
        rig.stored(ANA, delivery.id.as_str())
            .unwrap()
            .ephemeral_expiration,
        604_800
    );
}

#[test]
fn outgoing_mentions_reach_the_wire_and_the_local_copy() {
    let rig = Rig::new();
    let chat = ChatId::new(GROUP);
    let bob = Mention {
        token: "888000".into(),
        user: Some(UserId::new(BOB)),
        wire: Some("888000@lid".into()),
    };
    let delivery = outgoing::text(
        &rig.core,
        &chat,
        "@888000 hi".into(),
        None,
        vec![bob.clone()],
    )
    .unwrap();
    let context = delivery.message.context_info().unwrap();
    assert_eq!(context.mentioned_jid, vec!["888000@lid".to_owned()]);
    assert_eq!(
        rig.stored(GROUP, delivery.id.as_str()).unwrap().mentions,
        vec![bob]
    );

    let plain = outgoing::text(&rig.core, &chat, "hi".into(), None, Vec::new()).unwrap();
    assert!(plain.message.context_info().is_none());
}

#[test]
fn outgoing_receipts_record_per_recipient_timestamps_for_dm_and_group() {
    use whatsapp_rust::types::presence::ReceiptType;
    let rig = Rig::new();
    let dm = ChatId::new(ANA);
    let direct = outgoing::text(&rig.core, &dm, "hello".into(), None, Vec::new()).unwrap();
    let lid = "999000111@lid";
    for (kind, ts) in [
        (ReceiptType::Delivered, 1_000),
        (ReceiptType::Read, 1_100),
        (ReceiptType::Played, 1_200),
        (ReceiptType::Delivered, 900),
    ] {
        ingest::handle(
            &rig.core,
            &receipt_event(ANA, lid, Some(ANA), false, kind, &[direct.id.as_str()], ts),
        );
    }
    let direct_receipts = rig.store.list_message_receipts(&dm, &direct.id).unwrap();
    assert_eq!(direct_receipts.len(), 1);
    assert_eq!(direct_receipts[0].user_id, UserId::new(ANA));
    assert_eq!(direct_receipts[0].delivered_at, Some(900));
    assert_eq!(direct_receipts[0].read_at, Some(1_100));
    assert_eq!(direct_receipts[0].played_at, Some(1_200));
    assert_eq!(
        rig.stored(ANA, direct.id.as_str()).unwrap().receipt,
        ReceiptState::Read
    );

    let group = ChatId::new(GROUP);
    let grouped = outgoing::text(&rig.core, &group, "hi team".into(), None, Vec::new()).unwrap();
    let bob_lid = "203040904720543:2@lid";
    for (kind, ts) in [
        (ReceiptType::Delivered, 2_000),
        (ReceiptType::Read, 2_100),
        (ReceiptType::Played, 2_200),
    ] {
        ingest::handle(
            &rig.core,
            &receipt_event(
                GROUP,
                bob_lid,
                Some(BOB),
                false,
                kind,
                &[grouped.id.as_str()],
                ts,
            ),
        );
    }
    ingest::handle(
        &rig.core,
        &receipt_event(
            GROUP,
            "15550003333:5@s.whatsapp.net",
            None,
            false,
            ReceiptType::Delivered,
            &[grouped.id.as_str()],
            2_300,
        ),
    );
    let group_receipts = rig
        .store
        .list_message_receipts(&group, &grouped.id)
        .unwrap();
    assert_eq!(group_receipts.len(), 2);
    let bob = group_receipts
        .iter()
        .find(|entry| entry.user_id == UserId::new(BOB))
        .unwrap();
    assert_eq!(bob.delivered_at, Some(2_000));
    assert_eq!(bob.read_at, Some(2_100));
    assert_eq!(bob.played_at, Some(2_200));
    let carol = group_receipts
        .iter()
        .find(|entry| entry.user_id == UserId::new("15550003333@s.whatsapp.net"))
        .unwrap();
    assert_eq!(carol.delivered_at, Some(2_300));
    assert_eq!(carol.read_at, None);
    assert_eq!(carol.played_at, None);
}

#[test]
fn load_message_info_resolves_group_participant_and_contact_names() {
    let rig = Rig::new();
    let group = ChatId::new(GROUP);
    rig.store
        .upsert_group(&GroupInfo {
            id: group.clone(),
            subject: "Team".into(),
            description: None,
            owner: None,
            created_at: None,
            participants: vec![GroupParticipant {
                id: UserId::new(BOB),
                name: Some("Bob Group".into()),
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
        })
        .unwrap();
    let grouped = outgoing::text(&rig.core, &group, "hi team".into(), None, Vec::new()).unwrap();
    let dm = ChatId::new(ANA);
    let direct = outgoing::text(&rig.core, &dm, "hello".into(), None, Vec::new()).unwrap();
    rig.store
        .record_message_receipt(
            &group,
            &grouped.id,
            &UserId::new(BOB),
            ReceiptState::Read,
            true,
            2_100,
        )
        .unwrap();
    rig.store
        .record_message_receipt(
            &dm,
            &direct.id,
            &UserId::new(ANA),
            ReceiptState::Delivered,
            false,
            1_000,
        )
        .unwrap();
    rig.core.update_contact(ANA, Some("Ada Contact"), None);
    let _ = rig.events();

    actions::load_message_info(&rig.core, group.clone(), grouped.id.clone());
    let events = rig.events();
    let loaded = events
        .iter()
        .find_map(|event| match event {
            BackendEvent::MessageInfoLoaded {
                chat,
                message_id,
                receipts,
            } if chat == &group && message_id == &grouped.id => Some(receipts.clone()),
            _ => None,
        })
        .expect("group message info event");
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].user_name.as_deref(), Some("Bob Group"));
    assert_eq!(loaded[0].read_at, Some(2_100));
    assert_eq!(loaded[0].played_at, Some(2_100));

    actions::load_message_info(&rig.core, dm.clone(), direct.id.clone());
    let events = rig.events();
    let loaded = events
        .iter()
        .find_map(|event| match event {
            BackendEvent::MessageInfoLoaded {
                chat,
                message_id,
                receipts,
            } if chat == &dm && message_id == &direct.id => Some(receipts.clone()),
            _ => None,
        })
        .expect("direct message info event");
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].user_name.as_deref(), Some("Ada Contact"));
    assert_eq!(loaded[0].delivered_at, Some(1_000));
}

#[tokio::test]
async fn keep_message_rolls_back_when_offline() {
    let rig = Rig::new();
    let chat = ChatId::new(ANA);
    let id = MessageId::new("KP1");
    rig.receive(dm("KP1"), wa::Message::text("keep me"));
    rig.store.set_message_kept(&chat, &id, true).unwrap();
    let _ = rig.events();

    actions::keep_message(rig.core.clone(), None, chat.clone(), id.clone(), false).await;
    assert!(rig.stored(ANA, "KP1").unwrap().kept);
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::MessageUpserted(msg) if msg.id == id && msg.kept
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("offline")
    )));

    actions::keep_message(rig.core.clone(), None, chat.clone(), id.clone(), true).await;
    assert!(rig.stored(ANA, "KP1").unwrap().kept);

    rig.store.set_message_kept(&chat, &id, false).unwrap();
    let _ = rig.events();
    actions::keep_message(rig.core.clone(), None, chat, id.clone(), true).await;
    assert!(!rig.stored(ANA, "KP1").unwrap().kept);
    assert!(rig.events().iter().any(|event| matches!(
        event,
        BackendEvent::MessageUpserted(msg) if msg.id == id && !msg.kept
    )));
}

#[tokio::test]
async fn favorite_flags_and_lock_roll_back_when_offline() {
    let rig = Rig::new();
    let chat = ChatId::new(ANA);
    let mut summary = rig.core.blank_chat(&chat);
    summary.title = "Ana".into();
    summary.archived = true;
    summary.pinned = false;
    summary.muted_until = None;
    summary.favorite = false;
    summary.locked = false;
    rig.store.upsert_chat(&summary).unwrap();
    let _ = rig.events();

    actions::set_favorite(rig.core.clone(), None, chat.clone(), true).await;
    assert!(!rig.chat(ANA).favorite);
    assert!(rig.events().iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("offline")
    )));

    rig.store.set_chat_favorite(&chat, true).unwrap();
    let _ = rig.events();
    actions::set_favorite(rig.core.clone(), None, chat.clone(), false).await;
    assert!(rig.chat(ANA).favorite);

    actions::set_flags(rig.core.clone(), None, chat.clone(), ChatFlags::pinned(true)).await;
    let saved = rig.chat(ANA);
    assert!(!saved.pinned);
    assert!(saved.archived);
    assert!(rig.events().iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("offline")
    )));

    actions::set_flags(
        rig.core.clone(),
        None,
        chat.clone(),
        ChatFlags::muted(Some(MUTED_FOREVER)),
    )
    .await;
    assert_eq!(rig.chat(ANA).muted_until, None);

    actions::set_chat_locked(rig.core.clone(), None, chat.clone(), true).await;
    assert!(!rig.chat(ANA).locked);
    assert!(rig.events().iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("offline")
    )));
}

#[tokio::test]
async fn delete_chat_offline_warns_about_active_scheduled_messages_only() {
    let store = Arc::new(crate::storage::SqliteChatStore::open_in_memory().unwrap());
    let (app, worker) = crate::bridge::channel(None);
    let core = Arc::new(crate::whatsapp::core::Core::new(
        store.clone(),
        worker.sink(),
        std::env::temp_dir().join("whatsapp-rune-delete-scheduled-test"),
    ));
    let active_chat = ChatId::new(ANA);
    let rejected_chat = ChatId::new(BOB);
    for chat in [&active_chat, &rejected_chat] {
        store.upsert_chat(&core.blank_chat(chat)).unwrap();
    }
    store
        .save_scheduled_message(&ScheduledMessageItem {
            id: MessageId::new("SCHED-1"),
            chat_id: active_chat.clone(),
            preview: "later".into(),
            send_at: 2_000_000_000,
            reveal_key_id: "rk-1".into(),
            reveal_key: vec![1, 2, 3],
            created_at: 1_900_000_000,
            state: ScheduledState::Scheduled,
            ephemeral_expiration: 0,
        })
        .unwrap();
    store
        .save_scheduled_message(&ScheduledMessageItem {
            id: MessageId::new("SCHED-2"),
            chat_id: rejected_chat.clone(),
            preview: "nope".into(),
            send_at: 2_000_000_000,
            reveal_key_id: "rk-2".into(),
            reveal_key: vec![4, 5, 6],
            created_at: 1_900_000_000,
            state: ScheduledState::Rejected,
            ephemeral_expiration: 0,
        })
        .unwrap();
    let mut events = Vec::new();
    app.drain_events(&mut events);
    events.clear();

    actions::delete_chat(core.clone(), None, active_chat.clone()).await;
    assert!(store.get_chat(&active_chat).unwrap().is_none());
    let kept_scheduled = store.list_scheduled_messages(Some(&active_chat)).unwrap();
    assert_eq!(kept_scheduled.len(), 1);
    assert_eq!(kept_scheduled[0].id, MessageId::new("SCHED-1"));
    assert_eq!(kept_scheduled[0].reveal_key_id, "rk-1");
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::ScheduledMessagesLoaded(items)
            if items.iter().any(|item| item.id == MessageId::new("SCHED-1"))
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Toast { message, is_error: false }
            if message == "Chat deleted locally — will sync when connected"
    )));
    let queued_delete = store.list_offline_actions().unwrap();
    assert_eq!(
        queued_delete
            .iter()
            .map(|item| item.kind.clone())
            .collect::<Vec<_>>(),
        vec![
            crate::storage::OfflineActionKind::CancelScheduled {
                message_id: MessageId::new("SCHED-1"),
                reveal_key_id: "rk-1".into(),
            },
            crate::storage::OfflineActionKind::DeleteChat,
        ]
    );
    assert!(queued_delete[1].message_range.is_none());
    events.clear();

    let mut sys_summary = core.blank_chat(&rejected_chat);
    sys_summary.last_message_ts = 1_700_000_050;
    store.upsert_chat(&sys_summary).unwrap();
    store
        .upsert_message(&MessageItem {
            id: MessageId::new("SYS-1"),
            chat_id: rejected_chat.clone(),
            sender_id: UserId::new(BOB),
            sender_name: "Bob".into(),
            outgoing: false,
            timestamp: 1_700_000_040,
            seq: 0,
            kind: MessageKind::System("joined".into()),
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
        })
        .unwrap();
    actions::delete_chat(core, None, rejected_chat.clone()).await;
    assert!(store.get_chat(&rejected_chat).unwrap().is_none());
    assert!(
        store
            .list_scheduled_messages(Some(&rejected_chat))
            .unwrap()
            .is_empty()
    );
    app.drain_events(&mut events);
    assert!(!events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("scheduled messages")
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Toast { message, is_error: false }
            if message == "Chat deleted locally — will sync when connected"
    )));
    let queued_after = store.list_offline_actions().unwrap();
    assert_eq!(queued_after.len(), 3);
    let del_range = queued_after[2].message_range.as_ref().expect("delete range");
    assert_eq!(del_range.last_message_timestamp, 1_700_000_050);
    assert_eq!(del_range.last_system_message_timestamp, Some(1_700_000_040));
    assert_eq!(del_range.messages[0].message_id, MessageId::new("SYS-1"));
}

#[tokio::test]
async fn offline_mark_read_and_mark_unread_persist_across_core_restart() {
    let store = Arc::new(crate::storage::SqliteChatStore::open_in_memory().unwrap());
    let (_app, worker) = crate::bridge::channel(None);
    let dir = std::env::temp_dir().join("whatsapp-rune-pending-reads-test");
    let core = Arc::new(crate::whatsapp::core::Core::new(
        store.clone(),
        worker.sink(),
        dir.clone(),
    ));
    let chat = ChatId::new(ANA);
    let mut summary = core.blank_chat(&chat);
    summary.unread_count = 1;
    store.upsert_chat(&summary).unwrap();
    let incoming = MessageItem {
        id: MessageId::new("UR1"),
        chat_id: chat.clone(),
        sender_id: UserId::new(ANA),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: 1_700_000_000,
        seq: 0,
        kind: MessageKind::Text("hi".into()),
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Delivered,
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
    store.upsert_message(&incoming).unwrap();
    store.set_marked_unread(&chat, true).unwrap();
    store.add_pending_unread_mark(&chat, 10).unwrap();

    actions::mark_read(core.clone(), None, chat.clone()).await;
    assert_eq!(store.get_chat(&chat).unwrap().unwrap().unread_count, 0);
    assert!(!store.is_marked_unread(&chat).unwrap());
    assert!(store.list_pending_unread_marks().unwrap().is_empty());

    let (_app2, worker2) = crate::bridge::channel(None);
    let restarted = Arc::new(crate::whatsapp::core::Core::new(
        store.clone(),
        worker2.sink(),
        dir.clone(),
    ));
    let persisted_reads = restarted.store.list_pending_read_receipts().unwrap();
    assert_eq!(persisted_reads.len(), 1);
    assert_eq!(persisted_reads[0].chat_id, chat);
    assert_eq!(persisted_reads[0].message_ids, vec!["UR1".to_owned()]);
    let read_range = persisted_reads[0].message_range.as_ref().expect("read range");
    assert_eq!(read_range.last_message_timestamp, 1_700_000_000);
    assert_eq!(read_range.messages[0].message_id, MessageId::new("UR1"));

    actions::mark_unread(restarted.clone(), None, chat.clone()).await;
    assert!(store.is_marked_unread(&chat).unwrap());
    assert!(store.get_chat(&chat).unwrap().unwrap().unread_count >= 1);
    assert!(store.list_pending_read_receipts().unwrap().is_empty());

    let (_app3, worker3) = crate::bridge::channel(None);
    let restarted_again = Arc::new(crate::whatsapp::core::Core::new(
        store,
        worker3.sink(),
        dir,
    ));
    assert_eq!(
        restarted_again.store.list_pending_unread_marks().unwrap(),
        vec![chat]
    );
}
