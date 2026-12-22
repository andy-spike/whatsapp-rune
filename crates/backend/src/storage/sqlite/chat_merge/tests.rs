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

    assert!(store.delete_chat(&pn).unwrap());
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
