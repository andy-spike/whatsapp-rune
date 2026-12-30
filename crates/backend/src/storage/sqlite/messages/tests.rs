use super::*;
use crate::domain::*;
use crate::storage::sqlite::test_support::*;
#[test]
fn same_second_cursor_pagination() {
    let store = store();
    let batch: Vec<_> = [("e", 7), ("c", 5), ("a", 5), ("d", 5), ("b", 5), ("0", 1)]
        .into_iter()
        .map(|(id, ts)| text(id, ts, id))
        .collect();
    store.upsert_messages(&batch).unwrap();

    let mut cursor = None;
    let mut pages = Vec::new();
    loop {
        let page = store.list_messages(&c(), cursor.as_ref(), 2).unwrap();
        let Some(first) = page.first() else { break };
        cursor = Some(first.cursor());
        pages.push(ids(&page).join(""));
    }
    assert_eq!(pages.join("|"), "be|ad|0c");
    assert!(store.list_messages(&c(), None, 0).unwrap().is_empty());
}
#[test]
fn pages_around_a_message() {
    let store = store();
    for (ts, id) in (1..).zip(["a", "b", "c", "d", "e", "f", "g"]) {
        store.upsert_message(&text(id, ts, id)).unwrap();
    }
    let around =
        |id: &str, limit| ids(&store.list_messages_around(&c(), &m(id), limit).unwrap()).join("");
    assert_eq!(around("d", 5), "bcdef");
    assert_eq!(around("d", 4), "cdef");
    assert_eq!(around("a", 4), "abcd");
    assert_eq!(around("g", 4), "defg");
    assert_eq!(around("b", 5), "abcde");
    assert_eq!(around("d", 1), "d");
    assert_eq!(around("d", 100), "abcdefg");
    assert_eq!(around("d", 0), "");
    assert_eq!(around("missing", 5), "");
}
#[test]
fn messages_round_trip() {
    let store = store();
    let mut item = image("1", "look");
    item.reply_to = Some(QuotedMessage {
        message_id: m("0"),
        sender_name: "Bo".into(),
        preview: "yo".into(),
        thumbnail_path: None,
        remote_jid: None,
        from_me: false,
    });
    item.reactions = vec![reaction("a", "👍"), reaction("b", "🎉")];
    let media = item.kind.media_mut().unwrap();
    media.local_path = Some("/m/full.jpg".into());
    media.status = MediaStatus::Ready;
    store.upsert_message(&item).unwrap();
    let saved = store.get_message(&c(), &m("1")).unwrap().unwrap();
    assert!(saved.seq > 0);
    let mut expected = item;
    expected.seq = saved.seq;
    assert_eq!(Some(expected), store.get_message(&c(), &m("1")).unwrap());
    assert_eq!(store.get_message(&c(), &m("none")).unwrap(), None);
}
#[test]
fn upserts_never_undo_deletes_edits_stars_or_downgrade_content() {
    let store = store();
    let mut original = text("1", 1, "hello");
    original.starred = true;
    store.upsert_message(&original).unwrap();
    assert!(store.update_body(&c(), &m("1"), "edited", None, 0).unwrap());
    let mut stale = text("1", 1, "hello");
    stale.starred = false;
    store.upsert_message(&stale).unwrap();
    let after = store.get_message(&c(), &m("1")).unwrap().unwrap();
    assert_eq!(after.kind, MessageKind::Text("edited".into()));
    assert!(after.edited && after.starred);

    let mut placeholder = text("1", 1, "");
    placeholder.kind = MessageKind::Unavailable;
    store.upsert_message(&placeholder).unwrap();
    let kept = store.get_message(&c(), &m("1")).unwrap().unwrap();
    assert_eq!(kept.kind, MessageKind::Text("edited".into()));

    assert!(store.mark_deleted(&c(), &m("1")).unwrap());
    store.upsert_message(&text("1", 1, "hello")).unwrap();
    assert!(store.get_message(&c(), &m("1")).unwrap().unwrap().deleted);
}
#[test]
fn placeholders_are_replaced_by_the_real_message() {
    let store = store();
    let mut placeholder = text("p", 1, "");
    placeholder.kind = MessageKind::Unavailable;
    store.upsert_message(&placeholder).unwrap();
    store.upsert_message(&text("p", 1, "arrived")).unwrap();
    let real = store.get_message(&c(), &m("p")).unwrap().unwrap();
    assert_eq!(real.kind, MessageKind::Text("arrived".into()));
    assert_eq!(store.search_messages("arrived", None, 10).unwrap().len(), 1);
}
#[test]
fn edits_and_deletes_follow_the_index() {
    let store = store();
    store.upsert_message(&text("1", 1, "apple")).unwrap();
    store.upsert_message(&image("2", "banana")).unwrap();
    store.upsert_message(&text("2", 1, "banana")).unwrap();
    store.upsert_message(&image("3", "banana")).unwrap();

    assert!(store.update_body(&c(), &m("1"), "cherry", None, 0).unwrap());
    assert!(store.update_body(&c(), &m("3"), "mango", None, 0).unwrap());
    assert!(hits(&store, "apple").is_empty());
    assert_eq!(hits(&store, "cherry"), ["1"]);
    assert_eq!(hits(&store, "mango"), ["3"]);
    let edited = store.get_message(&c(), &m("1")).unwrap().unwrap();
    assert!(edited.edited);
    assert_eq!(edited.kind, MessageKind::Text("cherry".into()));
    assert!(!store.update_body(&c(), &m("none"), "x", None, 0).unwrap());

    assert!(store.mark_deleted(&c(), &m("1")).unwrap());
    assert!(hits(&store, "cherry").is_empty());
    let tombstone = store.get_message(&c(), &m("1")).unwrap().unwrap();
    assert!(tombstone.deleted);
    store.update_body(&c(), &m("1"), "cherry", None, 0).unwrap();
    store.upsert_message(&tombstone).unwrap();
    assert!(hits(&store, "cherry").is_empty());
    assert!(!store.mark_deleted(&c(), &m("none")).unwrap());

    assert!(store.delete_message(&c(), &m("2")).unwrap().0);
    assert!(!store.delete_message(&c(), &m("2")).unwrap().0);
    assert!(hits(&store, "banana").is_empty());
    assert_eq!(count(&store, "messages_fts"), 1);
}
#[test]
fn get_messages_by_ids_and_commit_history_conversation_are_atomic_and_complete() {
    let store = store();
    let cid = c();
    store.upsert_chat(&chat("c", 1000)).unwrap();

    let mut origin = text("origin", 100, "original");
    origin.receipt = ReceiptState::Pending;
    store.upsert_message(&origin).unwrap();
    let mut reply = text("reply", 50, "quoted");
    reply.reply_to = Some(QuotedMessage {
        message_id: m("origin"),
        sender_name: "Ana".into(),
        preview: "original".into(),
        thumbnail_path: None,
        remote_jid: None,
        from_me: false,
    });
    store.upsert_message(&reply).unwrap();
    store
        .upsert_message(&text("doomed", 60, "vanishword"))
        .unwrap();
    store.upsert_message(&text("plain", 70, "plain")).unwrap();
    let mut reacted = text("reacted", 80, "with reactions");
    reacted.reactions = vec![reaction("a", "👍"), reaction("b", "🎉")];
    store.upsert_message(&reacted).unwrap();

    let found = store
        .get_messages_by_ids(&cid, &[m("origin"), m("reacted"), m("missing")])
        .unwrap();
    assert_eq!(found.len(), 2);
    assert!(found.contains_key(&m("origin")));
    assert!(!found.contains_key(&m("missing")));
    assert_eq!(
        found.get(&m("reacted")).unwrap().reactions,
        vec![reaction("a", "👍"), reaction("b", "🎉")]
    );
    assert!(store.get_messages_by_ids(&cid, &[]).unwrap().is_empty());

    let updates = vec![
        HistoryExistingUpdate {
            id: m("origin"),
            timestamp: Some(1_000),
            mark_deleted: false,
            mark_starred: true,
            receipt: Some(ReceiptState::Delivered),
        },
        HistoryExistingUpdate {
            id: m("doomed"),
            timestamp: None,
            mark_deleted: true,
            mark_starred: false,
            receipt: None,
        },
        HistoryExistingUpdate {
            id: m("plain"),
            timestamp: None,
            mark_deleted: false,
            mark_starred: true,
            receipt: None,
        },
        HistoryExistingUpdate {
            id: m("missing"),
            timestamp: Some(1),
            mark_deleted: true,
            mark_starred: true,
            receipt: Some(ReceiptState::Read),
        },
    ];
    let mut incoming = text("incoming", 90, "fresh");
    incoming.chat_id = cid.clone();
    let mut wire_msg = text("wired", 95, "wired");
    wire_msg.chat_id = cid.clone();
    let raw_bytes = vec![9u8, 8, 7];
    let changed = store
        .commit_history_conversation(
            &cid,
            &updates,
            &[incoming, wire_msg],
            &[(m("incoming"), raw_bytes.clone())],
            &[(m("wired"), "999@lid".to_owned())],
            &[],
        )
        .unwrap();
    assert_eq!(changed.len(), 3);
    assert!(changed.contains(&m("origin")));
    assert!(changed.contains(&m("doomed")));
    assert!(changed.contains(&m("plain")));
    assert!(!changed.contains(&m("missing")));

    let origin = store.get_message(&cid, &m("origin")).unwrap().unwrap();
    assert_eq!(origin.timestamp, 49);
    assert!(origin.starred);
    assert_eq!(origin.receipt, ReceiptState::Delivered);
    assert!(hits(&store, "vanishword").is_empty());
    assert!(
        store
            .get_message(&cid, &m("doomed"))
            .unwrap()
            .unwrap()
            .deleted
    );
    assert!(
        store
            .get_message(&cid, &m("plain"))
            .unwrap()
            .unwrap()
            .starred
    );
    assert_eq!(
        store.get_raw_message(&cid, &m("incoming")).unwrap(),
        Some(raw_bytes)
    );
    assert_eq!(
        store.get_wire_sender(&cid, &m("wired")).unwrap(),
        Some("999@lid".to_owned())
    );
    let incoming = store.get_message(&cid, &m("incoming")).unwrap().unwrap();
    assert_eq!(incoming.kind, MessageKind::Text("fresh".into()));
    let wired = store.get_message(&cid, &m("wired")).unwrap().unwrap();
    assert_eq!(wired.timestamp, 95);
    assert!(store.get_message(&cid, &m("missing")).unwrap().is_none());
}
#[test]
fn update_message_kind_persists_poll_votes_without_touching_media_columns() {
    let store = store();
    store.upsert_chat(&chat("c", 1)).unwrap();
    let mut item = text("p1", 1, "placeholder");
    item.kind = MessageKind::Poll {
        question: "Lunch?".into(),
        options: vec![
            crate::domain::PollOption { name: "Yes".into() },
            crate::domain::PollOption { name: "No".into() },
        ],
        selectable_count: 1,
        is_quiz: false,
        correct_option: None,
        votes: vec![],
    };
    store.upsert_message(&item).unwrap();
    let mut updated = item.kind.clone();
    assert!(updated.apply_poll_vote(crate::domain::PollVote {
        voter_id: crate::domain::UserId::new("bob"),
        voter_name: Some("Bob".into()),
        selected: vec!["Yes".into()],
        timestamp: 42,
    }));
    assert!(store.update_message_kind(&c(), &m("p1"), &updated).unwrap());
    assert!(
        !store
            .update_message_kind(&c(), &m("missing"), &updated)
            .unwrap()
    );
    let saved = store.get_message(&c(), &m("p1")).unwrap().unwrap();
    assert_eq!(saved.kind, updated);
    let MessageKind::Poll { votes, .. } = &saved.kind else {
        panic!("expected poll");
    };
    assert_eq!(votes.len(), 1);
    assert_eq!(votes[0].selected, vec!["Yes".to_owned()]);
}
#[test]
fn jump_to_date_finds_earliest_after_or_latest_before_and_skips_deleted() {
    let store = store();
    for (id, ts) in [("m1", 100), ("m2", 200), ("m3", 300)] {
        store.upsert_message(&text(id, ts, id)).unwrap();
    }
    let mut deleted = text("deleted", 250, "gone");
    deleted.deleted = true;
    store.upsert_message(&deleted).unwrap();

    assert_eq!(
        store.find_message_on_or_after(&c(), 50).unwrap(),
        Some(m("m1"))
    );
    assert_eq!(
        store.find_message_on_or_after(&c(), 100).unwrap(),
        Some(m("m1"))
    );
    assert_eq!(
        store.find_message_on_or_after(&c(), 150).unwrap(),
        Some(m("m2"))
    );
    assert_eq!(
        store.find_message_on_or_after(&c(), 250).unwrap(),
        Some(m("m3"))
    );
    assert_eq!(
        store.find_message_on_or_after(&c(), 1000).unwrap(),
        Some(m("m3"))
    );
    assert_eq!(
        store
            .find_message_on_or_after(&ChatId::new("missing"), 100)
            .unwrap(),
        None
    );
    let mut only_deleted = text("d2", 400, "gone");
    only_deleted.chat_id = ChatId::new("empty");
    only_deleted.deleted = true;
    store.upsert_message(&only_deleted).unwrap();
    assert_eq!(
        store
            .find_message_on_or_after(&ChatId::new("empty"), 100)
            .unwrap(),
        None
    );
}

