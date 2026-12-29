use rune::{Color, Cursor, El, TextEdit, col, el, icon, oklch, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, TextInput, glyphs};
use zeroize::Zeroize;

use crate::bridge::UiCommand;
use crate::domain::{ChatId, MessageId, make_chat_lock_passcode};
use crate::theme::WhatsAppTheme;
use crate::ui::settings;
use crate::ui::state::{
    AppUiState, ChatLabelsDialogState, LabelEditorTarget, LockAccessEvent, ManageLabelsEvent,
    MessageLabelsDialogState, PasscodeDialogMode, PasscodeDialogState, clear_secret_text,
    secret_text_edit,
};
use crate::ui::typo;

pub const LABEL_PALETTE: [i32; 8] = [0, 1, 2, 3, 4, 5, 6, 7];

pub fn label_color(t: &WhatsAppTheme, index: i32) -> Color {
    const HUES: [f32; 10] = [
        22.0, 55.0, 95.0, 140.0, 175.0, 205.0, 240.0, 275.0, 305.0, 335.0,
    ];
    let hue = HUES[index.rem_euclid(HUES.len() as i32) as usize];
    if t.dark {
        oklch(0.76, 0.13, hue)
    } else {
        oklch(0.55, 0.15, hue)
    }
}

fn reset_label_editor(s: &mut AppUiState) {
    s.labels.label_name_input = TextEdit::default();
    s.labels.editor_target = LabelEditorTarget::New;
    s.labels.label_editor_color = 0;
}

pub fn open_manage_labels(s: &mut AppUiState) {
    reset_label_editor(s);
    let _ = s.labels.manage.step(ManageLabelsEvent::Open);
    s.dispatch(UiCommand::LoadLabels);
}

pub fn close_manage_labels(s: &mut AppUiState) {
    let _ = s.labels.manage.step(ManageLabelsEvent::Close);
    reset_label_editor(s);
}

fn edit_label(s: &mut AppUiState, id: &str) {
    let Some(label) = s.labels.items.iter().find(|label| label.id == id).cloned() else {
        return;
    };
    s.labels.editor_target = LabelEditorTarget::Existing(label.id);
    s.labels.label_name_input = TextEdit::new(label.name);
    s.labels.label_editor_color = label.color;
}

fn save_label_editor(s: &mut AppUiState) {
    let name = s.labels.label_name_input.text.trim().to_owned();
    if name.is_empty() {
        s.push_toast("Enter a label name", true);
        return;
    }
    let id = s.labels.editor_target.id().map(str::to_owned);
    let color = s.labels.label_editor_color;
    s.dispatch(UiCommand::SaveLabel { id, name, color });
    reset_label_editor(s);
}

pub fn open_chat_labels(s: &mut AppUiState, chat: ChatId) {
    s.labels.chat_labels_dialog.open(ChatLabelsDialogState {
        chat,
        new_name: TextEdit::default(),
        new_color: 0,
    });
    s.dispatch(UiCommand::LoadLabels);
}

pub fn close_chat_labels(s: &mut AppUiState) {
    s.labels.chat_labels_dialog.close();
}

pub fn open_message_labels(s: &mut AppUiState, chat: ChatId, message_id: MessageId) {
    s.labels
        .message_labels_dialog
        .open(MessageLabelsDialogState { chat, message_id });
    s.dispatch(UiCommand::LoadLabels);
}

pub fn close_message_labels(s: &mut AppUiState) {
    s.labels.message_labels_dialog.close();
}

pub fn open_passcode_dialog(s: &mut AppUiState) {
    let mode = if s.has_chat_lock_passcode() {
        PasscodeDialogMode::Change
    } else {
        PasscodeDialogMode::Set
    };
    s.labels.passcode_dialog.open(PasscodeDialogState {
        mode,
        current: secret_text_edit(),
        next: secret_text_edit(),
        confirm: secret_text_edit(),
        error: None,
    });
}

pub fn close_passcode_dialog(s: &mut AppUiState) {
    if let Some(dialog) = s.labels.passcode_dialog.as_mut() {
        clear_secret_text(&mut dialog.current);
        clear_secret_text(&mut dialog.next);
        clear_secret_text(&mut dialog.confirm);
    }
    s.labels.passcode_dialog.close();
}

