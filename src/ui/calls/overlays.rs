use super::*;

use crate::ui::active_call::{VIDEO_CALL_ICON, VOICE_CALL_ICON};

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
}

pub fn incoming_call_alert_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(alert) = s.calls.incoming.alert() else {
        return;
    };
    let locked_hidden = s.is_incoming_call_locked_hidden(alert);
    let call_icon = if alert.is_video {
        &VIDEO_CALL_ICON
    } else {
        &VOICE_CALL_ICON
    };
    let (avatar, info) = if locked_hidden {
        let title = if alert.is_video {
            "Incoming video call"
        } else {
            "Incoming voice call"
        };
        let avatar = el()
            .key("incoming-call-locked-avatar")
            .size(48.0, 48.0)
            .radius(24.0)
            .center()
            .fill(t.accent.alpha(if t.dark { 0.20 } else { 0.14 }))
            .child(icon(call_icon, 22.0).color(t.accent_ink));
        let info = col()
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .gap(2.0)
            .child(text(title.to_owned()).font(typo::HEADING).color(t.text).truncate());
        (avatar, info)
    } else {
        let scale = 2.0;
        let identity =
            resolve_caller_identity(s, &alert.caller, &alert.caller_name, "Unknown caller");
        let avatar_path = if alert.is_group {
            alert
                .group_jid
                .as_ref()
                .and_then(|group| s.chat_by_id(group))
                .and_then(|chat| chat.avatar_path.clone())
                .or_else(|| alert.caller_avatar.clone())
                .or_else(|| {
                    s.contacts
                        .items
                        .get(&alert.caller)
                        .and_then(|contact| contact.avatar_path.clone())
                })
        } else {
            alert.caller_avatar.clone().or_else(|| {
                s.contacts
                    .items
                    .get(&alert.caller)
                    .and_then(|contact| contact.avatar_path.clone())
            })
        };
        let group_name = alert
            .group_jid
            .as_ref()
            .and_then(|group| {
                s.groups
                    .group_info
                    .get(group)
                    .map(|info| info.subject.clone())
                    .or_else(|| s.chat_by_id(group).map(|chat| chat.title.clone()))
            })
            .map(|name| name.trim().to_owned())
            .filter(|name| !name.is_empty());
        let call_type_text = if alert.is_group {
            if alert.is_video {
                "Incoming group video call"
            } else {
                "Incoming group voice call"
            }
        } else if alert.is_video {
            "Incoming video call"
        } else {
            "Incoming voice call"
        };
        let (title, from_line) = if alert.is_group {
            match group_name {
                Some(group_name) => (
                    phone_display(&group_name),
                    Some(format!("From {}", identity.primary)),
                ),
                None => (identity.primary.clone(), None),
            }
        } else {
            (identity.primary.clone(), None)
        };
        let initials = initials_of(&title);
        let avatar_seed = if alert.is_group {
            alert
                .group_jid
                .as_ref()
                .map(ChatId::as_str)
                .unwrap_or(alert.caller.as_str())
        } else {
            alert.caller.as_str()
        };
        let avatar = photo_avatar(
            s,
            t,
            avatar_seed,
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
            .child(text(title).font(typo::HEADING).color(t.text).truncate());
        if !alert.is_group
            && let Some(phone) = identity.secondary
        {
            info = info.child(
                text(phone)
                    .font(typo::CAPTION)
                    .color(t.text_secondary)
                    .truncate(),
            );
        }
        info = info.child(
            row()
                .w_full()
                .gap(5.0)
                .center_y()
                .child(icon(call_icon, 14.0).color(t.accent))
                .child(
                    text(call_type_text.to_owned())
                        .font(typo::CAPTION)
                        .color(t.text_secondary)
                        .shrink()
                        .min_w(0.0)
                        .truncate(),
                ),
        );
        if let Some(from_line) = from_line {
            info = info.child(
                text(from_line)
                    .font(typo::META)
                    .color(t.text_secondary)
                    .truncate(),
            );
        }
        (avatar, info)
    };
    let busy = s.calls.active.is_active();
    let accept_call_id = alert.call_id.clone();
    let video_accept = alert.is_video && !alert.is_group;
    let actions = if video_accept {
        col()
            .key("incoming-call-video-actions")
            .w_full()
            .gap(8.0)
            .child(
                row().w_full().justify_end().child(
                    Button::new("Accept with video")
                        .variant(ButtonVariant::Submit)
                        .disabled(busy)
                        .on_press(|s: &mut AppUiState| {
                            s.calls_step(CallEvent::AcceptIncomingVideo { with_video: true });
                        })
                        .build(&t.kit)
                        .key("incoming-call-accept-video"),
                ),
            )
            .child(
                row().w_full().justify_end().child(
                    Button::new("Accept voice only")
                        .variant(ButtonVariant::Outline)
                        .disabled(busy)
                        .on_press(|s: &mut AppUiState| {
                            s.calls_step(CallEvent::AcceptIncomingVideo { with_video: false });
                        })
                        .build(&t.kit)
                        .key("incoming-call-accept-voice"),
                ),
            )
            .child(
                row().w_full().justify_end().child(
                    Button::new("Decline")
                        .variant(ButtonVariant::Danger)
                        .on_press(|s: &mut AppUiState| s.decline_incoming_call())
                        .build(&t.kit)
                        .key("incoming-call-decline"),
                ),
            )
    } else {
        let accept_label = if alert.is_video {
            "Accept voice only"
        } else {
            "Accept"
        };
        row()
            .w_full()
            .justify_end()
            .gap(8.0)
            .child(
                Button::new(accept_label)
                    .variant(ButtonVariant::Submit)
                    .disabled(busy)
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
            )
    };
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
