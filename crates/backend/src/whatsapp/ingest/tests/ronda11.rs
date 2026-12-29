use crate::bridge::{self, AppBridge, BackendEvent};
use crate::domain::*;
use crate::media::test_dir::TestDir;
use crate::storage::{ChatStore, SqliteChatStore};
use crate::whatsapp::core::Core;
use crate::whatsapp::test_support::*;
use crate::whatsapp::{actions, ingest, jid};
use std::sync::Arc;
use whatsapp_rust::Timestamp;
use whatsapp_rust::types::events::{BatchOrigin, Event, InboundMessage, MessageBatch};
use whatsapp_rust::types::message::{EditAttribute, MessageInfo, MessageSource};

fn sqlite_core() -> (TestDir, Arc<SqliteChatStore>, Arc<Core>, AppBridge) {
    let dir = TestDir::new();
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, worker) = bridge::channel(None);
    let core = Arc::new(Core::new(
        store.clone(),
        worker.sink(),
        dir.path().join("cache"),
    ));
    core.set_own(jid::parse("15559999999@s.whatsapp.net").as_ref(), None);
    (dir, store, core, app)
}

fn drain(app: &AppBridge) -> Vec<BackendEvent> {
    let mut out = Vec::new();
    app.drain_events(&mut out);
    out
}

#[allow(clippy::too_many_arguments)]
fn inbound(
    id: &str,
    chat: &str,
    sender: &str,
    from_me: bool,
    ts: i64,
    edit_attr: EditAttribute,
    push_name: &str,
    comment_target: Option<&str>,
    message: wa::Message,
) -> InboundMessage {
    let source = MessageSource {
        chat: jid::parse(chat).unwrap(),
        sender: jid::parse(sender).unwrap(),
        is_from_me: from_me,
        is_group: chat.ends_with("@g.us"),
        ..Default::default()
    };
    let info = MessageInfo {
        id: id.into(),
        source,
        push_name: push_name.into(),
        timestamp: Timestamp::from_secs(ts).unwrap(),
        edit: edit_attr,
        ..Default::default()
    };
    let builder = InboundMessage::builder()
        .info(Arc::new(info))
        .message(Arc::new(message));
    if let Some(parent_id) = comment_target {
        let mut parent_key = wa::MessageKey::default();
        parent_key.id = Some(parent_id.into());
        builder.comment_target(Box::new(parent_key)).build()
    } else {
        builder.build()
    }
}

fn live_loc(lat: f64, lon: f64) -> wa::Message {
    let mut live = wa::message::LiveLocationMessage::default();
    live.degrees_latitude = Some(lat);
    live.degrees_longitude = Some(lon);
    let mut msg = wa::Message::default();
    msg.live_location_message = MessageField::some(live);
    msg
}

fn live_loc_update(target: &str, lat: f64, lon: f64) -> wa::Message {
    let mut protocol = wa::message::ProtocolMessage::default();
    protocol.r#type = Some(wa::message::protocol_message::Type::MessageEdit);
    let mut key = wa::MessageKey::default();
    key.id = Some(target.into());
    protocol.key = MessageField::some(key);
    protocol.edited_message = MessageField::some(live_loc(lat, lon));
    let mut msg = wa::Message::default();
    msg.protocol_message = MessageField::some(protocol);
    msg
}

fn loc_msg(lat: f64, lon: f64) -> wa::Message {
    let mut loc = wa::message::LocationMessage::default();
    loc.degrees_latitude = Some(lat);
    loc.degrees_longitude = Some(lon);
    let mut msg = wa::Message::default();
    msg.location_message = MessageField::some(loc);
    msg
}

fn quote_reply(
    text: &str,
    stanza_id: &str,
    participant: Option<&str>,
    remote_jid: Option<&str>,
    quoted_text: &str,
) -> wa::Message {
    let mut ctx = wa::ContextInfo::default();
    ctx.stanza_id = Some(stanza_id.into());
    ctx.participant = participant.map(str::to_owned);
    ctx.remote_jid = remote_jid.map(str::to_owned);
    ctx.quoted_message = MessageField::some(wa::Message::text(quoted_text));
    wa::Message::text_with_context(text, ctx)
}

