//! Message composer, reply/edit banner and emoji picker (owned by Wave 1D).

use std::path::{Path, PathBuf};

use rune::tok::TextStyle;
use rune::{Cx, El, FileDialogOptions, Key, Tx, col, el, row, text};
use rune_kit::{IconButton, IconButtonVariant, Placement, Popover, TextArea, TextInput, glyphs};

use crate::bridge::{OutgoingMediaKind, UiCommand};
use crate::domain::PresenceState;
use crate::theme::WhatsAppTheme;
use crate::ui::format::{ATTACH_ICON, EMOJI_ICON, SEND_ICON, format_duration};
use crate::ui::state::AppUiState;

/// Focus key of the message field, for shortcuts that jump into the composer.
pub const COMPOSER_INPUT_KEY: &str = "composer/input";
pub const SEND_BUTTON_KEY: &str = "composer/send";
pub const MIC_BUTTON_KEY: &str = "composer/mic";
pub const EMOJI_BUTTON_KEY: &str = "composer/emoji";
pub const ATTACH_BUTTON_KEY: &str = "composer/attach";
pub const BANNER_CLOSE_KEY: &str = "composer/banner-close";

const SMALL: TextStyle = TextStyle::new(12.5, 400.0);
const SMALL_STRONG: TextStyle = TextStyle::new(12.5, 600.0);

/// The emoji picker's tabs: label, tab glyph and `emojis` group.
pub const EMOJI_CATEGORIES: [(&str, &str, emojis::Group); 8] = [
    ("Smileys", "😀", emojis::Group::SmileysAndEmotion),
    ("People", "👋", emojis::Group::PeopleAndBody),
    ("Nature", "🐻", emojis::Group::AnimalsAndNature),
    ("Food", "🍔", emojis::Group::FoodAndDrink),
    ("Travel", "✈️", emojis::Group::TravelAndPlaces),
    ("Activities", "⚽", emojis::Group::Activities),
    ("Objects", "💡", emojis::Group::Objects),
    ("Symbols", "🔣", emojis::Group::Symbols),
];

const EMOJI_SEARCH_LIMIT: usize = 160;

// ---------------------------------------------------------------------------------------------
// Actions (shared by buttons, keyboard shortcuts and tests)
// ---------------------------------------------------------------------------------------------

/// Sends the draft (or submits the pending edit). Clears the draft, reply and edit state.
/// Returns whether anything was dispatched.
pub fn submit_composer(s: &mut AppUiState) -> bool {
    let body = s.composer_draft.text.trim().to_owned();
    if body.is_empty() {
        return false;
    }
    if let Some((chat, message_id)) = s.editing_message.take() {
        s.dispatch(UiCommand::EditMessage {
            chat,
            message_id,
            text: body,
        });
    } else {
        let Some(chat) = s.active_chat.clone() else {
            return false;
        };
        let reply_to = s.reply_to.take().map(|q| q.message_id);
        s.dispatch(UiCommand::SendText {
            chat,
            text: body,
            reply_to,
        });
    }
    s.composer_draft.clear();
    s.reply_to = None;
    s.emoji_picker_open = false;
    if let Some(chat) = &s.active_chat {
        s.drafts.remove(chat);
    }
    stop_typing(s);
    true
}

/// Tells the peer we are typing while the draft has text, and stops when it empties.
pub fn note_draft_changed(s: &mut AppUiState) {
    let Some(chat) = s.active_chat.clone() else {
        return;
    };
    let empty = s.composer_draft.text.trim().is_empty();
    if !empty && s.typing_sent_for.as_ref() != Some(&chat) {
        stop_typing(s);
        s.typing_sent_for = Some(chat.clone());
        s.dispatch(UiCommand::SetTyping {
            chat,
            state: PresenceState::Composing,
        });
    } else if empty {
        stop_typing(s);
    }
}

fn stop_typing(s: &mut AppUiState) {
    if let Some(chat) = s.typing_sent_for.take() {
        s.dispatch(UiCommand::SetTyping {
            chat,
            state: PresenceState::Available,
        });
    }
}

/// Inserts `emoji` at the composer's caret (replacing any selection).
pub fn insert_emoji(s: &mut AppUiState, emoji: &str) {
    s.composer_draft.insert(emoji);
    note_draft_changed(s);
}

/// Clears a pending reply or edit. Cancelling an edit also drops the edit text.
pub fn cancel_banner(s: &mut AppUiState) -> bool {
    if s.editing_message.take().is_some() {
        s.composer_draft.clear();
        return true;
    }
    s.reply_to.take().is_some()
}

