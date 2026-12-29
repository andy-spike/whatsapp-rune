use rune::{Color, Cursor, El, FileDialogOptions, TextEdit, Tx, col, el, row, text};
use crate::ui::widgets::A11yActions;
use rune_kit::{Button, ButtonVariant, Dialog, SegmentedControl, TextInput};

use crate::domain::TextStatusDuration;
use crate::theme::WhatsAppTheme;
use crate::ui::format::phone_display;
use crate::ui::state::AppUiState;
use crate::ui::typo;
use crate::ui::widgets::{initials_of, photo_avatar};

const QUICK_EMOJIS: [&str; 6] = ["😀", "🎉", "✨", "❤️", "🔥", "🌙"];

pub fn close(s: &mut AppUiState) {
    s.close_own_profile();
}

fn open_avatar_picker(tx: &mut Tx) {
    let mut options =
        FileDialogOptions::new().filter("Images", &["jpg", "jpeg", "png", "webp", "gif"]);
    options.title = "Choose profile photo".into();
    tx.open_file(options, |s: &mut AppUiState, result, _tx| {
        if s.is_app_lock_locked() {
            return;
        }
        if let Ok(Some(path)) = result {
            s.submit_own_profile_picture(path);
        }
    });
}

fn formatted_phone(phone: &str) -> String {
    if phone.starts_with('+') {
        phone_display(phone)
    } else {
        phone_display(&format!("+{phone}"))
    }
}

fn field_label(t: &WhatsAppTheme, label: &str) -> El {
    text(label.to_owned())
        .font(typo::CAPTION_STRONG)
        .color(t.text_secondary)
}

fn info_row(t: &WhatsAppTheme, key: &str, label: &str, value: String) -> El {
    row()
        .key(key)
        .w_full()
        .gap(12.0)
        .center_y()
        .child(
            text(label.to_owned())
                .font(typo::CAPTION_STRONG)
                .color(t.text_secondary)
                .w(78.0),
        )
        .child(
            text(value)
                .font(typo::BODY)
                .color(t.text)
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .wrap(),
        )
}

fn emoji_chip(t: &WhatsAppTheme, key: String, emoji: &'static str) -> El {
    el().key(key)
        .size(32.0, 32.0)
        .radius(16.0)
        .center()
        .fill(t.row_selected)
        .role("button")
        .label(format!("Use {emoji}"))
        .help(emoji)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .on_press(move |s: &mut AppUiState| {
            s.profile.own_profile_emoji_input = TextEdit::new(emoji);
            s.mark_own_profile_dirty();
        })
        .child(text(emoji.to_owned()).font(typo::BODY_STRONG).color(t.text))
}

