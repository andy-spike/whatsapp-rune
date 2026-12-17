use std::path::PathBuf;

use rune::{Color, Cursor, Cx, El, Icon, ScrollSpec, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, ScrollBar};

use crate::bridge::UiCommand;
use crate::domain::{CallDirection, CallOutcome, CallRecord, ChatId, UserId};
use crate::theme::WhatsAppTheme;
use crate::ui::format::{format_date_divider, format_time, now_ts};
use crate::ui::state::{AppUiState, CallFilter};
use crate::ui::typo;
use crate::ui::widgets::{initials_of, photo_avatar};

static CALLS_ICON: Icon = Icon {
    name: "wa-calls-empty",
    view: 24.0,
    body: r#"<path d="M6.6 3.6 9.4 3c.5-.1 1 .2 1.2.7l1.3 3.3c.2.5.1 1-.3 1.3L9.9 9.5a14.2 14.2 0 0 0 4.6 4.6l1.2-1.7c.3-.4.8-.5 1.3-.3l3.3 1.3c.5.2.8.7.7 1.2l-.6 2.8c-.1.6-.7 1-1.3 1C11 18.9 5.1 13 3.6 4.9c-.1-.6.3-1.2.9-1.3Z" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round"/>"#,
};

static VOICE_ICON: Icon = Icon {
    name: "wa-calls-voice",
    view: 16.0,
    body: r#"<path d="M4.4 2.4 6.3 2c.3 0 .6.1.8.4l.8 2.1c.1.3.1.6-.2.8l-1 1a9.2 9.2 0 0 0 3 3l1-1c.2-.3.5-.3.8-.2l2.1.8c.3.2.5.5.4.8l-.4 1.9c0 .4-.4.7-.8.7-5.9 0-10.4-4.5-10.4-10.4 0-.4.3-.8.7-.8Z" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/>"#,
};

static VIDEO_ICON: Icon = Icon {
    name: "wa-calls-video",
    view: 16.0,
    body: r#"<rect x="2" y="4" width="8.5" height="8" rx="1.6" fill="none" stroke="currentColor" stroke-width="1.4"/><path d="M10.5 7.2 14 5.2v5.6l-3.5-2Z" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/>"#,
};

pub fn format_call_duration(secs: u32) -> String {
    let hours = secs / 3600;
    let minutes = (secs % 3600) / 60;
    let seconds = secs % 60;
    if hours > 0 {
        if minutes > 0 {
            format!("{hours}h {minutes}m")
        } else {
            format!("{hours}h")
        }
    } else if minutes > 0 {
        if seconds > 0 {
            format!("{minutes}m {seconds}s")
        } else {
            format!("{minutes}m")
        }
    } else {
        format!("{seconds}s")
    }
}

fn relative_time(ts: i64, now: i64) -> String {
    let diff = now.saturating_sub(ts).max(0);
    if diff < 60 {
        "just now".to_owned()
    } else if diff < 3_600 {
        format!("{}m ago", diff / 60)
    } else if diff < 86_400 {
        format!("{}h ago", diff / 3_600)
    } else if diff < 7 * 86_400 {
        format!("{}d ago", diff / 86_400)
    } else {
        format_date_divider(ts, now)
    }
}

fn display_user(s: &AppUiState, user: &UserId) -> String {
    if s.own_user_id.as_ref() == Some(user) {
        return "You".to_owned();
    }
    if let Some(contact) = s.contacts.get(user) {
        let name = contact.display_name();
        if !name.trim().is_empty() {
            return name;
        }
    }
    let chat_id = ChatId::new(user.as_str());
    if let Some(summary) = s.chats.iter().find(|chat| chat.id == chat_id)
        && !summary.title.trim().is_empty()
    {
        return summary.title.clone();
    }
    let raw = user.as_str();
    let local = raw.split('@').next().unwrap_or(raw);
    if raw.ends_with("@s.whatsapp.net")
        && !local.is_empty()
        && local.bytes().all(|byte| byte.is_ascii_digit())
    {
        format!("+{local}")
    } else if local.is_empty() {
        "Unknown".to_owned()
    } else {
        local.to_owned()
    }
}