#[test]
fn c1_history_final_live_location_ignores_invalid_coords() {
    let (_dir, store, core, _app) = sqlite_core();
    let chat = ChatId::new(ANA);
    for (idx, (lat, lon)) in [
        (f64::NAN, 10.0),
        (10.0, f64::INFINITY),
        (95.0, 0.0),
        (0.0, -185.0),
    ]
    .into_iter()
    .enumerate()
    {
        let id = format!("H-LIVE-{idx}");
        let mut key = wa::MessageKey::default();
        key.id = Some(id.clone());
        key.from_me = Some(false);
        key.remote_jid = Some(ANA.into());
        let mut final_live = wa::message::LiveLocationMessage::default();
        final_live.degrees_latitude = Some(lat);
        final_live.degrees_longitude = Some(lon);
        let mut info = wa::WebMessageInfo::default();
        info.key = MessageField::some(key);
        info.message_timestamp = Some(1_700_000_000 + idx as u64);
        info.message = MessageField::some(live_loc(4.711, -74.0721));
        info.final_live_location = MessageField::some(final_live);
        let mut outer = wa::HistorySyncMsg::default();
        outer.message = MessageField::some(info);
        let mut conv = wa::Conversation::default();
        conv.id = ANA.into();
        conv.messages = vec![outer];
        let mut sync = wa::HistorySync::default();
        sync.conversations = vec![conv];
        ingest::history(&core, &sync);

        let stored = store.get_message(&chat, &MessageId::new(id)).unwrap().unwrap();
        assert!(matches!(
            stored.kind,
            MessageKind::Location {
                latitude,
                longitude,
                live: true,
                live_ended: true,
                ..
            } if latitude == 4.711 && longitude == -74.0721
        ));
    }
}

#[test]
fn c1_live_ingest_nan_location_commits_unsupported_and_expires_cleanly() {
    let (_dir, store, core, _app) = sqlite_core();
    let chat = ChatId::new(ANA);
    let ts = crate::whatsapp::core::now();
    let bad_in = inbound(
        "LOC-NAN",
        ANA,
        ANA,
        false,
        ts,
        EditAttribute::Empty,
        "Ana",
        None,
        loc_msg(f64::NAN, -74.0),
    );
    ingest::message(&core, &bad_in, true);
    let stored = store
        .get_message(&chat, &MessageId::new("LOC-NAN"))
        .unwrap()
        .unwrap();
    assert_eq!(stored.kind, MessageKind::Unsupported);

    let good_live = inbound(
        "LIVE-OK",
        ANA,
        ANA,
        false,
        ts,
        EditAttribute::Empty,
        "Ana",
        None,
        live_loc(4.711, -74.0721),
    );
    ingest::message(&core, &good_live, true);
    let bad_upd = inbound(
        "LIVE-UPD-NAN",
        ANA,
        ANA,
        false,
        ts + 5,
        EditAttribute::Empty,
        "Ana",
        None,
        live_loc_update("LIVE-OK", f64::NAN, 10.0),
    );
    ingest::message(&core, &bad_upd, true);
    let after_upd = store
        .get_message(&chat, &MessageId::new("LIVE-OK"))
        .unwrap()
        .unwrap();
    assert!(matches!(
        after_upd.kind,
        MessageKind::Location {
            latitude,
            longitude,
            live: true,
            ..
        } if latitude == 4.711 && longitude == -74.0721
    ));

    let list = store.list_messages(&chat, None, 10).unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(actions::expire_messages(&core), 0);
}

