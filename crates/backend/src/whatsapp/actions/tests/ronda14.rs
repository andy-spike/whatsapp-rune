use super::*;
use crate::bridge;
use crate::domain::{
    ChatKind, ChatSummary, CommentItem, MediaMeta, MediaStatus, MessageId, MessageItem,
    MessageKind, QuotedMessage, ReceiptState, UserId,
};
use crate::media::test_dir::TestDir;
use crate::storage::{ChatStore, OfflineActionKind, SqliteChatStore};
use crate::whatsapp::actions;
use crate::whatsapp::actions::offline::{
    OfflineExecResult, flush_offline_queue_with, parse_mark_played_target,
};
use crate::whatsapp::actions::outgoing::strip_video_to_private_temp;
use crate::whatsapp::test_support::*;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

const GROUP_CHAT: &str = "120363000000014141@g.us";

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

fn chat_summary(chat: &ChatId, kind: ChatKind, ephemeral_expiration: u32) -> ChatSummary {
    ChatSummary {
        id: chat.clone(),
        kind,
        title: "Test".into(),
        avatar_path: None,
        initials: "T".into(),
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
        ephemeral_expiration,
        pinned_message_id: None,
        pinned_until: None,
        favorite: false,
        locked: false,
        label_ids: Vec::new(),
        notify_for: Default::default(),
        pinned_messages: Vec::new(),
    }
}

fn base_msg(chat: &ChatId, id: &str, sender: &str, outgoing: bool, ts: i64) -> MessageItem {
    MessageItem {
        id: MessageId::new(id),
        chat_id: chat.clone(),
        sender_id: UserId::new(sender),
        sender_name: if outgoing { "You".into() } else { "Ana".into() },
        outgoing,
        timestamp: ts,
        seq: 0,
        kind: MessageKind::Text("hi".into()),
        reply_to: None,
        reactions: Vec::new(),
        receipt: if outgoing {
            ReceiptState::Sent
        } else {
            ReceiptState::Delivered
        },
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

fn view_once_image(
    chat: &ChatId,
    id: &str,
    sender: &str,
    outgoing: bool,
    media_path: &Path,
    caption: &str,
) -> MessageItem {
    let mut item = base_msg(chat, id, sender, outgoing, now());
    item.view_once = true;
    item.kind = MessageKind::Image {
        media: MediaMeta {
            mime_type: "image/jpeg".into(),
            local_path: Some(media_path.to_path_buf()),
            status: MediaStatus::Ready,
            ..MediaMeta::default()
        },
        caption: Some(caption.to_owned()),
    };
    item
}

fn quoting_msg(chat: &ChatId, id: &str, target: &MessageId, secret: &str) -> MessageItem {
    let mut reply = base_msg(chat, id, ANA, false, now() + 1);
    reply.kind = MessageKind::Text("reply".into());
    reply.reply_to = Some(QuotedMessage {
        message_id: target.clone(),
        sender_name: "Ana".into(),
        preview: secret.to_owned(),
        thumbnail_path: None,
        remote_jid: None,
        from_me: false,
    });
    reply
}

fn bytes_contain(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|window| window == needle)
}

fn synthesize_tagged_mp4(path: &Path) -> bool {
    let status = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=blue:s=64x64:d=1",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=16000:cl=mono",
            "-t",
            "1",
            "-shortest",
            "-c:v",
            "mpeg4",
            "-c:a",
            "aac",
            "-metadata",
            "location=+40.6892-074.0445/",
            "-metadata",
            "title=SecretHome",
            "-metadata:s:v:0",
            "comment=PrivatePhone",
            "-y",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    status.is_ok_and(|s| s.success()) && path.is_file()
}

#[tokio::test]
async fn mark_view_once_opened_queues_played_offline_and_emits_redacted_quotes() {
    let (_dir, core, store, app) = sqlite_rig();
    std::fs::create_dir_all(&core.media_dir).unwrap();
    let dm = ChatId::new(ANA);
    let group = ChatId::new(GROUP_CHAT);
    store.upsert_chat(&chat_summary(&dm, ChatKind::Direct, 0)).unwrap();
    store.upsert_chat(&chat_summary(&group, ChatKind::Group, 0)).unwrap();

    let dm_file = core.media_dir.join("dm-vo.jpg");
    let group_file = core.media_dir.join("grp-vo.jpg");
    let out_file = core.media_dir.join("out-vo.jpg");
    std::fs::write(&dm_file, b"dm").unwrap();
    std::fs::write(&group_file, b"grp").unwrap();
    std::fs::write(&out_file, b"out").unwrap();

    let dm_vo = view_once_image(&dm, "VO-DM-1", ANA, false, &dm_file, "secret dm caption");
    let dm_quote = quoting_msg(&dm, "Q-DM-1", &dm_vo.id, "secret dm caption");
    let grp_vo = view_once_image(&group, "VO-GRP-1", ANA, false, &group_file, "secret grp");
    let out_vo = view_once_image(
        &dm,
        "VO-OUT-1",
        "15559999999@s.whatsapp.net",
        true,
        &out_file,
        "mine",
    );
    let normal = base_msg(&dm, "TXT-1", ANA, false, now());
    for item in [&dm_vo, &dm_quote, &grp_vo, &out_vo, &normal] {
        store.upsert_message(item).unwrap();
    }

    actions::mark_view_once_opened(core.clone(), None, dm.clone(), dm_vo.id.clone()).await;
    actions::mark_view_once_opened(core.clone(), None, dm.clone(), dm_vo.id.clone()).await;
    actions::mark_view_once_opened(core.clone(), None, group.clone(), grp_vo.id.clone()).await;
    actions::mark_view_once_opened(core.clone(), None, dm.clone(), out_vo.id.clone()).await;
    actions::mark_view_once_opened(core.clone(), None, dm.clone(), normal.id.clone()).await;

    assert!(store.get_message(&dm, &dm_vo.id).unwrap().unwrap().view_once_opened);
    let queued = store.list_offline_actions().unwrap();
    assert_eq!(queued.len(), 2);
    assert_eq!(queued[0].chat_id, dm);
    assert_eq!(
        queued[0].kind,
        OfflineActionKind::MarkPlayed {
            message_id: dm_vo.id.clone(),
            sender_jid: None,
        }
    );
    assert_eq!(queued[1].chat_id, group);
    assert_eq!(
        queued[1].kind,
        OfflineActionKind::MarkPlayed {
            message_id: grp_vo.id.clone(),
            sender_jid: Some(ANA.to_owned()),
        }
    );

    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::MessageUpserted(msg)
            if msg.id == dm_vo.id && msg.view_once_opened
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::MessageUpserted(msg)
            if msg.id == dm_quote.id
                && msg
                    .reply_to
                    .as_ref()
                    .is_some_and(|q| !q.preview.contains("secret dm caption"))
    )));
}

