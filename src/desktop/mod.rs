#![forbid(unsafe_code)]

pub mod autostart;
pub mod clipboard;
pub mod location;
pub mod notify;
pub mod paths;
pub mod screencast;
pub mod support;
pub mod tray;

pub use clipboard::{
    classify_dropped_files, copy_text, read_pasted_image_to_file, save_pasted_png,
};
pub use notify::{DesktopNotifier, NotificationAction};
pub use paths::{AppPaths, restrict_database_files};
pub use tray::{TrayAction, build_tray_spec, spawn_tray, update_tray};

pub const APP_ID: &str = "whatsapp-rune";
