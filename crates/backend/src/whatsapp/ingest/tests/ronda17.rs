use crate::bridge::{self, AppBridge, BackendEvent};
use crate::domain::*;
use crate::media::test_dir::TestDir;
use crate::storage::{ChatStore, SqliteChatStore};
use crate::whatsapp::core::{Core, now};
use crate::whatsapp::test_support::*;
use crate::whatsapp::{ingest, jid, outgoing};
use std::sync::Arc;
use whatsapp_rust::Timestamp;
use whatsapp_rust::types::events::{DisappearingModeChanged, Event, InboundMessage};
use whatsapp_rust::types::message::{EditAttribute, MessageInfo, MessageSource};

const OWN_PN: &str = "15559999999@s.whatsapp.net";
const CAROL: &str = "15553333333@s.whatsapp.net";
const DAVE: &str = "15554444444@s.whatsapp.net";

fn sqlite_core() -> (TestDir, Arc<SqliteChatStore>, Arc<Core>, AppBridge) {
    let dir = TestDir::new();
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, worker) = bridge::channel(None);
    let core = Arc::new(Core::new(
        store.clone(),
        worker.sink(),
        dir.path().join("cache"),
    ));
    core.set_own(jid::parse(OWN_PN).as_ref(), None);
    (dir, store, core, app)
}

fn dm_inbound(
    id: &str,
    chat: &str,
    sender: &str,
    from_me: bool,
    ts: i64,
    eph: Option<u32>,
    body: &str,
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
        push_name: "Sender".into(),
        timestamp: Timestamp::from_secs(ts).unwrap(),
        edit: EditAttribute::Empty,
        ..Default::default()
    };
    let mut ctx = wa::ContextInfo::default();
    ctx.expiration = eph;
    let mut ext = wa::message::ExtendedTextMessage::default();
    ext.text = Some(body.to_owned());
    ext.context_info = MessageField::some(ctx);
    let mut msg = wa::Message::default();
    msg.extended_text_message = MessageField::some(ext);
    InboundMessage::builder()
        .info(Arc::new(info))
        .message(Arc::new(msg))
        .maybe_ephemeral_expiration(eph)
        .build()
}

fn history_conv_without_eph(chat: &str, msg_id: &str, ts: u64, body: &str) -> wa::HistorySync {
    let mut key = wa::MessageKey::default();
    key.remote_jid = Some(chat.into());
    key.id = Some(msg_id.into());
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
    conv.ephemeral_expiration = None;
    conv.messages = vec![entry];
    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![conv];
    sync
}

#[test]
fn opus_h1_message_carried_disappearing_timer_updates_direct_chats_only() {
    let (_dir, store, core, _app) = sqlite_core();
    let ts = now() - 60;

    let ana = ChatId::new(ANA);
    ingest::message(
        &core,
        &dm_inbound("EPH-IN-1", ANA, ANA, false, ts, Some(86_400), "hi"),
        true,
    );
    assert_eq!(
        store.get_chat(&ana).unwrap().unwrap().ephemeral_expiration,
        86_400
    );
    let out = outgoing::pending(&core, &ana, MessageKind::Text("reply".into()), None, None);
    assert_eq!(out.ephemeral_expiration, 86_400);

    let bob = ChatId::new(BOB);
    ingest::message(
        &core,
        &dm_inbound("EPH-ME-1", BOB, OWN_PN, true, ts, Some(86_400), "started"),
        true,
    );
    assert_eq!(
        store.get_chat(&bob).unwrap().unwrap().ephemeral_expiration,
        86_400
    );
    let out_bob = outgoing::pending(&core, &bob, MessageKind::Text("follow up".into()), None, None);
    assert_eq!(out_bob.ephemeral_expiration, 86_400);

    let group = ChatId::new(GROUP);
    ingest::message(
        &core,
        &dm_inbound("EPH-GRP-1", GROUP, ANA, false, ts, Some(86_400), "grp"),
        true,
    );
    assert_eq!(
        store.get_chat(&group).unwrap().unwrap().ephemeral_expiration,
        0
    );

    let carol = ChatId::new(CAROL);
    ingest::message(
        &core,
        &dm_inbound("EPH-BAD-1", CAROL, CAROL, false, ts, Some(123), "invalid"),
        true,
    );
    assert_eq!(
        store.get_chat(&carol).unwrap().unwrap().ephemeral_expiration,
        0
    );

    ingest::message(
        &core,
        &dm_inbound("EPH-OLD-1", ANA, ANA, false, ts - 30, Some(604_800), "older"),
        true,
    );
    assert_eq!(
        store.get_chat(&ana).unwrap().unwrap().ephemeral_expiration,
        86_400
    );
}