pub fn own_profile_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    if !s.profile.panel.is_open() {
        return;
    }
    let k = &t.kit;
    let profile = s.profile.own_profile.as_ref();
    let name = profile
        .map(|profile| profile.push_name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "You".to_owned());
    let initials = initials_of(&name);
    let avatar_path = profile.and_then(|profile| profile.avatar_path.as_deref());
    let avatar_id = s
        .session
        .own_user_id
        .as_ref()
        .map_or("own-profile", |id| id.as_str());
    let avatar = el()
        .key("profile-avatar")
        .role("button")
        .label("Change profile photo")
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .radius(54.0)
        .padding(4.0)
        .border(2.0, Color::TRANSPARENT)
        .hover(t.tok.hover)
        .hover_border(t.accent.alpha(0.55))
        .press(t.tok.press)
        .focus_ring(2.0, 2.0, t.accent)
        .on_press(|_s: &mut AppUiState, tx: &mut Tx| open_avatar_picker(tx))
        .child(photo_avatar(
            s,
            t,
            avatar_id,
            &initials,
            avatar_path,
            96.0,
            2.0,
        ));
    let has_photo = avatar_path.is_some();

    let identity = col()
        .key("profile-identity")
        .w_full()
        .items_center()
        .gap(12.0)
        .py(4.0)
        .child(avatar)
        .child(
            row()
                .w_full()
                .justify_center()
                .gap(8.0)
                .child(
                    Button::new("Change photo")
                        .variant(ButtonVariant::Outline)
                        .on_press(|_s: &mut AppUiState, tx: &mut Tx| open_avatar_picker(tx))
                        .build(k).with_a11y_actions()
                        .key("profile-change-photo"),
                )
                .child(
                    Button::new("Remove photo")
                        .variant(ButtonVariant::Ghost)
                        .disabled(!has_photo)
                        .on_press(|s: &mut AppUiState| s.remove_own_profile_picture())
                        .build(k).with_a11y_actions()
                        .key("profile-remove-photo"),
                ),
        );

    let name_input = TextInput::new(&s.profile.own_profile_name_input)
        .placeholder("Your name")
        .label("Display name")
        .clear_button()
        .width(None)
        .on_edit(|s: &mut AppUiState| &mut s.profile.own_profile_name_input)
        .on_change(|s: &mut AppUiState, _tx| s.mark_own_profile_dirty())
        .on_submit(|s: &mut AppUiState, _tx| s.submit_own_profile_name())
        .on_action(|s: &mut AppUiState, _tx| {
            s.profile.own_profile_name_input = TextEdit::default();
            s.mark_own_profile_dirty();
        })
        .build(k).with_a11y_actions()
        .key("profile-name-input");
    let name_section = col()
        .key("profile-name-section")
        .w_full()
        .gap(6.0)
        .child(field_label(t, "Display name"))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(el().grow(1.0).shrink().min_w(0.0).child(name_input))
                .child(
                    Button::new("Save")
                        .variant(ButtonVariant::Submit)
                        .on_press(|s: &mut AppUiState| s.submit_own_profile_name())
                        .build(k).with_a11y_actions()
                        .key("profile-name-save"),
                ),
        )
        .child(
            text("This is the name your contacts see.")
                .font(typo::CAPTION)
                .color(t.text_secondary),
        );

    let about_input = TextInput::new(&s.profile.own_profile_about_input)
        .placeholder("What's on your mind?")
        .label("Status text")
        .clear_button()
        .width(None)
        .on_edit(|s: &mut AppUiState| &mut s.profile.own_profile_about_input)
        .on_change(|s: &mut AppUiState, _tx| s.mark_own_profile_dirty())
        .on_submit(|s: &mut AppUiState, _tx| s.submit_own_text_status())
        .on_action(|s: &mut AppUiState, _tx| {
            s.profile.own_profile_about_input = TextEdit::default();
            s.mark_own_profile_dirty();
        })
        .build(k).with_a11y_actions()
        .key("profile-about-input");
    let emoji_input = TextInput::new(&s.profile.own_profile_emoji_input)
        .placeholder("😀")
        .label("Status emoji")
        .clear_button()
        .width(Some(88.0))
        .on_edit(|s: &mut AppUiState| &mut s.profile.own_profile_emoji_input)
        .on_change(|s: &mut AppUiState, _tx| s.mark_own_profile_dirty())
        .on_submit(|s: &mut AppUiState, _tx| s.submit_own_text_status())
        .on_action(|s: &mut AppUiState, _tx| {
            s.profile.own_profile_emoji_input = TextEdit::default();
            s.mark_own_profile_dirty();
        })
        .build(k).with_a11y_actions()
        .key("profile-emoji-input");
    let mut emojis = row().w_full().gap(6.0).center_y().child(emoji_input);
    for (index, emoji) in QUICK_EMOJIS.iter().enumerate() {
        emojis = emojis.child(emoji_chip(t, format!("profile-emoji-quick-{index}"), emoji));
    }
    let labels: Vec<&str> = TextStatusDuration::ALL
        .iter()
        .map(|duration| duration.label())
        .collect();
    let selected = TextStatusDuration::ALL
        .iter()
        .position(|duration| *duration == s.profile.own_profile_duration);
    let duration = el().key("profile-duration").child(
        SegmentedControl::new(&labels, selected)
            .label("Status duration")
            .fit()
            .on_pick(|s: &mut AppUiState, index: usize, _tx| {
                if let Some(duration) = TextStatusDuration::ALL.get(index) {
                    s.profile.own_profile_duration = *duration;
                    s.mark_own_profile_dirty();
                }
            })
            .build(k).with_a11y_actions(),
    );
    let about_section = col()
        .key("profile-about-section")
        .w_full()
        .gap(8.0)
        .child(field_label(t, "About"))
        .child(about_input)
        .child(emojis)
        .child(
            row()
                .w_full()
                .gap(12.0)
                .center_y()
                .child(field_label(t, "Status lasts"))
                .child(duration),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .child(el().grow(1.0))
                .child(
                    Button::new("Clear")
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut AppUiState| s.clear_own_text_status())
                        .build(k).with_a11y_actions()
                        .key("profile-about-clear"),
                )
                .child(
                    Button::new("Save")
                        .variant(ButtonVariant::Submit)
                        .on_press(|s: &mut AppUiState| s.submit_own_text_status())
                        .build(k).with_a11y_actions()
                        .key("profile-about-save"),
                ),
        );

    let mut body = col()
        .key("profile-content")
        .w_full()
        .gap(18.0)
        .child(identity)
        .child(name_section)
        .child(about_section);

    let mut details = col().key("profile-details").w_full().gap(8.0);
    let mut has_details = false;
    if let Some(phone) = profile.and_then(|profile| profile.phone.as_deref())
        && !phone.trim().is_empty()
    {
        details = details.child(info_row(
            t,
            "profile-phone",
            "Phone",
            formatted_phone(phone),
        ));
        has_details = true;
    }
    if let Some(username) = profile
        .and_then(|profile| profile.username.as_deref())
        .map(str::trim)
        .filter(|username| !username.is_empty())
    {
        details = details.child(info_row(
            t,
            "profile-username",
            "Username",
            format!("@{username}"),
        ));
        has_details = true;
    }
    if has_details {
        body = body
            .child(el().w_full().h(1.0).fill(t.separator))
            .child(details);
    }

    Dialog::new("profile", "Profile")
        .open(true)
        .width(460.0)
        .fit()
        .body_padded(true)
        .body_scrollable(true)
        .child(body)
        .on_close(close)
        .build(k, layer);
}
