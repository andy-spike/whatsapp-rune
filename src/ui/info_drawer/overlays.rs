use super::*;

pub fn overlays(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    block_confirm_overlay(s, t, layer);
    report_dialog_overlay(s, t, layer);
}

pub(super) fn contact_name_for(s: &AppUiState, user: &UserId) -> String {
    let chat_id = ChatId::new(user.0.clone());
    s.contacts.items
        .get(user)
        .map(ContactInfo::display_name)
        .or_else(|| {
            s.chat_list.chats
                .iter()
                .find(|chat| chat.id == chat_id)
                .map(|chat| chat.title.clone())
        })
        .unwrap_or_else(|| user.to_string())
}

pub(super) fn block_confirm_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(user) = s.contacts.confirm_block_user.as_ref() else {
        return;
    };
    let k = &t.kit;
    let name = contact_name_for(s, user);
    let body = col()
        .key("confirm-block-body")
        .w_full()
        .gap(12.0)
        .child(
            text(format!(
                "Block {name}? They won't be able to send you messages or call you.",
            ))
            .font(BODY)
            .color(t.text)
            .wrap()
            .w_full(),
        );
    let footer = row()
        .w_full()
        .gap(8.0)
        .child(el().grow(1.0))
        .child(
            el().key("confirm-block-cancel").child(
                Button::new("Cancel")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut AppUiState| s.cancel_block_contact())
                    .build(k),
            ),
        )
        .child(
            el().key("confirm-block-confirm").child(
                Button::new("Block")
                    .variant(ButtonVariant::Danger)
                    .on_press(|s: &mut AppUiState| s.confirm_block_contact())
                    .build(k),
            ),
        );
    Dialog::new("confirm-block", "Block contact?")
        .open(true)
        .width(400.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(|s: &mut AppUiState| s.cancel_block_contact())
        .build(k, layer);
}

pub(super) fn report_dialog_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.dialogs.report_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    let body = col()
        .key("report-spam-body")
        .w_full()
        .gap(12.0)
        .child(
            text(format!(
                "Report {} to WhatsApp as spam? WhatsApp may review recent messages from this chat.",
                dialog.name,
            ))
            .font(BODY)
            .color(t.text)
            .wrap()
            .w_full(),
        )
        .child(setting_row(
            t,
            "report-block-toggle",
            "Also block contact",
            Some("Block them from sending new messages"),
            Toggle::new(dialog.block_after.is_block())
                .on_toggle(|s: &mut AppUiState| s.toggle_report_block()),
        ));
    let footer = row()
        .w_full()
        .gap(8.0)
        .child(el().grow(1.0))
        .child(
            el().key("report-spam-cancel").child(
                Button::new("Cancel")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut AppUiState| s.close_report_dialog())
                    .build(k),
            ),
        )
        .child(
            el().key("report-spam-submit").child(
                Button::new(if dialog.block_after.is_block() {
                    "Report and block"
                } else {
                    "Report"
                })
                .variant(ButtonVariant::Danger)
                .on_press(|s: &mut AppUiState| s.submit_report_dialog())
                .build(k),
            ),
        );
    Dialog::new("report-spam", "Report to WhatsApp")
        .open(true)
        .width(420.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(|s: &mut AppUiState| s.close_report_dialog())
        .build(k, layer);
}
