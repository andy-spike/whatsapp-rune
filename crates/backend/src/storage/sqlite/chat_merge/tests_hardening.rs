use crate::domain::*;
use crate::storage::StoredChatFlags;
use crate::storage::sqlite::test_support::*;

#[test]
fn list_unmerged_lid_pairs_skips_merged_and_detects_group_and_chat_refs() {
    let store = store();
    let merged_lid = "100@lid";
    let merged_pn = "15550000100@s.whatsapp.net";
    let chat_lid = "200@lid";
    let chat_pn = "15550000200@s.whatsapp.net";
    let sender_lid = "300@lid";
    let sender_pn = "15550000300@s.whatsapp.net";
    let react_lid = "400@lid";
    let react_pn = "15550000400@s.whatsapp.net";
    let rcpt_lid = "500@lid";
    let rcpt_pn = "15550000500@s.whatsapp.net";
    for (lid, pn) in [
        (merged_lid, merged_pn),
        (chat_lid, chat_pn),
        (sender_lid, sender_pn),
        (react_lid, react_pn),
        (rcpt_lid, rcpt_pn),
    ] {
        store.upsert_lid_pn(lid, pn).unwrap();
    }
    store.upsert_chat(&chat(merged_pn, 10)).unwrap();
    store.upsert_chat(&chat(chat_lid, 10)).unwrap();
    let group = ChatId::new("g@g.us");
    store.upsert_chat(&chat(&group.0, 20)).unwrap();
    let mut gm1 = text("gm1", 20, "from lid");
    gm1.chat_id = group.clone();
    gm1.sender_id = UserId::new(sender_lid);
    gm1.outgoing = false;
    let mut gm2 = text("gm2", 21, "target");
    gm2.chat_id = group.clone();
    gm2.sender_id = UserId::new(merged_pn);
    gm2.outgoing = false;
    store.upsert_messages(&[gm1, gm2]).unwrap();
    store
        .set_reaction(&group, &m("gm2"), &reaction(react_lid, "👍"))
        .unwrap();
    store
        .record_message_receipt(
            &group,
            &m("gm2"),
            &UserId::new(rcpt_lid),
            ReceiptState::Read,
            false,
            25,
        )
        .unwrap();
    let pairs = store.list_unmerged_lid_pairs().unwrap();
    assert_eq!(
        pairs,
        vec![
            (chat_lid.to_owned(), chat_pn.to_owned()),
            (sender_lid.to_owned(), sender_pn.to_owned()),
            (react_lid.to_owned(), react_pn.to_owned()),
            (rcpt_lid.to_owned(), rcpt_pn.to_owned()),
        ]
    );
}

