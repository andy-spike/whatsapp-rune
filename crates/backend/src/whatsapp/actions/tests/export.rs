use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use super::*;
use crate::bridge;
use crate::domain::*;
use crate::storage::{ChatStore, SqliteChatStore};
use crate::whatsapp::actions;
use crate::whatsapp::core::Core;

fn rig(name: &str) -> (Arc<Core>, Arc<SqliteChatStore>, bridge::AppBridge, PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "whatsapp-rune-export-action-{}-{name}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos())
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store.clone(), worker.sink(), dir.join("cache")));
    (core, store, app, dir)
}

fn item(chat: &ChatId, id: &str, ts: i64, kind: MessageKind) -> MessageItem {
    MessageItem {
        id: MessageId::new(id),
        chat_id: chat.clone(),
        sender_id: UserId::new("15550001111@s.whatsapp.net"),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: ts,
        seq: 0,
        kind,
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
    }
}

fn drain(app: &bridge::AppBridge) -> Vec<BackendEvent> {
    let mut events = Vec::new();
    app.drain_events(&mut events);
    events
}

#[tokio::test]
async fn export_chat_emits_progress_finishes_and_honours_cancel() {
    let (core, store, app, dir) = rig("events");
    let chat = ChatId::new("15550001111@s.whatsapp.net");
    let mut summary = ChatSummary {
        id: chat.clone(),
        kind: ChatKind::Direct,
        title: "Ana".into(),
        avatar_path: None,
        initials: "A".into(),
        last_message_preview: String::new(),
        last_mentions: Vec::new(),
        last_sender: None,
        last_media: None,
        last_message_ts: 0,
        last_message_outgoing: false,
        last_receipt: None,
        unread_count: 0,
        pinned: false,
        muted_until: None,
        archived: false,
        typing_users: Vec::new(),
        ephemeral_expiration: 0,
        pinned_message_id: None,
        pinned_until: None,
        favorite: false,
        locked: false,
        label_ids: Vec::new(),
        notify_for: ChatNotify::All,
        pinned_messages: Vec::new(),
    };
    summary.last_message_preview.clear();
    store.upsert_chat(&summary).unwrap();
    let mut view_once = item(
        &chat,
        "vo",
        10,
        MessageKind::Image {
            media: MediaMeta::default(),
            caption: Some("Once".into()),
        },
    );
    view_once.view_once = true;
    store
        .upsert_messages(&[
            item(&chat, "a", 1, MessageKind::Text("hello".into())),
            item(&chat, "b", 2, MessageKind::Text("world".into())),
            view_once,
        ])
        .unwrap();

    let target = dir.join("export.zip");
    actions::export_chat(
        core.clone(),
        9,
        chat.clone(),
        false,
        target.clone(),
        Arc::new(AtomicBool::new(false)),
    )
    .await;
    let events = drain(&app);
    assert!(
        events.iter().any(|event| matches!(
            event,
            BackendEvent::ExportProgress { export_id: 9, done: 2, total: 2, .. }
        )),
        "{events:?}"
    );
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::ExportFinished {
            export_id: 9,
            outcome: ExportOutcome::Completed { messages: 2, excluded: 1, media_files: 0, .. },
            ..
        }
    )));
    assert!(target.is_file());

    let cancelled_target = dir.join("cancelled.zip");
    actions::export_chat(
        core,
        10,
        chat,
        true,
        cancelled_target.clone(),
        Arc::new(AtomicBool::new(true)),
    )
    .await;
    let events = drain(&app);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::ExportFinished {
            export_id: 10,
            outcome: ExportOutcome::Cancelled,
            ..
        }
    )));
    assert!(!cancelled_target.exists());
    let _ = std::fs::remove_dir_all(&dir);
}
