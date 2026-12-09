//! Rune views and shared UI state, built on [`WhatsAppTheme`](crate::theme::WhatsAppTheme).

pub mod chat;
pub mod composer;
pub mod format;
pub mod info_drawer;
pub mod linking;
pub mod media;
pub mod menus;
pub mod root;
pub mod search;
pub mod settings;
pub mod sidebar;
pub mod state;
pub mod widgets;

pub use root::root_view;
pub use state::{AppUiState, VoiceRecordingAction};