#[test]
fn m1_community_comment_revoke_auth_window_admin_and_tombstone() {
    let (_dir, store, core, app) = sqlite_core();
    let chat = ChatId::new(GROUP);
    let parent = MessageId::new("POST-1");
    let base_ts = 1_700_000_000;

    let post = inbound(
        "POST-1",
        GROUP,
        ANA,
        false,
        base_ts,
        EditAttribute::Empty,
        "Ana",
        None,
        wa::Message::text("Announcement"),
    );
    ingest::message(&core, &post, true);

    let c1 = inbound(
        "C-1",
        GROUP,
        BOB,
        false,
        base_ts + 10,
        EditAttribute::Empty,
        "Bob",
        Some("POST-1"),
        wa::Message::text("First comment"),
    );
    ingest::message(&core, &c1, true);
    let c2 = inbound(
        "C-2",
        GROUP,
        BOB,
        false,
        base_ts + 20,
        EditAttribute::Empty,
        "Bob",
        Some("POST-1"),
        wa::Message::text("Second comment"),
    );
    ingest::message(&core, &c2, true);
    drain(&app);

    let unauth = inbound(
        "REV-UNAUTH",
        GROUP,
        ANA,
        false,
        base_ts + 30,
        EditAttribute::SenderRevoke,
        "Ana",
        None,
        revoke("C-1"),
    );
    ingest::message(&core, &unauth, true);
    assert!(store.get_community_comment(&chat, &MessageId::new("C-1")).unwrap().is_some());
    assert!(!store.is_message_deleted_tombstone(&chat, &MessageId::new("C-1")).unwrap());

    let late = inbound(
        "REV-LATE",
        GROUP,
        BOB,
        false,
        base_ts + 10 + 259_201,
        EditAttribute::SenderRevoke,
        "Bob",
        None,
        revoke("C-1"),
    );
    ingest::message(&core, &late, true);
    assert!(store.get_community_comment(&chat, &MessageId::new("C-1")).unwrap().is_some());
    assert!(!store.is_message_deleted_tombstone(&chat, &MessageId::new("C-1")).unwrap());

    let author_rev = inbound(
        "REV-OK",
        GROUP,
        BOB,
        false,
        base_ts + 60,
        EditAttribute::SenderRevoke,
        "Bob",
        None,
        revoke("C-1"),
    );
    ingest::message(&core, &author_rev, true);
    assert!(store.get_community_comment(&chat, &MessageId::new("C-1")).unwrap().is_none());
    assert!(store.is_message_deleted_tombstone(&chat, &MessageId::new("C-1")).unwrap());
    let events = drain(&app);
    assert!(events.iter().any(|ev| matches!(
        ev,
        BackendEvent::MessageCommentsLoaded {
            chat: ev_chat,
            parent_message_id,
            comments,
        } if ev_chat == &chat
            && parent_message_id == &parent
            && comments.len() == 1
            && comments[0].id == MessageId::new("C-2")
    )));
    assert!(events.iter().any(|ev| matches!(
        ev,
        BackendEvent::CommentCountsUpdated { chat: ev_chat, counts }
            if ev_chat == &chat && counts == &vec![(parent.clone(), 1)]
    )));

    ingest::message(&core, &c1, true);
    assert!(store.get_community_comment(&chat, &MessageId::new("C-1")).unwrap().is_none());

    let admin_rev = inbound(
        "REV-ADMIN",
        GROUP,
        ANA,
        false,
        base_ts + 500_000,
        EditAttribute::AdminRevoke,
        "Ana",
        None,
        revoke("C-2"),
    );
    let batch = Event::Messages(
        MessageBatch::builder()
            .messages(Arc::from(vec![admin_rev]))
            .origin(BatchOrigin::Live)
            .build(),
    );
    ingest::handle(&core, &batch);
    assert!(store.get_community_comment(&chat, &MessageId::new("C-2")).unwrap().is_none());
    assert!(store.is_message_deleted_tombstone(&chat, &MessageId::new("C-2")).unwrap());
    let events = drain(&app);
    assert!(events.iter().any(|ev| matches!(
        ev,
        BackendEvent::MessageCommentsLoaded {
            chat: ev_chat,
            parent_message_id,
            comments,
        } if ev_chat == &chat && parent_message_id == &parent && comments.is_empty()
    )));
    assert!(events.iter().any(|ev| matches!(
        ev,
        BackendEvent::CommentCountsUpdated { chat: ev_chat, counts }
            if ev_chat == &chat && counts.is_empty()
    )));
}

