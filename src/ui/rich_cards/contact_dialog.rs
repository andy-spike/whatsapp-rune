use super::*;

pub(super) fn contact_dialog_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.composer.create_contact_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    let display_name = TextInput::new(&dialog.display_name)
        .placeholder("Contact name")
        .label("Name")
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.composer
                .create_contact_dialog
                .as_mut()
                .map(|dialog| &mut dialog.display_name)
        })
        .build(k)
        .key("contact-dialog-name");
    let phone = TextInput::new(&dialog.phone)
        .placeholder("+1 555 123 4567")
        .label("Phone number")
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.composer
                .create_contact_dialog
                .as_mut()
                .map(|dialog| &mut dialog.phone)
        })
        .build(k)
        .key("contact-dialog-phone");
    let body = col()
        .w_full()
        .gap(12.0)
        .child(field(t, "Name", display_name))
        .child(field(t, "Phone number", phone));
    let footer = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(close_contact_dialog)
                .build(k)
                .key("contact-dialog-cancel"),
        )
        .child(
            Button::new("Send contact")
                .variant(ButtonVariant::Submit)
                .on_press(submit_contact_dialog)
                .build(k)
                .key("contact-dialog-submit"),
        );
    Dialog::new("send-contact-dialog", "Send contact")
        .open(true)
        .width(420.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(close_contact_dialog)
        .build(k, layer);
}