fn call_name(record: &CallRecord) -> String {
    let trimmed = record.peer_name.trim();
    if trimmed.is_empty() {
        "Unknown call".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn call_avatar_path(s: &AppUiState, record: &CallRecord) -> Option<PathBuf> {
    let chat_id = record.chat_target();
    s.chats
        .iter()
        .find(|chat| chat.id == chat_id)
        .and_then(|chat| chat.avatar_path.clone())
        .or_else(|| {
            s.contacts
                .get(&record.peer_id)
                .and_then(|contact| contact.avatar_path.clone())
        })
}

fn call_status_label(record: &CallRecord) -> String {
    let direction = match record.direction {
        CallDirection::Incoming => "Incoming",
        CallDirection::Outgoing => "Outgoing",
    };
    format!("{direction} · {}", record.outcome.label())
}

fn call_status_color(t: &WhatsAppTheme, record: &CallRecord) -> Color {
    if record.outcome == CallOutcome::Missed {
        t.danger
    } else if record.outcome == CallOutcome::Connected
        || record.direction == CallDirection::Outgoing
    {
        t.accent
    } else {
        t.text_secondary
    }
}

fn call_type_label(record: &CallRecord) -> &'static str {
    match (record.is_group, record.is_video) {
        (true, true) => "Group video call",
        (true, false) => "Group voice call",
        (false, true) => "Video call",
        (false, false) => "Voice call",
    }
}

fn filter_pill(t: &WhatsAppTheme, filter: CallFilter, active: bool) -> El {
    el().key(format!("calls-filter-{}", filter.label().to_ascii_lowercase()))
        .role("button")
        .label(format!("{} calls", filter.label()))
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .px(12.0)
        .py(5.0)
        .radius(14.0)
        .fill(if active {
            t.accent.alpha(if t.dark { 0.18 } else { 0.12 })
        } else {
            Color::default()
        })
        .border(
            1.0,
            if active {
                t.accent.alpha(0.6)
            } else {
                t.separator
            },
        )
        .hover(t.tok.hover)
        .press(t.tok.press)
        .on_press(move |s: &mut AppUiState| s.call_filter = filter)
        .child(
            text(filter.label().to_owned())
                .font(typo::CAPTION_STRONG)
                .color(if active { t.accent } else { t.text_secondary }),
        )
}

fn call_row(s: &AppUiState, t: &WhatsAppTheme, record: &CallRecord, scale: f32) -> El {
    let selected = s.selected_call.as_deref() == Some(record.call_id.as_str());
    let name = call_name(record);
    let initials = initials_of(&name);
    let avatar_path = call_avatar_path(s, record);
    let avatar_id = record.chat_target();
    let call_id = record.call_id.clone();
    let name_for_label = name.clone();
    let now = now_ts();
    let timestamp = relative_time(record.started_at, now);
    let status_color = call_status_color(t, record);
    let status_label = call_status_label(record);
    let missed = record.outcome == CallOutcome::Missed;
    let mut meta = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(
            icon(
                if record.is_video {
                    &VIDEO_ICON
                } else {
                    &VOICE_ICON
                },
                14.0,
            )
            .color(if missed { t.danger } else { t.text_secondary }),
        )
        .child(
            text(status_label)
                .font(typo::META)
                .color(status_color)
                .shrink()
                .min_w(0.0)
                .truncate(),
        );
    if record.is_group {
        meta = meta.child(
            text("Group".to_owned())
                .font(typo::META)
                .color(t.text_secondary),
        );
    }
    if let Some(duration) = record.duration_secs {
        meta = meta.child(
            text(format_call_duration(duration))
                .font(typo::META)
                .color(t.text_secondary),
        );
    }
    let info = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .child(
            row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(
                    text(name)
                        .font(typo::ROW_TITLE)
                        .color(t.text)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .truncate(),
                )
                .child(
                    text(timestamp)
                        .font(typo::META)
                        .color(if missed { t.danger } else { t.text_secondary }),
                ),
        )
        .child(meta);
    row().key(format!("call-row-{}", record.call_id))
        .role("button")
        .label(name_for_label)
        .focusable(true)
        .press_on_return()
        .press_on_down()
        .cursor(Cursor::Pointer)
        .w_full()
        .px(12.0)
        .py(8.0)
        .gap(10.0)
        .center_y()
        .radius(10.0)
        .fill(if selected {
            t.row_selected
        } else {
            Color::default()
        })
        .hover(t.tok.hover)
        .press(t.tok.press)
        .on_press(move |s: &mut AppUiState| s.select_call(call_id.clone()))
        .child(photo_avatar(
            s,
            t,
            avatar_id.as_str(),
            &initials,
            avatar_path.as_deref(),
            42.0,
            scale,
        ))
        .child(info)
}

fn empty_sidebar(t: &WhatsAppTheme, title: &str, subtitle: &str) -> El {
    col()
        .key("calls-empty-sidebar")
        .w_full()
        .grow(1.0)
        .px(24.0)
        .gap(10.0)
        .center()
        .child(
            el().size(48.0, 48.0)
                .radius(24.0)
                .center()
                .fill(t.row_selected)
                .child(icon(&CALLS_ICON, 22.0).color(t.accent)),
        )
        .child(
            text(title.to_owned())
                .font(typo::HEADING)
                .color(t.text),
        )
        .child(
            text(subtitle.to_owned())
                .font(typo::UI)
                .color(t.text_secondary)
                .align(rune::Align::Center)
                .wrap()
                .w_full(),
        )
}

pub fn calls_sidebar_view(
    s: &AppUiState,
    t: &WhatsAppTheme,
    cx: &mut Cx<AppUiState>,
) -> El {
    let scale = cx.env().scale;
    let k = &t.kit;
    let mut header = row()
        .key("calls-header")
        .w_full()
        .h(56.0)
        .px(16.0)
        .pr(10.0)
        .gap(8.0)
        .center_y()
        .child(text("Calls".to_owned()).font(typo::TITLE).color(t.text))
        .child(el().grow(1.0));
    if !s.calls.is_empty() {
        header = header.child(
            Button::new("Clear")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut AppUiState| s.request_clear_call_logs())
                .build(k)
                .key("calls-clear"),
        );
    }
    let filters = row()
        .key("calls-filters")
        .w_full()
        .px(12.0)
        .pb(10.0)
        .gap(6.0)
        .child(filter_pill(
            t,
            CallFilter::All,
            s.call_filter == CallFilter::All,
        ))
        .child(filter_pill(
            t,
            CallFilter::Missed,
            s.call_filter == CallFilter::Missed,
        ));
    let body = if s.calls.is_empty() {
        if s.calls_loaded {
            empty_sidebar(
                t,
                "No recent calls yet",
                "Voice and video calls synced from your phone will appear here.",
            )
        } else {
            empty_sidebar(
                t,
                "Loading calls…",
                "Your call history will appear here.",
            )
        }
    } else {
        let calls = s.filtered_calls();
        if calls.is_empty() {
            empty_sidebar(t, "No missed calls", "You are all caught up.")
        } else {
            let mut list = col().key("calls-list").w_full().py(4.0);
            for call in calls {
                list = list.child(call_row(s, t, call, scale));
            }
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(list)
                .scroll_bar(k)
        }
    };
    col()
        .key("calls-sidebar")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(t.sidebar)
        .child(header)
        .child(filters)
        .child(el().w_full().h(1.0).fill(t.separator))
        .child(body)
}