pub fn unlock_locked_chats(s: &mut AppUiState) {
    let mut passcode = s.labels.lock_gate_input.text.clone();
    let unlocked = s.try_unlock_locked_chats(&passcode);
    passcode.zeroize();
    if unlocked {
        s.push_toast("Locked chats unlocked", false);
    }
}

fn set_passcode_error(s: &mut AppUiState, message: &str) {
    if let Some(dialog) = s.labels.passcode_dialog.as_mut() {
        dialog.error = Some(message.to_owned());
    }
}

fn save_passcode_dialog(s: &mut AppUiState) {
    let Some(dialog) = s.labels.passcode_dialog.as_ref() else {
        return;
    };
    let mode = dialog.mode;
    let mut current = dialog.current.text.clone();
    let mut next = dialog.next.text.clone();
    let mut confirm = dialog.confirm.text.clone();
    if mode != PasscodeDialogMode::Set
        && let Err(error) = s.verify_chat_lock_passcode_checked(&current, false)
    {
        current.zeroize();
        next.zeroize();
        confirm.zeroize();
        set_passcode_error(s, &error);
        return;
    }
    match mode {
        PasscodeDialogMode::Set | PasscodeDialogMode::Change => {
            if next.is_empty() {
                current.zeroize();
                next.zeroize();
                confirm.zeroize();
                set_passcode_error(s, "Enter a passcode");
                return;
            }
            if next != confirm {
                current.zeroize();
                next.zeroize();
                confirm.zeroize();
                set_passcode_error(s, "Passcodes do not match");
                return;
            }
            let (hash, salt) = make_chat_lock_passcode(&next);
            current.zeroize();
            next.zeroize();
            confirm.zeroize();
            settings::update_settings(s, |st| {
                st.chat_lock_passcode_hash = Some(hash);
                st.chat_lock_passcode_salt = Some(salt);
            });
            s.labels.lock_failed_attempts = 0;
            s.labels.lock_lockout_until = 0;
            clear_secret_text(&mut s.labels.lock_gate_input);
            let _ = s.labels.lock_access.step(LockAccessEvent::UnlockSuccess);
            close_passcode_dialog(s);
            s.push_toast("Passcode saved", false);
        }
        PasscodeDialogMode::Remove => {
            current.zeroize();
            next.zeroize();
            confirm.zeroize();
            settings::update_settings(s, |st| {
                st.chat_lock_passcode_hash = None;
                st.chat_lock_passcode_salt = None;
            });
            s.labels.lock_failed_attempts = 0;
            s.labels.lock_lockout_until = 0;
            s.lock_chat_access();
            close_passcode_dialog(s);
            s.push_toast("Passcode removed", false);
        }
    }
}

pub fn overlays(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    manage_labels_overlay(s, t, layer);
    chat_labels_overlay(s, t, layer);
    message_labels_overlay(s, t, layer);
    passcode_overlay(s, t, layer);
}

