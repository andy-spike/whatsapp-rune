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
async fn sending_while_offline_fails_visibly_and_can_be_deleted() {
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
        ReceiptState::Failed
    );
    assert_eq!(rig.chat(ANA).last_receipt, Some(ReceiptState::Failed));
    actions::delete_message(rig.core.clone(), None, chat, id.clone(), true).await;
    assert!(rig.stored(ANA, id.as_str()).is_none());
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
        BackendEvent::Error { message, .. } if message.contains("offline")
    )));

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