#[test]
fn incoming_resends_never_move_timestamps_later_while_outgoing_confirms_and_history_repairs() {
    let store = store();
    let mut incoming = text("in", 100, "hello");
    incoming.outgoing = false;
    store.upsert_message(&incoming).unwrap();
    let mut later = text("in", 200, "hello");
    later.outgoing = false;
    store.upsert_message(&later).unwrap();
    assert_eq!(store.get_message(&c(), &m("in")).unwrap().unwrap().timestamp, 100);
    let mut earlier = text("in", 50, "hello");
    earlier.outgoing = false;
    store.upsert_message(&earlier).unwrap();
    assert_eq!(store.get_message(&c(), &m("in")).unwrap().unwrap().timestamp, 50);

    let mut outgoing = text("out", 100, "mine");
    outgoing.outgoing = true;
    store.upsert_message(&outgoing).unwrap();
    let mut confirmation = text("out", 180, "mine");
    confirmation.outgoing = true;
    store.upsert_message(&confirmation).unwrap();
    assert_eq!(store.get_message(&c(), &m("out")).unwrap().unwrap().timestamp, 180);

    let mut placeholder = text("ph", 120, "");
    placeholder.outgoing = false;
    placeholder.kind = MessageKind::Unavailable;
    store.upsert_message(&placeholder).unwrap();
    let mut resent = text("ph", 5000, "finally");
    resent.outgoing = false;
    store.upsert_message(&resent).unwrap();
    let saved = store.get_message(&c(), &m("ph")).unwrap().unwrap();
    assert_eq!(saved.timestamp, 120);
    assert_eq!(saved.kind, MessageKind::Text("finally".into()));
}


