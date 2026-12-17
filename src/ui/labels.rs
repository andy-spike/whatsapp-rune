use rune::{Color, Cursor, El, TextEdit, col, el, icon, oklch, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, TextInput, glyphs};

use crate::bridge::UiCommand;
use crate::domain::{ChatId, make_chat_lock_passcode, verify_chat_lock_passcode};
use crate::theme::WhatsAppTheme;
use crate::ui::settings;
use crate::ui::state::{
    AppUiState, ChatLabelsDialogState, PasscodeDialogMode, PasscodeDialogState,
};
use crate::ui::typo;

pub const LABEL_PALETTE: [i32; 8] = [0, 1, 2, 3, 4, 5, 6, 7];

pub fn label_color(t: &WhatsAppTheme, index: i32) -> Color {
    const HUES: [f32; 10] = [22.0, 55.0, 95.0, 140.0, 175.0, 205.0, 240.0, 275.0, 305.0, 335.0];
    let hue = HUES[index.rem_euclid(HUES.len() as i32) as usize];
    if t.dark {
        oklch(0.76, 0.13, hue)
    } else {
        oklch(0.55, 0.15, hue)
    }
}

fn reset_label_editor(s: &mut AppUiState) {
    s.label_name_input = TextEdit::default();
    s.label_editor_id = None;
    s.label_editor_color = 0;
}

pub fn open_manage_labels(s: &mut AppUiState) {
    reset_label_editor(s);
    s.manage_labels_open = true;
    s.dispatch(UiCommand::LoadLabels);
}

pub fn close_manage_labels(s: &mut AppUiState) {
    s.manage_labels_open = false;
    reset_label_editor(s);
}

fn edit_label(s: &mut AppUiState, id: &str) {
    let Some(label) = s.labels.iter().find(|label| label.id == id).cloned() else {
        return;
    };
    s.label_editor_id = Some(label.id);
    s.label_name_input = TextEdit::new(label.name);
    s.label_editor_color = label.color;
}

fn save_label_editor(s: &mut AppUiState) {
    let name = s.label_name_input.text.trim().to_owned();
    if name.is_empty() {
        s.push_toast("Enter a label name", true);
        return;
    }
    let id = s.label_editor_id.clone();
    let color = s.label_editor_color;
    s.dispatch(UiCommand::SaveLabel { id, name, color });
    reset_label_editor(s);
}

pub fn open_chat_labels(s: &mut AppUiState, chat: ChatId) {
    s.chat_labels_dialog = Some(ChatLabelsDialogState {
        chat,
        new_name: TextEdit::default(),
        new_color: 0,
    });
    s.dispatch(UiCommand::LoadLabels);
}

pub fn close_chat_labels(s: &mut AppUiState) {
    s.chat_labels_dialog = None;
}

pub fn open_passcode_dialog(s: &mut AppUiState) {
    let mode = if s.has_chat_lock_passcode() {
        PasscodeDialogMode::Change
    } else {
        PasscodeDialogMode::Set
    };
    s.passcode_dialog = Some(PasscodeDialogState {
        mode,
        current: TextEdit::default(),
        next: TextEdit::default(),
        confirm: TextEdit::default(),
        error: None,
    });
}

pub fn close_passcode_dialog(s: &mut AppUiState) {
    s.passcode_dialog = None;
}

pub fn unlock_locked_chats(s: &mut AppUiState) {
    let passcode = s.lock_gate_input.text.clone();
    if s.try_unlock_locked_chats(&passcode) {
        s.push_toast("Locked chats unlocked", false);
    }
}

fn set_passcode_error(s: &mut AppUiState, message: &str) {
    if let Some(dialog) = s.passcode_dialog.as_mut() {
        dialog.error = Some(message.to_owned());
    }
}