#[test]
fn opus_h1_default_disappearing_persists_syncs_resets_and_skips_history() {
    let (dir, store, core, app) = sqlite_core();
    let ts = now() - 100;

    core.set_default_disappearing_secs(86_400);
    assert_eq!(core.default_disappearing_secs(), 86_400);
    assert_eq!(store.load_settings().unwrap().default_disappearing_secs, 86_400);
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::PrivacySettingsLoaded(p) if p.default_disappearing_secs == 86_400
    )));

    let (_reloaded_app, reloaded_worker) = bridge::channel(None);
    let reloaded = Arc::new(Core::new(
        store.clone(),
        reloaded_worker.sink(),
        dir.path().join("cache"),
    ));
    reloaded.set_own(jid::parse(OWN_PN).as_ref(), None);
    assert_eq!(reloaded.default_disappearing_secs(), 86_400);

    let fresh_dm = ChatId::new(DAVE);
    assert_eq!(reloaded.blank_chat(&fresh_dm).ephemeral_expiration, 86_400);

    ingest::history(
        &reloaded,
        &history_conv_without_eph(CAROL, "HIST-NO-EPH", ts as u64, "old chat"),
    );
    assert_eq!(
        store
            .get_chat(&ChatId::new(CAROL))
            .unwrap()
            .unwrap()
            .ephemeral_expiration,
        0
    );

    let mut reset_settings = store.load_settings().unwrap();
    assert_eq!(reset_settings.default_disappearing_secs, 86_400);
    reset_settings.reset_account_scoped();
    assert_eq!(reset_settings.default_disappearing_secs, 0);

    let own_update = Event::DisappearingModeChanged(
        DisappearingModeChanged::builder()
            .from(jid::parse(OWN_PN).unwrap())
            .duration(604_800)
            .setting_timestamp(Timestamp::from_secs(ts).unwrap())
            .build(),
    );
    ingest::handle(&reloaded, &own_update);
    assert_eq!(reloaded.default_disappearing_secs(), 604_800);
    assert_eq!(store.load_settings().unwrap().default_disappearing_secs, 604_800);

    let stale_own = Event::DisappearingModeChanged(
        DisappearingModeChanged::builder()
            .from(jid::parse(OWN_PN).unwrap())
            .duration(86_400)
            .setting_timestamp(Timestamp::from_secs(ts - 10).unwrap())
            .build(),
    );
    ingest::handle(&reloaded, &stale_own);
    assert_eq!(reloaded.default_disappearing_secs(), 604_800);
    assert_eq!(store.load_settings().unwrap().default_disappearing_secs, 604_800);

    let turn_off = Event::DisappearingModeChanged(
        DisappearingModeChanged::builder()
            .from(jid::parse(OWN_PN).unwrap())
            .duration(0)
            .setting_timestamp(Timestamp::from_secs(ts + 10).unwrap())
            .build(),
    );
    ingest::handle(&reloaded, &turn_off);
    assert_eq!(reloaded.default_disappearing_secs(), 0);
    assert_eq!(store.load_settings().unwrap().default_disappearing_secs, 0);

    let mut persisted = store.load_settings().unwrap();
    persisted.default_disappearing_secs = 7_776_000;
    store.save_settings(&persisted).unwrap();
    reloaded.reload_settings().unwrap();
    assert_eq!(reloaded.default_disappearing_secs(), 7_776_000);
}