fn empty_detail(t: &WhatsAppTheme, title: &str, subtitle: &str) -> El {
    col()
        .key("calls-empty-detail")
        .w_full()
        .h_full()
        .center()
        .gap(12.0)
        .padding(32.0)
        .child(
            el().size(88.0, 88.0)
                .radius(44.0)
                .center()
                .fill(t.accent.alpha(0.12))
                .child(icon(&CALLS_ICON, 40.0).color(t.accent)),
        )
        .child(text(title.to_owned()).font(typo::HEADING).color(t.text))
        .child(
            text(subtitle.to_owned())
                .font(typo::UI)
                .color(t.text_secondary)
                .align(rune::Align::Center)
                .max_w(420.0)
                .wrap(),
        )
}

fn call_detail(
    s: &AppUiState,
    t: &WhatsAppTheme,
    record: &CallRecord,
    scale: f32,
) -> El {
    let name = call_name(record);
    let initials = initials_of(&name);
    let avatar_path = call_avatar_path(s, record);
    let avatar_id = record.chat_target();
    let outcome_color = match record.outcome {
        CallOutcome::Missed => t.danger,
        CallOutcome::Connected => t.accent,
        _ => t.text_secondary,
    };
    let direction_label = match record.direction {
        CallDirection::Incoming => "Incoming",
        CallDirection::Outgoing => "Outgoing",
    };
    let now = now_ts();
    let when = format!(
        "{} · {}",
        format_date_divider(record.started_at, now),
        format_time(record.started_at)
    );
    let chat_id = record.chat_target();
    let call_id = record.call_id.clone();
    let mut details = col()
        .key("call-detail")
        .w_full()
        .max_w(460.0)
        .gap(10.0)
        .center()
        .child(photo_avatar(
            s,
            t,
            avatar_id.as_str(),
            &initials,
            avatar_path.as_deref(),
            96.0,
            scale,
        ))
        .child(
            text(name)
                .font(typo::DISPLAY)
                .color(t.text)
                .align(rune::Align::Center),
        )
        .child(
            text(call_type_label(record).to_owned())
                .font(typo::UI)
                .color(t.text_secondary),
        )
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(
                    el().px(10.0)
                        .py(3.0)
                        .radius(10.0)
                        .fill(outcome_color.alpha(0.14))
                        .child(
                            text(record.outcome.label().to_owned())
                                .font(typo::CAPTION_STRONG)
                                .color(outcome_color),
                        ),
                )
                .child(
                    text(direction_label.to_owned())
                        .font(typo::CAPTION)
                        .color(t.text_secondary),
                ),
        )
        .child(
            text(when)
                .font(typo::UI)
                .color(t.text_secondary)
                .align(rune::Align::Center),
        );
    if let Some(duration) = record.duration_secs {
        details = details.child(
            text(format!("Duration {}", format_call_duration(duration)))
                .font(typo::UI)
                .color(t.text_secondary),
        );
    }
    if record.is_group && !record.participants.is_empty() {
        let mut participants = col()
            .key("call-participants")
            .w_full()
            .gap(6.0)
            .padding(12.0)
            .radius(12.0)
            .fill(t.bubble_incoming)
            .border(1.0, t.bubble_border)
            .child(
                text("Participants".to_owned())
                    .font(typo::SECTION)
                    .color(t.text_secondary),
            );
        for participant in &record.participants {
            let participant_name = display_user(s, participant);
            let participant_initials = initials_of(&participant_name);
            let participant_avatar = s
                .contacts
                .get(participant)
                .and_then(|contact| contact.avatar_path.clone());
            participants = participants.child(
                row()
                    .key(format!("call-participant-{}", participant.as_str()))
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(photo_avatar(
                        s,
                        t,
                        participant.as_str(),
                        &participant_initials,
                        participant_avatar.as_deref(),
                        28.0,
                        scale,
                    ))
                    .child(
                        text(participant_name)
                            .font(typo::UI)
                            .color(t.text)
                            .grow(1.0)
                            .shrink()
                            .min_w(0.0)
                            .truncate(),
                    ),
            );
        }
        details = details.child(participants);
    }
    let call_back_chat = chat_id.clone();
    details = details.child(
        row()
            .gap(8.0)
            .center_y()
            .child(
                Button::new("Voice call")
                    .variant(ButtonVariant::Submit)
                    .disabled(s.active_call.is_some())
                    .on_press(move |s: &mut AppUiState| {
                        s.dispatch(UiCommand::StartVoiceCall {
                            chat: call_back_chat.clone(),
                        });
                    })
                    .build(&t.kit)
                    .key("call-back-voice"),
            )
            .child(
                Button::new("Message")
                    .variant(ButtonVariant::Outline)
                    .on_press(move |s: &mut AppUiState| s.message_call_peer(chat_id.clone()))
                    .build(&t.kit)
                    .key("call-message"),
            )
            .child(
                Button::new("Remove from log")
                    .variant(ButtonVariant::Outline)
                    .on_press(move |s: &mut AppUiState| {
                        s.remove_call_log(call_id.clone());
                    })
                    .build(&t.kit)
                    .key("call-remove"),
            ),
    );
    col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .center()
        .padding(32.0)
        .child(details)
}