#[test]
fn m1_out_of_order_comment_revoke_deletes_on_arrival() {
    let (_dir, store, core, app) = sqlite_core();
    let chat = ChatId::new(GROUP);
    let parent = MessageId::new("POST-OOO");
    let base_ts = 1_700_000_000;

    let early_rev = inbound(
        "REV-OOO",
        GROUP,
        BOB,
        false,
        base_ts + 30,
        EditAttribute::SenderRevoke,
        "Bob",
        None,
        revoke("C-OOO"),
    );
    ingest::message(&core, &early_rev, true);
    assert_eq!(
        store
            .list_pending_mutations(&chat, &MessageId::new("C-OOO"))
            .unwrap()
            .len(),
        1
    );

    let early_unauth = inbound(
        "REV-OOO-UNAUTH",
        GROUP,
        ANA,
        false,
        base_ts + 30,
        EditAttribute::SenderRevoke,
        "Ana",
        None,
        revoke("C-KEEP"),
    );
    ingest::message(&core, &early_unauth, true);
    drain(&app);

    let comment_revoked = inbound(
        "C-OOO",
        GROUP,
        BOB,
        false,
        base_ts + 10,
        EditAttribute::Empty,
        "Bob",
        Some("POST-OOO"),
        wa::Message::text("Should disappear"),
    );
    ingest::message(&core, &comment_revoked, true);
    assert!(store.get_community_comment(&chat, &MessageId::new("C-OOO")).unwrap().is_none());
    assert!(store.is_message_deleted_tombstone(&chat, &MessageId::new("C-OOO")).unwrap());
    assert!(
        store
            .list_pending_mutations(&chat, &MessageId::new("C-OOO"))
            .unwrap()
            .is_empty()
    );
    let events = drain(&app);
    assert!(events.iter().any(|ev| matches!(
        ev,
        BackendEvent::MessageCommentsLoaded {
            chat: ev_chat,
            parent_message_id,
            comments,
        } if ev_chat == &chat && parent_message_id == &parent && comments.is_empty()
    )));
    assert!(events.iter().any(|ev| matches!(
        ev,
        BackendEvent::CommentCountsUpdated { chat: ev_chat, counts }
            if ev_chat == &chat && counts.is_empty()
    )));

    let comment_kept = inbound(
        "C-KEEP",
        GROUP,
        BOB,
        false,
        base_ts + 10,
        EditAttribute::Empty,
        "Bob",
        Some("POST-OOO"),
        wa::Message::text("Must survive"),
    );
    ingest::message(&core, &comment_kept, true);
    assert!(store.get_community_comment(&chat, &MessageId::new("C-KEEP")).unwrap().is_some());
    assert!(!store.is_message_deleted_tombstone(&chat, &MessageId::new("C-KEEP")).unwrap());
    assert!(
        store
            .list_pending_mutations(&chat, &MessageId::new("C-KEEP"))
            .unwrap()
            .is_empty()
    );
    let events = drain(&app);
    assert_eq!(
        events
            .iter()
            .filter(|ev| matches!(ev, BackendEvent::MessageCommentsLoaded { .. }))
            .count(),
        1
    );
}

