use super::*;
use crate::storage::{ChatStore as _, SqliteChatStore};
use async_trait::async_trait;
use std::collections::HashSet;
use std::sync::atomic::{AtomicU32, Ordering};

static NEXT_DIR: AtomicU32 = AtomicU32::new(0);

struct TestEnv {
    core: Arc<Core>,
    store: Arc<SqliteChatStore>,
    chat: ChatId,
    dir: PathBuf,
}

fn env(name: &str) -> TestEnv {
    let dir = std::env::temp_dir().join(format!(
        "whatsapp-rune-album-{}-{}-{}",
        std::process::id(),
        name,
        NEXT_DIR.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, worker) = crate::bridge::channel(None);
    let core = Arc::new(Core::new(
        store.clone(),
        worker.sink(),
        dir.join("media"),
    ));
    let own = jid::parse("15559999999@s.whatsapp.net").unwrap();
    core.set_own(Some(&own), None);
    let chat = ChatId::new("15550001111@s.whatsapp.net");
    TestEnv {
        core,
        store,
        chat,
        dir,
    }
}

fn image(dir: &Path, name: &str, rgb: [u8; 3]) -> PathBuf {
    let path = dir.join(name);
    let img = image::RgbImage::from_pixel(8, 8, image::Rgb(rgb));
    img.save(&path).unwrap();
    path
}

fn album_item(path: PathBuf, caption: Option<&str>) -> crate::domain::AlbumItem {
    crate::domain::AlbumItem {
        path,
        kind: OutgoingMediaKind::Image,
        caption: caption.map(str::to_owned),
        hd: false,
        gif_playback: false,
    }
}

#[derive(Default)]
struct MockState {
    fail_captions: HashSet<String>,
    fail_parent: bool,
    uploads: Vec<(String, String)>,
    sends: Vec<(MessageId, wa::Message)>,
    active: usize,
    max_active: usize,
    expect_pending: Option<usize>,
    rows_ready_at_first_upload: Option<bool>,
    store: Option<Arc<SqliteChatStore>>,
    chat: Option<ChatId>,
}

struct MockTransport {
    state: Arc<std::sync::Mutex<MockState>>,
}

impl MockTransport {
    fn new(
        store: Arc<SqliteChatStore>,
        chat: ChatId,
        fail_captions: &[&str],
        fail_parent: bool,
        expect_pending: usize,
    ) -> Self {
        Self {
            state: Arc::new(std::sync::Mutex::new(MockState {
                fail_captions: fail_captions.iter().map(|c| (*c).to_owned()).collect(),
                fail_parent,
                expect_pending: Some(expect_pending),
                store: Some(store),
                chat: Some(chat),
                ..MockState::default()
            })),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, MockState> {
        self.state.lock().unwrap()
    }
}

fn item_caption(state: &MockState, id: &MessageId) -> String {
    let store = state.store.clone().unwrap();
    let chat = state.chat.clone().unwrap();
    store
        .get_message(&chat, id)
        .ok()
        .flatten()
        .and_then(|item| match item.kind {
            MessageKind::Image { caption, .. } | MessageKind::Video { caption, .. } => caption,
            _ => None,
        })
        .unwrap_or_default()
}

#[async_trait]
impl MediaUploader for MockTransport {
    async fn upload_media(
        &self,
        id: &MessageId,
        bytes: Vec<u8>,
        _media_type: MediaType,
    ) -> Result<UploadFields, String> {
        let caption = {
            let mut state = self.state();
            if state.rows_ready_at_first_upload.is_none() {
                let store = state.store.clone().unwrap();
                let chat = state.chat.clone().unwrap();
                let messages = store.list_messages(&chat, None, 100).unwrap();
                let ready = state.expect_pending.is_some_and(|expected| {
                    messages.len() == expected
                        && messages
                            .iter()
                            .all(|message| message.receipt == ReceiptState::Pending)
                });
                state.rows_ready_at_first_upload = Some(ready);
            }
            let caption = item_caption(&state, id);
            state.uploads.push((id.0.clone(), caption.clone()));
            state.active += 1;
            state.max_active = state.max_active.max(state.active);
            caption
        };
        tokio::time::sleep(std::time::Duration::from_millis(40)).await;
        {
            let mut state = self.state();
            state.active -= 1;
        }
        if self.state().fail_captions.contains(&caption) {
            return Err("Upload failed".to_owned());
        }
        Ok(UploadFields {
            url: format!("https://example.invalid/{}", id.as_str()),
            direct_path: format!("/v/{}", id.as_str()),
            media_key: [1; 32],
            file_enc_sha256: [2; 32],
            file_sha256: [3; 32],
            file_length: bytes.len() as u64,
            media_key_timestamp: 1,
            streaming_sidecar: None,
        })
    }
}

#[async_trait]
impl AlbumTransport for MockTransport {
    async fn send_message(
        &self,
        _chat: ChatId,
        id: MessageId,
        message: wa::Message,
        _ephemeral: u32,
    ) -> Result<(), String> {
        let mut state = self.state();
        let fail_parent = state.fail_parent && message.album_message.is_set();
        state.sends.push((id, message));
        if fail_parent {
            Err("Parent send failed".to_owned())
        } else {
            Ok(())
        }
    }
}

async fn run_album(
    env: &TestEnv,
    items: Vec<crate::domain::AlbumItem>,
    mock: &Arc<MockTransport>,
) {
    let transport: Arc<dyn AlbumTransport> = mock.clone();
    album_with(
        env.core.clone(),
        transport,
        AlbumRequest {
            chat: env.chat.clone(),
            items,
            reply_to: None,
            reply_chat: None,
        },
    )
    .await;
}

fn find_by_caption(env: &TestEnv, caption: &str) -> MessageItem {
    env.store
        .list_messages(&env.chat, None, 100)
        .unwrap()
        .into_iter()
        .find(|item| match &item.kind {
            MessageKind::Image { caption: Some(c), .. }
            | MessageKind::Video { caption: Some(c), .. } => c == caption,
            _ => false,
        })
        .expect("staged item")
}

async fn retry_normal(env: &TestEnv, mock: &Arc<MockTransport>, item: &MessageItem) {
    mock.state().fail_captions.clear();
    let uploader: &dyn MediaUploader = mock.as_ref();
    let delivery = upload_with(&env.core, uploader, item)
        .await
        .expect("retried upload");
    env.store
        .update_receipt(&env.chat, &item.id, ReceiptState::Pending)
        .unwrap();
    assert!(delivery.message.image_message.is_set());
    assert!(delivery.message.associated_child_message.is_unset());
    assert!(delivery.message.message_context_info.message_association.is_unset());
    let transport: Arc<dyn AlbumTransport> = mock.clone();
    let phase = deliver_with(
        env.core.clone(),
        delivery,
        move |chat, id, message, ephemeral| {
            let transport = transport.clone();
            async move { transport.send_message(chat, id, message, ephemeral).await }
        },
    )
    .await;
    assert_eq!(phase, DeliveryPhase::AwaitingAck);
    let saved = env.store.get_message(&env.chat, &item.id).unwrap().unwrap();
    assert_eq!(saved.receipt, ReceiptState::Pending);
    assert!(lock(&env.core.sending).contains_key(item.id.as_str()));
    assert!(
        env.store
            .has_queued_offline_send(&env.chat, &item.id)
            .unwrap()
    );
    crate::whatsapp::ingest::server_ack(
        &env.core,
        &whatsapp_rust::types::events::ServerAck::builder()
            .id(item.id.0.clone())
            .class("message".into())
            .from(jid::parse(env.chat.as_str()).unwrap())
            .build(),
    );
    let saved = env.store.get_message(&env.chat, &item.id).unwrap().unwrap();
    assert_eq!(saved.receipt, ReceiptState::Sent);
    assert!(!lock(&env.core.sending).contains_key(item.id.as_str()));
    assert!(
        !env.store
            .has_queued_offline_send(&env.chat, &item.id)
            .unwrap()
    );
    let raw = env.store.get_raw_message(&env.chat, &item.id).unwrap().unwrap();
    let decoded = whatsapp_rust::waproto::codec::message_decode(&raw).unwrap();
    assert!(decoded.image_message.is_set());
    assert!(decoded.associated_child_message.is_unset());
}

#[tokio::test]
async fn album_one_of_two_fails_sends_single_normal_and_keeps_failed_row_for_retry() {
    let env = env("one-of-two");
    let items = vec![
        album_item(image(&env.dir, "ok.png", [255, 0, 0]), Some("ok")),
        album_item(image(&env.dir, "fail.png", [0, 255, 0]), Some("fail")),
    ];
    let mock = Arc::new(MockTransport::new(
        env.store.clone(),
        env.chat.clone(),
        &["fail"],
        false,
        2,
    ));
    run_album(&env, items, &mock).await;
    {
        let state = mock.state();
        assert_eq!(state.rows_ready_at_first_upload, Some(true));
        assert_eq!(state.sends.len(), 1);
        let (_, message) = &state.sends[0];
        assert!(message.image_message.is_set());
        assert!(message.album_message.is_unset());
        assert!(message.associated_child_message.is_unset());
        assert!(message.message_context_info.message_association.is_unset());
        assert!(state.max_active <= 2);
    }
    let failed = find_by_caption(&env, "fail");
    assert_eq!(failed.receipt, ReceiptState::Failed);
    assert!(failed.kind.media().unwrap().local_path.as_ref().is_some_and(|p| p.is_file()));
    assert_eq!(env.store.get_raw_message(&env.chat, &failed.id).unwrap(), None);
    let ok = find_by_caption(&env, "ok");
    assert_eq!(ok.receipt, ReceiptState::Pending);
    assert!(lock(&env.core.sending).contains_key(ok.id.as_str()));
    assert!(env.store.has_queued_offline_send(&env.chat, &ok.id).unwrap());
    assert!(env.store.get_chat(&env.chat).unwrap().unwrap().last_message_ts > 0);
    retry_normal(&env, &mock, &failed).await;
    let _ = std::fs::remove_dir_all(&env.dir);
}

#[tokio::test]
async fn album_one_of_five_fails_sends_four_as_one_album_in_order() {
    let env = env("one-of-five");
    let mut items = Vec::new();
    for (index, caption) in ["ok-0", "fail", "ok-2", "ok-3", "ok-4"]
        .into_iter()
        .enumerate()
    {
        let color = [(index * 40) as u8, 100, 200];
        items.push(album_item(
            image(&env.dir, &format!("{index}.png"), color),
            Some(caption),
        ));
    }
    let mock = Arc::new(MockTransport::new(
        env.store.clone(),
        env.chat.clone(),
        &["fail"],
        false,
        5,
    ));
    run_album(&env, items, &mock).await;
    {
        let state = mock.state();
        assert_eq!(state.rows_ready_at_first_upload, Some(true));
        assert_eq!(state.max_active, 2);
        assert_eq!(state.sends.len(), 5);
        let (parent_id, parent) = &state.sends[0];
        let album = parent.album_message.as_option().unwrap();
        assert_eq!(album.expected_image_count, Some(4));
        assert_eq!(album.expected_video_count, Some(0));
        let mut captions = Vec::new();
        for (_, message) in &state.sends[1..] {
            let inner = message
                .associated_child_message
                .as_option()
                .unwrap()
                .message
                .as_option()
                .unwrap();
            let association = message
                .message_context_info
                .as_option()
                .unwrap()
                .message_association
                .as_option()
                .unwrap();
            let key = association.parent_message_key.as_option().unwrap();
            assert_eq!(key.id.as_deref(), Some(parent_id.as_str()));
            captions.push(
                inner
                    .image_message
                    .as_option()
                    .unwrap()
                    .caption
                    .clone()
                    .unwrap_or_default(),
            );
        }
        assert_eq!(captions, vec!["ok-0", "ok-2", "ok-3", "ok-4"]);
    }
    let failed = find_by_caption(&env, "fail");
    assert_eq!(failed.receipt, ReceiptState::Failed);
    assert_eq!(env.store.get_raw_message(&env.chat, &failed.id).unwrap(), None);
    retry_normal(&env, &mock, &failed).await;
    let _ = std::fs::remove_dir_all(&env.dir);
}

#[tokio::test]
async fn album_all_uploads_fail_sends_nothing_and_rows_stay_retryable() {
    let env = env("all-fail");
    let items = vec![
        album_item(image(&env.dir, "a.png", [11, 0, 0]), Some("fail-a")),
        album_item(image(&env.dir, "b.png", [22, 0, 0]), Some("fail-b")),
    ];
    let mock = Arc::new(MockTransport::new(
        env.store.clone(),
        env.chat.clone(),
        &["fail-a", "fail-b"],
        false,
        2,
    ));
    run_album(&env, items, &mock).await;
    assert!(mock.state().sends.is_empty());
    let a = find_by_caption(&env, "fail-a");
    let b = find_by_caption(&env, "fail-b");
    assert_eq!(a.receipt, ReceiptState::Failed);
    assert_eq!(b.receipt, ReceiptState::Failed);
    assert_eq!(env.store.get_raw_message(&env.chat, &a.id).unwrap(), None);
    assert_eq!(env.store.get_raw_message(&env.chat, &b.id).unwrap(), None);
    retry_normal(&env, &mock, &a).await;
    retry_normal(&env, &mock, &b).await;
    let _ = std::fs::remove_dir_all(&env.dir);
}

#[tokio::test]
async fn album_parent_failure_leaves_children_failed_and_retryable_normal() {
    let env = env("parent-fail");
    let items = vec![
        album_item(image(&env.dir, "a.png", [33, 0, 0]), Some("ok-a")),
        album_item(image(&env.dir, "b.png", [44, 0, 0]), Some("ok-b")),
    ];
    let mock = Arc::new(MockTransport::new(
        env.store.clone(),
        env.chat.clone(),
        &[],
        true,
        2,
    ));
    run_album(&env, items, &mock).await;
    {
        let state = mock.state();
        assert_eq!(state.sends.len(), 1);
        assert!(state.sends[0].1.album_message.is_set());
    }
    let a = find_by_caption(&env, "ok-a");
    let b = find_by_caption(&env, "ok-b");
    for item in [&a, &b] {
        assert_eq!(item.receipt, ReceiptState::Failed);
        assert_eq!(env.store.get_raw_message(&env.chat, &item.id).unwrap(), None);
    }
    mock.state().fail_parent = false;
    retry_normal(&env, &mock, &a).await;
    retry_normal(&env, &mock, &b).await;
    let _ = std::fs::remove_dir_all(&env.dir);
}

#[tokio::test]
async fn album_restart_mid_upload_keeps_rows_and_retry_sends_normal() {
    let env = env("restart");
    let path_a = image(&env.dir, "a.png", [55, 0, 0]);
    let path_b = image(&env.dir, "b.png", [66, 0, 0]);
    let mut staged = Vec::new();
    for (path, caption) in [(&path_a, "mid-a"), (&path_b, "mid-b")] {
        let item = stage_attachment(
            &env.core,
            Attachment {
                chat: env.chat.clone(),
                path: (*path).clone(),
                kind: OutgoingMediaKind::Image,
                caption: Some(caption.to_owned()),
                reply_to: None,
                reply_chat: None,
                voice: None,
                view_once: false,
                hd: false,
                gif_playback: false,
                video_note: false,
            },
        )
        .await
        .expect("staged");
        staged.push(item);
    }
    assert_eq!(staged.len(), 2);
    for item in &staged {
        let stored = env.store.get_message(&env.chat, &item.id).unwrap().unwrap();
        assert_eq!(stored.receipt, ReceiptState::Pending);
        assert_eq!(env.store.get_raw_message(&env.chat, &item.id).unwrap(), None);
        assert!(stored.kind.media().unwrap().local_path.as_ref().is_some_and(|p| p.is_file()));
    }
    let failed = env.store.fail_all_pending_outgoing().unwrap();
    assert_eq!(failed, 2);
    let mock = Arc::new(MockTransport::new(
        env.store.clone(),
        env.chat.clone(),
        &[],
        false,
        2,
    ));
    for caption in ["mid-a", "mid-b"] {
        let item = find_by_caption(&env, caption);
        assert_eq!(item.receipt, ReceiptState::Failed);
        retry_normal(&env, &mock, &item).await;
    }
    let _ = std::fs::remove_dir_all(&env.dir);
}

#[tokio::test]
async fn view_once_voice_notes_are_staged_and_plain_audio_is_not() {
    let env = env("view-once-voice");
    let path = env.dir.join("voice.ogg");
    std::fs::write(&path, b"OggS-invented-voice-note").unwrap();
    let voice = stage_attachment(
        &env.core,
        Attachment {
            chat: env.chat.clone(),
            path: path.clone(),
            kind: OutgoingMediaKind::Audio,
            caption: None,
            reply_to: None,
            reply_chat: None,
            voice: Some((4, vec![10, 20, 30])),
            view_once: true,
            hd: false,
            gif_playback: false,
            video_note: false,
        },
    )
    .await
    .expect("voice note staged");
    assert!(voice.view_once);
    assert!(matches!(
        voice.kind,
        MessageKind::Audio { ptt: true, .. }
    ));
    let audio = stage_attachment(
        &env.core,
        Attachment {
            chat: env.chat.clone(),
            path,
            kind: OutgoingMediaKind::Audio,
            caption: None,
            reply_to: None,
            reply_chat: None,
            voice: None,
            view_once: true,
            hd: false,
            gif_playback: false,
            video_note: false,
        },
    )
    .await
    .expect("audio staged");
    assert!(!audio.view_once);
    let _ = std::fs::remove_dir_all(&env.dir);
}

#[test]
fn outgoing_ptv_uses_ptv_message_field() {
    let kind = build_attachment_kind(
        OutgoingMediaKind::Video,
        MediaMeta {
            mime_type: "video/mp4".into(),
            width: Some(320),
            height: Some(320),
            ..MediaMeta::default()
        },
        "note.mp4".into(),
        None,
        None,
        false,
        true,
    );
    assert!(matches!(kind, MessageKind::Video { ptv: true, .. }));
    let message = media_message_fields(
        &kind,
        UploadFields {
            url: "https://example.invalid/v".into(),
            direct_path: "/v".into(),
            media_key: [1; 32],
            file_enc_sha256: [2; 32],
            file_sha256: [3; 32],
            file_length: 10,
            media_key_timestamp: 1,
            streaming_sidecar: None,
        },
        None,
    )
    .unwrap();
    assert!(message.ptv_message.is_set());
    assert!(message.video_message.is_unset());
    let normal = build_attachment_kind(
        OutgoingMediaKind::Video,
        MediaMeta {
            mime_type: "video/mp4".into(),
            ..MediaMeta::default()
        },
        "clip.mp4".into(),
        None,
        None,
        false,
        false,
    );
    assert!(matches!(normal, MessageKind::Video { ptv: false, .. }));
}


async fn run_album_with_reply(
    env: &TestEnv,
    items: Vec<crate::domain::AlbumItem>,
    mock: &Arc<MockTransport>,
    reply_to: Option<MessageId>,
    reply_chat: Option<ChatId>,
) {
    let transport: Arc<dyn AlbumTransport> = mock.clone();
    album_with(
        env.core.clone(),
        transport,
        AlbumRequest {
            chat: env.chat.clone(),
            items,
            reply_to,
            reply_chat,
        },
    )
    .await;
}

fn seed_original(env: &TestEnv, chat: &ChatId, id: &str, body: &str) {
    let mut original = pending(
        &env.core,
        chat,
        MessageKind::Text(body.into()),
        None,
        None,
    );
    original.id = MessageId::new(id);
    original.timestamp = 100;
    original.receipt = ReceiptState::Read;
    env.store.upsert_message(&original).unwrap();
}

#[tokio::test]
async fn single_staged_album_item_keeps_reply_context_in_wire_and_store() {
    let env = env("single-staged-reply");
    seed_original(&env, &env.chat, "ORIG", "original message");
    let items = vec![
        album_item(image(&env.dir, "ok.png", [200, 10, 10]), Some("only")),
        album_item(env.dir.join("missing.png"), Some("missing")),
    ];
    let mock = Arc::new(MockTransport::new(
        env.store.clone(),
        env.chat.clone(),
        &[],
        false,
        2,
    ));
    run_album_with_reply(
        &env,
        items,
        &mock,
        Some(MessageId::new("ORIG")),
        None,
    )
    .await;
    {
        let state = mock.state();
        assert_eq!(state.sends.len(), 1);
        let (_, message) = &state.sends[0];
        assert!(message.album_message.is_unset());
        let image = message.image_message.as_option().unwrap();
        let context = image.context_info.as_option().unwrap();
        assert_eq!(context.stanza_id.as_deref(), Some("ORIG"));
    }
    let stored = find_by_caption(&env, "only");
    let quote = stored.reply_to.as_ref().expect("stored reply");
    assert_eq!(quote.message_id, MessageId::new("ORIG"));
    assert_eq!(quote.preview, "original message");
    let raw = env
        .store
        .get_raw_message(&env.chat, &stored.id)
        .unwrap()
        .unwrap();
    let decoded = whatsapp_rust::waproto::codec::message_decode(&raw).unwrap();
    let context = decoded
        .image_message
        .as_option()
        .unwrap()
        .context_info
        .as_option()
        .unwrap();
    assert_eq!(context.stanza_id.as_deref(), Some("ORIG"));
    let _ = std::fs::remove_dir_all(&env.dir);
}

#[tokio::test]
async fn single_uploaded_album_item_keeps_cross_chat_reply_context_in_wire_and_store() {
    let env = env("single-uploaded-reply");
    let other = ChatId::new("15550002222@s.whatsapp.net");
    seed_original(&env, &other, "ORIG", "other chat message");
    let items = vec![
        album_item(image(&env.dir, "ok.png", [20, 200, 10]), Some("ok")),
        album_item(image(&env.dir, "fail.png", [10, 20, 200]), Some("fail")),
    ];
    let mock = Arc::new(MockTransport::new(
        env.store.clone(),
        env.chat.clone(),
        &["fail"],
        false,
        2,
    ));
    run_album_with_reply(
        &env,
        items,
        &mock,
        Some(MessageId::new("ORIG")),
        Some(other.clone()),
    )
    .await;
    {
        let state = mock.state();
        assert_eq!(state.sends.len(), 1);
        let (_, message) = &state.sends[0];
        assert!(message.album_message.is_unset());
        let image = message.image_message.as_option().unwrap();
        let context = image.context_info.as_option().unwrap();
        assert_eq!(context.stanza_id.as_deref(), Some("ORIG"));
        assert_eq!(
            context.remote_jid.as_deref(),
            Some(other.as_str()),
            "cross-chat reply keeps source chat"
        );
    }
    let stored = find_by_caption(&env, "ok");
    let quote = stored.reply_to.as_ref().expect("stored reply");
    assert_eq!(quote.message_id, MessageId::new("ORIG"));
    assert_eq!(quote.remote_jid.as_ref(), Some(&other));
    let raw = env
        .store
        .get_raw_message(&env.chat, &stored.id)
        .unwrap()
        .unwrap();
    let decoded = whatsapp_rust::waproto::codec::message_decode(&raw).unwrap();
    let context = decoded
        .image_message
        .as_option()
        .unwrap()
        .context_info
        .as_option()
        .unwrap();
    assert_eq!(context.stanza_id.as_deref(), Some("ORIG"));
    assert_eq!(context.remote_jid.as_deref(), Some(other.as_str()));
    let failed = find_by_caption(&env, "fail");
    assert!(failed.reply_to.is_none());
    let _ = std::fs::remove_dir_all(&env.dir);
}
