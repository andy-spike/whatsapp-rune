use std::os::unix::fs::PermissionsExt;

use super::super::test_support::*;
use crate::domain::{
    AppLockPasswordError, AppSettings, CHAT_LOCK_MIN_PASSCODE_LEN, LinkPreview, MediaMeta,
    MessageKind, chat_lock_passcode_error_message, create_private_dir,
    hash_chat_lock_passcode, is_legacy_chat_lock_hash, make_chat_lock_passcode,
    make_chat_lock_passcode_checked, new_chat_lock_salt, set_private_file,
    validate_new_chat_lock_passcode, verify_chat_lock_passcode, write_private_atomic,
};

#[test]
fn migrate_v43_to_v44_adds_wipe_pending_removes_view_once_fts_and_strips_opened_captions() {
    let dir = std::env::temp_dir().join(format!("wr-mig-v44-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        store.upsert_chat(&chat("c", 10)).unwrap();
        store.set_account_owner(&crate::storage::AccountOwner {
            pn: Some("1555@s.whatsapp.net".into()),
            lid: Some("100@lid".into()),
        }).unwrap();
        store.set_app_state_needs_resync(true).unwrap();

        let mut plain = text("plain", 10, "plain searchable token");
        plain.chat_id = c();
        let mut vo_opened_img = image("vo-img", "opened secret photo");
        vo_opened_img.view_once = true;
        vo_opened_img.view_once_opened = true;
        let mut vo_opened_vid = message(
            "vo-vid",
            12,
            MessageKind::Video {
                media: MediaMeta::default(),
                caption: Some("opened secret video".into()),
                duration_secs: Some(3),
                gif_playback: false,
                ptv: false,
            },
        );
        vo_opened_vid.view_once = true;
        vo_opened_vid.view_once_opened = true;
        let mut vo_opened_doc = message(
            "vo-doc",
            13,
            MessageKind::Document {
                media: MediaMeta::default(),
                file_name: "secret.pdf".into(),
                caption: Some("opened secret doc".into()),
            },
        );
        vo_opened_doc.view_once = true;
        vo_opened_doc.view_once_opened = true;
        let mut vo_unopened = image("vo-unopened", "unopened caption stays");
        vo_unopened.view_once = true;
        vo_unopened.view_once_opened = false;
        vo_unopened.link_preview = Some(LinkPreview {
            url: "https://example.com".into(),
            title: None,
            description: None,
            canonical_url: None,
            thumbnail_path: None,
        });
        store
            .upsert_messages(&[plain, vo_opened_img, vo_opened_vid, vo_opened_doc, vo_unopened])
            .unwrap();

        store
            .conn()
            .execute_batch(
                "INSERT INTO messages_fts (rowid, chat_id, message_id, body)
                 SELECT row_id, chat_id, id, 'leaked view once token'
                 FROM messages WHERE view_once = 1;
                 ALTER TABLE account_meta DROP COLUMN wipe_pending;
                 PRAGMA user_version = 43;",
            )
            .unwrap();
    }

    let reopened = SqliteChatStore::open(&path).unwrap();
    {
        let conn = reopened.conn();
        let version: u32 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let has_col: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('account_meta') WHERE name = 'wipe_pending')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(has_col);
        let vo_fts_rows: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM messages_fts
                 WHERE rowid IN (SELECT row_id FROM messages WHERE view_once = 1)",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(vo_fts_rows, 0);
    }
    assert!(!reopened.get_wipe_flags().unwrap().wipe_media);
    assert!(reopened.get_app_state_needs_resync().unwrap());
    assert_eq!(
        reopened.get_account_owner().unwrap().unwrap().pn.as_deref(),
        Some("1555@s.whatsapp.net")
    );
    assert_eq!(reopened.search_messages("plain", None, 10).unwrap().len(), 1);
    assert!(reopened.search_messages("leaked", None, 10).unwrap().is_empty());
    let MessageKind::Image { caption, .. } = reopened.get_message(&c(), &m("vo-img")).unwrap().unwrap().kind else {
        panic!("expected image");
    };
    assert!(caption.is_none());
    let MessageKind::Video { caption, .. } = reopened.get_message(&c(), &m("vo-vid")).unwrap().unwrap().kind else {
        panic!("expected video");
    };
    assert!(caption.is_none());
    let MessageKind::Document { caption, .. } = reopened.get_message(&c(), &m("vo-doc")).unwrap().unwrap().kind else {
        panic!("expected document");
    };
    assert!(caption.is_none());
    let MessageKind::Image { caption, .. } = reopened.get_message(&c(), &m("vo-unopened")).unwrap().unwrap().kind else {
        panic!("expected unopened image");
    };
    assert_eq!(caption.as_deref(), Some("unopened caption stays"));
    drop(reopened);

    let again = SqliteChatStore::open(&path).unwrap();
    assert!(!again.get_wipe_flags().unwrap().wipe_media);
    drop(again);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn platform_fs_helpers_enforce_private_permissions_and_atomic_write() {
    let dir = std::env::temp_dir().join(format!("wr-platform-fs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let private_dir = dir.join("nested/private");
    create_private_dir(&private_dir).unwrap();
    assert_eq!(
        std::fs::metadata(&private_dir).unwrap().permissions().mode() & 0o777,
        0o700
    );

    let target = private_dir.join("secret.bin");
    write_private_atomic(&target, b"first payload").unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), b"first payload");
    assert_eq!(
        std::fs::metadata(&target).unwrap().permissions().mode() & 0o777,
        0o600
    );
    write_private_atomic(&target, b"updated").unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), b"updated");
    assert_eq!(std::fs::read_dir(&private_dir).unwrap().count(), 1);

    let loose = private_dir.join("loose.bin");
    std::fs::write(&loose, b"x").unwrap();
    std::fs::set_permissions(&loose, std::fs::Permissions::from_mode(0o644)).unwrap();
    set_private_file(&loose).unwrap();
    assert_eq!(
        std::fs::metadata(&loose).unwrap().permissions().mode() & 0o777,
        0o600
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn chat_lock_validation_argon2id_only_and_settings_defaults() {
    assert_eq!(CHAT_LOCK_MIN_PASSCODE_LEN, 4);
    assert_eq!(
        validate_new_chat_lock_passcode("123", "123"),
        Err(AppLockPasswordError::TooShort)
    );
    assert_eq!(
        validate_new_chat_lock_passcode("1234", "5678"),
        Err(AppLockPasswordError::Mismatch)
    );
    assert_eq!(validate_new_chat_lock_passcode("1234", "1234"), Ok(()));
    assert_eq!(
        chat_lock_passcode_error_message(AppLockPasswordError::TooShort),
        "Use at least 4 characters"
    );
    assert_eq!(
        chat_lock_passcode_error_message(AppLockPasswordError::Mismatch),
        "Passcodes do not match"
    );
    assert_eq!(
        chat_lock_passcode_error_message(AppLockPasswordError::HashFailed),
        "Couldn't save the passcode. Try again."
    );

    let (hash, salt) = make_chat_lock_passcode("2468");
    assert!(!is_legacy_chat_lock_hash(&hash));
    assert!(salt.is_empty());
    assert!(verify_chat_lock_passcode("2468", &hash, &salt));
    assert!(!verify_chat_lock_passcode("0000", &hash, &salt));
    let (checked_hash, checked_salt) = make_chat_lock_passcode_checked("1357").unwrap();
    assert!(!is_legacy_chat_lock_hash(&checked_hash));
    assert!(checked_salt.is_empty());
    assert!(verify_chat_lock_passcode("1357", &checked_hash, &checked_salt));

    let legacy_salt = new_chat_lock_salt();
    let legacy_hash = hash_chat_lock_passcode("9876", &legacy_salt);
    assert!(is_legacy_chat_lock_hash(&legacy_hash));
    assert!(verify_chat_lock_passcode("9876", &legacy_hash, &legacy_salt));

    let settings = AppSettings::default();
    assert_eq!(settings.chat_lock_failed_attempts, 0);
    assert_eq!(settings.chat_lock_lockout_until, 0);
    let round_trip: AppSettings = serde_json::from_str("{}").unwrap();
    assert_eq!(round_trip.chat_lock_failed_attempts, 0);
    assert_eq!(round_trip.chat_lock_lockout_until, 0);
}
