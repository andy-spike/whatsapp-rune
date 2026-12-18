use super::*;

pub(super) const QUICK_REACTIONS: [&str; 6] = ["👍", "❤️", "😂", "😮", "😢", "🙏"];

pub(super) fn followers_text(count: u64) -> String {
    let amount = if count >= 1_000_000_000 {
        format!("{:.1}B", count as f64 / 1_000_000_000.0)
    } else if count >= 1_000_000 {
        format!("{:.1}M", count as f64 / 1_000_000.0)
    } else if count >= 1_000 {
        format!("{:.1}K", count as f64 / 1_000.0)
    } else {
        count.to_string()
    };
    if count == 1 {
        "1 follower".to_owned()
    } else {
        format!("{amount} followers")
    }
}

pub(super) fn media_label(media_type: &str) -> String {
    match media_type {
        "" => "Media".to_owned(),
        "image" => "Photo".to_owned(),
        "gif" => "GIF".to_owned(),
        "video" | "ptv" | "motion_video" | "motion_photo" => "Video".to_owned(),
        "audio" | "ptt" => "Audio".to_owned(),
        "document" => "Document".to_owned(),
        "sticker" | "1p_sticker" | "avatar_sticker" | "genai_sticker" | "user_created_sticker" => {
            "Sticker".to_owned()
        }
        other => other.replace('_', " ").to_uppercase(),
    }
}

pub(super) fn channel_name(s: &AppUiState, channel: &ChatId) -> String {
    s.channels
        .items
        .iter()
        .find(|summary| &summary.id == channel)
        .map(|summary| summary.name.clone())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "this channel".to_owned())
}
