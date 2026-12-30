use super::SqliteChatStore;
use super::sql::{read_json, to_json};
use crate::domain::AppSettings;
use crate::storage::Result;

impl SqliteChatStore {
    pub fn load_settings(&self) -> Result<AppSettings> {
        let settings = read_json(
            &self.read_conn(),
            "SELECT json FROM settings WHERE id = ?1",
            [1],
        )?;
        Ok(settings.unwrap_or_default())
    }

    pub fn save_settings(&self, settings: &AppSettings) -> Result<()> {
        self.conn().execute(
            "INSERT OR REPLACE INTO settings (id, json) VALUES (1, ?1)",
            [to_json(settings)?],
        )?;
        Ok(())
    }
}
