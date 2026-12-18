use super::*;

pub(super) fn event_dialog_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.composer.create_event_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    let name = TextInput::new(&dialog.name)
        .placeholder("Event name")
        .label("Event name")
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.composer
                .create_event_dialog
                .as_mut()
                .map(|dialog| &mut dialog.name)
        })
        .build(k)
        .key("event-dialog-name");
    let description = TextArea::new(&dialog.description)
        .placeholder("Add details (optional)")
        .label("Description")
        .width(None)
        .auto_grow(2, 4)
        .on_edit_opt(|s: &mut AppUiState| {
            s.composer
                .create_event_dialog
                .as_mut()
                .map(|dialog| &mut dialog.description)
        })
        .build(k)
        .key("event-dialog-description");
    let start = TextInput::new(&dialog.start)
        .placeholder("2026-12-16 18:00")
        .label("Start")
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.composer
                .create_event_dialog
                .as_mut()
                .map(|dialog| &mut dialog.start)
        })
        .build(k)
        .key("event-dialog-start");
    let end = TextInput::new(&dialog.end)
        .placeholder("Optional end")
        .label("End")
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.composer
                .create_event_dialog
                .as_mut()
                .map(|dialog| &mut dialog.end)
        })
        .build(k)
        .key("event-dialog-end");
    let location = TextInput::new(&dialog.location)
        .placeholder("Add location (optional)")
        .label("Location")
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.composer
                .create_event_dialog
                .as_mut()
                .map(|dialog| &mut dialog.location)
        })
        .build(k)
        .key("event-dialog-location");
    let join_link = TextInput::new(&dialog.join_link)
        .placeholder("Video call link (optional)")
        .label("Join link")
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.composer
                .create_event_dialog
                .as_mut()
                .map(|dialog| &mut dialog.join_link)
        })
        .build(k)
        .key("event-dialog-link");
    let body = col()
        .w_full()
        .gap(12.0)
        .child(field(t, "Event name", name))
        .child(field(t, "Description", description))
        .child(field(t, "Start (YYYY-MM-DD HH:MM)", start))
        .child(field(t, "End (optional)", end))
        .child(field(t, "Location (optional)", location))
        .child(field(t, "Join link (optional)", join_link));
    let footer = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(close_event_dialog)
                .build(k)
                .key("event-dialog-cancel"),
        )
        .child(
            Button::new("Create event")
                .variant(ButtonVariant::Submit)
                .on_press(submit_event_dialog)
                .build(k)
                .key("event-dialog-submit"),
        );
    Dialog::new("create-event-dialog", "Create event")
        .open(true)
        .width(480.0)
        .fit()
        .body_padded(true)
        .body_scrollable(true)
        .child(body)
        .footer(footer)
        .on_close(close_event_dialog)
        .build(k, layer);
}