/// What WhatsApp would send a file as, from its extension.
pub fn infer_media_kind(path: &Path) -> OutgoingMediaKind {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" | "heif" | "bmp" => {
            OutgoingMediaKind::Image
        }
        "mp4" | "mov" | "m4v" | "mkv" | "webm" | "avi" | "3gp" => OutgoingMediaKind::Video,
        "mp3" | "ogg" | "oga" | "opus" | "m4a" | "aac" | "wav" | "flac" | "amr" => {
            OutgoingMediaKind::Audio
        }
        _ => OutgoingMediaKind::Document,
    }
}

/// Sends a picked file to the active chat, quoting the pending reply.
pub fn send_attachment(s: &mut AppUiState, path: PathBuf) {
    let Some(chat) = s.active_chat.clone() else {
        return;
    };
    let kind = infer_media_kind(&path);
    let reply_to = s.reply_to.take().map(|q| q.message_id);
    s.dispatch(UiCommand::SendMedia {
        chat,
        path,
        kind,
        caption: None,
        reply_to,
    });
}

fn open_attach_dialog(tx: &mut Tx) {
    let mut options = FileDialogOptions::new()
        .filter("All files", &["*"])
        .filter("Images", &["jpg", "jpeg", "png", "gif", "webp", "heic"])
        .filter("Videos", &["mp4", "mov", "mkv", "webm"])
        .filter("Audio", &["mp3", "ogg", "opus", "m4a", "wav"]);
    options.title = "Attach a file".into();
    tx.open_file(options, |s: &mut AppUiState, result, _tx| {
        if let Ok(Some(path)) = result {
            send_attachment(s, path);
        }
    });
}

// ---------------------------------------------------------------------------------------------
// View
// ---------------------------------------------------------------------------------------------

/// The composer pinned under the timeline: reply/edit banner, then the input row.
pub fn composer_view(
    s: &AppUiState,
    t: &WhatsAppTheme,
    _cx: &mut Cx<AppUiState>,
    layer: &mut Vec<El>,
) -> El {
    let mut bar = col()
        .key("composer")
        .w_full()
        .fill(t.header)
        .border_sides([1.0, 0.0, 0.0, 0.0], t.separator)
        .px(12.0)
        .py(8.0)
        .gap(6.0);
    if let Some(banner) = banner(s, t) {
        bar = bar.child(banner);
    }
    let input_row = if s.recording_voice {
        recording_row(s, t)
    } else {
        input_row(s, t, layer)
    };
    bar.child(input_row)
}

fn banner(s: &AppUiState, t: &WhatsAppTheme) -> Option<El> {
    let (title, preview) = if s.editing_message.is_some() {
        ("Editing message".to_owned(), None)
    } else {
        let quote = s.reply_to.as_ref()?;
        (
            format!("Replying to {}", quote.sender_name),
            Some(quote.preview.clone()),
        )
    };
    let mut body = col()
        .grow(1.0)
        .shrink()
        .gap(2.0)
        .child(text(title).font(SMALL_STRONG).color(t.accent).truncate());
    if let Some(preview) = preview {
        body = body.child(text(preview).font(SMALL).color(t.text_secondary).truncate());
    }
    let close = IconButton::new(&glyphs::CLOSE)
        .variant(IconButtonVariant::GhostMuted)
        .label(if s.editing_message.is_some() {
            "Cancel edit"
        } else {
            "Cancel reply"
        })
        .on_press(|s: &mut AppUiState| {
            cancel_banner(s);
        })
        .build(&t.kit)
        .key(BANNER_CLOSE_KEY);
    Some(
        row()
            .key("composer/banner")
            .w_full()
            .radius(8.0)
            .fill(t.chat_bg)
            .clip_rounded(8.0)
            .center_y()
            .gap(10.0)
            .pr(4.0)
            .child(el().w(4.0).h(40.0).fill(t.accent))
            .child(body)
            .child(close),
    )
}