pub fn call_detail_view(
    s: &AppUiState,
    t: &WhatsAppTheme,
    cx: &mut Cx<AppUiState>,
) -> El {
    let scale = cx.env().scale;
    let content = if s.calls.is_empty() {
        if s.calls_loaded {
            empty_detail(
                t,
                "No recent calls yet",
                "Voice and video calls synced from your phone will appear here.",
            )
        } else {
            empty_detail(
                t,
                "Loading calls…",
                "Your call history will appear here.",
            )
        }
    } else if let Some(record) = s.selected_call_record() {
        call_detail(s, t, record, scale)
    } else {
        empty_detail(
            t,
            "Select a call to view details",
            "Choose a call from the list to see its details and message the person.",
        )
    };
    col()
        .key("calls-detail")
        .w_full()
        .h_full()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .min_h(0.0)
        .fill(t.chat_bg)
        .child(content)
}

fn confirm_clear_calls_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    if !s.confirm_clear_calls {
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
    let Some(alert) = s.incoming_call.as_ref() else {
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
            s.contacts
                .get(&alert.caller)
                .and_then(|contact| contact.avatar_path.clone())
        })
        .or_else(|| {
            alert
                .group_jid
                .as_ref()
                .and_then(|group| s.chats.iter().find(|chat| &chat.id == group))
                .and_then(|chat| chat.avatar_path.clone())
        });
    let group_name = alert
        .group_jid
        .as_ref()
        .and_then(|group| {
            s.group_info
                .get(group)
                .map(|info| info.subject.clone())
                .or_else(|| {
                    s.chats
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
                .disabled(s.active_call.is_some())
                .on_press(move |s: &mut AppUiState| {
                    s.incoming_call = None;
                    s.dispatch(UiCommand::AcceptCall {
                        call_id: accept_call_id.clone(),
                    });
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

#[cfg(test)]
mod tests {
    use super::format_call_duration;

    #[test]
    fn formats_call_durations_compactly() {
        assert_eq!(format_call_duration(0), "0s");
        assert_eq!(format_call_duration(9), "9s");
        assert_eq!(format_call_duration(60), "1m");
        assert_eq!(format_call_duration(135), "2m 15s");
        assert_eq!(format_call_duration(3_600), "1h");
        assert_eq!(format_call_duration(3_725), "1h 2m");
    }
}
