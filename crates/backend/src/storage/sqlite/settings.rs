use super::SqliteChatStore;
use super::sql::{read_json, to_json};
use crate::domain::AppSettings;
use crate::storage::Result;

pub(super) fn load_settings(store: &SqliteChatStore) -> Result<AppSettings> {
    let settings = read_json(
        &store.read_conn(),
        "SELECT json FROM settings WHERE id = ?1",
        [1],
    )?;
    Ok(settings.unwrap_or_default())
}

pub(super) fn save_settings(store: &SqliteChatStore, settings: &AppSettings) -> Result<()> {
    store.conn().execute(
        "INSERT OR REPLACE INTO settings (id, json) VALUES (1, ?1)",
        [to_json(settings)?],
    )?;
    Ok(())
}
