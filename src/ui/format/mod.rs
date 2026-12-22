mod emoji;
mod icons;
mod inline;
mod mentions;
mod phone;
mod render;
mod time;

pub use emoji::is_big_emoji;
pub use icons::{
    ARCHIVE_ICON, ATTACH_ICON, BACK_ICON, BELL_ICON, DOCUMENT_ICON, DOWNLOAD_ICON, EDIT_ICON,
    EMOJI_ICON, EXPAND_ICON, FORWARD_ICON, IMAGE_ICON, INFO_ICON, MUSIC_ICON, PAUSE_ICON,
    PERSON_ICON, PLAY_ICON, RETRY_ICON, SEND_ICON, SPEAKER_ICON, SPEAKER_MUTE_ICON, STICKER_ICON,
    TICK_DOUBLE, TICK_SINGLE, UNREAD_ICON, VIDEO_ICON,
};
pub use inline::{FormattedBlock, InlineSpan, parse_whatsapp_blocks, parse_whatsapp_text};
pub use mentions::{
    MENTION_LINK_PREFIX, MESSAGE_TEXT, MentionLabel, command_query, encode_mentions,
    label_mentions, link_target, mention_query, open_link,
};
pub use phone::{format_jid_phone, phone_display};
pub use render::render_formatted_text;
pub use time::{
    format_local_datetime_input, format_month, format_scheduled_time,
    format_chat_timestamp, format_date_divider, format_duration, format_file_size,
    format_last_seen, format_time, local_day_start, now_ts, parse_date_input, same_local_day,
};

pub fn pluralize(count: u64, singular: &str, plural: &str) -> String {
    format!("{count} {}", if count == 1 { singular } else { plural })
}
