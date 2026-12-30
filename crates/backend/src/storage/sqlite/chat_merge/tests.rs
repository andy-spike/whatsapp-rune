use crate::domain::*;
use crate::storage::sqlite::test_support::*;
#[test]
fn merge_chat_atomic_preserves_archived_flags_and_moves_messages() {
    let store = store();
    let lid = ChatId::new("123@lid");
    let pn = ChatId::new("555@s.whatsapp.net");
    let mut target = chat("555@s.whatsapp.net", 100);
    target.archived = true;
    store.upsert_chat(&target).unwrap();
    let mut src = chat("123@lid", 200);
    src.pinned = true;
    src.unread_count = 1;
    store.upsert_chat(&src).unwrap();
    let mut m = text("m1", 200, "from lid");
    m.chat_id = lid.clone();
    store.upsert_message(&m).unwrap();

    let (merged, moved) = store.merge_chat_atomic(&lid, &pn).unwrap().unwrap();
    assert!(moved);
    assert!(merged.archived);
    assert!(merged.pinned);
    assert_eq!(merged.unread_count, 1);
    assert!(store.get_chat(&lid).unwrap().is_none());
    assert!(
        store
            .get_message(&pn, &MessageId::new("m1"))
            .unwrap()
            .is_some()
    );
}
#[test]
fn merging_a_chat_into_itself_keeps_it() {
    let store = store();
    store.upsert_chat(&chat(&c().0, 1)).unwrap();
    store.upsert_message(&text("1", 1, "keep")).unwrap();
    assert!(store.merge_chat_atomic(&c(), &c()).unwrap().is_none());
    assert!(store.get_message(&c(), &m("1")).unwrap().is_some());
    assert!(store.get_chat(&c()).unwrap().is_some());
}
#[test]
fn merge_chat_moves_and_merges_message_receipts_and_delete_clears_them() {
    let store = store();
    let lid = ChatId::new("100@lid");
    let pn = ChatId::new("15550001111@s.whatsapp.net");
    store.upsert_chat(&chat("100@lid", 10)).unwrap();
    store
        .upsert_chat(&chat("15550001111@s.whatsapp.net", 5))
        .unwrap();
    let mut target_msg = text("m1", 9, "hello");
    target_msg.chat_id = pn.clone();
    let mut source_msg = target_msg.clone();
    source_msg.chat_id = lid.clone();
    let mut unique_msg = text("m2", 10, "unique");
    unique_msg.chat_id = lid.clone();
    store
        .upsert_messages(&[target_msg, source_msg, unique_msg])
        .unwrap();

    let bob = UserId::new("bob@s.whatsapp.net");
    let carol = UserId::new("carol@s.whatsapp.net");
    store
        .record_message_receipt(&pn, &m("m1"), &bob, ReceiptState::Delivered, false, 250)
        .unwrap();
    store
        .record_message_receipt(&lid, &m("m1"), &bob, ReceiptState::Delivered, false, 300)
        .unwrap();
    store
        .record_message_receipt(&lid, &m("m1"), &bob, ReceiptState::Read, true, 280)
        .unwrap();
    store
        .record_message_receipt(&lid, &m("m2"), &carol, ReceiptState::Delivered, false, 150)
        .unwrap();

    let (_, moved) = store.merge_chat_atomic(&lid, &pn).unwrap().unwrap();
    assert!(moved);
    let merged = store.list_message_receipts(&pn, &m("m1")).unwrap();
    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0].delivered_at, Some(250));
    assert_eq!(merged[0].read_at, Some(280));
    assert_eq!(merged[0].played_at, Some(280));
    let unique = store.list_message_receipts(&pn, &m("m2")).unwrap();
    assert_eq!(unique.len(), 1);
    assert_eq!(unique[0].user_id, carol);
    assert_eq!(unique[0].delivered_at, Some(150));
    assert!(
        store
            .list_message_receipts(&lid, &m("m1"))
            .unwrap()
            .is_empty()
    );
    let source_count = store
        .conn()
        .query_row(
            "SELECT count(*) FROM message_receipts WHERE chat_id = ?1",
            [&lid.0],
            |row| row.get::<_, i64>(0),
        )
        .unwrap();
    assert_eq!(source_count, 0);

    assert!(store.delete_chat(&pn).unwrap().0);
    assert_eq!(count(&store, "message_receipts"), 0);
}
#[test]
fn set_receipt_failed_overrides_sent_and_merge_unions_reactions_and_edits() {
    let store = store();
    let lid = ChatId::new("100@lid");
    let pn = ChatId::new("15550001111@s.whatsapp.net");
    let mut out = text("out-1", 10, "hello");
    out.chat_id = pn.clone();
    out.receipt = ReceiptState::Sent;
    store
        .upsert_chat(&chat("15550001111@s.whatsapp.net", 10))
        .unwrap();
    store.upsert_message(&out).unwrap();
    assert!(store.set_receipt_failed(&pn, &m("out-1")).unwrap());
    assert_eq!(
        store
            .get_message(&pn, &m("out-1"))
            .unwrap()
            .unwrap()
            .receipt,
        ReceiptState::Failed
    );

    let mut dup_pn = text("dup-1", 20, "orig");
    dup_pn.chat_id = pn.clone();
    dup_pn.outgoing = false;
    dup_pn.sender_id = UserId::new(pn.as_str());
    dup_pn.reactions = vec![reaction("other@s.whatsapp.net", "👍")];
    store.upsert_message(&dup_pn).unwrap();

    let mut dup_lid = text("dup-1", 20, "edited body");
    dup_lid.chat_id = lid.clone();
    dup_lid.outgoing = false;
    dup_lid.edited = true;
    dup_lid.sender_id = UserId::new(lid.as_str());
    dup_lid.reactions = vec![reaction("100@lid", "❤️")];
    store.upsert_chat(&chat("100@lid", 20)).unwrap();
    store.upsert_message(&dup_lid).unwrap();

    let merged = store.merge_chat_atomic(&lid, &pn).unwrap();
    assert!(merged.is_some());
    let saved = store.get_message(&pn, &m("dup-1")).unwrap().unwrap();
    assert!(saved.edited);
    assert_eq!(saved.kind, MessageKind::Text("edited body".into()));
    assert!(
        saved
            .reactions
            .iter()
            .any(|r| r.sender_id.as_str() == pn.as_str() && r.emoji == "❤️")
    );
    assert!(
        saved
            .reactions
            .iter()
            .any(|r| r.sender_id.as_str() == "other@s.whatsapp.net" && r.emoji == "👍")
    );
    let hits = store.search_messages("edited", Some(&pn), 10).unwrap();
    assert_eq!(hits.len(), 1);
}
#[test]
fn merge_transfers_favorites_lock_and_labels_and_wipe_clears_labels() {
    let store = store();
    let from = ChatId::new("from");
    let into = ChatId::new("into");
    let mut from_chat = chat("from", 20);
    from_chat.favorite = true;
    from_chat.locked = true;
    from_chat.label_ids = vec!["work".into(), "family".into()];
    let mut into_chat = chat("into", 10);
    into_chat.label_ids = vec!["work".into()];
    store.upsert_chat(&from_chat).unwrap();
    store.upsert_chat(&into_chat).unwrap();
    store
        .upsert_label(&ChatLabel {
            id: "work".into(),
            name: "Work".into(),
            color: 1,
            order_index: 0,
        })
        .unwrap();
    store
        .upsert_label(&ChatLabel {
            id: "family".into(),
            name: "Family".into(),
            color: 2,
            order_index: 1,
        })
        .unwrap();
    store.set_chat_label(&from, "work", true).unwrap();
    store.set_chat_label(&from, "family", true).unwrap();
    store.set_chat_label(&into, "work", true).unwrap();

    let (merged, _) = store.merge_chat_atomic(&from, &into).unwrap().unwrap();
    assert!(merged.favorite && merged.locked);
    assert_eq!(
        merged.label_ids,
        vec!["family".to_owned(), "work".to_owned()]
    );
    assert_eq!(
        store.get_chat(&into).unwrap().unwrap().label_ids,
        vec!["family".to_owned(), "work".to_owned()]
    );
    let moved: i64 = store
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM chat_labels WHERE chat_id = 'into'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(moved, 2);
    let leftover: i64 = store
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM chat_labels WHERE chat_id = 'from'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(leftover, 0);
    assert!(
        !store
            .list_chats(ChatFilter::All)
            .unwrap()
            .iter()
            .any(|c| c.id == into)
    );
    assert!(
        store
            .list_chats(ChatFilter::Locked)
            .unwrap()
            .iter()
            .any(|c| c.id == into)
    );

    store.clear_account_data().unwrap();
    assert!(store.list_labels().unwrap().is_empty());
    assert_eq!(count(&store, "chat_labels"), 0);
    assert_eq!(count(&store, "labels"), 0);
}

