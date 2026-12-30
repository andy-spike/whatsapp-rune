use super::*;
use crate::bridge;
use crate::domain::{
    EventRsvpStatus, MessageId, MessageItem, MessageKind, PollOption, ReceiptState,
    ScheduledMessageItem, ScheduledState, UserId,
};
use crate::media::test_dir::TestDir;
use crate::storage::{ChatStore, OfflineActionKind, SqliteChatStore};
use crate::whatsapp::actions::channel_admin::extract_video_thumbnail_bytes;
use crate::whatsapp::actions::offline::{
    CancelScheduledOutcome, apply_scheduled_cancel_outcome, classify_scheduled_ack,
};
use crate::whatsapp::actions::profile::validate_avatar_url;
use crate::whatsapp::test_support::*;
use std::sync::Arc;
use whatsapp_rust::ScheduledAcknowledgement;

fn sqlite_rig() -> (TestDir, Arc<Core>, Arc<SqliteChatStore>) {
    let dir = TestDir::new();
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, worker) = bridge::channel(None);
    let core = Arc::new(Core::new(
        store.clone(),
        worker.sink(),
        dir.path().join("cache"),
    ));
    core.set_own(jid::parse("15559999999@s.whatsapp.net").as_ref(), None);
    (dir, core, store)
}

fn scheduled_item(chat: &ChatId, id: &str) -> ScheduledMessageItem {
    ScheduledMessageItem {
        id: MessageId::new(id),
        chat_id: chat.clone(),
        preview: "later".into(),
        send_at: now() + 3_600,
        reveal_key_id: format!("rk-{id}"),
        reveal_key: vec![1, 2, 3],
        created_at: now(),
        state: ScheduledState::Scheduled,
        ephemeral_expiration: 0,
    }
}

#[test]
fn m1_scheduled_cancel_preserves_retry_on_indeterminate_and_clears_on_accepted_or_rejected() {
    assert_eq!(
        classify_scheduled_ack(&ScheduledAcknowledgement::Accepted),
        CancelScheduledOutcome::Accepted
    );
    assert_eq!(
        classify_scheduled_ack(&ScheduledAcknowledgement::Rejected {
            code: "404".into()
        }),
        CancelScheduledOutcome::Rejected
    );
    assert_eq!(
        classify_scheduled_ack(&ScheduledAcknowledgement::Indeterminate),
        CancelScheduledOutcome::Indeterminate
    );

    let (_dir, core, store) = sqlite_rig();
    let chat = ChatId::new(ANA);

    let item_i = scheduled_item(&chat, "SCH-IND");
    store.save_scheduled_message(&item_i).unwrap();
    let q_ind = store
        .enqueue_offline_action(
            &chat,
            &OfflineActionKind::CancelScheduled {
                message_id: item_i.id.clone(),
                reveal_key_id: item_i.reveal_key_id.clone(),
            },
            10,
        )
        .unwrap();
    let step_i = apply_scheduled_cancel_outcome(
        &core,
        &item_i,
        Some(q_ind),
        Ok(CancelScheduledOutcome::Indeterminate),
    );
    assert_eq!(step_i.pending_cancels, 1);
    assert_eq!(step_i.failed_scheduled, 0);
    assert!(!step_i.cancel_queue_failed);
    assert!(!step_i.changed);
    assert!(
        store
            .list_offline_actions()
            .unwrap()
            .iter()
            .any(|row| row.id == q_ind)
    );
    assert!(store.get_scheduled_message(&item_i.id).unwrap().is_some());

    let step_i_unqueued = apply_scheduled_cancel_outcome(
        &core,
        &item_i,
        None,
        Ok(CancelScheduledOutcome::Indeterminate),
    );
    assert_eq!(step_i_unqueued.pending_cancels, 0);
    assert_eq!(step_i_unqueued.failed_scheduled, 1);
    assert!(step_i_unqueued.cancel_queue_failed);

    let item_r = scheduled_item(&chat, "SCH-REJ");
    store.save_scheduled_message(&item_r).unwrap();
    let q_rej = store
        .enqueue_offline_action(
            &chat,
            &OfflineActionKind::CancelScheduled {
                message_id: item_r.id.clone(),
                reveal_key_id: item_r.reveal_key_id.clone(),
            },
            11,
        )
        .unwrap();
    let step_r = apply_scheduled_cancel_outcome(
        &core,
        &item_r,
        Some(q_rej),
        Ok(CancelScheduledOutcome::Rejected),
    );
    assert_eq!(step_r.pending_cancels, 0);
    assert_eq!(step_r.failed_scheduled, 1);
    assert!(!step_r.cancel_queue_failed);
    assert!(!step_r.changed);
    assert!(
        !store
            .list_offline_actions()
            .unwrap()
            .iter()
            .any(|row| row.id == q_rej)
    );
    assert!(store.get_scheduled_message(&item_r.id).unwrap().is_some());

    let item_a = scheduled_item(&chat, "SCH-ACC");
    store.save_scheduled_message(&item_a).unwrap();
    let q_acc = store
        .enqueue_offline_action(
            &chat,
            &OfflineActionKind::CancelScheduled {
                message_id: item_a.id.clone(),
                reveal_key_id: item_a.reveal_key_id.clone(),
            },
            12,
        )
        .unwrap();
    let step_a = apply_scheduled_cancel_outcome(
        &core,
        &item_a,
        Some(q_acc),
        Ok(CancelScheduledOutcome::Accepted),
    );
    assert_eq!(step_a.pending_cancels, 0);
    assert_eq!(step_a.failed_scheduled, 0);
    assert!(!step_a.cancel_queue_failed);
    assert!(step_a.changed);
    assert!(
        !store
            .list_offline_actions()
            .unwrap()
            .iter()
            .any(|row| row.id == q_acc)
    );
    assert!(store.get_scheduled_message(&item_a.id).unwrap().is_none());
}