#[test]
fn live_same_second_ties_follow_insertion_order_and_resave_keeps_seq() {
    let store = store();
    let mut items = Vec::new();
    for id in ["m-c", "m-a", "m-b"] {
        let mut item = text(id, 100, id);
        item.outgoing = false;
        items.push(item);
    }
    store.upsert_messages(&items).unwrap();
    let stored = store.list_messages(&c(), None, 10).unwrap();
    assert_eq!(ids(&stored), ["m-c", "m-a", "m-b"]);
    let seqs: Vec<i64> = stored.iter().map(|m| m.seq).collect();
    assert_eq!(seqs, [1, 2, 3]);

    let mut edited = stored[0].clone();
    edited.starred = true;
    store.upsert_message(&edited).unwrap();
    let saved = store.get_message(&c(), &m("m-c")).unwrap().unwrap();
    assert_eq!(saved.seq, 1);
    assert!(saved.starred);

    assert!(store.delete_message(&c(), &m("m-b")).unwrap().0);
    let mut next = text("m-d", 100, "m-d");
    next.outgoing = false;
    store.upsert_message(&next).unwrap();
    assert_eq!(store.get_message(&c(), &m("m-d")).unwrap().unwrap().seq, 4);
}

#[test]
fn paging_same_second_ties_in_both_directions_does_not_skip_or_repeat() {
    let store = store();
    let order = ["m3", "m1", "m5", "m2", "m4"];
    for id in order {
        let mut item = text(id, 100, id);
        item.outgoing = false;
        store.upsert_message(&item).unwrap();
    }
    let mut cursor = None;
    let mut pages = Vec::new();
    loop {
        let page = store.list_messages(&c(), cursor.as_ref(), 2).unwrap();
        let Some(first) = page.first() else { break };
        cursor = Some(first.cursor());
        pages.push(ids(&page).join(","));
    }
    assert_eq!(pages, ["m2,m4", "m1,m5", "m3"]);
    let mut seen: Vec<String> = pages
        .iter()
        .flat_map(|page| page.split(',').map(str::to_owned))
        .collect();
    seen.sort();
    let mut expected: Vec<String> = order.iter().map(|id| (*id).to_owned()).collect();
    expected.sort();
    assert_eq!(seen, expected);

    let around = ids(&store.list_messages_around(&c(), &m("m5"), 3).unwrap()).join(",");
    assert_eq!(around, "m1,m5,m2");
    let edge = ids(&store.list_messages_around(&c(), &m("m3"), 3).unwrap()).join(",");
    assert_eq!(edge, "m3,m1,m5");
}