#[test]
fn merge_preserves_original_sequence_order_for_same_second_ties() {
    let store = store();
    let lid = ChatId::new("100@lid");
    let pn = ChatId::new("15550001111@s.whatsapp.net");
    store.upsert_chat(&chat("100@lid", 10)).unwrap();
    store
        .upsert_chat(&chat("15550001111@s.whatsapp.net", 10))
        .unwrap();
    let mut first = text("s1", 100, "one");
    first.chat_id = lid.clone();
    first.outgoing = false;
    let mut second = text("s2", 100, "two");
    second.chat_id = lid.clone();
    second.outgoing = false;
    store.upsert_messages(&[first, second]).unwrap();
    let mut target = text("t1", 100, "target");
    target.chat_id = pn.clone();
    target.outgoing = false;
    store.upsert_message(&target).unwrap();
    store.merge_chat_atomic(&lid, &pn).unwrap().unwrap();
    let page = store.list_messages(&pn, None, 10).unwrap();
    assert_eq!(ids(&page), ["s1", "s2", "t1"]);
}

#[test]
fn merge_migrates_message_labels_after_messages_for_dup_and_non_dup() {
    let store = store();
    let fk_enabled: i64 = store
        .conn()
        .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
        .unwrap();
    assert_eq!(fk_enabled, 1);
    let lid = ChatId::new("123@lid");
    let pn = ChatId::new("15550001111@s.whatsapp.net");
    store.upsert_chat(&chat(&lid.0, 200)).unwrap();
    store.upsert_chat(&chat(&pn.0, 100)).unwrap();
    store
        .upsert_label(&ChatLabel {
            id: "vip".into(),
            name: "VIP".into(),
            color: 1,
            order_index: 0,
        })
        .unwrap();
    store
        .upsert_label(&ChatLabel {
            id: "todo".into(),
            name: "Todo".into(),
            color: 2,
            order_index: 1,
        })
        .unwrap();

    let mut non_dup = text("m1", 200, "only on lid");
    non_dup.chat_id = lid.clone();
    let mut dup_lid = text("m2", 150, "dup");
    dup_lid.chat_id = lid.clone();
    let mut dup_pn = text("m2", 150, "dup");
    dup_pn.chat_id = pn.clone();
    store.upsert_messages(&[non_dup, dup_lid, dup_pn]).unwrap();
    store.set_message_label(&lid, &m("m1"), "vip", true).unwrap();
    store.set_message_label(&lid, &m("m2"), "vip", true).unwrap();
    store
        .set_message_label(&lid, &m("m2"), "todo", true)
        .unwrap();
    store.set_message_label(&pn, &m("m2"), "vip", true).unwrap();

    let (merged, moved) = store.merge_chat_atomic(&lid, &pn).unwrap().unwrap();
    assert!(moved);
    assert_eq!(merged.last_message_preview, "only on lid");
    assert_eq!(
        store.get_message(&pn, &m("m1")).unwrap().unwrap().label_ids,
        vec!["vip".to_owned()]
    );
    assert_eq!(
        store.get_message(&pn, &m("m2")).unwrap().unwrap().label_ids,
        vec!["todo".to_owned(), "vip".to_owned()]
    );
    let leftover: i64 = store
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM message_labels WHERE chat_id = ?1",
            [&lid.0],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(leftover, 0);
}

