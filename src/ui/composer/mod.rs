use rune::tok::TextStyle;
use rune::{Cx, El, col};

use crate::theme::WhatsAppTheme;
use crate::ui::state::AppUiState;
use crate::ui::typo;

mod actions;
mod attachments;
mod emoji;
mod files;
mod input;
mod mentions;
mod pickers;
mod quick_replies;

pub use actions::{
    cancel_banner, infer_media_kind, insert_emoji, note_draft_changed, recent_gif_paths,
    send_sticker, stage_attachment, stage_gif_attachment, submit_composer, wrap_composer_selection,
};
pub use emoji::EMOJI_CATEGORIES;
pub(crate) use emoji::reaction_emoji_picker;
pub use mentions::{MENTION_PICKER_KEY, MentionCandidate, mention_candidates, pick_mention};
pub use quick_replies::{
    QUICK_REPLY_PICKER_KEY, pick_quick_reply, quick_reply_candidates, quick_reply_query_active,
};

use attachments::{attachments_strip, banner};
use input::input_row;
use mentions::mention_picker;
use quick_replies::quick_reply_picker;

pub const COMPOSER_INPUT_KEY: &str = "composer/input";
pub const SEND_BUTTON_KEY: &str = "composer/send";
pub const MIC_BUTTON_KEY: &str = "composer/mic";
pub const EMOJI_BUTTON_KEY: &str = "composer/emoji";
pub const ATTACH_BUTTON_KEY: &str = "composer/attach";
pub const BANNER_CLOSE_KEY: &str = "composer/banner-close";
pub const ATTACHMENTS_BAR_KEY: &str = "composer/attachments";
pub const ATTACHMENTS_CLEAR_KEY: &str = "composer/attachments-clear";
pub const ATTACHMENT_HD_KEY: &str = "composer/attachment-hd";
pub const ATTACHMENT_DOCUMENT_KEY: &str = "composer/attachment-document";
pub const STICKER_IMPORT_KEY: &str = "composer/sticker-import";
pub const GIF_ATTACH_KEY: &str = "composer/gif-attach";
pub const PICKER_TAB_EMOJI_KEY: &str = "composer/picker-tab/emoji";
pub const PICKER_TAB_STICKERS_KEY: &str = "composer/picker-tab/stickers";
pub const PICKER_TAB_GIFS_KEY: &str = "composer/picker-tab/gifs";

pub(super) const SMALL: TextStyle = typo::CAPTION;
pub(super) const SMALL_STRONG: TextStyle = typo::CAPTION_STRONG;

pub fn composer_view(
    s: &AppUiState,
    t: &WhatsAppTheme,
    cx: &mut Cx<AppUiState>,
    layer: &mut Vec<El>,
) -> El {
    let scale = cx.env().scale;
    let mut bar = col()
        .key("composer")
        .w_full()
        .fill(t.header)
        .border_sides([1.0, 0.0, 0.0, 0.0], t.separator)
        .px(12.0)
        .py(8.0)
        .gap(6.0);
    if let Some(picker) = quick_reply_picker(s, t) {
        bar = bar.child(picker);
    }
    if let Some(picker) = mention_picker(s, t) {
        bar = bar.child(picker);
    }
    if let Some(banner) = banner(s, t) {
        bar = bar.child(banner);
    }
    if let Some(strip) = attachments_strip(s, t, scale) {
        bar = bar.child(strip);
    }
    if s.audio.recording.is_active() {
        return bar.child(crate::ui::media::voice_recording_bar(s, t));
    }
    bar.child(input_row(s, t, layer))
}