#[test]
fn ordered_views_tie_break_by_seq_before_id() {
    let store = store();
    let order = ["z", "a", "m"];
    let mut items = Vec::new();
    for id in order {
        let mut item = text(id, 100, id);
        item.outgoing = false;
        item.starred = true;
        item.kind = MessageKind::Image {
            media: MediaMeta::default(),
            caption: Some(id.into()),
        };
        items.push(item);
    }
    store.upsert_messages(&items).unwrap();
    for id in order {
        assert!(store.set_message_label(&c(), &m(id), "work", true).unwrap());
    }
    assert_eq!(ids(&store.list_messages(&c(), None, 10).unwrap()), order);
    let descending = ["m", "a", "z"];
    assert_eq!(
        ids(&store.list_starred_messages(None, 10).unwrap()),
        descending
    );
    assert_eq!(
        ids(&store.list_labeled_messages("work", 10).unwrap()),
        descending
    );
    assert_eq!(
        ids(&store.list_chat_gallery(&c(), 10).unwrap()),
        descending
    );
    assert_eq!(
        ids(
            &store
                .search_messages_filtered("", None, Some(SearchMediaFilter::Photos), 10)
                .unwrap()
                .into_iter()
                .map(|hit| store.get_message(&c(), &hit.message_id).unwrap().unwrap())
                .collect::<Vec<_>>()
        ),
        descending
    );
    let newest = store
        .list_global_media(MediaViewFilter::All, MediaViewSort::Newest, None, 2)
        .unwrap();
    assert_eq!(ids(&newest.messages), ["m", "a"]);
    let cursor = MediaViewCursor::for_message(newest.messages.last().unwrap(), MediaViewSort::Newest);
    let next = store
        .list_global_media(MediaViewFilter::All, MediaViewSort::Newest, Some(&cursor), 2)
        .unwrap();
    assert_eq!(ids(&next.messages), ["z"]);
    let oldest = store
        .list_global_media(MediaViewFilter::All, MediaViewSort::Oldest, None, 10)
        .unwrap();
    assert_eq!(ids(&oldest.messages), order);
    let mut exported = Vec::new();
    store
        .stream_export_messages(&c(), 500, &mut |message| {
            exported.push(message.id.0);
            Ok(true)
        })
        .unwrap();
    assert_eq!(exported, ["z", "a", "m"]);
}