fn manage_labels_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    if !s.labels.manage.is_open() {
        return;
    }
    let k = &t.kit;
    let mut list = col().key("manage-labels-list").w_full().gap(4.0);
    if s.labels.items.is_empty() {
        list = list.child(text("No labels yet").font(typo::UI).color(t.text_secondary));
    }
    for label in &s.labels.items {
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
        let selected = s.labels.label_editor_color == color;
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
            .on_press(move |s: &mut AppUiState| s.labels.label_editor_color = color)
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

    let name_input = TextInput::new(&s.labels.label_name_input)
        .placeholder("Label name")
        .label("Label name")
        .plain()
        .text_style(typo::UI)
        .width(None)
        .on_edit(|s: &mut AppUiState| &mut s.labels.label_name_input)
        .on_submit(|s: &mut AppUiState, _tx| save_label_editor(s))
        .build(k);
    let editor_title = if s.labels.editor_target.is_existing() {
        "Edit label"
    } else {
        "New label"
    };
    let can_save = !s.labels.label_name_input.text.trim().is_empty();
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
        .child(
            text(editor_title)
                .font(typo::SECTION)
                .color(t.text_secondary),
        )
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
    let Some(dialog) = s.labels.chat_labels_dialog.state() else {
        return;
    };
    let k = &t.kit;
    let chat = dialog.chat.clone();
    let mut list = col().key("chat-labels-list").w_full().gap(2.0);
    if s.labels.items.is_empty() {
        list = list.child(text("No labels yet").font(typo::UI).color(t.text_secondary));
    }
    for label in &s.labels.items {
        let label_id = label.id.clone();
        let row_chat = chat.clone();
        let checked = s
            .chat_list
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
                    .chat_list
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
                if let Some(dialog) = s.labels.chat_labels_dialog.as_mut() {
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
        .on_edit(
            |s: &mut AppUiState| match s.labels.chat_labels_dialog.as_mut() {
                Some(dialog) => &mut dialog.new_name,
                None => &mut s.labels.label_name_input,
            },
        )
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
    let footer = row().w_full().gap(8.0).child(el().grow(1.0)).child(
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

fn message_labels_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.labels.message_labels_dialog.state() else {
        return;
    };
    let k = &t.kit;
    let chat = dialog.chat.clone();
    let message_id = dialog.message_id.clone();
    let mut list = col().key("message-labels-list").w_full().gap(2.0);
    if s.labels.items.is_empty() {
        list = list.child(
            text("No labels yet. Create one from a chat's menu.")
                .font(typo::UI)
                .color(t.text_secondary)
                .wrap(),
        );
    }
    for label in &s.labels.items {
        let label_id = label.id.clone();
        let chat_row = chat.clone();
        let message_row = message_id.clone();
        let checked = s
            .message(&chat, &message_id)
            .is_some_and(|message| message.label_ids.contains(&label.id));
        let label_row = row()
            .key(format!("message-label-row-{}", label.id))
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
                    .message(&chat_row, &message_row)
                    .is_some_and(|message| message.label_ids.contains(&label_id));
                let labeled = !currently;
                if let Some(message) = s.message_mut(&chat_row, &message_row) {
                    if labeled {
                        if !message.label_ids.contains(&label_id) {
                            message.label_ids.push(label_id.clone());
                        }
                    } else {
                        message.label_ids.retain(|id| id != &label_id);
                    }
                }
                s.dispatch(UiCommand::SetMessageLabel {
                    chat: chat_row.clone(),
                    message_id: message_row.clone(),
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
    let footer = row().w_full().gap(8.0).child(el().grow(1.0)).child(
        el().key("message-labels-close").child(
            Button::new("Done")
                .variant(ButtonVariant::Ghost)
                .on_press(close_message_labels)
                .build(k),
        ),
    );
    Dialog::new("message-labels", "Labels on this message")
        .open(true)
        .width(360.0)
        .fit()
        .body_padded(true)
        .child(col().key("message-labels-content").w_full().gap(8.0).child(list))
        .footer(footer)
        .on_close(close_message_labels)
        .build(k, layer);
}

fn create_label_from_chat_dialog(s: &mut AppUiState) {
    let Some(dialog) = s.labels.chat_labels_dialog.as_mut() else {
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
    let Some(dialog) = s.labels.passcode_dialog.state() else {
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
    let mut content = col().key("passcode-content").w_full().gap(10.0).child(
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
            .text_style(typo::UI)
            .width(None)
            .on_edit(
                |s: &mut AppUiState| match s.labels.passcode_dialog.as_mut() {
                    Some(dialog) => &mut dialog.current,
                    None => &mut s.labels.lock_gate_input,
                },
            )
            .build(k);
        content = content.child(el().key("passcode-current").w_full().child(input));
    }
    if dialog.mode != PasscodeDialogMode::Remove {
        let new_input = TextInput::new(&dialog.next)
            .placeholder("New passcode")
            .label("New passcode")
            .text_style(typo::UI)
            .width(None)
            .on_edit(
                |s: &mut AppUiState| match s.labels.passcode_dialog.as_mut() {
                    Some(dialog) => &mut dialog.next,
                    None => &mut s.labels.lock_gate_input,
                },
            )
            .build(k);
        let confirm_input = TextInput::new(&dialog.confirm)
            .placeholder("Confirm passcode")
            .label("Confirm passcode")
            .text_style(typo::UI)
            .width(None)
            .on_edit(
                |s: &mut AppUiState| match s.labels.passcode_dialog.as_mut() {
                    Some(dialog) => &mut dialog.confirm,
                    None => &mut s.labels.lock_gate_input,
                },
            )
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
    let mut footer = row().w_full().gap(8.0).child(el().grow(1.0)).child(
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
                        close_passcode_dialog(s);
                        s.labels.passcode_dialog.open(PasscodeDialogState {
                            mode: PasscodeDialogMode::Remove,
                            current: secret_text_edit(),
                            next: secret_text_edit(),
                            confirm: secret_text_edit(),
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
