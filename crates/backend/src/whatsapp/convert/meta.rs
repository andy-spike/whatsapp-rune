use crate::domain::{LinkPreview, MUTED_FOREVER, MessageKind};
use whatsapp_rust::prelude::{MessageExt, wa};

use super::non_empty;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WireQuote {
    pub message_id: String,
    pub participant: Option<String>,
    pub remote_jid: Option<String>,
    pub preview: String,
}

pub fn quote(message: &wa::Message) -> Option<WireQuote> {
    let context = message.context_info()?;
    let message_id = context.stanza_id.clone().filter(|id| !id.is_empty())?;
    let preview = context
        .quoted_message
        .as_option()
        .map(|quoted| {
            let view_once = is_view_once_quoted(quoted);
            let kind = super::kind_of(quoted.get_base_message());
            if view_once {
                match kind {
                    Some(MessageKind::Image { .. }) => "Photo".to_owned(),
                    Some(MessageKind::Video { .. }) => "Video".to_owned(),
                    Some(MessageKind::Audio { .. }) => "Voice message".to_owned(),
                    _ => "View once message".to_owned(),
                }
            } else {
                kind.map(|kind| kind.preview()).unwrap_or_default()
            }
        })
        .unwrap_or_default();
    Some(WireQuote {
        message_id,
        participant: context.participant.clone(),
        remote_jid: non_empty(&context.remote_jid),
        preview,
    })
}

fn is_view_once_quoted(message: &wa::Message) -> bool {
    let base = message.get_base_message();
    message.is_view_once()
        || message.view_once_message.is_set()
        || message.view_once_message_v2.is_set()
        || message.view_once_message_v2_extension.is_set()
        || message
            .ephemeral_message
            .as_option()
            .and_then(|wrapper| wrapper.message.as_option())
            .is_some_and(is_view_once_quoted)
        || base.image_message.as_option().and_then(|m| m.view_once) == Some(true)
        || base.video_message.as_option().and_then(|m| m.view_once) == Some(true)
        || base.audio_message.as_option().and_then(|m| m.view_once) == Some(true)
}

#[derive(Debug, PartialEq)]
pub struct ParsedLinkPreview {
    pub preview: LinkPreview,
    pub thumbnail: Option<Vec<u8>>,
}

pub fn first_url(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let (start, scheme_len) = if let Some(at) = lower.find("https://") {
        (at, "https://".len())
    } else {
        let at = lower.find("http://")?;
        (at, "http://".len())
    };
    let tail = &text[start..];
    let end = tail
        .char_indices()
        .find(|(_, c)| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | ')' | ']' | '}'))
        .map_or(tail.len(), |(at, _)| at);
    let mut url = &tail[..end];
    while url.ends_with(['.', ',', ';', ':', '!', '?']) {
        url = &url[..url.len() - 1];
    }
    (url.len() > scheme_len).then(|| url.to_owned())
}

pub fn first_https_url(text: &str) -> Option<String> {
    first_url(text).filter(|url| url.to_ascii_lowercase().starts_with("https://"))
}

pub fn link_preview(message: &wa::Message) -> Option<ParsedLinkPreview> {
    let base = message.get_base_message();
    let ext = base.extended_text_message.as_option()?;
    let matched =
        non_empty(&ext.matched_text).or_else(|| first_url(base.text_content().unwrap_or_default()));
    let title = non_empty(&ext.title)
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty());
    let description = non_empty(&ext.description)
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty());
    let thumbnail = ext
        .jpeg_thumbnail
        .as_deref()
        .filter(|bytes| !bytes.is_empty())
        .map(<[u8]>::to_vec);
    let url = matched?;
    if title.is_none() && description.is_none() && thumbnail.is_none() {
        return None;
    }
    Some(ParsedLinkPreview {
        preview: LinkPreview {
            url,
            title,
            description,
            canonical_url: None,
            thumbnail_path: None,
        },
        thumbnail,
    })
}

pub fn muted_until(muted: Option<bool>, end_ms: Option<i64>) -> Option<i64> {
    if !muted.unwrap_or(false) {
        return None;
    }
    match end_ms {
        Some(ms) if ms > 0 => Some(ms / 1000),
        _ => Some(MUTED_FOREVER),
    }
}

pub fn history_muted_until(end: Option<u64>) -> Option<i64> {
    match end? {
        0 => None,
        end if end >= i64::MAX as u64 => Some(MUTED_FOREVER),
        end if end >= 100_000_000_000 => Some((end / 1000) as i64),
        end => Some(end as i64),
    }
}