#[test]
fn merge_upsert_preserves_downloading_ready_media_and_outgoing_timestamp() {
    let store = store();
    let mut dl = image("dl", "pic");
    store.upsert_message(&dl).unwrap();
    assert!(
        store
            .update_media(&c(), &m("dl"), &MediaStatus::Downloading(0.5), None, None)
            .unwrap()
    );
    dl.kind.media_mut().unwrap().status = MediaStatus::NotDownloaded;
    store.upsert_message(&dl).unwrap();
    assert_eq!(
        store
            .get_message(&c(), &m("dl"))
            .unwrap()
            .unwrap()
            .kind
            .media()
            .unwrap()
            .status,
        MediaStatus::Downloading(0.5)
    );

    let mut ready = image("ready", "pic");
    ready.kind.media_mut().unwrap().local_path = Some("/m/r.jpg".into());
    ready.kind.media_mut().unwrap().status = MediaStatus::Ready;
    store.upsert_message(&ready).unwrap();
    let mut unavailable = text("ready", 1, "");
    unavailable.kind = MessageKind::Unavailable;
    store.upsert_message(&unavailable).unwrap();
    let loaded = store.get_message(&c(), &m("ready")).unwrap().unwrap();
    assert_eq!(loaded.kind.media().unwrap().status, MediaStatus::Ready);

    let mut out = text("out", 500, "sent");
    out.outgoing = true;
    store.upsert_message(&out).unwrap();
    let mut zero_ts = text("out", 0, "sent");
    zero_ts.outgoing = true;
    store.upsert_message(&zero_ts).unwrap();
    assert_eq!(
        store.get_message(&c(), &m("out")).unwrap().unwrap().timestamp,
        500
    );
}

