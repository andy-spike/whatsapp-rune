use rune::{El, Key, Tx, col, el, icon, row, text};
use rune_kit::{IconButton, IconButtonVariant, Placement, Popover, TextArea, glyphs};

use crate::theme::WhatsAppTheme;
use crate::ui::chat::TIMELINE_KEY;
use crate::ui::format::{ATTACH_ICON, EMOJI_ICON, PERSON_ICON, SEND_ICON, VIDEO_ICON};
use crate::ui::rich_cards::{
    LOCATION_ICON, POLL_ICON, open_contact_dialog, open_event_dialog, open_location_dialog,
    open_poll_dialog, open_schedule_dialog,
};
use crate::ui::state::{AppUiState, AudioEvent, ComposerEvent};
use crate::ui::typo;
use crate::ui::widgets::icon_disc;

use super::actions::{
    cancel_banner, handle_composer_paste, note_draft_changed, open_video_note_dialog,
    submit_and_focus, wrap_composer_selection,
};
use super::files::{open_document_dialog, open_photo_video_dialog};
use super::mentions::mention_key;
use super::pickers::composer_picker;
use super::quick_replies::quick_reply_key;
use super::{
    ATTACH_BUTTON_KEY, COMPOSER_INPUT_KEY, EMOJI_BUTTON_KEY, MIC_BUTTON_KEY, SEND_BUTTON_KEY,
};

const SEND_TO_MIC_COOLDOWN_SECS: f64 = 0.65;
pub const SCHEDULE_BUTTON_KEY: &str = "composer/schedule";

pub(super) fn input_row(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) -> El {
    row()
        .key("composer/row")
        .w_full()
        .items_end()
        .gap(4.0)
        .child(
            row()
                .h(40.0)
                .center_y()
                .gap(2.0)
                .child(emoji_control(s, t, layer))
                .child(attach_control(s, t, layer)),
        )
        .child(composer_input(s, t))
        .child(row().h(40.0).center_y().child(send_or_mic_action(s, t)))
}

fn attach_menu_item(
    t: &WhatsAppTheme,
    key: &'static str,
    label: &'static str,
    glyph: &'static rune::Icon,
    action: impl Fn(&mut AppUiState) + 'static,
) -> El {
    el().key(key)
        .w_full()
        .h(34.0)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .radius(6.0)
        .role("button")
        .label(label)
        .focusable(true)
        .press_on_return()
        .cursor(rune::Cursor::Pointer)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .on_press(move |s: &mut AppUiState| {
            s.composer_step(ComposerEvent::CloseAttachMenu);
            action(s);
        })
        .child(icon(glyph, 16.0).color(t.text_secondary))
        .child(text(label).font(typo::UI).color(t.text).grow(1.0))
}

fn attach_dialog_item(
    t: &WhatsAppTheme,
    key: &'static str,
    label: &'static str,
    glyph: &'static rune::Icon,
    open: fn(&AppUiState, &mut Tx),
) -> El {
    el().key(key)
        .w_full()
        .h(34.0)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .radius(6.0)
        .role("button")
        .label(label)
        .focusable(true)
        .press_on_return()
        .cursor(rune::Cursor::Pointer)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .on_press(move |s: &mut AppUiState, tx: &mut Tx| {
            s.composer_step(ComposerEvent::CloseAttachMenu);
            open(s, tx);
        })
        .child(icon(glyph, 16.0).color(t.text_secondary))
        .child(text(label).font(typo::UI).color(t.text).grow(1.0))
}