#[test]
fn merge_migrates_scheduled_call_logs_receipts_title_and_newer_chat_theme() {
    let store = store();
    let lid = ChatId::new("200@lid");
    let pn = ChatId::new("15550002222@s.whatsapp.net");
    let group = ChatId::new("120363000000000001@g.us");
    let mut src = chat(&lid.0, 200);
    src.title = "Ana Real".into();
    src.initials = "AR".into();
    let mut dst = chat(&pn.0, 100);
    dst.title = "+15550002222".into();
    dst.initials = "#".into();
    store.upsert_chat(&src).unwrap();
    store.upsert_chat(&dst).unwrap();

    let mut m_lid = text("m1", 200, "edited lid");
    m_lid.chat_id = lid.clone();
    m_lid.edited = true;
    let mut m_pn = text("m1", 200, "orig pn");
    m_pn.chat_id = pn.clone();
    store.upsert_messages(&[m_lid, m_pn]).unwrap();

    store
        .record_message_receipt(
            &lid,
            &m("m1"),
            &UserId::new(lid.as_str()),
            ReceiptState::Delivered,
            false,
            100,
        )
        .unwrap();
    store
        .record_message_receipt(
            &lid,
            &m("m1"),
            &UserId::new(lid.as_str()),
            ReceiptState::Read,
            false,
            200,
        )
        .unwrap();
    store
        .record_message_receipt(
            &pn,
            &m("m1"),
            &UserId::new(pn.as_str()),
            ReceiptState::Delivered,
            false,
            150,
        )
        .unwrap();
    store
        .record_message_receipt(
            &pn,
            &m("m1"),
            &UserId::new(pn.as_str()),
            ReceiptState::Read,
            true,
            250,
        )
        .unwrap();

    store
        .save_scheduled_message(&ScheduledMessageItem {
            id: MessageId::new("sched-1"),
            chat_id: lid.clone(),
            preview: "later".into(),
            send_at: 999,
            reveal_key_id: "rk-1".into(),
            reveal_key: vec![1; 32],
            created_at: 100,
            state: ScheduledState::Scheduled,
            ephemeral_expiration: 0,
        })
        .unwrap();

    let mut direct_call = call_record("call-dm", &lid.0, 200);
    direct_call.chat_id = Some(lid.clone());
    let mut group_call = call_record("call-grp", &lid.0, 210);
    group_call.chat_id = Some(group.clone());
    group_call.is_group = true;
    store.upsert_call_log(&direct_call).unwrap();
    store.upsert_call_log(&group_call).unwrap();

    let older_theme = ChatTheme {
        color_scheme_id: Some("Old".into()),
        background_light_argb: None,
        background_dark_argb: None,
        doodle_enabled: false,
        stock_image_id: None,
        timestamp_ms: 200,
    };
    let newer_theme = ChatTheme {
        color_scheme_id: Some("New".into()),
        timestamp_ms: 500,
        ..older_theme.clone()
    };
    store.set_chat_theme(&pn, &older_theme).unwrap();
    store.set_chat_theme(&lid, &newer_theme).unwrap();

    let (merged, _) = store.merge_chat_atomic(&lid, &pn).unwrap().unwrap();
    assert_eq!(merged.title, "Ana Real");
    assert_eq!(merged.initials, "AR");
    assert_eq!(merged.last_message_preview, "edited lid");
    assert_eq!(
        store.list_scheduled_messages(Some(&pn)).unwrap().len(),
        1
    );
    assert!(
        store
            .list_scheduled_messages(Some(&lid))
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store.get_call_log("call-dm").unwrap().unwrap().chat_id,
        Some(pn.clone())
    );
    assert_eq!(
        store.get_call_log("call-dm").unwrap().unwrap().peer_id,
        UserId::new(pn.as_str())
    );
    assert_eq!(
        store.get_call_log("call-grp").unwrap().unwrap().chat_id,
        Some(group)
    );
    assert_eq!(
        store.get_call_log("call-grp").unwrap().unwrap().peer_id,
        UserId::new(pn.as_str())
    );
    assert_eq!(store.get_chat_theme(&pn).unwrap(), Some(newer_theme.clone()));
    assert!(store.get_chat_theme(&lid).unwrap().is_none());

    let receipts = store.list_message_receipts(&pn, &m("m1")).unwrap();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].user_id, UserId::new(pn.as_str()));
    assert_eq!(receipts[0].delivered_at, Some(100));
    assert_eq!(receipts[0].read_at, Some(200));
    assert_eq!(receipts[0].played_at, Some(250));

    let lid2 = ChatId::new("201@lid");
    let pn2 = ChatId::new("15550002223@s.whatsapp.net");
    store.upsert_chat(&chat(&lid2.0, 10)).unwrap();
    store.upsert_chat(&chat(&pn2.0, 10)).unwrap();
    let pn2_theme = ChatTheme {
        color_scheme_id: Some("TargetNewer".into()),
        timestamp_ms: 400,
        ..older_theme.clone()
    };
    let lid2_theme = ChatTheme {
        color_scheme_id: Some("SourceOlder".into()),
        timestamp_ms: 100,
        ..older_theme
    };
    store.set_chat_theme(&pn2, &pn2_theme).unwrap();
    store.set_chat_theme(&lid2, &lid2_theme).unwrap();
    store.merge_chat_atomic(&lid2, &pn2).unwrap().unwrap();
    assert_eq!(store.get_chat_theme(&pn2).unwrap(), Some(pn2_theme));
    assert!(store.get_chat_theme(&lid2).unwrap().is_none());
}