#[test]
fn out_of_order_edits_and_reactions_respect_timestamps_and_tombstones() {
    let store = store();
    store.upsert_message(&text("e1", 10, "orig")).unwrap();
    assert!(store.update_body(&c(), &m("e1"), "second", None, 200).unwrap());
    assert!(!store.update_body(&c(), &m("e1"), "first", None, 150).unwrap());
    assert_eq!(
        store.get_message(&c(), &m("e1")).unwrap().unwrap().kind,
        MessageKind::Text("second".into())
    );
    assert_eq!(store.get_message_edited_at(&c(), &m("e1")).unwrap(), Some(200));

    assert!(store.set_reaction_at(&c(), &m("e1"), &reaction("u1", "🔥"), 200).unwrap());
    assert!(!store.set_reaction_at(&c(), &m("e1"), &reaction("u1", "👍"), 150).unwrap());
    let reactions = store.get_message(&c(), &m("e1")).unwrap().unwrap().reactions;
    assert_eq!(reactions, vec![reaction("u1", "🔥")]);

    assert!(store.set_reaction_at(&c(), &m("e1"), &reaction("u2", ""), 200).unwrap());
    assert!(!store.set_reaction_at(&c(), &m("e1"), &reaction("u2", "❤️"), 150).unwrap());
    assert_eq!(
        store.get_message(&c(), &m("e1")).unwrap().unwrap().reactions,
        vec![reaction("u1", "🔥")]
    );
    assert!(store.set_reaction_at(&c(), &m("e1"), &reaction("u2", "🎉"), 250).unwrap());
    assert_eq!(
        store.get_message(&c(), &m("e1")).unwrap().unwrap().reactions.len(),
        2
    );
}

#[test]
fn delete_message_queues_unreferenced_media_and_sticker_sounds() {
    let store = store();
    let mut shared = image("shared1", "s");
    shared.kind.media_mut().unwrap().local_path = Some("/m/shared.jpg".into());
    let mut shared2 = image("shared2", "s2");
    shared2.kind.media_mut().unwrap().local_path = Some("/m/shared.jpg".into());
    let mut sticker = message(
        "stk",
        2,
        MessageKind::Sticker {
            media: MediaMeta {
                local_path: Some("/m/stk.webp".into()),
                thumbnail_path: Some("/m/stk.thumb.jpg".into()),
                status: MediaStatus::Ready,
                ..Default::default()
            },
            sound: Some(StickerSound {
                mime_type: "audio/ogg".into(),
                duration_secs: None,
            }),
        },
    );
    sticker.link_preview = Some(LinkPreview {
        url: "https://example.com".into(),
        title: None,
        description: None,
        canonical_url: None,
        thumbnail_path: Some("/m/stk.link.jpg".into()),
    });
    store.upsert_messages(&[shared, shared2, sticker]).unwrap();

    assert!(store.delete_message(&c(), &m("shared1")).unwrap().0);
    assert!(store.pending_file_deletes().unwrap().is_empty());

    assert!(store.delete_message(&c(), &m("stk")).unwrap().0);
    let queued: Vec<String> = store
        .pending_file_deletes()
        .unwrap()
        .into_iter()
        .map(|p| p.path.to_string_lossy().into_owned())
        .collect();
    assert!(queued.contains(&"/m/stk.webp".to_owned()));
    assert!(queued.contains(&"/m/stk.sound.ogg".to_owned()));
    assert!(queued.contains(&"/m/stk.thumb.jpg".to_owned()));
    assert!(queued.contains(&"/m/stk.link.jpg".to_owned()));
}

