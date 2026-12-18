use rune::Icon;

pub static SEND_ICON: Icon = Icon {
    name: "wa-send",
    view: 24.0,
    body: r#"<path d="M4.2 3.6 21 12 4.2 20.4a.7.7 0 0 1-1-.8L5 13l8.5-1L5 11 3.2 4.4a.7.7 0 0 1 1-.8Z" fill="currentColor"/>"#,
};
pub static ATTACH_ICON: Icon = Icon {
    name: "wa-attach",
    view: 24.0,
    body: r#"<path d="M20.5 11.3 12.4 19.4a5.2 5.2 0 0 1-7.4-7.4l8.3-8.3a3.5 3.5 0 0 1 4.9 4.9l-8.3 8.3a1.7 1.7 0 0 1-2.5-2.5l7.6-7.6" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub static TICK_SINGLE: Icon = Icon {
    name: "wa-tick",
    view: 16.0,
    body: r#"<path d="M3.2 8.6 6.3 11.4 12.8 4.6" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub static TICK_DOUBLE: Icon = Icon {
    name: "wa-tick-double",
    view: 16.0,
    body: r#"<path d="M1 8.6 4 11.4 10.2 4.6M7.1 10.6 8 11.4 14.6 4.6" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub static EMOJI_ICON: Icon = Icon {
    name: "wa-emoji",
    view: 24.0,
    body: r#"<circle cx="12" cy="12" r="9" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M8.2 14.2a4.6 4.6 0 0 0 7.6 0" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/><circle cx="9" cy="9.8" r="1.2" fill="currentColor"/><circle cx="15" cy="9.8" r="1.2" fill="currentColor"/>"#,
};
pub static FORWARD_ICON: Icon = Icon {
    name: "wa-forward",
    view: 24.0,
    body: r#"<path d="M14.5 14.5l5-5-5-5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/><path d="M19.5 9.5H10a5.5 5.5 0 0 0-5.5 5.5v4" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>"#,
};
pub static EDIT_ICON: Icon = Icon {
    name: "wa-edit",
    view: 24.0,
    body: r#"<path d="M15.2 5.3l3.5 3.5M4.5 19.5l1-4.2L16.3 4.5a1.4 1.4 0 0 1 2 0l1.2 1.2a1.4 1.4 0 0 1 0 2L8.7 18.5z" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub static ARCHIVE_ICON: Icon = Icon {
    name: "wa-archive",
    view: 24.0,
    body: r#"<path d="M3.5 5.5h17v3.5h-17zM5 9v9a1.5 1.5 0 0 0 1.5 1.5h11A1.5 1.5 0 0 0 19 18V9M10 13h4" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub static PERSON_ICON: Icon = Icon {
    name: "wa-person",
    view: 24.0,
    body: r#"<path d="M12 12.4a4.2 4.2 0 1 0 0-8.4 4.2 4.2 0 0 0 0 8.4zM4 20.2c0-3.3 3.6-5.6 8-5.6s8 2.3 8 5.6V21H4z" fill="currentColor"/>"#,
};
pub static BACK_ICON: Icon = Icon {
    name: "wa-back",
    view: 24.0,
    body: r#"<path d="M19.5 12h-15M10.5 6l-6 6 6 6" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub static BELL_ICON: Icon = Icon {
    name: "wa-bell",
    view: 24.0,
    body: r#"<path d="M6 16.5V11a6 6 0 0 1 12 0v5.5l1.5 1.5h-15zM10 20.5h4" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub static UNREAD_ICON: Icon = Icon {
    name: "wa-unread",
    view: 24.0,
    body: r#"<path d="M13 4.6A8 8 0 1 0 19.4 11" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/><circle cx="18.5" cy="5.5" r="2.5" fill="currentColor"/>"#,
};
pub static INFO_ICON: Icon = Icon {
    name: "wa-info",
    view: 24.0,
    body: r#"<circle cx="12" cy="12" r="9" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M12 11v5.5" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/><circle cx="12" cy="7.8" r="1.1" fill="currentColor"/>"#,
};
pub static PLAY_ICON: Icon = Icon {
    name: "wa-play",
    view: 24.0,
    body: r#"<path d="M8 5.2v13.6a.8.8 0 0 0 1.2.7l10.6-6.8a.8.8 0 0 0 0-1.4L9.2 4.5a.8.8 0 0 0-1.2.7Z" fill="currentColor"/>"#,
};
pub static PAUSE_ICON: Icon = Icon {
    name: "wa-pause",
    view: 24.0,
    body: r#"<rect x="6.5" y="5" width="3.8" height="14" rx="1" fill="currentColor"/><rect x="13.7" y="5" width="3.8" height="14" rx="1" fill="currentColor"/>"#,
};
pub static DOWNLOAD_ICON: Icon = Icon {
    name: "wa-download",
    view: 24.0,
    body: r#"<path d="M12 4v11M7 10.5l5 5 5-5M5 19.5h14" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub static DOCUMENT_ICON: Icon = Icon {
    name: "wa-document",
    view: 24.0,
    body: r#"<path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8Z" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/><path d="M14 3v5h5M8.5 13h7M8.5 16.5h5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>"#,
};
pub static IMAGE_ICON: Icon = Icon {
    name: "wa-image",
    view: 24.0,
    body: r#"<rect x="3.5" y="4.5" width="17" height="15" rx="2.5" fill="none" stroke="currentColor" stroke-width="1.6"/><circle cx="9" cy="9.5" r="1.7" fill="currentColor"/><path d="m4 17 5-4.5 3.5 3 3-2.5 4.5 4" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/>"#,
};
pub static VIDEO_ICON: Icon = Icon {
    name: "wa-video",
    view: 24.0,
    body: r#"<rect x="3" y="6.5" width="12.5" height="11" rx="2.2" fill="none" stroke="currentColor" stroke-width="1.7"/><path d="m15.5 10.5 4.4-2.6a.7.7 0 0 1 1.1.6v7a.7.7 0 0 1-1.1.6l-4.4-2.6Z" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/>"#,
};
pub static MUSIC_ICON: Icon = Icon {
    name: "wa-music",
    view: 24.0,
    body: r#"<path d="M9.5 17.5V6l10-2v11.5" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/><circle cx="7" cy="17.5" r="2.5" fill="none" stroke="currentColor" stroke-width="1.7"/><circle cx="17" cy="15.5" r="2.5" fill="none" stroke="currentColor" stroke-width="1.7"/>"#,
};
pub static STICKER_ICON: Icon = Icon {
    name: "wa-sticker",
    view: 24.0,
    body: r#"<path d="M20.5 12.5V7a3.5 3.5 0 0 0-3.5-3.5H7A3.5 3.5 0 0 0 3.5 7v10A3.5 3.5 0 0 0 7 20.5h5.5Z" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/><path d="M12.5 20.5v-4.5a3.5 3.5 0 0 1 3.5-3.5h4.5" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/><path d="M8.5 14.5a4 4 0 0 0 3.5 1.5" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/><circle cx="9" cy="9.5" r="1.1" fill="currentColor"/><circle cx="15" cy="9.5" r="1.1" fill="currentColor"/>"#,
};
pub static SPEAKER_ICON: Icon = Icon {
    name: "wa-speaker",
    view: 24.0,
    body: r#"<path d="M4.5 9.5h3l4.5-4v13l-4.5-4h-3a1 1 0 0 1-1-1v-3a1 1 0 0 1 1-1Z" fill="currentColor"/><path d="M15.5 9a4 4 0 0 1 0 6M18 6.5a7.5 7.5 0 0 1 0 11" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/>"#,
};
pub static SPEAKER_MUTE_ICON: Icon = Icon {
    name: "wa-speaker-mute",
    view: 24.0,
    body: r#"<path d="M4.5 9.5h3l4.5-4v13l-4.5-4h-3a1 1 0 0 1-1-1v-3a1 1 0 0 1 1-1Z" fill="currentColor"/><path d="m16 9.5 5 5M21 9.5l-5 5" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#,
};
pub static EXPAND_ICON: Icon = Icon {
    name: "wa-expand",
    view: 24.0,
    body: r#"<path d="M9 4.5H4.5V9M15 4.5h4.5V9M9 19.5H4.5V15M15 19.5h4.5V15" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub static RETRY_ICON: Icon = Icon {
    name: "wa-retry",
    view: 24.0,
    body: r#"<path d="M19.5 12a7.5 7.5 0 1 1-2.2-5.3M19.5 4.5v4.5H15" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