#[test]
fn m2_inbound_quote_preserves_remote_jid_redacts_deleted_and_prefers_local() {
    let rig = Rig::new();
    let group_chat = ChatId::new(GROUP);
    let ana_chat = ChatId::new(ANA);
    let bob_lid = "222222222222222@lid";
    rig.core.learn(&jid::parse(bob_lid).unwrap(), &jid::parse(BOB).unwrap());
    rig.core.learn(&jid::parse("111111111111111@lid").unwrap(), &jid::parse(ANA).unwrap());

    rig.receive_at(
        from("GRP-ORIG", GROUP, BOB),
        100,
        wa::Message::text("Trusted group text"),
    );
    rig.receive_at(
        from("DM-REPLY-GRP", ANA, ANA),
        110,
        quote_reply(
            "replying privately",
            "GRP-ORIG",
            Some(bob_lid),
            Some(GROUP),
            "SPOOFED TEXT",
        ),
    );
    let reply = rig.stored(ANA, "DM-REPLY-GRP").unwrap();
    let quoted = reply.reply_to.unwrap();
    assert_eq!(quoted.message_id, MessageId::new("GRP-ORIG"));
    assert_eq!(quoted.remote_jid, Some(group_chat.clone()));
    assert_eq!(quoted.preview, "Trusted group text");

    let mut img_item = rig.stored(GROUP, "GRP-ORIG").unwrap();
    img_item.id = MessageId::new("GRP-DEL-IMG");
    img_item.deleted = true;
    img_item.kind = MessageKind::Image {
        media: MediaMeta {
            mime_type: "image/jpeg".into(),
            thumbnail_path: Some(PathBuf::from("/tmp/should-hide.jpg")),
            ..MediaMeta::default()
        },
        caption: Some("Secret".into()),
    };
    rig.store.upsert_message(&img_item).unwrap();

    rig.receive_at(
        from("DM-REPLY-DEL", ANA, ANA),
        120,
        quote_reply(
            "quoting deleted",
            "GRP-DEL-IMG",
            Some(BOB),
            Some(GROUP),
            "LEAKED SPOOF",
        ),
    );
    let del_quoted = rig.stored(ANA, "DM-REPLY-DEL").unwrap().reply_to.unwrap();
    assert_eq!(del_quoted.remote_jid, Some(group_chat));
    assert_eq!(del_quoted.preview, "This message was deleted");
    assert_eq!(del_quoted.thumbnail_path, None);

    rig.receive_at(
        dm("DM-SELF-QUOTE"),
        130,
        quote_reply(
            "same chat via lid",
            "DM-SELF-TARGET",
            Some(ANA),
            Some("111111111111111@lid"),
            "fallback preview",
        ),
    );
    let same_chat_quoted = rig.stored(ANA, "DM-SELF-QUOTE").unwrap().reply_to.unwrap();
    assert_eq!(same_chat_quoted.remote_jid, None);
    assert_eq!(same_chat_quoted.preview, "fallback preview");
    assert_eq!(rig.stored(ANA, "DM-SELF-QUOTE").unwrap().chat_id, ana_chat);

    let mut vo_item = rig.stored(ANA, "DM-REPLY-GRP").unwrap();
    vo_item.id = MessageId::new("DM-VO");
    vo_item.view_once = true;
    vo_item.kind = MessageKind::Image {
        media: MediaMeta {
            mime_type: "image/jpeg".into(),
            thumbnail_path: Some(PathBuf::from("/tmp/vo-thumb.jpg")),
            ..MediaMeta::default()
        },
        caption: Some("Hidden".into()),
    };
    rig.store.upsert_message(&vo_item).unwrap();
    rig.receive_at(
        dm("DM-REPLY-VO"),
        140,
        quote_reply("vo reply", "DM-VO", Some(ANA), None, "SPOOF VO"),
    );
    let vo_quoted = rig.stored(ANA, "DM-REPLY-VO").unwrap().reply_to.unwrap();
    assert_eq!(vo_quoted.thumbnail_path, None);
    assert_eq!(vo_quoted.preview, vo_item.preview());

    let mut empty_item = rig.stored(ANA, "DM-REPLY-GRP").unwrap();
    empty_item.id = MessageId::new("DM-EMPTY");
    empty_item.kind = MessageKind::Text(String::new());
    rig.store.upsert_message(&empty_item).unwrap();
    rig.receive_at(
        dm("DM-REPLY-EMPTY"),
        150,
        quote_reply("empty reply", "DM-EMPTY", Some(ANA), None, "wire fallback"),
    );
    assert_eq!(
        rig.stored(ANA, "DM-REPLY-EMPTY").unwrap().reply_to.unwrap().preview,
        "wire fallback"
    );
}

