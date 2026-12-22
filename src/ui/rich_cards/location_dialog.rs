use super::*;

pub fn open_location_dialog(s: &mut AppUiState) {
    if s.chat.active_chat.is_none() {
        return;
    }
    s.composer_step(ComposerEvent::CloseAttachMenu);
    s.composer_step(ComposerEvent::CloseEmojiPicker);
    let mut input = TextEdit::default();
    input.focused = true;
    s.composer_step(ComposerEvent::OpenLocationDialog(LocationDialogState::new(
        input,
    )));
}

pub fn close_location_dialog(s: &mut AppUiState) {
    s.runtime.location_lookup = None;
    s.composer_step(ComposerEvent::CloseLocationDialog);
}

pub fn use_current_location(s: &mut AppUiState) {
    let Some(dialog) = s.composer.create_location_dialog.as_mut() else {
        return;
    };
    if dialog.is_looking_up() {
        return;
    }
    dialog.lookup = LocationLookupPhase::Requesting;
    dialog.error = None;
    let (tx, rx) = std::sync::mpsc::channel();
    s.runtime.location_lookup = Some(rx);
    let waker = s.runtime.waker.clone();
    let spawned = std::thread::Builder::new()
        .name("geoclue-location".into())
        .spawn(move || {
            let result = crate::desktop::location::current_location()
                .map_err(|error| error.message().to_owned());
            let _ = tx.send(result);
            if let Some(waker) = waker {
                waker();
            }
        });
    if spawned.is_err() {
        s.runtime.location_lookup = None;
        if let Some(dialog) = s.composer.create_location_dialog.as_mut() {
            let message = "Couldn't get your current location. Try again.".to_owned();
            dialog.error = Some(message.clone());
            dialog.lookup = LocationLookupPhase::Failed(message);
        }
    }
}

pub(super) fn submit_location_dialog(s: &mut AppUiState) {
    let Some(chat) = s.chat.active_chat.id_cloned() else {
        return;
    };
    let Some(dialog) = s.composer.create_location_dialog.as_ref() else {
        return;
    };
    let coords = match parse_location_input(&dialog.input.text) {
        Ok(coords) => coords,
        Err(error) => {
            let message = error.message().to_owned();
            if let Some(dialog) = s.composer.create_location_dialog.as_mut() {
                dialog.error = Some(message);
            }
            return;
        }
    };
    let name = trimmed_edit(&dialog.name);
    let address = trimmed_edit(&dialog.address);
    let (reply_to, reply_chat) = s
        .composer
        .take_reply()
        .map_or((None, None), |quote| (Some(quote.message_id), quote.remote_jid));
    close_location_dialog(s);
    s.prepare_for_send(&chat);
    s.dispatch(UiCommand::SendLocation {
        chat,
        latitude: coords.latitude,
        longitude: coords.longitude,
        name,
        address,
        reply_to,
        reply_chat,
    });
    s.sync_active_draft();
}

pub(in crate::ui::rich_cards) fn location_dialog_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.composer.create_location_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    let input = TextInput::new(&dialog.input)
        .placeholder("4.711, -74.0721 or a map link")
        .label("Coordinates or map link")
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.composer
                .create_location_dialog
                .as_mut()
                .map(|dialog| &mut dialog.input)
        })
        .on_submit(|s: &mut AppUiState, _tx| submit_location_dialog(s))
        .build(k)
        .key("location-dialog-input");
    let parsed = parse_location_input(&dialog.input.text);
    let mut hint = col().w_full().gap(4.0);
    if !dialog.input.text.trim().is_empty() {
        match &parsed {
            Ok(coords) => {
                hint = hint.child(
                    text(format!("Will send {}", coords.formatted()))
                        .key("location-dialog-coords")
                        .font(typo::CAPTION)
                        .color(t.text_secondary),
                );
            }
            Err(error) => {
                hint = hint.child(
                    text(error.message().to_owned())
                        .key("location-dialog-hint")
                        .font(typo::CAPTION)
                        .color(t.danger)
                        .wrap(),
                );
            }
        }
    }
    let looking_up = dialog.is_looking_up();
    let current = el().key("location-dialog-current").child(
        Button::new(if looking_up {
            "Finding your location…"
        } else {
            "Use my current location"
        })
        .variant(ButtonVariant::Outline)
        .icon(&LOCATION_ICON)
        .disabled(looking_up)
        .on_press(use_current_location)
        .build(k)
        .key("location-dialog-current-button"),
    );
    let name = TextInput::new(&dialog.name)
        .placeholder("Name (optional)")
        .label("Name")
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.composer
                .create_location_dialog
                .as_mut()
                .map(|dialog| &mut dialog.name)
        })
        .build(k)
        .key("location-dialog-name");
    let address = TextInput::new(&dialog.address)
        .placeholder("Address (optional)")
        .label("Address")
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.composer
                .create_location_dialog
                .as_mut()
                .map(|dialog| &mut dialog.address)
        })
        .build(k)
        .key("location-dialog-address");
    let mut body = col()
        .w_full()
        .gap(12.0)
        .child(field(t, "Coordinates or map link", input))
        .child(hint)
        .child(
            text("Links are read on this computer. Nothing is sent until you press Send location.")
                .font(typo::META)
                .color(t.text_secondary)
                .wrap()
                .w_full(),
        )
        .child(current)
        .child(field(t, "Name (optional)", name))
        .child(field(t, "Address (optional)", address));
    if let Some(error) = &dialog.error {
        body = body.child(
            text(error.clone())
                .key("location-dialog-error")
                .font(typo::CAPTION)
                .color(t.danger)
                .wrap()
                .w_full(),
        );
    }
    let can_send = parsed.is_ok();
    let footer = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(close_location_dialog)
                .build(k)
                .key("location-dialog-cancel"),
        )
        .child(
            Button::new("Send location")
                .variant(ButtonVariant::Submit)
                .disabled(!can_send)
                .on_press(submit_location_dialog)
                .build(k)
                .key("location-dialog-submit"),
        );
    Dialog::new("send-location-dialog", "Send location")
        .open(true)
        .width(440.0)
        .fit()
        .body_padded(true)
        .body_scrollable(true)
        .child(body)
        .footer(footer)
        .on_close(close_location_dialog)
        .build(k, layer);
}

fn trimmed_edit(edit: &TextEdit) -> Option<String> {
    let value = edit.text.trim();
    (!value.is_empty()).then(|| value.to_owned())
}
