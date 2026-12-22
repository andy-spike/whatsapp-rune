use serde::{Deserialize, Serialize};

use super::ids::ChatId;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatTheme {
    #[serde(default)]
    pub color_scheme_id: Option<String>,
    #[serde(default)]
    pub background_light_argb: Option<u32>,
    #[serde(default)]
    pub background_dark_argb: Option<u32>,
    #[serde(default)]
    pub doodle_enabled: bool,
    #[serde(default)]
    pub stock_image_id: Option<String>,
    #[serde(default)]
    pub timestamp_ms: i64,
}

impl ChatTheme {
    pub fn is_empty(&self) -> bool {
        self.color_scheme_id.is_none()
            && self.background_light_argb.is_none()
            && self.background_dark_argb.is_none()
            && self.stock_image_id.is_none()
    }

    pub fn background_argb(&self, dark: bool) -> Option<u32> {
        if dark {
            self.background_dark_argb.or(self.background_light_argb)
        } else {
            self.background_light_argb.or(self.background_dark_argb)
        }
    }

    pub fn display_name(&self) -> String {
        self.color_scheme_id
            .as_deref()
            .map(|id| id.split('@').next().unwrap_or(id).replace('-', " "))
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| "Shared theme".to_owned())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatThemeEntry {
    pub chat_id: ChatId,
    pub theme: ChatTheme,
}

pub const CHAT_THEME_PRESETS: [(&str, &str, u32, u32); 4] = [
    ("Blue", "Royal-Blue@Tonal", 0xFFE7F1FF, 0xFF10243A),
    ("Emerald", "Emerald", 0xFFE6F6EC, 0xFF0F2A1C),
    ("Rose", "Rose", 0xFFFDEBEF, 0xFF34141C),
    ("Sand", "Sand", 0xFFF6F0E4, 0xFF2A2318),
];