fn attach_menu(_s: &AppUiState, t: &WhatsAppTheme) -> El {
    col()
        .key("composer/attach-menu-items")
        .w_full()
        .gap(2.0)
        .child(attach_dialog_item(
            t,
            "composer/attach-photos-videos",
            "Photos & videos",
            &glyphs::FILE_IMAGE,
            open_photo_video_dialog,
        ))
        .child(attach_dialog_item(
            t,
            "composer/attach-document",
            "Document",
            &glyphs::FILE_TEXT,
            open_document_dialog,
        ))
        .child(attach_menu_item(
            t,
            "composer/attach-camera",
            "Camera",
            &crate::ui::camera::CAMERA_ICON,
            |s| {
                s.open_camera_dialog();
            },
        ))
        .child(rune::rule(1.0, t.separator))
        .child(attach_menu_item(
            t,
            "composer/attach-poll",
            "Poll",
            &POLL_ICON,
            open_poll_dialog,
        ))
        .child(attach_menu_item(
            t,
            "composer/attach-event",
            "Event",
            &glyphs::CALENDAR,
            open_event_dialog,
        ))
        .child(attach_menu_item(
            t,
            "composer/attach-contact",
            "Contact",
            &PERSON_ICON,
            open_contact_dialog,
        ))
        .child(attach_menu_item(
            t,
            "composer/attach-location",
            "Location",
            &LOCATION_ICON,
            open_location_dialog,
        ))
        .child(
            el().key("composer/attach-video-note")
                .w_full()
                .h(34.0)
                .px(8.0)
                .gap(8.0)
                .center_y()
                .radius(6.0)
                .role("button")
                .label("Video note")
                .focusable(true)
                .press_on_return()
                .cursor(rune::Cursor::Pointer)
                .hover(t.tok.hover)
                .press(t.tok.press)
                .on_press(|s: &mut AppUiState, tx: &mut Tx| {
                    s.composer_step(ComposerEvent::CloseAttachMenu);
                    open_video_note_dialog(s, tx);
                })
                .child(icon(&VIDEO_ICON, 16.0).color(t.text_secondary))
                .child(text("Video note").font(typo::UI).color(t.text).grow(1.0)),
        )
}

fn attach_control(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) -> El {
    let trigger = IconButton::new(&ATTACH_ICON)
        .variant(IconButtonVariant::GhostMuted)
        .label("Attach")
        .pressed(s.composer.attach_menu.is_open())
        .on_press(|s: &mut AppUiState| {
            s.composer_step(ComposerEvent::ToggleAttachMenu);
        })
        .build(&t.kit)
        .key(ATTACH_BUTTON_KEY);
    let popover = Popover::new("composer/attach-menu")
        .trigger(trigger)
        .open(s.composer.attach_menu.is_open())
        .placement(Placement::TopStart)
        .gutter(10.0)
        .padding(4.0)
        .width(210.0)
        .label("Attach")
        .on_close(|s: &mut AppUiState| {
            s.composer_step(ComposerEvent::CloseAttachMenu);
        });
    let popover = if s.composer.attach_menu.is_open() {
        popover.child(attach_menu(s, t))
    } else {
        popover
    };
    popover.build(&t.kit, layer)
}

fn emoji_control(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) -> El {
    let k = &t.kit;
    let emoji_trigger = IconButton::new(&EMOJI_ICON)
        .variant(IconButtonVariant::GhostMuted)
        .label("Emoji")
        .pressed(s.composer.emoji_picker.is_open())
        .on_press(|s: &mut AppUiState, tx: &mut Tx| {
            s.composer_step(ComposerEvent::ToggleEmojiPicker { now: tx.clock() });
        })
        .build(k)
        .key(EMOJI_BUTTON_KEY);
    let popover = Popover::new("composer/emoji-picker")
        .trigger(emoji_trigger)
        .open(s.composer.emoji_picker.is_open())
        .placement(Placement::TopStart)
        .gutter(10.0)
        .padding(0.0)
        .width(352.0)
        .label("Emoji, stickers and GIFs")
        .non_blocking_dismiss(true)
        .on_close_tx(|s: &mut AppUiState, tx| {
            s.composer_step(ComposerEvent::CloseEmojiPickerAt { now: tx.clock() });
        });
    let popover = if s.composer.emoji_picker.is_open() {
        popover.child(composer_picker(s, t))
    } else {
        popover
    };
    popover.build(k, layer)
}