fn save_passcode_dialog(s: &mut AppUiState) {
    let Some(dialog) = s.passcode_dialog.as_ref() else {
        return;
    };
    let mode = dialog.mode;
    let current = dialog.current.text.clone();
    let next = dialog.next.text.clone();
    let confirm = dialog.confirm.text.clone();
    if mode != PasscodeDialogMode::Set {
        let valid = match (
            s.settings.chat_lock_passcode_hash.as_deref(),
            s.settings.chat_lock_passcode_salt.as_deref(),
        ) {
            (Some(hash), Some(salt)) => verify_chat_lock_passcode(&current, hash, salt),
            _ => true,
        };
        if !valid {
            set_passcode_error(s, "Incorrect passcode");
            return;
        }
    }
    match mode {
        PasscodeDialogMode::Set | PasscodeDialogMode::Change => {
            if next.is_empty() {
                set_passcode_error(s, "Enter a passcode");
                return;
            }
            if next != confirm {
                set_passcode_error(s, "Passcodes do not match");
                return;
            }
            let (hash, salt) = make_chat_lock_passcode(&next);
            settings::update_settings(s, |st| {
                st.chat_lock_passcode_hash = Some(hash);
                st.chat_lock_passcode_salt = Some(salt);
            });
            s.locked_chats_unlocked = true;
            s.passcode_dialog = None;
            s.push_toast("Passcode saved", false);
        }
        PasscodeDialogMode::Remove => {
            settings::update_settings(s, |st| {
                st.chat_lock_passcode_hash = None;
                st.chat_lock_passcode_salt = None;
            });
            s.locked_chats_unlocked = false;
            s.lock_gate_input = TextEdit::default();
            s.lock_gate_error = None;
            s.passcode_dialog = None;
            s.push_toast("Passcode removed", false);
        }
    }
}

pub fn overlays(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    manage_labels_overlay(s, t, layer);
    chat_labels_overlay(s, t, layer);
    passcode_overlay(s, t, layer);
}

fn manage_labels_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    if !s.manage_labels_open {
        return;
    }
    let k = &t.kit;
    let mut list = col().key("manage-labels-list").w_full().gap(4.0);
    if s.labels.is_empty() {
        list = list.child(
            text("No labels yet")
                .font(typo::UI)
                .color(t.text_secondary),
        );
    }
    for label in &s.labels {
        let edit_id = label.id.clone();
        let delete_id = label.id.clone();
        let label_row = row()
            .key(format!("label-row-{}", label.id))
            .w_full()
            .h(42.0)
            .gap(10.0)
            .center_y()
            .child(
                el().size(10.0, 10.0)
                    .radius(5.0)
                    .fill(label_color(t, label.color)),
            )
            .child(
                text(label.name.clone())
                    .font(typo::UI)
                    .color(t.text)
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .truncate(),
            )
            .child(
                el().key(format!("label-edit-{}", label.id)).child(
                    Button::new("Edit")
                        .variant(ButtonVariant::Ghost)
                        .on_press(move |s: &mut AppUiState| edit_label(s, &edit_id))
                        .build(k),
                ),
            )
            .child(
                el().key(format!("label-delete-{}", label.id)).child(
                    Button::new("Delete")
                        .variant(ButtonVariant::Ghost)
                        .on_press(move |s: &mut AppUiState| {
                            s.dispatch(UiCommand::DeleteLabel {
                                id: delete_id.clone(),
                            });
                        })
                        .build(k),
                ),
            );
        list = list.child(label_row);
    }

    let mut colors = row().key("label-colors").w_full().gap(8.0).center_y();
    for &color in &LABEL_PALETTE {
        let selected = s.label_editor_color == color;
        let mut swatch = el()
            .key(format!("label-color-{color}"))
            .size(26.0, 26.0)
            .radius(13.0)
            .center()
            .role("button")
            .label(format!("Color {color}"))
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .hover(t.tok.hover)
            .press(t.tok.press)
            .on_press(move |s: &mut AppUiState| s.label_editor_color = color)
            .child(
                el().size(16.0, 16.0)
                    .radius(8.0)
                    .fill(label_color(t, color)),
            );
        if selected {
            swatch = swatch.border(2.0, t.text);
        }
        colors = colors.child(swatch);
    }

    let name_input = TextInput::new(&s.label_name_input)
        .placeholder("Label name")
        .label("Label name")
        .plain()
        .text_style(typo::UI)
        .width(None)
        .on_edit(|s: &mut AppUiState| &mut s.label_name_input)
        .on_submit(|s: &mut AppUiState, _tx| save_label_editor(s))
        .build(k);
    let editor_title = if s.label_editor_id.is_some() {
        "Edit label"
    } else {
        "New label"
    };
    let can_save = !s.label_name_input.text.trim().is_empty();
    let editor_buttons = row()
        .w_full()
        .gap(8.0)
        .child(el().grow(1.0))
        .child(
            el().key("label-new").child(
                Button::new("New label")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut AppUiState| reset_label_editor(s))
                    .build(k),
            ),
        )
        .child(
            el().key("label-save").child(
                Button::new("Save")
                    .variant(ButtonVariant::Submit)
                    .disabled(!can_save)
                    .on_press(save_label_editor)
                    .build(k),
            ),
        );

    let content = col()
        .key("manage-labels-content")
        .w_full()
        .gap(12.0)
        .child(list)
        .child(rune::rule(1.0, t.separator))
        .child(text(editor_title).font(typo::SECTION).color(t.text_secondary))
        .child(el().key("label-name-input").w_full().child(name_input))
        .child(colors)
        .child(editor_buttons);

    Dialog::new("manage-labels", "Manage labels")
        .open(true)
        .width(420.0)
        .fit()
        .body_padded(true)
        .child(content)
        .on_close(close_manage_labels)
        .build(k, layer);
}

