use std::path::Path;

use rusqlite::Connection;

use super::super::test_support::*;
use super::steps_v46::migrate_v45_to_v46;
use crate::bridge::{self, BackendEvent, UiCommand};
use crate::domain::*;
use crate::storage::{AccountOwner, WipeFlags};

#[test]
fn migrate_v45_to_v46_adds_wipe_db_clears_view_once_sha_and_redacts_replies() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v46-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        store.upsert_chat(&chat("c", 100)).unwrap();
        store
            .set_account_owner(&AccountOwner {
                pn: Some("1555@s.whatsapp.net".into()),
                lid: Some("100@lid".into()),
            })
            .unwrap();
        let mut vo_img = image("vo-img", "secret caption");
        vo_img.view_once = true;
        vo_img.kind.media_mut().unwrap().thumbnail_path = Some("/m/vo.thumb.jpg".into());
        let mut vo_vid = message(
            "vo-vid",
            2,
            MessageKind::Video {
                media: MediaMeta::default(),
                caption: Some("secret video".into()),
                duration_secs: Some(5),
                gif_playback: false,
                ptv: false,
            },
        );
        vo_vid.view_once = true;
        let mut normal_img = image("norm-img", "public caption");
        normal_img.kind.media_mut().unwrap().thumbnail_path = Some("/m/norm.thumb.jpg".into());
        let mut reply_vo = text("r-vo", 10, "reply to vo");
        reply_vo.reply_to = Some(QuotedMessage {
            message_id: m("vo-img"),
            sender_name: "Ana".into(),
            preview: "secret caption".into(),
            thumbnail_path: Some("/m/vo.thumb.jpg".into()),
            remote_jid: None,
            from_me: false,
        });
        let mut reply_vo_vid = text("r-vo-vid", 11, "reply to vo vid");
        reply_vo_vid.reply_to = Some(QuotedMessage {
            message_id: m("vo-vid"),
            sender_name: "Ana".into(),
            preview: "secret video".into(),
            thumbnail_path: Some("/m/vo-vid.thumb.jpg".into()),
            remote_jid: None,
            from_me: false,
        });
        let mut reply_norm = text("r-norm", 12, "reply to norm");
        reply_norm.reply_to = Some(QuotedMessage {
            message_id: m("norm-img"),
            sender_name: "Ana".into(),
            preview: "public caption".into(),
            thumbnail_path: Some("/m/norm.thumb.jpg".into()),
            remote_jid: None,
            from_me: false,
        });
        store
            .upsert_messages(&[vo_img, vo_vid, normal_img, reply_vo, reply_vo_vid, reply_norm])
            .unwrap();
        let conn = store.conn();
        conn.execute(
            "UPDATE messages SET media_sha256 = ?1 WHERE id IN ('vo-img', 'norm-img')",
            [&[0x55u8; 32][..]],
        )
        .unwrap();
        conn.execute_batch(
            "ALTER TABLE account_meta DROP COLUMN wipe_db;
             PRAGMA user_version = 45;",
        )
        .unwrap();
    }
    let reopened = SqliteChatStore::open(&path).unwrap();
    {
        let mut conn = reopened.conn();
        let version: u32 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let vo_sha: Option<Vec<u8>> = conn
            .query_row(
                "SELECT media_sha256 FROM messages WHERE chat_id = 'c' AND id = 'vo-img'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let norm_sha: Option<Vec<u8>> = conn
            .query_row(
                "SELECT media_sha256 FROM messages WHERE chat_id = 'c' AND id = 'norm-img'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(vo_sha.is_none());
        assert_eq!(norm_sha, Some(vec![0x55u8; 32]));
        let tx = conn.transaction().unwrap();
        migrate_v45_to_v46(&tx).unwrap();
        tx.commit().unwrap();
    }
    let r_vo = reopened.get_message(&c(), &m("r-vo")).unwrap().unwrap().reply_to.unwrap();
    assert_eq!(r_vo.preview, "Photo");
    assert!(r_vo.thumbnail_path.is_none());
    let r_vo_vid = reopened.get_message(&c(), &m("r-vo-vid")).unwrap().unwrap().reply_to.unwrap();
    assert_eq!(r_vo_vid.preview, "Video");
    assert!(r_vo_vid.thumbnail_path.is_none());
    let r_norm = reopened.get_message(&c(), &m("r-norm")).unwrap().unwrap().reply_to.unwrap();
    assert_eq!(r_norm.preview, "public caption");
    assert_eq!(r_norm.thumbnail_path.as_deref(), Some(Path::new("/m/norm.thumb.jpg")));
    assert_eq!(reopened.get_wipe_flags().unwrap(), WipeFlags::default());
    assert!(!reopened.get_wipe_flags().unwrap().any());
    drop(reopened);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn v46_schema_matches_migrated_v45_account_meta_columns() {
    let dir = std::env::temp_dir().join(format!("wr-v46-parity-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let fresh_path = dir.join("fresh.db");
    let old_path = dir.join("old.db");
    let _ = SqliteChatStore::open(&fresh_path).unwrap();
    {
        let old = SqliteChatStore::open(&old_path).unwrap();
        old.conn()
            .execute_batch(
                "ALTER TABLE account_meta DROP COLUMN wipe_db;
                 PRAGMA user_version = 45;",
            )
            .unwrap();
    }
    let _ = SqliteChatStore::open(&old_path).unwrap();
    let cols = |p: &Path| -> Vec<String> {
        let conn = Connection::open(p).unwrap();
        let mut stmt = conn.prepare("PRAGMA table_info(account_meta)").unwrap();
        stmt.query_map([], |r| {
            Ok(format!(
                "{}|{}|{}|{:?}|{}",
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, i64>(5)?
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
    };
    assert_eq!(cols(&fresh_path), cols(&old_path));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn granular_wipe_flags_transition_independently() {
    let store = store();
    assert_eq!(store.get_wipe_flags().unwrap(), WipeFlags::default());
    assert!(!store.get_wipe_flags().unwrap().any());

    store.begin_logout_wipe().unwrap();
    assert_eq!(
        store.get_wipe_flags().unwrap(),
        WipeFlags {
            wipe_db: true,
            wipe_session: true,
            wipe_media: true,
        }
    );
    assert!(store.get_wipe_flags().unwrap().any());

    store.clear_account_data().unwrap();
    assert_eq!(
        store.get_wipe_flags().unwrap(),
        WipeFlags {
            wipe_db: false,
            wipe_session: true,
            wipe_media: true,
        }
    );

    store.clear_wipe_session().unwrap();
    assert_eq!(
        store.get_wipe_flags().unwrap(),
        WipeFlags {
            wipe_db: false,
            wipe_session: false,
            wipe_media: true,
        }
    );
    assert!(store.get_wipe_flags().unwrap().any());

    store.clear_wipe_media().unwrap();
    assert_eq!(store.get_wipe_flags().unwrap(), WipeFlags::default());
    assert!(!store.get_wipe_flags().unwrap().any());

    store.begin_logout_wipe().unwrap();
    let mut flags = store.get_wipe_flags().unwrap();
    flags.wipe_media = true;
    store.set_wipe_flags(flags).unwrap();
    assert_eq!(
        store.get_wipe_flags().unwrap(),
        WipeFlags {
            wipe_db: true,
            wipe_session: true,
            wipe_media: true,
        }
    );
    store.set_wipe_flags(WipeFlags::default()).unwrap();
    assert_eq!(store.get_wipe_flags().unwrap(), WipeFlags::default());
}

#[test]
fn quote_redaction_and_monotonic_poll_and_event_updates() {
    let mut vo = image("vo1", "secret");
    vo.view_once = true;
    vo.kind.media_mut().unwrap().thumbnail_path = Some("/m/vo.thumb.jpg".into());
    vo.kind.media_mut().unwrap().local_path = Some("/m/vo.jpg".into());
    let quote = QuotedMessage::from_message(&vo, "Ana");
    assert_eq!(quote.preview, "Photo");
    assert!(quote.thumbnail_path.is_none());

    let mut norm = image("n1", "shown");
    norm.kind.media_mut().unwrap().thumbnail_path = Some("/m/n.thumb.jpg".into());
    let norm_quote = QuotedMessage::from_message(&norm, "Ana");
    assert_eq!(norm_quote.preview, "shown");
    assert_eq!(norm_quote.thumbnail_path.as_deref(), Some(Path::new("/m/n.thumb.jpg")));

    let mut poll = MessageKind::Poll {
        question: "Lunch?".into(),
        options: vec![PollOption { name: "A".into() }, PollOption { name: "B".into() }],
        selectable_count: 1,
        is_quiz: false,
        correct_option: None,
        votes: Vec::new(),
    };
    let voter = UserId::new("u1");
    assert!(poll.apply_poll_vote(PollVote {
        voter_id: voter.clone(),
        voter_name: None,
        selected: vec!["A".into()],
        timestamp: 200,
    }));
    assert!(!poll.apply_poll_vote(PollVote {
        voter_id: voter.clone(),
        voter_name: None,
        selected: vec!["B".into()],
        timestamp: 100,
    }));
    assert!(poll.apply_poll_vote(PollVote {
        voter_id: voter.clone(),
        voter_name: None,
        selected: vec!["B".into()],
        timestamp: 250,
    }));
    let MessageKind::Poll { votes, .. } = poll else { panic!("expected poll") };
    assert_eq!(votes.len(), 1);
    assert_eq!(votes[0].selected, vec!["B"]);
    assert_eq!(votes[0].timestamp, 250);

    let mut event = MessageKind::Event {
        name: "Standup".into(),
        description: None,
        start_time: 1000,
        end_time: None,
        location_name: None,
        location_address: None,
        join_link: None,
        canceled: false,
        extra_guests_allowed: false,
        responses: Vec::new(),
    };
    assert!(event.apply_event_rsvp(EventRsvp {
        user_id: voter.clone(),
        user_name: None,
        status: EventRsvpStatus::Going,
        extra_guests: 0,
        timestamp: 200,
    }));
    assert!(!event.apply_event_rsvp(EventRsvp {
        user_id: voter.clone(),
        user_name: None,
        status: EventRsvpStatus::NotGoing,
        extra_guests: 0,
        timestamp: 150,
    }));
    assert!(event.apply_event_rsvp(EventRsvp {
        user_id: voter,
        user_name: None,
        status: EventRsvpStatus::Maybe,
        extra_guests: 1,
        timestamp: 300,
    }));
    let MessageKind::Event { responses, .. } = event else { panic!("expected event") };
    assert_eq!(responses.len(), 1);
    assert_eq!(responses[0].status, EventRsvpStatus::Maybe);
    assert_eq!(responses[0].timestamp, 300);
}

#[tokio::test]
async fn app_bridge_tags_commands_with_account_epoch_bumped_on_logout() {
    let (app, mut worker) = bridge::channel(None);
    assert!(app.send(UiCommand::Shutdown));
    assert_eq!(worker.recv_command_with_epoch().await.map(|(e, _)| e), Some(0));

    assert!(worker.emit(BackendEvent::LoggedOut));
    let mut events = Vec::new();
    assert!(app.drain_events(&mut events));
    assert_eq!(events.len(), 1);

    assert!(app.send(UiCommand::Shutdown));
    assert_eq!(worker.recv_command_with_epoch().await.map(|(e, _)| e), Some(1));

    assert!(worker.emit(BackendEvent::LoggedOut));
    assert!(worker.emit(BackendEvent::LoggedOut));
    assert!(app.drain_events(&mut events));
    assert!(app.send(UiCommand::Shutdown));
    assert_eq!(worker.recv_command_with_epoch().await.map(|(e, _)| e), Some(3));
}