#[tokio::test]
async fn finish_view_once_media_scrubs_and_emits_redacted_quotes() {
    let (_dir, core, store, app) = sqlite_rig();
    std::fs::create_dir_all(&core.media_dir).unwrap();
    let dm = ChatId::new(ANA);
    store.upsert_chat(&chat_summary(&dm, ChatKind::Direct, 0)).unwrap();

    let media_path = core.media_dir.join("vo-finish.jpg");
    std::fs::write(&media_path, b"photo-bytes").unwrap();
    let vo = view_once_image(&dm, "VO-FIN-1", ANA, false, &media_path, "top secret");
    let quote = quoting_msg(&dm, "Q-FIN-1", &vo.id, "top secret");
    store.upsert_message(&vo).unwrap();
    store.upsert_message(&quote).unwrap();

    actions::finish_view_once_media(core, dm.clone(), vo.id.clone()).await;
    assert!(!media_path.exists());

    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::MessageUpserted(msg) if msg.id == vo.id
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::MessageUpserted(msg)
            if msg.id == quote.id
                && msg
                    .reply_to
                    .as_ref()
                    .is_some_and(|q| !q.preview.contains("top secret"))
    )));
}

#[tokio::test]
async fn mark_audio_played_allows_view_once_audio_and_queues_offline() {
    let (_dir, core, store, _app) = sqlite_rig();
    let dm = ChatId::new(ANA);
    let group = ChatId::new(GROUP_CHAT);
    store.upsert_chat(&chat_summary(&dm, ChatKind::Direct, 0)).unwrap();
    store.upsert_chat(&chat_summary(&group, ChatKind::Group, 0)).unwrap();

    let make_audio = |chat: &ChatId, id: &str, outgoing: bool, ptt: bool, view_once: bool| {
        let sender = if outgoing {
            "15559999999@s.whatsapp.net"
        } else {
            ANA
        };
        let mut msg = base_msg(chat, id, sender, outgoing, now());
        msg.view_once = view_once;
        msg.kind = MessageKind::Audio {
            media: MediaMeta {
                mime_type: "audio/ogg".into(),
                ..MediaMeta::default()
            },
            duration_secs: Some(3),
            ptt,
            waveform: Vec::new(),
        };
        msg
    };

    let dm_vo_audio = make_audio(&dm, "AUD-VO-DM", false, false, true);
    let grp_vo_audio = make_audio(&group, "AUD-VO-GRP", false, false, true);
    let dm_plain_audio = make_audio(&dm, "AUD-PLAIN", false, false, false);
    let out_vo_audio = make_audio(&dm, "AUD-VO-OUT", true, false, true);
    for item in [&dm_vo_audio, &grp_vo_audio, &dm_plain_audio, &out_vo_audio] {
        store.upsert_message(item).unwrap();
    }

    actions::mark_audio_played(core.clone(), None, dm.clone(), dm_vo_audio.id.clone()).await;
    actions::mark_audio_played(core.clone(), None, group.clone(), grp_vo_audio.id.clone()).await;
    actions::mark_audio_played(core.clone(), None, dm.clone(), dm_plain_audio.id.clone()).await;
    actions::mark_audio_played(core.clone(), None, dm.clone(), out_vo_audio.id.clone()).await;

    let queued = store.list_offline_actions().unwrap();
    assert_eq!(queued.len(), 2);
    assert_eq!(
        queued[0].kind,
        OfflineActionKind::MarkPlayed {
            message_id: dm_vo_audio.id,
            sender_jid: None,
        }
    );
    assert_eq!(
        queued[1].kind,
        OfflineActionKind::MarkPlayed {
            message_id: grp_vo_audio.id,
            sender_jid: Some(ANA.to_owned()),
        }
    );
}