#[test]
fn commit_history_with_secrets_scrub_deleted_and_ephemeral_hydration() {
    let store = store();
    store.set_test_now(100);
    let cid = c();
    store.upsert_chat(&chat("c", 100)).unwrap();
    let mut hist = text("h1", 50, "secret msg");
    hist.ephemeral_expiration = 3600;
    hist.ephemeral_start = 40;
    let secret = vec![0xABu8; 32];
    store
        .commit_history_conversation(
            &cid,
            &[],
            &[hist],
            &[(m("h1"), vec![1, 2, 3])],
            &[],
            &[(m("h1"), secret.clone())],
        )
        .unwrap();
    assert_eq!(store.get_message_secret(&cid, &m("h1")).unwrap(), Some(secret));
    let listed = store.list_messages(&cid, None, 10).unwrap();
    assert_eq!(listed[0].ephemeral_start, 40);
    let around = store.list_messages_around(&cid, &m("h1"), 5).unwrap();
    assert_eq!(around[0].ephemeral_start, 40);

    let mut d1 = image("d1", "delete me one");
    d1.kind.media_mut().unwrap().local_path = Some("/m/d1.jpg".into());
    d1.kind.media_mut().unwrap().thumbnail_path = Some("/m/d1.thumb.jpg".into());
    d1.deleted = true;
    d1.link_preview = Some(LinkPreview {
        url: "https://example.com".into(),
        title: None,
        description: None,
        canonical_url: None,
        thumbnail_path: Some("/m/d1.link.jpg".into()),
    });
    let mut d2 = text("d2", 60, "delete me two");
    d2.deleted = true;
    store.upsert_messages(&[d1, d2]).unwrap();
    store.set_raw_message(&cid, &m("d1"), b"raw1").unwrap();
    store.set_raw_message(&cid, &m("d2"), b"raw2").unwrap();

    assert!(!store.scrub_deleted_message(&cid, &m("h1")).unwrap().0);
    assert!(store.scrub_deleted_message(&cid, &m("d1")).unwrap().0);
    let scrubbed = store.get_message(&cid, &m("d1")).unwrap().unwrap();
    assert_eq!(scrubbed.kind, MessageKind::Text(String::new()));
    assert!(scrubbed.link_preview.is_none());
    assert!(store.get_raw_message(&cid, &m("d1")).unwrap().is_none());
    let queued: Vec<_> = store
        .pending_file_deletes()
        .unwrap()
        .into_iter()
        .map(|p| p.path.to_string_lossy().into_owned())
        .collect();
    for expected in ["/m/d1.jpg", "/m/d1.thumb.jpg", "/m/d1.link.jpg"] {
        assert!(queued.contains(&expected.to_owned()));
    }
    assert_eq!(store.scrub_all_deleted_messages().unwrap(), 1);
    assert_eq!(store.scrub_all_deleted_messages().unwrap(), 0);
    assert_eq!(
        store.get_message(&cid, &m("d2")).unwrap().unwrap().kind,
        MessageKind::Text(String::new())
    );
    assert!(store.get_raw_message(&cid, &m("d2")).unwrap().is_none());
}

#[test]
fn restore_message_body_rolls_back_edited_flag_timestamp_and_fts() {
    let store = store();
    store.upsert_chat(&chat("c", 10)).unwrap();
    store.upsert_message(&text("m1", 10, "original body")).unwrap();
    assert!(store.update_body(&c(), &m("m1"), "bad edit", None, 500).unwrap());
    assert_eq!(hits(&store, "original"), Vec::<String>::new());
    assert_eq!(hits(&store, "bad"), vec!["m1"]);
    assert_eq!(store.get_message_edited_at(&c(), &m("m1")).unwrap(), Some(500));

    assert!(
        store
            .restore_message_body(&c(), &m("m1"), "original body", false, 0)
            .unwrap()
    );
    let restored = store.get_message(&c(), &m("m1")).unwrap().unwrap();
    assert_eq!(restored.kind, MessageKind::Text("original body".into()));
    assert!(!restored.edited);
    assert_eq!(store.get_message_edited_at(&c(), &m("m1")).unwrap(), Some(0));
    assert_eq!(hits(&store, "original"), vec!["m1"]);
    assert!(hits(&store, "bad").is_empty());

    assert!(
        store
            .restore_message_body(&c(), &m("m1"), "previous edit", true, 250)
            .unwrap()
    );
    let restored_edit = store.get_message(&c(), &m("m1")).unwrap().unwrap();
    assert_eq!(restored_edit.kind, MessageKind::Text("previous edit".into()));
    assert!(restored_edit.edited);
    assert_eq!(store.get_message_edited_at(&c(), &m("m1")).unwrap(), Some(250));
    assert_eq!(hits(&store, "previous"), vec!["m1"]);
    assert!(!store.restore_message_body(&c(), &m("missing"), "x", false, 0).unwrap());
}