fn input_row(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) -> El {
    let k = &t.kit;
    let emoji_trigger = IconButton::new(&EMOJI_ICON)
        .variant(IconButtonVariant::GhostMuted)
        .label("Emoji")
        .pressed(s.emoji_picker_open)
        .on_press(|s: &mut AppUiState| s.emoji_picker_open = !s.emoji_picker_open)
        .build(k)
        .key(EMOJI_BUTTON_KEY);
    let emoji = Popover::new("composer/emoji-picker")
        .trigger(emoji_trigger)
        .open(s.emoji_picker_open)
        .placement(Placement::TopStart)
        .gutter(10.0)
        .padding(0.0)
        .width(352.0)
        .label("Emoji picker")
        .on_close(|s: &mut AppUiState| s.emoji_picker_open = false)
        .child(emoji_picker(s, t))
        .build(k, layer);

    let attach = IconButton::new(&ATTACH_ICON)
        .variant(IconButtonVariant::GhostMuted)
        .label("Attach")
        .on_press_tx(|_: &mut AppUiState, tx| open_attach_dialog(tx))
        .build(k)
        .key(ATTACH_BUTTON_KEY);

    let field = TextArea::new(&s.composer_draft)
        .placeholder("Type a message")
        .plain()
        .auto_grow(1, 6)
        .on_edit(|s: &mut AppUiState| &mut s.composer_draft)
        .on_change(|s: &mut AppUiState, _tx| note_draft_changed(s))
        .on_submit(|s: &mut AppUiState, _tx| {
            submit_composer(s);
        })
        .on_key(|s: &mut AppUiState, key, _tx| key.key == Key::Escape && cancel_banner(s))
        .build(k)
        .key(COMPOSER_INPUT_KEY);
    let field = row()
        .grow(1.0)
        .shrink()
        .min_h(40.0)
        .center_y()
        .px(6.0)
        .radius(20.0)
        .fill(t.tok.card)
        .border(1.0, t.separator)
        .child(field.grow(1.0).shrink());

    let has_text = !s.composer_draft.text.trim().is_empty();
    let action = if has_text {
        el().key(SEND_BUTTON_KEY)
            .size(40.0, 40.0)
            .radius(20.0)
            .center()
            .fill(t.accent)
            .hover(t.accent.alpha(0.88))
            .press_scale(0.94)
            .role("button")
            .label(if s.editing_message.is_some() {
                "Save edit"
            } else {
                "Send"
            })
            .cursor(rune::Cursor::Pointer)
            .child(rune::icon(&SEND_ICON, 20.0).color(t.on_accent))
            .on_press(|s: &mut AppUiState| {
                submit_composer(s);
            })
    } else {
        IconButton::new(&glyphs::MIC)
            .variant(IconButtonVariant::GhostMuted)
            .label("Record voice message")
            .on_press(|s: &mut AppUiState| {
                s.recording_voice = !s.recording_voice;
                s.recording_elapsed_secs = 0.0;
            })
            .build(k)
            .key(MIC_BUTTON_KEY)
    };

    row()
        .key("composer/row")
        .w_full()
        .items_end()
        .gap(4.0)
        .child(row().h(40.0).center_y().gap(2.0).child(emoji).child(attach))
        .child(field)
        .child(row().h(40.0).center_y().child(action))
}

fn recording_row(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let k = &t.kit;
    let cancel = IconButton::new(&glyphs::CLOSE)
        .variant(IconButtonVariant::GhostDanger)
        .label("Cancel recording")
        .on_press(|s: &mut AppUiState| {
            s.recording_voice = false;
            s.recording_elapsed_secs = 0.0;
        })
        .build(k)
        .key("composer/record-cancel");
    let elapsed = format_duration(s.recording_elapsed_secs.max(0.0) as u32);
    row()
        .key("composer/recording")
        .w_full()
        .h(40.0)
        .center_y()
        .gap(10.0)
        .child(cancel)
        .child(el().size(10.0, 10.0).radius(5.0).fill(t.danger))
        .child(
            text(elapsed)
                .font(TextStyle::new(14.0, 500.0))
                .color(t.text),
        )
        .child(
            text("Recording…")
                .font(SMALL)
                .color(t.text_secondary)
                .grow(1.0),
        )
}

