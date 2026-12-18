use super::*;

pub(super) fn confirm_clear_calls_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    if !s.calls.confirm_clear.is_open() {
        return;
    }
    let k = &t.kit;
    let body = col().w_full().gap(8.0).child(
        text("Clear all call history? This removes every call from your log.".to_owned())
            .font(typo::BODY)
            .color(t.text)
            .wrap()
            .w_full(),
    );
    let footer = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut AppUiState| s.cancel_clear_call_logs())
                .build(k)
                .key("calls-clear-cancel"),
        )
        .child(
            Button::new("Clear")
                .variant(ButtonVariant::Danger)
                .on_press(|s: &mut AppUiState| {
                    s.cancel_clear_call_logs();
                    s.dispatch(UiCommand::ClearCallLogs);
                })
                .build(k)
                .key("calls-clear-confirm"),
        );
    Dialog::new("calls-clear", "Clear call history")
        .open(true)
        .width(400.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(|s: &mut AppUiState| s.cancel_clear_call_logs())
        .build(k, layer);
}

pub fn incoming_call_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    confirm_clear_calls_overlay(s, t, layer);
    let Some(alert) = s.calls.incoming.alert() else {
        return;
    };
    let scale = 1.0;
    let title = if alert.caller_name.trim().is_empty() {
        display_user(s, &alert.caller)
    } else {
        alert.caller_name.trim().to_owned()
    };
    let initials = initials_of(&title);
    let avatar_path = alert
        .caller_avatar
        .clone()
        .or_else(|| {
            s.contacts.items
                .get(&alert.caller)
                .and_then(|contact| contact.avatar_path.clone())
        })
        .or_else(|| {
            alert
                .group_jid
                .as_ref()
                .and_then(|group| s.chat_list.chats.iter().find(|chat| &chat.id == group))
                .and_then(|chat| chat.avatar_path.clone())
        });
    let group_name = alert
        .group_jid
        .as_ref()
        .and_then(|group| {
            s.groups.group_info
                .get(group)
                .map(|info| info.subject.clone())
                .or_else(|| {
                    s.chat_list.chats
                        .iter()
                        .find(|chat| &chat.id == group)
                        .map(|chat| chat.title.clone())
                })
        })
        .filter(|name| !name.trim().is_empty());
    let subtitle = if alert.is_video {
        "Incoming video call".to_owned()
    } else {
        "Incoming voice call".to_owned()
    };
    let avatar = photo_avatar(
        s,
        t,
        alert.caller.as_str(),
        &initials,
        avatar_path.as_deref(),
        48.0,
        scale,
    );
    let mut info = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .child(
            text(title)
                .font(typo::HEADING)
                .color(t.text)
                .truncate(),
        )
        .child(
            text(subtitle)
                .font(typo::CAPTION)
                .color(t.text_secondary)
                .truncate(),
        );
    if let Some(group_name) = group_name {
        info = info.child(
            text(group_name)
                .font(typo::META)
                .color(t.text_secondary)
                .truncate(),
        );
    }
    let accept_call_id = alert.call_id.clone();
    let actions = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(
            Button::new("Accept")
                .variant(ButtonVariant::Submit)
                .disabled(s.calls.active.is_active())
                .on_press(move |s: &mut AppUiState| {
                    let _ = &accept_call_id;
                    s.calls_step(CallEvent::AcceptIncoming);
                })
                .build(&t.kit)
                .key("incoming-call-accept"),
        )
        .child(
            Button::new("Silence")
                .variant(ButtonVariant::Outline)
                .on_press(|s: &mut AppUiState| s.silence_incoming_call())
                .build(&t.kit)
                .key("incoming-call-silence"),
        )
        .child(
            Button::new("Decline")
                .variant(ButtonVariant::Danger)
                .on_press(|s: &mut AppUiState| s.decline_incoming_call())
                .build(&t.kit)
                .key("incoming-call-decline"),
        );
    layer.push(
        col()
            .key("incoming-call-overlay")
            .pin(None, Some(16.0), Some(16.0), None)
            .w(360.0)
            .gap(12.0)
            .px(16.0)
            .py(14.0)
            .radius(16.0)
            .fill(t.header)
            .border(1.0, t.separator)
            .shadow(10.0, 30.0, Color::BLACK.alpha(0.35))
            .child(
                row()
                    .w_full()
                    .gap(12.0)
                    .center_y()
                    .child(avatar)
                    .child(info),
            )
            .child(actions),
    );
}
