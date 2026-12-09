//! Desktop integration: XDG paths, notifications, tray, clipboard and dropped files.
//!
//! Everything here is safe to call headless: a missing session bus, tray host or clipboard
//! shows up as `false` / `None`, never as a panic.

#![forbid(unsafe_code)]

pub mod clipboard;
pub mod notify;
pub mod paths;
pub mod tray;

pub use clipboard::{classify_dropped_files, copy_text, read_pasted_image_to_file};
pub use notify::{DesktopNotifier, NotificationAction};
pub use paths::AppPaths;
pub use tray::{TrayAction, build_tray_spec, spawn_tray, update_tray};

/// Desktop-entry id: `<APP_ID>.desktop`, the icon theme name and the window class.
pub const APP_ID: &str = "whatsapp-rune";