fn emoji_picker(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let k = &t.kit;
    let search = TextInput::new(&s.emoji_search)
        .placeholder("Search emoji")
        .leading_icon(&glyphs::SEARCH)
        .clear_button()
        .on_edit(|s: &mut AppUiState| &mut s.emoji_search)
        .build(k)
        .key("composer/emoji-search");

    let query = s.emoji_search.text.trim().to_lowercase();
    let category = s.emoji_category.min(EMOJI_CATEGORIES.len() - 1);
    let mut tabs = row().w_full().justify_between().px(6.0);
    for (i, (label, glyph, _)) in EMOJI_CATEGORIES.iter().enumerate() {
        let selected = query.is_empty() && i == category;
        let underline = el().w(20.0).h(2.0).radius(1.0).fill(if selected {
            t.accent
        } else {
            t.accent.alpha(0.0)
        });
        tabs = tabs.child(
            col()
                .key(format!("composer/emoji-tab/{i}"))
                .center()
                .gap(3.0)
                .size(36.0, 34.0)
                .radius(6.0)
                .hover(t.separator)
                .label(*label)
                .role("tab")
                .opacity(if selected { 1.0 } else { 0.6 })
                .child(text(*glyph).font(TextStyle::new(17.0, 400.0)))
                .child(underline)
                .on_press(move |s: &mut AppUiState| {
                    s.emoji_category = i;
                    s.emoji_search.clear();
                }),
        );
    }

    let list: Vec<&'static emojis::Emoji> = if query.is_empty() {
        EMOJI_CATEGORIES[category].2.emojis().collect()
    } else {
        emojis::iter()
            .filter(|e| e.name().contains(&query) || e.shortcodes().any(|c| c.contains(&query)))
            .take(EMOJI_SEARCH_LIMIT)
            .collect()
    };
    let heading = if query.is_empty() {
        EMOJI_CATEGORIES[category].0.to_owned()
    } else {
        "Search results".into()
    };

    let mut grid = row().w_full().flex_wrap().px(6.0);
    for e in &list {
        let glyph = e.as_str();
        grid = grid.child(
            el().key(format!("emoji/{glyph}"))
                .size(37.0, 37.0)
                .center()
                .radius(8.0)
                .hover(t.separator)
                .label(e.name())
                .role("button")
                .child(text(glyph).font(TextStyle::new(22.0, 400.0)))
                .on_press(move |s: &mut AppUiState| insert_emoji(s, glyph)),
        );
    }
    if list.is_empty() {
        grid = grid.child(
            text("No emoji found")
                .font(SMALL)
                .color(t.text_secondary)
                .py(24.0)
                .w_full()
                .center(),
        );
    }

    col()
        .key("composer/emoji-body")
        .w_full()
        .h(380.0)
        .gap(6.0)
        .pt(10.0)
        .child(row().px(10.0).child(search.grow(1.0)))
        .child(tabs)
        .child(rune::rule(1.0, t.separator))
        .child(
            text(heading)
                .font(SMALL_STRONG)
                .color(t.text_secondary)
                .px(12.0),
        )
        .child(
            col()
                .key("composer/emoji-grid")
                .grow(1.0)
                .shrink()
                .min_h(0.0)
                .pb(8.0)
                .scroll(rune::ScrollSpec::default())
                .child(grid),
        )
}

#[cfg(test)]
mod tests {
    use rune::{Env, KeyEvent, Mods, Runtime, TextEdit};

    use super::*;
    use crate::domain::{ChatId, MessageId, QuotedMessage};

    fn view(s: &AppUiState, cx: &mut Cx<AppUiState>) -> El {
        let t = WhatsAppTheme::new(true);
        let mut layer = Vec::new();
        let composer = composer_view(s, &t, cx, &mut layer);
        col()
            .w_full()
            .h_full()
            .justify_end()
            .child(composer)
            .children(layer)
    }

