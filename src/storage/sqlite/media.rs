use super::SqliteChatStore;
use std::path::{Path, PathBuf};

use rusqlite::params;

use super::sql::{path_text, to_json};
use crate::domain::{
    ChatId, MediaStatus, MessageId, MessageItem, MessageKind, message_urls,
};
use crate::storage::Result;

pub(super) fn update_media(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
    status: &MediaStatus,
    local_path: Option<&Path>,
    thumbnail_path: Option<&Path>,
) -> Result<bool> {
    let changed = store.conn().execute(
        "UPDATE messages SET media_status_json = ?3,
             media_local_path = COALESCE(?4, media_local_path),
             media_thumbnail_path = COALESCE(?5, media_thumbnail_path)
         WHERE chat_id = ?1 AND id = ?2",
        params![
            chat.0,
            id.0,
            to_json(status)?,
            path_text(local_path)?,
            path_text(thumbnail_path)?,
        ],
    )?;
    Ok(changed > 0)
}

pub(super) fn clear_media_path(store: &SqliteChatStore, path: &Path) -> Result<usize> {
    let Some(text) = path_text(Some(path))? else {
        return Ok(0);
    };
    let status = to_json(&MediaStatus::NotDownloaded)?;
    let updated = store.conn().execute(
        "UPDATE messages
         SET media_local_path = NULL, media_status_json = ?2
         WHERE media_local_path = ?1",
        params![text, status],
    )?;
    Ok(updated)
}

pub(super) fn irreplaceable_media_paths(store: &SqliteChatStore) -> Result<Vec<PathBuf>> {
    let conn = store.conn();
    let mut stmt = conn.prepare(
        "SELECT media_local_path FROM messages
         WHERE media_local_path IS NOT NULL AND raw_proto IS NULL",
    )?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(PathBuf::from(row?));
    }
    Ok(out)
}

pub(super) fn message_in_gallery(message: &MessageItem) -> bool {
    if message.deleted {
        return false;
    }
    matches!(
        message.kind,
        MessageKind::Image { .. } | MessageKind::Video { .. } | MessageKind::Document { .. }
    ) || message.link_preview.is_some()
        || !message_urls(message).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::*;
    use crate::storage::sqlite::test_support::*;
    #[test]
    fn media_paths_survive_replacement_and_update() {
        let store = store();
        let original = image("1", "cat");
        store.upsert_message(&original).unwrap();
        let (local, thumb) = (Path::new("/m/f.jpg"), Path::new("/m/t.jpg"));
        assert!(
            store
                .update_media(&c(), &m("1"), &MediaStatus::Ready, Some(local), Some(thumb))
                .unwrap()
        );
        store
            .upsert_messages(std::slice::from_ref(&original))
            .unwrap();

        let media = |store: &SqliteChatStore| {
            let item = store.get_message(&c(), &m("1")).unwrap().unwrap();
            item.kind.media().unwrap().clone()
        };
        let saved = media(&store);
        assert_eq!(saved.local_path, Some(PathBuf::from(local)));
        assert_eq!(saved.thumbnail_path, Some(PathBuf::from(thumb)));
        assert_eq!(saved.status, MediaStatus::Ready);

        let failed = MediaStatus::Failed("nope".into());
        store
            .update_media(&c(), &m("1"), &failed, None, None)
            .unwrap();
        assert_eq!(media(&store).status, failed);
        assert_eq!(media(&store).local_path, Some(PathBuf::from(local)));

        let mut replaced = original;
        replaced.kind.media_mut().unwrap().local_path = Some("/m/new.jpg".into());
        store.upsert_message(&replaced).unwrap();
        assert_eq!(media(&store).local_path, Some("/m/new.jpg".into()));
        assert!(
            !store
                .update_media(&c(), &m("none"), &MediaStatus::Ready, None, None)
                .unwrap()
        );
    }
}