fn check_mark(checked: bool, t: &WhatsAppTheme) -> El {
    let mark = el().size(20.0, 20.0).radius(10.0).center();
    if checked {
        mark.fill(t.accent)
            .child(icon(&glyphs::CHECK_SMALL, 14.0).color(t.on_accent))
    } else {
        mark.border(1.5, t.text_secondary.alpha(0.7))
    }
}

fn chat_labels_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = &s.chat_labels_dialog else {
        return;
    };
    let k = &t.kit;
    let chat = dialog.chat.clone();
    let mut list = col().key("chat-labels-list").w_full().gap(2.0);
    if s.labels.is_empty() {
        list = list.child(
            text("No labels yet")
                .font(typo::UI)
                .color(t.text_secondary),
        );
    }
    for label in &s.labels {
        let label_id = label.id.clone();
        let row_chat = chat.clone();
        let checked = s
            .chats
            .iter()
            .find(|c| c.id == chat)
            .is_some_and(|c| c.label_ids.contains(&label.id));
        let label_row = row()
            .key(format!("chat-label-row-{}", label.id))
            .role("checkbox")
            .label(label.name.clone())
            .checked(checked)
            .focusable(true)
            .press_on_return()
            .press_on_down()
            .cursor(Cursor::Pointer)
            .w_full()
            .h(42.0)
            .px(8.0)
            .gap(10.0)
            .center_y()
            .radius(8.0)
            .hover(t.tok.hover)
            .press(t.tok.press)
            .on_press(move |s: &mut AppUiState| {
                let currently = s
                    .chats
                    .iter()
                    .find(|c| c.id == row_chat)
                    .is_some_and(|c| c.label_ids.contains(&label_id));
                let labeled = !currently;
                if let Some(chat) = s.chat_mut(&row_chat) {
                    if labeled {
                        if !chat.label_ids.contains(&label_id) {
                            chat.label_ids.push(label_id.clone());
                        }
                    } else {
                        chat.label_ids.retain(|id| id != &label_id);
                    }
                }
                s.bump_chats_version();
                s.dispatch(UiCommand::SetChatLabel {
                    chat: row_chat.clone(),
                    label_id: label_id.clone(),
                    labeled,
                });
            })
            .child(
                el().size(10.0, 10.0)
                    .radius(5.0)
                    .fill(label_color(t, label.color)),
            )
            .child(
                text(label.name.clone())
                    .font(typo::UI)
                    .color(t.text)
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .truncate(),
            )
            .child(check_mark(checked, t));
        list = list.child(label_row);
    }

    let mut colors = row().key("chat-label-colors").w_full().gap(8.0).center_y();
    for &color in &LABEL_PALETTE {
        let selected = dialog.new_color == color;
        let mut swatch = el()
            .key(format!("chat-label-color-{color}"))
            .size(24.0, 24.0)
            .radius(12.0)
            .center()
            .role("button")
            .label(format!("Color {color}"))
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .hover(t.tok.hover)
            .press(t.tok.press)
            .on_press(move |s: &mut AppUiState| {
                if let Some(dialog) = s.chat_labels_dialog.as_mut() {
                    dialog.new_color = color;
                }
            })
            .child(
                el().size(15.0, 15.0)
                    .radius(7.5)
                    .fill(label_color(t, color)),
            );
        if selected {
            swatch = swatch.border(2.0, t.text);
        }
        colors = colors.child(swatch);
    }

    let new_input = TextInput::new(&dialog.new_name)
        .placeholder("New label name")
        .label("New label name")
        .plain()
        .text_style(typo::UI)
        .width(None)
        .on_edit(|s: &mut AppUiState| match s.chat_labels_dialog.as_mut() {
            Some(dialog) => &mut dialog.new_name,
            None => &mut s.lock_gate_input,
        })
        .on_submit(|s: &mut AppUiState, _tx| create_label_from_chat_dialog(s))
        .build(k);
    let can_create = !dialog.new_name.text.trim().is_empty();
    let create_row = row()
        .key("chat-label-create-row")
        .w_full()
        .h(38.0)
        .gap(8.0)
        .center_y()
        .child(
            el().key("chat-label-new-input")
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .child(new_input),
        )
        .child(
            el().key("chat-label-create").child(
                Button::new("Create")
                    .variant(ButtonVariant::Submit)
                    .disabled(!can_create)
                    .on_press(create_label_from_chat_dialog)
                    .build(k),
            ),
        );
    let footer = row()
        .w_full()
        .gap(8.0)
        .child(el().grow(1.0))
        .child(
            el().key("chat-labels-close").child(
                Button::new("Done")
                    .variant(ButtonVariant::Ghost)
                    .on_press(close_chat_labels)
                    .build(k),
            ),
        );

    let content = col()
        .key("chat-labels-content")
        .w_full()
        .gap(10.0)
        .child(list)
        .child(rune::rule(1.0, t.separator))
        .child(
            text("Create new label")
                .font(typo::SECTION)
                .color(t.text_secondary),
        )
        .child(create_row)
        .child(colors);

    Dialog::new("chat-labels", "Labels")
        .open(true)
        .width(400.0)
        .fit()
        .body_padded(true)
        .child(content)
        .footer(footer)
        .on_close(close_chat_labels)
        .build(k, layer);
}

