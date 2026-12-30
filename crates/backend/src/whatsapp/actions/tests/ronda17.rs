use super::*;
use crate::bridge;
use crate::domain::{MessageId, MessageItem, MessageKind, ReceiptState, UserId};
use crate::media::test_dir::TestDir;
use crate::storage::{ChatStore, SqliteChatStore};
use crate::whatsapp::actions;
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

fn future_message(chat: &ChatId, id: &str, sender: &str, timestamp: i64) -> MessageItem {
    MessageItem {
        id: MessageId::new(id),
        chat_id: chat.clone(),
        sender_id: UserId::new(sender),
        sender_name: "Peer".into(),
        outgoing: false,
        timestamp,
        seq: 0,
        kind: MessageKind::Text("future".into()),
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
    }
}

#[tokio::test]
async fn opus_m1_clear_and_delete_chat_cap_future_cutoff_at_server_clock() {
    let (_dir, core, store, _app) = sqlite_rig();
    let server_now = 1_700_000_500;
    core.observe_authoritative_server_timestamp(server_now);
    assert!(core.has_server_clock());
    let effective = core.effective_now();
    let future_ts = effective + 86_400;

    let ana = ChatId::new(ANA);
    let mut ana_summary = core.blank_chat(&ana);
    ana_summary.last_message_ts = future_ts;
    store.upsert_chat(&ana_summary).unwrap();
    store
        .upsert_message(&future_message(&ana, "FUT-CLR", ANA, future_ts))
        .unwrap();

    actions::clear_chat(core.clone(), None, ana.clone(), true).await;
    assert!(
        store
            .get_message(&ana, &MessageId::new("FUT-CLR"))
            .unwrap()
            .is_none()
    );
    let (cleared, _) = store.get_chat_history_cutoff(&ana).unwrap().unwrap();
    assert!(
        cleared <= core.effective_now() && cleared >= effective,
        "expected cleared cutoff near {effective}, got {cleared}"
    );

    let bob = ChatId::new(BOB);
    let mut bob_summary = core.blank_chat(&bob);
    bob_summary.last_message_ts = future_ts;
    store.upsert_chat(&bob_summary).unwrap();
    store
        .upsert_message(&future_message(&bob, "FUT-DEL", BOB, future_ts))
        .unwrap();

    actions::delete_chat(core.clone(), None, bob.clone()).await;
    assert!(store.get_chat(&bob).unwrap().is_none());
    let (_, deleted) = store.get_chat_history_cutoff(&bob).unwrap().unwrap();
    assert!(
        deleted <= core.effective_now() && deleted >= effective,
        "expected deleted cutoff near {effective}, got {deleted}"
    );
}