#[test]
fn l2_tombstoned_message_edit_is_not_staged_in_pending_mutations() {
    let (_dir, store, core, _app) = sqlite_core();
    let chat = ChatId::new(ANA);
    let target = MessageId::new("TOMB-EDIT-1");
    let ts = 1_700_000_000;

    let original = inbound(
        "TOMB-EDIT-1",
        ANA,
        ANA,
        false,
        ts,
        EditAttribute::Empty,
        "Ana",
        None,
        wa::Message::text("to delete"),
    );
    ingest::message(&core, &original, true);
    store.delete_message(&chat, &target).unwrap();
    assert!(store.is_message_deleted_tombstone(&chat, &target).unwrap());

    let late_edit = inbound(
        "EDIT-FOR-TOMB",
        ANA,
        ANA,
        false,
        ts + 30,
        EditAttribute::Empty,
        "Ana",
        None,
        edit("TOMB-EDIT-1", "secret plaintext edit"),
    );
    ingest::message(&core, &late_edit, true);
    assert!(
        store
            .list_pending_mutations(&chat, &target)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn l2_pin_event_requires_existing_non_deleted_non_view_once_target() {
    let rig = Rig::new();
    let chat = ChatId::new(ANA);
    let ts = crate::whatsapp::core::now();

    ingest::apply_pin_event(&rig.core, &chat, &MessageId::new("MISSING"), true, 86_400, ts);
    assert!(rig.chat_opt(ANA).is_none());

    rig.receive_at(dm("DEL-PIN"), ts - 10, wa::Message::text("deleted"));
    let mut del = rig.stored(ANA, "DEL-PIN").unwrap();
    del.deleted = true;
    rig.store.upsert_message(&del).unwrap();
    ingest::apply_pin_event(&rig.core, &chat, &MessageId::new("DEL-PIN"), true, 86_400, ts);
    assert!(rig.chat(ANA).pinned_messages.is_empty());

    rig.receive_at(dm("VO-PIN"), ts - 10, wa::Message::text("view once"));
    let mut vo = rig.stored(ANA, "VO-PIN").unwrap();
    vo.view_once = true;
    rig.store.upsert_message(&vo).unwrap();
    ingest::apply_pin_event(&rig.core, &chat, &MessageId::new("VO-PIN"), true, 86_400, ts);
    assert!(rig.chat(ANA).pinned_messages.is_empty());

    rig.receive_at(dm("OK-PIN"), ts - 10, wa::Message::text("normal"));
    ingest::apply_pin_event(&rig.core, &chat, &MessageId::new("OK-PIN"), true, 86_400, ts);
    assert_eq!(rig.chat(ANA).pinned_messages.len(), 1);

    let mut pinned_now_del = rig.stored(ANA, "OK-PIN").unwrap();
    pinned_now_del.deleted = true;
    rig.store.upsert_message(&pinned_now_del).unwrap();
    ingest::apply_pin_event(&rig.core, &chat, &MessageId::new("OK-PIN"), false, 0, ts + 5);
    assert!(rig.chat(ANA).pinned_messages.is_empty());
}

trait RigExt {
    fn chat_opt(&self, id: &str) -> Option<ChatSummary>;
}

impl RigExt for Rig {
    fn chat_opt(&self, id: &str) -> Option<ChatSummary> {
        self.store.get_chat(&ChatId::new(id)).unwrap()
    }
}