#[test]
fn l5_own_poll_vote_and_event_rsvp_use_effective_now() {
    let (_dir, core, store) = sqlite_rig();
    let chat = ChatId::new(ANA);
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();

    let server_ts = now() - 86_400;
    core.observe_authoritative_server_timestamp(server_ts);
    let expected = core.effective_now();
    assert!((expected - server_ts).abs() <= 2);

    let poll_id = MessageId::new("POLL-R13");
    store
        .upsert_message(&MessageItem {
            id: poll_id.clone(),
            chat_id: chat.clone(),
            sender_id: UserId::new(ANA),
            sender_name: "Ana".into(),
            outgoing: false,
            timestamp: server_ts - 10,
            seq: 0,
            kind: MessageKind::Poll {
                question: "Lunch?".into(),
                options: vec![
                    PollOption { name: "Tacos".into() },
                    PollOption { name: "Sushi".into() },
                ],
                selectable_count: 1,
                is_quiz: false,
                correct_option: None,
                votes: Vec::new(),
            },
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
        })
        .unwrap();
    apply_local_poll_vote(&core, &chat, &poll_id, vec!["Tacos".into()]);
    let saved_poll = store.get_message(&chat, &poll_id).unwrap().unwrap();
    let MessageKind::Poll { votes, .. } = saved_poll.kind else {
        panic!("expected poll");
    };
    assert_eq!(votes.len(), 1);
    assert!((votes[0].timestamp - server_ts).abs() <= 2);

    let event_id = MessageId::new("EVT-R13");
    store
        .upsert_message(&MessageItem {
            id: event_id.clone(),
            chat_id: chat.clone(),
            sender_id: UserId::new(ANA),
            sender_name: "Ana".into(),
            outgoing: false,
            timestamp: server_ts - 10,
            seq: 0,
            kind: event_kind(
                "Sync".into(),
                None,
                server_ts + 3_600,
                None,
                None,
                None,
                false,
            ),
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
        })
        .unwrap();
    apply_local_event_rsvp(&core, &chat, &event_id, EventRsvpStatus::Going, 0);
    let saved_event = store.get_message(&chat, &event_id).unwrap().unwrap();
    let MessageKind::Event { responses, .. } = saved_event.kind else {
        panic!("expected event");
    };
    assert_eq!(responses.len(), 1);
    assert!((responses[0].timestamp - server_ts).abs() <= 2);
}

#[test]
fn l1_validate_avatar_url_allows_public_https_and_rejects_unsafe_targets() {
    assert!(validate_avatar_url("https://pps.whatsapp.net/v/t61.24694-24/photo.jpg?ccb=11-4").is_ok());
    assert!(validate_avatar_url("https://pps.whatsapp.net:443/avatar.jpg").is_ok());

    for rejected in [
        "",
        "http://pps.whatsapp.net/v/t61.24694-24/photo.jpg",
        "https://127.0.0.1/photo.jpg",
        "https://10.0.0.1/photo.jpg",
        "https://172.16.0.1/photo.jpg",
        "https://192.168.1.1/photo.jpg",
        "https://[::1]/photo.jpg",
        "https://[::ffff:127.0.0.1]/photo.jpg",
        "https://169.254.169.254/latest/meta-data",
        "https://localhost/photo.jpg",
        "https://LOCALHOST./photo.jpg",
        "https://sub.localhost/photo.jpg",
        "https://printer.local/photo.jpg",
        "https://service.internal/photo.jpg",
        "https:///photo.jpg",
        "https://user:pass@pps.whatsapp.net/photo.jpg",
        "https://[fe80::1%25eth0]/photo.jpg",
    ] {
        assert!(
            validate_avatar_url(rejected).is_err(),
            "expected rejected avatar url: {rejected}"
        );
    }
}

#[test]
fn m5_extract_video_thumbnail_bytes_cleans_up_on_invalid_input() {
    let dir = TestDir::new();
    let cache = dir.path().join("cache");
    let missing = dir.path().join("missing.mp4");
    assert!(extract_video_thumbnail_bytes(&cache, &missing).is_none());
    assert!(!cache.exists() || std::fs::read_dir(&cache).unwrap().count() == 0);
}