    fn runtime(s: AppUiState) -> Runtime<AppUiState> {
        let mut rt = Runtime::new(s, view, (720.0, 640.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt
    }

    fn state() -> AppUiState {
        AppUiState {
            active_chat: Some(ChatId::new("1@s.whatsapp.net")),
            ..Default::default()
        }
    }

    fn has_key(rt: &Runtime<AppUiState>, key: &str) -> bool {
        rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some(key) && !e.exiting)
    }

    #[test]
    fn send_button_dispatches_send_text_and_clears() {
        let mut s = state();
        s.composer_draft = TextEdit::new("  hello *world*  ");
        s.reply_to = Some(QuotedMessage {
            message_id: MessageId::new("Q1"),
            sender_name: "Ana".into(),
            preview: "hi".into(),
        });
        let mut rt = runtime(s);
        assert!(!has_key(&rt, MIC_BUTTON_KEY));
        rt.click(SEND_BUTTON_KEY);
        rt.frame(0.0);
        let s = &rt.state;
        assert_eq!(
            s.dispatched_commands.last(),
            Some(&UiCommand::SendText {
                chat: ChatId::new("1@s.whatsapp.net"),
                text: "hello *world*".into(),
                reply_to: Some(MessageId::new("Q1")),
            })
        );
        assert!(s.composer_draft.text.is_empty());
        assert!(s.reply_to.is_none());
        assert!(has_key(&rt, MIC_BUTTON_KEY));
    }

    #[test]
    fn typing_and_enter_submits() {
        let mut rt = runtime(state());
        rt.update(|_, tx| tx.focus(COMPOSER_INPUT_KEY, false));
        rt.frame(0.0);
        for c in "hey".chars() {
            rt.key(KeyEvent {
                key: Key::Text(c.to_string()),
                mods: Mods::default(),
            });
            rt.frame(0.0);
        }
        assert_eq!(rt.state.composer_draft.text, "hey");
        assert!(rt.state.dispatched_commands.iter().any(|c| matches!(
            c,
            UiCommand::SetTyping {
                state: PresenceState::Composing,
                ..
            }
        )));
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert!(
            rt.state
                .dispatched_commands
                .iter()
                .any(|c| matches!(c, UiCommand::SendText { text, .. } if text == "hey"))
        );
        assert!(rt.state.composer_draft.text.is_empty());
        assert!(matches!(
            rt.state.dispatched_commands.last(),
            Some(UiCommand::SetTyping {
                state: PresenceState::Available,
                ..
            })
        ));
    }

    #[test]
    fn empty_draft_does_not_send() {
        let mut s = state();
        s.composer_draft = TextEdit::new("   ");
        assert!(!submit_composer(&mut s));
        assert!(s.dispatched_commands.is_empty());
    }

    #[test]
    fn edit_submits_edit_message() {
        let mut s = state();
        let chat = ChatId::new("1@s.whatsapp.net");
        s.editing_message = Some((chat.clone(), MessageId::new("M9")));
        s.composer_draft = TextEdit::new("fixed");
        assert!(submit_composer(&mut s));
        assert_eq!(
            s.dispatched_commands,
            vec![UiCommand::EditMessage {
                chat,
                message_id: MessageId::new("M9"),
                text: "fixed".into()
            }]
        );
        assert!(s.editing_message.is_none());
    }

    #[test]
    fn reply_banner_dismisses() {
        let mut s = state();
        s.reply_to = Some(QuotedMessage {
            message_id: MessageId::new("Q1"),
            sender_name: "Ana".into(),
            preview: "see you".into(),
        });
        let mut rt = runtime(s);
        assert!(has_key(&rt, "composer/banner"));
        rt.click(BANNER_CLOSE_KEY);
        rt.frame(0.0);
        assert!(rt.state.reply_to.is_none());
        rt.frame(1.0);
        assert!(!has_key(&rt, "composer/banner"));
    }

    #[test]
    fn edit_banner_cancel_clears_draft() {
        let mut s = state();
        s.editing_message = Some((ChatId::new("1@s.whatsapp.net"), MessageId::new("M1")));
        s.composer_draft = TextEdit::new("old text");
        let mut rt = runtime(s);
        rt.click(BANNER_CLOSE_KEY);
        rt.frame(0.0);
        assert!(rt.state.editing_message.is_none());
        assert!(rt.state.composer_draft.text.is_empty());
    }

    #[test]
    fn emoji_picker_inserts_into_draft() {
        let mut s = state();
        s.composer_draft = TextEdit::new("Hi ");
        s.composer_draft.set_caret(3);
        let mut rt = runtime(s);
        rt.click(EMOJI_BUTTON_KEY);
        for _ in 0..3 {
            rt.frame(0.5);
        }
        assert!(rt.state.emoji_picker_open);
        rt.click("emoji/😀");
        rt.frame(0.0);
        assert_eq!(rt.state.composer_draft.text, "Hi 😀");

        // Search narrows across every category.
        rt.update(|s, _| s.emoji_search = TextEdit::new("pizza"));
        rt.frame(0.0);
        assert!(has_key(&rt, "emoji/🍕"));
        assert!(!has_key(&rt, "emoji/😀"));
    }

    #[test]
    fn mic_toggles_recording() {
        let mut rt = runtime(state());
        rt.click(MIC_BUTTON_KEY);
        rt.frame(0.0);
        assert!(rt.state.recording_voice);
        assert!(has_key(&rt, "composer/recording"));
    }

    #[test]
    fn infers_media_kinds() {
        assert_eq!(
            infer_media_kind(Path::new("a/B.JPG")),
            OutgoingMediaKind::Image
        );
        assert_eq!(
            infer_media_kind(Path::new("clip.mov")),
            OutgoingMediaKind::Video
        );
        assert_eq!(
            infer_media_kind(Path::new("note.opus")),
            OutgoingMediaKind::Audio
        );
        assert_eq!(
            infer_media_kind(Path::new("report.pdf")),
            OutgoingMediaKind::Document
        );
        assert_eq!(
            infer_media_kind(Path::new("Makefile")),
            OutgoingMediaKind::Document
        );
    }
}