#[test]
fn merge_preserves_edited_at_reaction_timestamps_tombstones_deferred_flags_and_group_sender() {
    let store = store();
    let lid = ChatId::new("600@lid");
    let pn = ChatId::new("15550000600@s.whatsapp.net");
    let lid_user = UserId::new(lid.as_str());
    let pn_user = UserId::new(pn.as_str());
    store.upsert_chat(&chat(&lid.0, 20)).unwrap();
    store.upsert_chat(&chat(&pn.0, 10)).unwrap();
    store
        .save_deferred_chat_flags(
            &lid,
            &StoredChatFlags {
                archived: Some(true),
                favorite: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
    store
        .save_deferred_chat_flags(
            &pn,
            &StoredChatFlags {
                pinned: Some(true),
                ..Default::default()
            },
        )
        .unwrap();

    let mut moved = text("mv1", 100, "initial");
    moved.chat_id = lid.clone();
    moved.outgoing = false;
    moved.sender_id = lid_user.clone();
    store.upsert_message(&moved).unwrap();
    assert!(store.update_body_at(&lid, &m("mv1"), "edited-mv", 555).unwrap());
    assert!(
        store
            .set_reaction_at(&lid, &m("mv1"), &reaction(lid.as_str(), ""), 600)
            .unwrap()
    );

    let mut dup_pn = text("dup1", 110, "orig-pn");
    dup_pn.chat_id = pn.clone();
    dup_pn.outgoing = false;
    dup_pn.sender_id = pn_user.clone();
    let mut dup_lid = text("dup1", 110, "orig-lid");
    dup_lid.chat_id = lid.clone();
    dup_lid.outgoing = false;
    dup_lid.sender_id = lid_user.clone();
    store.upsert_messages(&[dup_pn, dup_lid]).unwrap();
    assert!(store.update_body_at(&pn, &m("dup1"), "old-edit", 200).unwrap());
    assert!(store.update_body_at(&lid, &m("dup1"), "new-edit", 700).unwrap());
    assert!(
        store
            .set_reaction_at(&pn, &m("dup1"), &reaction(pn.as_str(), "❤️"), 100)
            .unwrap()
    );
    assert!(
        store
            .set_reaction_at(&lid, &m("dup1"), &reaction(lid.as_str(), ""), 400)
            .unwrap()
    );

    let group = ChatId::new("g-sender@g.us");
    store.upsert_chat(&chat(&group.0, 30)).unwrap();
    let mut gm = text("gm1", 30, "group hello");
    gm.chat_id = group.clone();
    gm.sender_id = lid_user.clone();
    gm.outgoing = false;
    store.upsert_message(&gm).unwrap();

    let (merged, was_moved) = store.merge_chat_atomic(&lid, &pn).unwrap().unwrap();
    assert!(was_moved);
    assert!(merged.pinned && merged.archived && merged.favorite);
    assert!(store.list_favorite_chat_ids().unwrap().contains(&pn));
    assert_eq!(store.get_deferred_chat_flags(&lid).unwrap(), None);
    assert_eq!(store.get_deferred_chat_flags(&pn).unwrap(), None);
    assert_eq!(store.get_message_edited_at(&pn, &m("mv1")).unwrap(), Some(555));
    assert_eq!(store.get_message_edited_at(&pn, &m("dup1")).unwrap(), Some(700));
    assert_eq!(
        store.get_message(&pn, &m("dup1")).unwrap().unwrap().kind,
        MessageKind::Text("new-edit".into())
    );
    assert!(
        store
            .get_message(&pn, &m("dup1"))
            .unwrap()
            .unwrap()
            .reactions
            .is_empty()
    );
    let mv_tombstone: (String, i64) = store
        .conn()
        .query_row(
            "SELECT emoji, timestamp FROM message_reactions WHERE chat_id = ?1 AND message_id = 'mv1' AND sender_id = ?1",
            [&pn.0],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(mv_tombstone, (String::new(), 600));
    let dup_tombstone: (String, i64) = store
        .conn()
        .query_row(
            "SELECT emoji, timestamp FROM message_reactions WHERE chat_id = ?1 AND message_id = 'dup1' AND sender_id = ?1",
            [&pn.0],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(dup_tombstone, (String::new(), 400));
    assert_eq!(
        store.get_message(&group, &m("gm1")).unwrap().unwrap().sender_id,
        pn_user
    );
}

#[test]
fn merge_migrates_orphaned_lid_messages_remaps_dm_sender_and_detects_call_peer() {
    let store = store();
    let lid = ChatId::new("888@lid");
    let pn = ChatId::new("15550008888@s.whatsapp.net");
    let lid_user = UserId::new(lid.as_str());
    let pn_user = UserId::new(pn.as_str());
    let call_lid = "889@lid";
    let call_pn = "15550008889@s.whatsapp.net";
    store.upsert_lid_pn(call_lid, call_pn).unwrap();
    let mut call = call_record("peer-call", call_lid, 50);
    call.chat_id = None;
    store.upsert_call_log(&call).unwrap();
    assert_eq!(
        store.list_unmerged_lid_pairs().unwrap(),
        vec![(call_lid.to_owned(), call_pn.to_owned())]
    );

    store.upsert_chat(&chat(&pn.0, 10)).unwrap();
    store
        .upsert_label(&ChatLabel {
            id: "vip".into(),
            name: "VIP".into(),
            color: 1,
            order_index: 0,
        })
        .unwrap();
    let mut orphan = text("orph1", 99, "orphan lid message");
    orphan.chat_id = lid.clone();
    orphan.outgoing = false;
    orphan.sender_id = lid_user.clone();
    store.upsert_message(&orphan).unwrap();
    store.set_raw_message(&lid, &m("orph1"), b"raw-orph").unwrap();
    store.set_wire_sender(&lid, &m("orph1"), lid.as_str()).unwrap();
    store.set_media_sha256(&lid, &m("orph1"), &[0x44; 32]).unwrap();
    store.update_body_at(&lid, &m("orph1"), "orphan lid edited", 321).unwrap();
    store.set_message_label(&lid, &m("orph1"), "vip", true).unwrap();
    store
        .set_reaction_at(&lid, &m("orph1"), &reaction(lid.as_str(), "🔥"), 350)
        .unwrap();
    store
        .record_message_receipt(&lid, &m("orph1"), &lid_user, ReceiptState::Read, false, 360)
        .unwrap();

    let mut dm_msg = text("dm1", 25, "sender lid in dm");
    dm_msg.chat_id = pn.clone();
    dm_msg.outgoing = false;
    dm_msg.sender_id = lid_user.clone();
    store.upsert_message(&dm_msg).unwrap();

    let (merged, moved) = store.merge_chat_atomic(&lid, &pn).unwrap().unwrap();
    assert!(moved);
    assert_eq!(merged.last_message_preview, "orphan lid edited");
    let moved_msg = store.get_message(&pn, &m("orph1")).unwrap().unwrap();
    assert_eq!(moved_msg.sender_id, pn_user);
    assert_eq!(moved_msg.label_ids, vec!["vip".to_owned()]);
    assert_eq!(store.get_message_edited_at(&pn, &m("orph1")).unwrap(), Some(321));
    assert_eq!(store.get_raw_message(&pn, &m("orph1")).unwrap(), Some(b"raw-orph".to_vec()));
    assert_eq!(store.get_wire_sender(&pn, &m("orph1")).unwrap().as_deref(), Some(lid.as_str()));
    assert_eq!(moved_msg.reactions[0].sender_id, pn_user);
    assert_eq!(store.list_message_receipts(&pn, &m("orph1")).unwrap()[0].user_id, pn_user);
    assert_eq!(
        store.get_message(&pn, &m("dm1")).unwrap().unwrap().sender_id,
        pn_user
    );
    let left_fts: i64 = store
        .conn()
        .query_row("SELECT COUNT(*) FROM messages_fts WHERE chat_id = ?1", [&lid.0], |r| r.get(0))
        .unwrap();
    assert_eq!(left_fts, 0);
    assert!(store.get_message(&lid, &m("orph1")).unwrap().is_none());
}