#[test]
fn merge_replaces_unavailable_placeholder_with_real_message_and_indexes_fts() {
    let store = store();
    let lid = ChatId::new("300@lid");
    let pn = ChatId::new("15550003333@s.whatsapp.net");
    store.upsert_chat(&chat(&lid.0, 200)).unwrap();
    store.upsert_chat(&chat(&pn.0, 100)).unwrap();

    let mut placeholder = text("u1", 100, "");
    placeholder.chat_id = pn.clone();
    placeholder.kind = MessageKind::Unavailable;
    placeholder.outgoing = false;
    store.upsert_message(&placeholder).unwrap();
    store
        .conn()
        .execute(
            "UPDATE messages SET raw_proto = X'0102' WHERE chat_id = ?1 AND id = 'u1'",
            [&pn.0],
        )
        .unwrap();

    let mut real = text("u1", 105, "recovered secret phrase");
    real.chat_id = lid.clone();
    real.outgoing = false;
    real.edited = true;
    real.kept = true;
    real.ephemeral_expiration = 60;
    real.ephemeral_start = 100;
    real.reply_to = Some(QuotedMessage {
        message_id: MessageId::new("q1"),
        sender_name: "Ana".into(),
        preview: "quoted".into(),
        thumbnail_path: None,
        remote_jid: None,
        from_me: false,
    });
    real.mentions = vec![Mention {
        token: "15550009999".into(),
        user: Some(UserId::new("15550009999@s.whatsapp.net")),
        wire: Some("15550009999@s.whatsapp.net".into()),
    }];
    real.link_preview = Some(LinkPreview {
        url: "https://example.com".into(),
        title: Some("Example".into()),
        description: None,
        canonical_url: None,
        thumbnail_path: None,
    });
    store.upsert_message(&real).unwrap();
    store
        .conn()
        .execute(
            "UPDATE messages SET raw_proto = X'0A0B', wire_sender = ?2
             WHERE chat_id = ?1 AND id = 'u1'",
            rusqlite::params![&lid.0, &lid.0],
        )
        .unwrap();

    let mut img_placeholder = text("u2", 200, "");
    img_placeholder.chat_id = pn.clone();
    img_placeholder.kind = MessageKind::Unavailable;
    img_placeholder.outgoing = false;
    store.upsert_message(&img_placeholder).unwrap();

    let mut img_real = image("u2", "recovered photo");
    img_real.chat_id = lid.clone();
    img_real.timestamp = 190;
    img_real.outgoing = false;
    if let Some(media) = img_real.kind.media_mut() {
        media.local_path = Some("/tmp/u2.jpg".into());
        media.status = MediaStatus::Ready;
    }
    store.upsert_message(&img_real).unwrap();

    let mut del_placeholder = text("u3", 210, "");
    del_placeholder.chat_id = pn.clone();
    del_placeholder.kind = MessageKind::Unavailable;
    del_placeholder.deleted = true;
    store.upsert_message(&del_placeholder).unwrap();

    let mut del_real = text("u3", 210, "do not resurrect");
    del_real.chat_id = lid.clone();
    store.upsert_message(&del_real).unwrap();

    let (merged, _) = store.merge_chat_atomic(&lid, &pn).unwrap().unwrap();
    let recovered = store.get_message(&pn, &m("u1")).unwrap().unwrap();
    assert_eq!(
        recovered.kind,
        MessageKind::Text("recovered secret phrase".into())
    );
    assert_eq!(recovered.timestamp, 100);
    assert!(recovered.edited);
    assert!(recovered.kept);
    assert_eq!(recovered.ephemeral_expiration, 60);
    assert_eq!(recovered.ephemeral_start, 100);
    assert_eq!(recovered.reply_to, real.reply_to);
    assert_eq!(recovered.mentions, real.mentions);
    assert_eq!(recovered.link_preview, real.link_preview);
    let (raw_proto, wire_sender): (Option<Vec<u8>>, Option<String>) = store
        .conn()
        .query_row(
            "SELECT raw_proto, wire_sender FROM messages WHERE chat_id = ?1 AND id = 'u1'",
            [&pn.0],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(raw_proto, Some(vec![0x0A, 0x0B]));
    assert_eq!(wire_sender.as_deref(), Some(lid.as_str()));
    let hits = store.search_messages("recovered", Some(&pn), 10).unwrap();
    assert!(hits.iter().any(|hit| hit.message_id == m("u1")));

    let recovered_img = store.get_message(&pn, &m("u2")).unwrap().unwrap();
    assert_eq!(recovered_img.timestamp, 190);
    let recovered_media = recovered_img.kind.media().unwrap();
    assert_eq!(recovered_media.local_path.as_deref(), Some(std::path::Path::new("/tmp/u2.jpg")));
    assert_eq!(recovered_media.status, MediaStatus::Ready);
    let (img_kind_json, img_status_json): (String, Option<String>) = store
        .conn()
        .query_row(
            "SELECT kind_json, media_status_json FROM messages WHERE chat_id = ?1 AND id = 'u2'",
            [&pn.0],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert!(img_kind_json.contains("\"status\":\"NotDownloaded\""));
    assert!(img_kind_json.contains("\"local_path\":null"));
    assert!(img_kind_json.contains("\"thumbnail_path\":null"));
    assert_eq!(img_status_json.as_deref(), Some("\"Ready\""));

    let stayed_deleted = store.get_message(&pn, &m("u3")).unwrap().unwrap();
    assert!(stayed_deleted.deleted);
    assert_eq!(stayed_deleted.kind, MessageKind::Text(String::new()));
    assert!(
        store
            .search_messages("resurrect", Some(&pn), 10)
            .unwrap()
            .is_empty()
    );
    assert_eq!(merged.last_message_preview, "This message was deleted");
}

#[test]
fn reconcile_unmerged_lid_chats_and_failed_merge_does_not_poison_merged_to() {
    use crate::bridge;
    use crate::whatsapp::test_support::{ChatFlags, Core};
    use std::path::PathBuf;
    use std::sync::Arc;

    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let lid = ChatId::new("400@lid");
    let pn = ChatId::new("15550004444@s.whatsapp.net");
    store.upsert_lid_pn(&lid.0, &pn.0).unwrap();
    store.upsert_chat(&chat(&lid.0, 200)).unwrap();
    store.upsert_chat(&chat(&pn.0, 100)).unwrap();
    store
        .upsert_label(&ChatLabel {
            id: "work".into(),
            name: "Work".into(),
            color: 1,
            order_index: 0,
        })
        .unwrap();
    let mut msg = text("r1", 200, "survives failed merge");
    msg.chat_id = lid.clone();
    store.upsert_message(&msg).unwrap();
    store.set_message_label(&lid, &m("r1"), "work", true).unwrap();

    store
        .conn()
        .execute_batch(
            "CREATE TRIGGER fail_label_copy BEFORE INSERT ON message_labels
             BEGIN SELECT RAISE(ABORT, 'simulated failure'); END;",
        )
        .unwrap();

    let (_app, worker) = bridge::channel(None);
    let core = Core::new(store.clone(), worker.sink(), PathBuf::from("/tmp/media-cache"));
    core.record_read_inclusive(&lid, 150);
    core.set_flags(&lid, ChatFlags::pinned(true));

    core.merge_chats(&lid, &pn);
    assert_eq!(core.resolve_merged(&lid), lid);
    assert!(core.is_read_at(&lid, 150));
    assert!(store.get_chat(&lid).unwrap().is_some());
    assert!(store.get_message(&pn, &m("r1")).unwrap().is_none());

    store
        .conn()
        .execute_batch("DROP TRIGGER fail_label_copy;")
        .unwrap();

    core.reconcile_unmerged_lid_chats();
    assert_eq!(core.resolve_merged(&lid), pn);
    assert!(core.is_read_at(&pn, 150));
    assert!(store.get_chat(&lid).unwrap().is_none());
    let moved = store.get_message(&pn, &m("r1")).unwrap().unwrap();
    assert_eq!(moved.kind, MessageKind::Text("survives failed merge".into()));
    assert_eq!(moved.label_ids, vec!["work".to_owned()]);
}

#[test]
fn orphan_lid_merge_migrates_aux_tables_contacts_status_and_group_remaps() {
    use crate::storage::{IncomingScheduledEnvelope, PendingScheduledReveal, StoredChatFlags};
    let store = store();
    let lid = ChatId::new("900@lid");
    let pn = ChatId::new("15550009999@s.whatsapp.net");
    let lid_user = UserId::new(lid.as_str());
    let pn_user = UserId::new(pn.as_str());
    let group = ChatId::new("g@g.us");
    store.upsert_chat(&chat(&pn.0, 10)).unwrap();
    store.upsert_chat(&chat(&group.0, 20)).unwrap();
    store.set_chat_favorite(&lid, true).unwrap();
    store.set_chat_label(&lid, "vip", true).unwrap();
    store.save_deferred_chat_flags(&lid, &StoredChatFlags { pinned: Some(true), ..Default::default() }).unwrap();
    store.save_incoming_scheduled_envelope(&IncomingScheduledEnvelope {
        reveal_key_id: "e1".into(), chat_id: lid.clone(), message_id: m("em1"),
        sender_id: lid_user.clone(), sender_name: "Ana".into(), wire_sender: None,
        outgoing: false, timestamp: 1, scheduled_at: 2, raw_proto: vec![7], created_at: 1, ephemeral_expiration: 0,
    }).unwrap();
    store.save_pending_scheduled_reveal(&PendingScheduledReveal {
        reveal_key_id: "r1".into(), chat_id: Some(lid.clone()), reveal_key: vec![8],
        scheduled_at: Some(2), created_at: 1,
    }).unwrap();
    store.add_pending_read_receipt(&lid, Some(lid.as_str()), &["x".into()], None, 1).unwrap();
    store.add_pending_unread_mark(&lid, 5).unwrap();
    store.upsert_community_comment(&CommentItem {
        id: m("cm1"), chat_id: lid.clone(), parent_message_id: m("p1"),
        sender_id: lid_user.clone(), sender_name: "Ana".into(), outgoing: false, timestamp: 1, text: "hi".into(), ephemeral_expiration: 0, ephemeral_start: 0,
    }).unwrap();
    store.set_contact_disappearing_default(&lid_user, 86_400, 300).unwrap();
    store.set_contact_disappearing_default(&pn_user, 3_600, 100).unwrap();
    store.upsert_contact(&ContactInfo {
        id: lid_user.clone(), name: Some("Ana LID".into()), push_name: Some("AnaP".into()),
        phone: None, about: Some("bio".into()), avatar_path: Some("/a.jpg".into()), username: Some("ana".into()),
    }).unwrap();
    store.upsert_contact(&ContactInfo {
        id: pn_user.clone(), name: None, push_name: None, phone: Some("15550009999".into()),
        about: None, avatar_path: None, username: None,
    }).unwrap();
    let mut own_status = status_item("st1", lid.as_str(), 100, StatusContent::Text { text: "s".into(), background_argb: 1, font: 0 });
    own_status.outgoing = true;
    store.upsert_status(&own_status, None).unwrap();
    store.set_status_muted(&lid_user, true).unwrap();
    store.record_status_viewer(&m("st1"), &lid_user, 100).unwrap();
    store.set_status_reaction(&m("st1"), &lid_user, "🔥", 300).unwrap();
    store.record_status_viewer(&m("st1"), &pn_user, 200).unwrap();
    store.set_status_reaction(&m("st1"), &pn_user, "👍", 150).unwrap();
    let mut gm = text("gm1", 20, "group msg");
    gm.chat_id = group.clone();
    store.upsert_message(&gm).unwrap();
    store.set_reaction_at(&group, &m("gm1"), &reaction(lid.as_str(), "🎉"), 250).unwrap();
    store.set_reaction_at(&group, &m("gm1"), &reaction(pn.as_str(), "😐"), 100).unwrap();
    store.record_message_receipt(&group, &m("gm1"), &lid_user, ReceiptState::Delivered, false, 90).unwrap();
    store.record_message_receipt(&group, &m("gm1"), &pn_user, ReceiptState::Delivered, false, 120).unwrap();

    let (refreshed, moved) = store.merge_chat_atomic(&lid, &pn).unwrap().unwrap();
    assert!(!moved && refreshed.favorite && refreshed.pinned);
    assert_eq!(refreshed.label_ids, vec!["vip".to_owned()]);
    assert_eq!(store.get_incoming_scheduled_envelope_for_chat(&pn, "e1").unwrap().unwrap().chat_id, pn);
    assert_eq!(store.get_pending_scheduled_reveal_for_chat(&pn, "r1").unwrap().unwrap().chat_id, Some(pn.clone()));
    assert_eq!(store.list_pending_read_receipts().unwrap()[0].chat_id, pn);
    assert_eq!(store.list_pending_unread_marks().unwrap(), vec![pn.clone()]);
    assert_eq!(store.list_community_comments(&pn, &m("p1")).unwrap()[0].sender_id, pn_user);
    assert_eq!(store.get_contact_disappearing_default(&pn_user).unwrap(), Some((86_400, 300)));
    assert_eq!(store.get_contact(&lid_user).unwrap(), None);
    let merged_contact = store.get_contact(&pn_user).unwrap().unwrap();
    assert_eq!(merged_contact.name.as_deref(), Some("Ana LID"));
    assert_eq!(merged_contact.phone.as_deref(), Some("15550009999"));
    assert_eq!(store.get_status(&m("st1")).unwrap().unwrap().author, pn_user);
    assert_eq!(store.list_muted_status_users().unwrap(), vec![pn_user.clone()]);
    let viewers = store.list_status_viewers(&m("st1")).unwrap();
    assert_eq!((viewers.len(), viewers[0].viewed_at, viewers[0].reaction.as_deref()), (1, Some(100), Some("🔥")));
    let g_msg = store.get_message(&group, &m("gm1")).unwrap().unwrap();
    assert_eq!(g_msg.reactions.len(), 1);
    assert_eq!((&g_msg.reactions[0].sender_id, g_msg.reactions[0].emoji.as_str()), (&pn_user, "🎉"));
    let g_rcpts = store.list_message_receipts(&group, &m("gm1")).unwrap();
    assert_eq!((g_rcpts.len(), &g_rcpts[0].user_id, g_rcpts[0].delivered_at), (1, &pn_user, Some(90)));
    assert!(store.merge_chat_atomic(&ChatId::new("ghost@lid"), &ChatId::new("none@s.whatsapp.net")).unwrap().is_none());
}

#[test]
fn remap_user_in_group_messages_preserves_newer_reaction_tombstone() {
    let store = store();
    let group = ChatId::new("g2@g.us");
    let lid = UserId::new("777@lid");
    let pn = UserId::new("15550007777@s.whatsapp.net");
    let mut gm = text("m1", 10, "hi");
    gm.chat_id = group.clone();
    store.upsert_message(&gm).unwrap();
    store.set_reaction_at(&group, &m("m1"), &reaction(lid.as_str(), ""), 300).unwrap();
    store.set_reaction_at(&group, &m("m1"), &reaction(pn.as_str(), "❤️"), 100).unwrap();
    store.remap_user_in_group_messages(&lid, &pn).unwrap();
    assert!(store.get_message(&group, &m("m1")).unwrap().unwrap().reactions.is_empty());
}
