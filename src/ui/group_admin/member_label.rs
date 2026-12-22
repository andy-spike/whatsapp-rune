use super::*;

pub fn member_label_section(
    s: &AppUiState,
    t: &WhatsAppTheme,
    chat: &ChatId,
    group: &GroupInfo,
) -> Option<El> {
    if !group.participant_label_enabled {
        return None;
    }
    let k = &t.kit;
    let current = own_member_label(s, chat);
    let chat_edit = chat.clone();
    let label_text = current
        .clone()
        .unwrap_or_else(|| "No label".to_owned());
    Some(
        panel(t, "group-member-label")
            .child(
                text("Your label in this group")
                    .key("group-member-label-title")
                    .font(typo::SECTION)
                    .color(t.text_secondary),
            )
            .child(
                row()
                    .key("group-member-label-row")
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(
                        text(label_text)
                            .key("group-member-label-value")
                            .font(typo::BODY)
                            .color(if current.is_some() {
                                t.text
                            } else {
                                t.text_secondary
                            })
                            .grow(1.0)
                            .shrink()
                            .min_w(0.0)
                            .truncate(),
                    )
                    .child(
                        Button::new("Edit label")
                            .variant(ButtonVariant::Outline)
                            .on_press(move |s: &mut AppUiState| {
                                open_member_label_dialog(s, &chat_edit);
                            })
                            .build(k)
                            .key("group-member-label-edit"),
                    ),
            )
            .child(
                text("Admins and members see this label next to your name.")
                    .key("group-member-label-hint")
                    .font(typo::CAPTION)
                    .color(t.text_secondary)
                    .wrap()
                    .w_full(),
            ),
    )
}

pub(super) fn member_label_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.groups.member_label_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    let input = TextInput::new(&dialog.input)
        .placeholder("e.g. Design lead")
        .label("Your label in this group")
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.groups
                .member_label_dialog
                .as_mut()
                .map(|dialog| &mut dialog.input)
        })
        .on_submit(|s: &mut AppUiState, _tx| save_member_label(s))
        .build(k)
        .key("group-member-label-input");
    let body = col().w_full().gap(10.0).child(
        field(t, "Your label in this group", input).key("group-member-label-field"),
    );
    let clear_chat = dialog.chat.clone();
    let footer = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(close_member_label_dialog)
                .build(k)
                .key("group-member-label-cancel"),
        )
        .child(
            Button::new("Clear")
                .variant(ButtonVariant::Outline)
                .on_press(move |s: &mut AppUiState| {
                    if let Some(dialog) = s.groups.member_label_dialog.as_mut() {
                        dialog.input = TextEdit::default();
                    }
                    save_member_label(s);
                    let _ = clear_chat;
                })
                .build(k)
                .key("group-member-label-clear"),
        )
        .child(
            Button::new("Save")
                .variant(ButtonVariant::Submit)
                .on_press(save_member_label)
                .build(k)
                .key("group-member-label-save"),
        );
    Dialog::new("group-member-label", "Group label")
        .open(true)
        .width(420.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(close_member_label_dialog)
        .build(k, layer);
}