#[tokio::test]
async fn offline_flush_executes_and_retries_mark_played() {
    let (_dir, core, store, _app) = sqlite_rig();
    let dm = ChatId::new(ANA);
    let group = ChatId::new(GROUP_CHAT);

    let (dm_jid, dm_sender) = parse_mark_played_target(&dm, None).unwrap();
    assert_eq!(dm_jid.to_non_ad_string(), ANA);
    assert!(dm_sender.is_none());
    let (grp_jid, grp_sender) = parse_mark_played_target(&group, Some(ANA)).unwrap();
    assert_eq!(grp_jid.to_non_ad_string(), GROUP_CHAT);
    assert_eq!(grp_sender.unwrap().to_non_ad_string(), ANA);
    assert!(parse_mark_played_target(&group, Some("not a valid jid")).is_err());

    let ok_kind = OfflineActionKind::MarkPlayed {
        message_id: MessageId::new("MP-OK"),
        sender_jid: Some(ANA.to_owned()),
    };
    store.enqueue_offline_action(&group, &ok_kind, 10).unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_exec = seen.clone();
    flush_offline_queue_with(core.clone(), || true, move |_, kind, _, _| {
        let seen = seen_exec.clone();
        async move {
            lock(&seen).push(kind);
            OfflineExecResult::Succeeded
        }
    })
    .await;
    assert_eq!(*lock(&seen), vec![ok_kind]);
    assert!(store.list_offline_actions().unwrap().is_empty());

    let retry_kind = OfflineActionKind::MarkPlayed {
        message_id: MessageId::new("MP-RETRY"),
        sender_jid: None,
    };
    store.enqueue_offline_action(&dm, &retry_kind, 20).unwrap();
    flush_offline_queue_with(core.clone(), || true, |_, _, _, _| async {
        OfflineExecResult::Failed("timed out".to_owned())
    })
    .await;
    let remaining = store.list_offline_actions().unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].attempts, 1);

    flush_offline_queue_with(core, || true, |_, _, _, _| async {
        OfflineExecResult::Failed("bad stanza".to_owned())
    })
    .await;
    assert!(store.list_offline_actions().unwrap().is_empty());
}

