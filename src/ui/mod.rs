//! Rune views and shared UI state, built on [`WhatsAppTheme`](crate::theme::WhatsAppTheme).

pub mod chat;
pub mod composer;
pub mod format;
pub mod linking;
pub mod search;
pub mod sidebar;
pub mod state;

pub use state::AppUiState;