fn composer_input(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let placeholder = if s.composer.pending_attachments.is_empty() {
        "Type a message"
    } else {
        "Add a caption"
    };
    let field = TextArea::new(&s.composer.composer_draft)
        .placeholder(placeholder)
        .plain()
        .auto_grow(1, 6)
        .on_edit(|s: &mut AppUiState| &mut s.composer.composer_draft)
        .on_change(|s: &mut AppUiState, _tx| {
            if !s.composer.pending_attachments.is_empty() {
                s.sync_selected_attachment_caption();
            }
            s.composer_step(ComposerEvent::DraftEdited);
            note_draft_changed(s);
            s.sync_quick_reply_picker();
        })
        .on_key_preview(|s: &mut AppUiState, key, tx| {
            mention_key(s, key, tx) || quick_reply_key(s, key, tx)
        })
        .on_input_paste(handle_composer_paste)
        .on_submit(submit_and_focus)
        .on_key(|s: &mut AppUiState, key, tx| {
            if composer_format_shortcut(s, key) {
                return true;
            }
            match key.key {
                Key::Escape => cancel_banner(s),
                Key::PageUp => {
                    tx.scroll_page(TIMELINE_KEY, -1);
                    true
                }
                Key::PageDown => {
                    tx.scroll_page(TIMELINE_KEY, 1);
                    true
                }
                _ => false,
            }
        })
        .build(&t.kit)
        .key(COMPOSER_INPUT_KEY);
    row()
        .grow(1.0)
        .shrink()
        .min_h(40.0)
        .center_y()
        .px(6.0)
        .radius(20.0)
        .fill(t.tok.card)
        .border(1.0, t.separator)
        .child(field.grow(1.0).shrink())
}

fn composer_format_shortcut(s: &mut AppUiState, ev: &rune::KeyEvent) -> bool {
    let m = ev.mods;
    if !(m.cmd || m.ctrl) || m.alt {
        return false;
    }
    let c = match &ev.key {
        Key::Command(c) => c.to_ascii_lowercase(),
        Key::Text(text) if !text.is_empty() => {
            let mut chars = text.chars();
            let Some(first) = chars.next() else {
                return false;
            };
            if chars.next().is_some() {
                return false;
            }
            first.to_ascii_lowercase()
        }
        _ => return false,
    };
    let marker = match (c, m.shift) {
        ('b', false) => '*',
        ('i', false) => '_',
        ('e', false) => '`',
        ('x', true) => '~',
        _ => return false,
    };
    wrap_composer_selection(s, marker)
}

fn send_or_mic_action(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let can_send = !s.composer.composer_draft.text.trim().is_empty()
        || !s.composer.pending_attachments.is_empty();
    if can_send {
        let label = if s.composer.is_editing() {
            "Save edit"
        } else {
            "Send"
        };
        let send = icon_disc(SEND_BUTTON_KEY, 40.0, label, &SEND_ICON, 20.0, t.on_accent)
            .fill(t.accent)
            .hover(t.accent.alpha(0.88))
            .press_scale(0.94)
            .on_press(submit_and_focus);
        let schedule = (!s.composer.is_editing()
            && s.composer.pending_attachments.is_empty())
        .then(|| {
            IconButton::new(&glyphs::CLOCK)
                .variant(IconButtonVariant::GhostMuted)
                .label("Schedule send")
                .help("Schedule send")
                .on_press(open_schedule_dialog)
                .build(&t.kit)
                .key(SCHEDULE_BUTTON_KEY)
        });
        row().items_center().child(send).children(schedule)
    } else {
        IconButton::new(&glyphs::MIC)
            .variant(IconButtonVariant::GhostMuted)
            .label("Record voice message")
            .on_press(|s: &mut AppUiState, tx: &mut Tx| {
                if s.composer
                    .last_send_cooldown
                    .is_cooling_at(tx.clock(), SEND_TO_MIC_COOLDOWN_SECS)
                {
                    return;
                }
                s.stop_audio_playback();
                s.audio_step(AudioEvent::RecordingRequestStart);
            })
            .build(&t.kit)
            .key(MIC_BUTTON_KEY)
    }
}