#[test]
fn expire_messages_purges_disappearing_comments_and_emits_events() {
    let (_dir, core, store, app) = sqlite_rig();
    let current = now();
    core.observe_authoritative_server_timestamp(current);
    let chat = ChatId::new(GROUP_CHAT);
    store.upsert_chat(&chat_summary(&chat, ChatKind::Group, 60)).unwrap();

    let parent_a = MessageId::new("POST-A");
    let parent_b = MessageId::new("POST-B");
    for parent in [&parent_a, &parent_b] {
        store
            .upsert_message(&base_msg(&chat, parent.as_str(), ANA, false, current - 200))
            .unwrap();
    }

    let make_comment = |id: &str, parent: &MessageId, ts: i64, exp: u32, start: i64| CommentItem {
        id: MessageId::new(id),
        chat_id: chat.clone(),
        parent_message_id: parent.clone(),
        sender_id: UserId::new(ANA),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: ts,
        text: id.to_owned(),
        ephemeral_expiration: exp,
        ephemeral_start: start,
    };

    store
        .upsert_community_comment(&make_comment("C-EXP-A", &parent_a, current - 120, 60, current - 120))
        .unwrap();
    store
        .upsert_community_comment(&make_comment("C-LIVE-A", &parent_a, current - 10, 60, current - 10))
        .unwrap();
    store
        .upsert_community_comment(&make_comment("C-EXP-B", &parent_b, current - 120, 60, current - 120))
        .unwrap();
    store
        .upsert_community_comment(&make_comment("C-PERM-B", &parent_b, current - 500, 0, 0))
        .unwrap();

    let expired_total = expire_messages(&core);
    assert_eq!(expired_total, 2);

    let left_a = store.list_community_comments(&chat, &parent_a).unwrap();
    assert_eq!(left_a.len(), 1);
    assert_eq!(left_a[0].id.as_str(), "C-LIVE-A");

    let left_b = store.list_community_comments(&chat, &parent_b).unwrap();
    assert_eq!(left_b.len(), 1);
    assert_eq!(left_b[0].id.as_str(), "C-PERM-B");

    let mut events = Vec::new();
    app.drain_events(&mut events);
    let loaded_a = events.iter().any(|event| matches!(
        event,
        BackendEvent::MessageCommentsLoaded { chat: c, parent_message_id, comments }
            if c == &chat && parent_message_id == &parent_a && comments.len() == 1
    ));
    let loaded_b = events.iter().any(|event| matches!(
        event,
        BackendEvent::MessageCommentsLoaded { chat: c, parent_message_id, comments }
            if c == &chat && parent_message_id == &parent_b && comments.len() == 1
    ));
    let count_events: Vec<_> = events
        .iter()
        .filter(|event| matches!(event, BackendEvent::CommentCountsUpdated { chat: c, .. } if c == &chat))
        .collect();
    assert!(loaded_a);
    assert!(loaded_b);
    assert_eq!(count_events.len(), 1);
}

#[tokio::test]
async fn strip_video_to_private_temp_strips_metadata_and_cleans_up() {
    let dir = TestDir::new();
    let cache = dir.path().join("cache");
    let src = dir.path().join("tagged.mp4");
    assert!(synthesize_tagged_mp4(&src), "ffmpeg failed to synthesize tagged mp4");

    let stripped = strip_video_to_private_temp(&cache, &src, "mp4")
        .await
        .expect("strip video");
    let temp_path = stripped.path().to_path_buf();
    assert!(temp_path.is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&temp_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    let clean_bytes = std::fs::read(&temp_path).unwrap();
    for secret in ["40.6892", "074.0445", "SecretHome", "PrivatePhone"] {
        assert!(
            !bytes_contain(&clean_bytes, secret.as_bytes()),
            "stripped temp leaked {secret}"
        );
    }
    drop(stripped);
    assert!(!temp_path.exists());

    let corrupt = dir.path().join("corrupt.mp4");
    std::fs::write(&corrupt, b"not a valid mp4").unwrap();
    assert!(strip_video_to_private_temp(&cache, &corrupt, "mp4").await.is_err());
    let leftovers: Vec<_> = std::fs::read_dir(&cache)
        .unwrap()
        .filter_map(|entry| entry.ok())
        .collect();
    assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");
}
