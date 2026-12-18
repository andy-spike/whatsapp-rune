use super::*;
use crate::storage::sqlite::test_support::*;

#[test]
fn history_sync_staging_is_idempotent_rejects_conflicts_and_reclaims_blobs() {
    let store = store();
    let key = StagedHistoryKey {
        chat: "me@s.whatsapp.net".into(),
        sender: "me@s.whatsapp.net".into(),
        id: "sync-1".into(),
    };
    let meta = StagedHistoryMeta {
        sync_type: Some(0),
        chunk_order: Some(1),
        progress: Some(40),
        session_id: Some("session-1".into()),
    };
    let notification = b"notification-bytes".to_vec();
    store
        .stage_history_notification(&key, &meta, &notification, 100)
        .unwrap();
    store
        .stage_history_notification(&key, &meta, &notification, 101)
        .unwrap();
    assert!(matches!(
        store.stage_history_notification(&key, &meta, b"other", 102),
        Err(StorageError::Corrupt(_))
    ));
    assert_eq!(
        store
            .list_pending_staged_history_notifications(200)
            .unwrap(),
        vec![StagedHistoryNotification {
            key: key.clone(),
            notification: notification.clone(),
            created_at: 100,
        }]
    );

    let compressed = b"compressed-chunk-bytes".to_vec();
    let chunk_meta = StagedHistoryMeta {
        sync_type: Some(0),
        chunk_order: Some(2),
        progress: Some(55),
        session_id: Some("session-2".into()),
    };
    store
        .stage_history_chunk(&key, &chunk_meta, &compressed, 110)
        .unwrap();
    store
        .stage_history_chunk(&key, &chunk_meta, &compressed, 111)
        .unwrap();
    assert!(matches!(
        store.stage_history_chunk(&key, &chunk_meta, b"different", 112),
        Err(StorageError::Corrupt(_))
    ));
    assert_eq!(
        store.list_pending_staged_history_chunks().unwrap(),
        vec![StagedHistoryChunk {
            key: key.clone(),
            meta: chunk_meta.clone(),
            compressed: compressed.clone(),
        }]
    );
    assert!(
        store
            .list_pending_staged_history_notifications(200)
            .unwrap()
            .is_empty()
    );

    let hash = crate::storage::sha256_hex(&compressed);
    assert_eq!(
        store.mark_staged_history_ingested_by_hash(&hash).unwrap(),
        1
    );
    assert!(
        store
            .list_pending_staged_history_chunks()
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .list_pending_staged_history_notifications(200)
            .unwrap()
            .is_empty()
    );
    let blobs: (Option<Vec<u8>>, Option<Vec<u8>>) = store
        .conn()
        .query_row(
            "SELECT notification, compressed FROM history_sync_staging
             WHERE chat = ?1 AND sender = ?2 AND id = ?3",
            [&key.chat, &key.sender, &key.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(blobs, (None, None));
    assert!(matches!(
        store.stage_history_notification(&key, &meta, b"other", 120),
        Err(StorageError::Corrupt(_))
    ));
    assert!(matches!(
        store.stage_history_chunk(&key, &chunk_meta, b"different", 120),
        Err(StorageError::Corrupt(_))
    ));
    assert_eq!(
        store.mark_staged_history_ingested_by_hash(&hash).unwrap(),
        0
    );

    let second = StagedHistoryKey {
        id: "sync-2".into(),
        ..key.clone()
    };
    store
        .stage_history_chunk(&second, &chunk_meta, b"chunk-two", 130)
        .unwrap();
    assert!(store.mark_staged_history_ingested_by_key(&second).unwrap());
    assert!(!store.mark_staged_history_ingested_by_key(&second).unwrap());
    assert!(
        store
            .list_pending_staged_history_chunks()
            .unwrap()
            .is_empty()
    );

    store.clear_account_data().unwrap();
    assert_eq!(count(&store, "history_sync_staging"), 0);
}