fn create_label_from_chat_dialog(s: &mut AppUiState) {
    let Some(dialog) = s.chat_labels_dialog.as_mut() else {
        return;
    };
    let name = dialog.new_name.text.trim().to_owned();
    if name.is_empty() {
        return;
    }
    let color = dialog.new_color;
    dialog.new_name = TextEdit::default();
    s.dispatch(UiCommand::SaveLabel {
        id: None,
        name,
        color,
    });
}

fn passcode_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = &s.passcode_dialog else {
        return;
    };
    let k = &t.kit;
    let (title, detail) = match dialog.mode {
        PasscodeDialogMode::Set => (
            "Set passcode",
            "Locked chats stay hidden until you enter this passcode on this computer.",
        ),
        PasscodeDialogMode::Change => (
            "Change passcode",
            "Enter your current passcode, then choose a new one.",
        ),
        PasscodeDialogMode::Remove => (
            "Remove passcode",
            "Enter your current passcode to remove desktop chat lock protection.",
        ),
    };
    let mut content = col()
        .key("passcode-content")
        .w_full()
        .gap(10.0)
        .child(
            text(detail)
                .font(typo::UI)
                .color(t.text_secondary)
                .wrap()
                .w_full(),
        );
    if dialog.mode != PasscodeDialogMode::Set {
        let input = TextInput::new(&dialog.current)
            .placeholder("Current passcode")
            .label("Current passcode")
            .secure()
            .plain()
            .text_style(typo::UI)
            .width(None)
            .on_edit(|s: &mut AppUiState| match s.passcode_dialog.as_mut() {
                Some(dialog) => &mut dialog.current,
                None => &mut s.lock_gate_input,
            })
            .build(k);
        content = content.child(
            el().key("passcode-current")
                .w_full()
                .child(input),
        );
    }
    if dialog.mode != PasscodeDialogMode::Remove {
        let new_input = TextInput::new(&dialog.next)
            .placeholder("New passcode")
            .label("New passcode")
            .secure()
            .plain()
            .text_style(typo::UI)
            .width(None)
            .on_edit(|s: &mut AppUiState| match s.passcode_dialog.as_mut() {
                Some(dialog) => &mut dialog.next,
                None => &mut s.lock_gate_input,
            })
            .build(k);
        let confirm_input = TextInput::new(&dialog.confirm)
            .placeholder("Confirm passcode")
            .label("Confirm passcode")
            .secure()
            .plain()
            .text_style(typo::UI)
            .width(None)
            .on_edit(|s: &mut AppUiState| match s.passcode_dialog.as_mut() {
                Some(dialog) => &mut dialog.confirm,
                None => &mut s.lock_gate_input,
            })
            .on_submit(|s: &mut AppUiState, _tx| save_passcode_dialog(s))
            .build(k);
        content = content
            .child(el().key("passcode-new").w_full().child(new_input))
            .child(el().key("passcode-confirm").w_full().child(confirm_input));
    }
    if let Some(error) = &dialog.error {
        content = content.child(
            text(error.clone())
                .key("passcode-error")
                .font(typo::CAPTION)
                .color(t.danger),
        );
    }
    let mut footer = row()
        .w_full()
        .gap(8.0)
        .child(el().grow(1.0))
        .child(
            el().key("passcode-cancel").child(
                Button::new("Cancel")
                    .variant(ButtonVariant::Ghost)
                    .on_press(close_passcode_dialog)
                    .build(k),
            ),
        );
    if dialog.mode == PasscodeDialogMode::Change {
        footer = footer.child(
            el().key("passcode-remove").child(
                Button::new("Remove passcode")
                    .variant(ButtonVariant::Outline)
                    .on_press(|s: &mut AppUiState| {
                        s.passcode_dialog = Some(PasscodeDialogState {
                            mode: PasscodeDialogMode::Remove,
                            current: TextEdit::default(),
                            next: TextEdit::default(),
                            confirm: TextEdit::default(),
                            error: None,
                        });
                    })
                    .build(k),
            ),
        );
    }
    let save_label = match dialog.mode {
        PasscodeDialogMode::Remove => "Remove passcode",
        PasscodeDialogMode::Set | PasscodeDialogMode::Change => "Save passcode",
    };
    let save_variant = match dialog.mode {
        PasscodeDialogMode::Remove => ButtonVariant::Danger,
        PasscodeDialogMode::Set | PasscodeDialogMode::Change => ButtonVariant::Submit,
    };
    footer = footer.child(
        el().key("passcode-save").child(
            Button::new(save_label)
                .variant(save_variant)
                .on_press(save_passcode_dialog)
                .build(k),
        ),
    );

    Dialog::new("passcode", title)
        .open(true)
        .width(420.0)
        .fit()
        .body_padded(true)
        .child(content)
        .footer(footer)
        .on_close(close_passcode_dialog)
        .build(k, layer);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{ChatFilter, ChatKind, ChatLabel, ChatSummary};
    use crate::ui::state::ChatLabelsDialogState;

    fn summary(id: &str, label_ids: Vec<String>) -> ChatSummary {
        ChatSummary {
            id: ChatId::new(id),
            kind: ChatKind::Direct,
            title: "Ada".into(),
            avatar_path: None,
            initials: "A".into(),
            last_message_preview: "hi".into(),
            last_sender: None,
            last_media: None,
            last_message_ts: 1,
            last_message_outgoing: false,
            last_receipt: None,
            unread_count: 0,
            pinned: false,
            muted_until: None,
            archived: false,
            typing_users: Vec::new(),
            ephemeral_expiration: 0,
            pinned_message_id: None,
            pinned_until: None,
            favorite: false,
            locked: false,
            label_ids,
        }
    }

    #[test]
    fn passcode_dialog_hashes_sets_verifies_and_removes_without_plaintext() {
        let mut s = AppUiState::default();
        open_passcode_dialog(&mut s);
        let dialog = s.passcode_dialog.as_mut().unwrap();
        assert_eq!(dialog.mode, PasscodeDialogMode::Set);
        dialog.next = TextEdit::new("secret pin");
        dialog.confirm = TextEdit::new("secret pin");
        save_passcode_dialog(&mut s);
        assert!(s.passcode_dialog.is_none());
        assert!(s.has_chat_lock_passcode());
        assert_ne!(
            s.settings.chat_lock_passcode_hash.as_deref(),
            Some("secret pin")
        );
        assert_ne!(
            s.settings.chat_lock_passcode_salt.as_deref(),
            Some("secret pin")
        );
        assert!(s.locked_chats_unlocked);
        let hash = s.settings.chat_lock_passcode_hash.clone().unwrap();
        let salt = s.settings.chat_lock_passcode_salt.clone().unwrap();
        assert!(verify_chat_lock_passcode("secret pin", &hash, &salt));

        s.locked_chats_unlocked = false;
        assert!(!s.try_unlock_locked_chats("wrong"));
        assert_eq!(s.lock_gate_error.as_deref(), Some("Incorrect passcode"));
        assert!(s.try_unlock_locked_chats("secret pin"));
        assert!(s.locked_chats_unlocked);
        assert!(s.lock_gate_error.is_none());

        open_passcode_dialog(&mut s);
        assert_eq!(
            s.passcode_dialog.as_ref().unwrap().mode,
            PasscodeDialogMode::Change
        );
        s.passcode_dialog.as_mut().unwrap().current = TextEdit::new("wrong");
        s.passcode_dialog.as_mut().unwrap().next = TextEdit::new("new pin");
        s.passcode_dialog.as_mut().unwrap().confirm = TextEdit::new("new pin");
        save_passcode_dialog(&mut s);
        assert_eq!(
            s.passcode_dialog.as_ref().unwrap().error.as_deref(),
            Some("Incorrect passcode")
        );

        s.passcode_dialog.as_mut().unwrap().current = TextEdit::new("secret pin");
        save_passcode_dialog(&mut s);
        assert!(s.passcode_dialog.is_none());
        assert!(s.has_chat_lock_passcode());
        let new_hash = s.settings.chat_lock_passcode_hash.clone().unwrap();
        let new_salt = s.settings.chat_lock_passcode_salt.clone().unwrap();
        assert!(verify_chat_lock_passcode("new pin", &new_hash, &new_salt));
        assert!(!verify_chat_lock_passcode("secret pin", &new_hash, &new_salt));

        open_passcode_dialog(&mut s);
        s.passcode_dialog.as_mut().unwrap().mode = PasscodeDialogMode::Remove;
        s.passcode_dialog.as_mut().unwrap().current = TextEdit::new("new pin");
        save_passcode_dialog(&mut s);
        assert!(!s.has_chat_lock_passcode());
        assert!(s.passcode_dialog.is_none());
        assert!(s.settings.chat_lock_passcode_hash.is_none());
        assert!(s.settings.chat_lock_passcode_salt.is_none());
    }

    #[test]
    fn chat_labels_dialog_toggles_membership_and_creates_labels() {
        let mut s = AppUiState::default();
        let chat = ChatId::new("a@s.whatsapp.net");
        s.chats = vec![summary(chat.as_str(), vec![])];
        s.labels = vec![ChatLabel {
            id: "work".into(),
            name: "Work".into(),
            color: 2,
            order_index: 0,
        }];
        open_chat_labels(&mut s, chat.clone());
        assert!(s.chat_labels_dialog.is_some());
        s.dispatch(UiCommand::SetChatLabel {
            chat: chat.clone(),
            label_id: "work".into(),
            labeled: true,
        });
        s.chat_mut(&chat).unwrap().label_ids.push("work".into());
        assert!(ChatFilter::Label("work".into()).matches(&s.chats[0]));
        {
            let dialog = s.chat_labels_dialog.as_mut().unwrap();
            dialog.new_name = TextEdit::new("  Family  ");
            dialog.new_color = 4;
        }
        create_label_from_chat_dialog(&mut s);
        assert!(
            s.dispatched_commands
                .iter()
                .any(|command| matches!(
                    command,
                    UiCommand::SaveLabel {
                        id: None,
                        name,
                        color: 4
                    } if name == "Family"
                ))
        );
        assert!(
            s.chat_labels_dialog
                .as_ref()
                .is_some_and(|dialog: &ChatLabelsDialogState| dialog.new_name.text.is_empty())
        );
        close_chat_labels(&mut s);
        assert!(s.chat_labels_dialog.is_none());
    }
}
