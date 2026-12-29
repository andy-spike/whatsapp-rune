use super::*;

pub(super) fn empty_detail(t: &WhatsAppTheme, title: &str, subtitle: &str) -> El {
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
                .child(icon(&CALLS_ICON, 40.0).color(t.accent_ink)),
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

pub(super) fn call_detail(
    s: &AppUiState,
    t: &WhatsAppTheme,
    record: &CallRecord,
    scale: f32,
) -> El {
    let name = call_name(s, record);
    let secondary_phone = call_secondary_phone(s, record);
    let initials = initials_of(&name);
    let avatar_path = call_avatar_path(s, record);
    let avatar_id = record.chat_target();
    let outcome_color = match record.outcome {
        CallOutcome::Missed => t.danger,
        CallOutcome::Connected | CallOutcome::AcceptedElsewhere => t.accent,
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
        .child(
            photo_avatar(
                s,
                t,
                avatar_id.as_str(),
                &initials,
                avatar_path.as_deref(),
                96.0,
                scale,
            )
            .key("call-avatar"),
        )
        .child(
            text(name)
                .key("call-name")
                .font(typo::DISPLAY)
                .color(t.text)
                .align(rune::Align::Center),
        );
    if let Some(phone) = secondary_phone {
        details = details.child(
            text(phone)
                .key("call-phone")
                .font(typo::UI)
                .color(t.text_secondary)
                .align(rune::Align::Center),
        );
    }
    details = details
        .child(
            text(call_type_label(record).to_owned())
                .key("call-type")
                .font(typo::UI)
                .color(t.text_secondary),
        )
        .child(
            row()
                .key("call-outcome")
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
                .key("call-when")
                .font(typo::UI)
                .color(t.text_secondary)
                .align(rune::Align::Center),
        );
    if let Some(duration) = record.duration_secs {
        details = details.child(
            text(format!("Duration {}", format_call_duration(duration)))
                .key("call-duration")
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
                .items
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
    let video_callback = record.is_video && !record.is_group;
    let voice_chat = chat_id.clone();
    let mut call_buttons = row()
        .gap(8.0)
        .center_y()
        .child(
            Button::new("Voice call")
                .variant(ButtonVariant::Submit)
                .disabled(s.calls.active.is_active())
                .on_press(move |s: &mut AppUiState| {
                    s.dispatch(UiCommand::StartVoiceCall {
                        chat: voice_chat.clone(),
                    });
                })
                .build(&t.kit)
                .key("call-back-voice"),
        );
    if video_callback {
        let video_chat = call_back_chat.clone();
        call_buttons = call_buttons.child(
            Button::new("Video call")
                .variant(ButtonVariant::Outline)
                .disabled(s.calls.active.is_active())
                .on_press(move |s: &mut AppUiState| {
                    s.dispatch(UiCommand::StartVideoCall {
                        chat: video_chat.clone(),
                    });
                })
                .build(&t.kit)
                .key("call-back-video"),
        );
    }
    let actions = col()
        .key("call-actions")
        .gap(8.0)
        .center()
        .child(call_buttons.child(
            Button::new("Message")
                .variant(ButtonVariant::Outline)
                .on_press(move |s: &mut AppUiState| s.message_call_peer(chat_id.clone()))
                .build(&t.kit)
                .key("call-message"),
        ))
        .child(
            row().gap(8.0).child(
                Button::new("Remove from log")
                    .variant(ButtonVariant::Outline)
                    .on_press(move |s: &mut AppUiState| {
                        s.remove_call_log(call_id.clone());
                    })
                    .build(&t.kit)
                    .key("call-remove"),
            ),
        );
    details = details.child(actions);
    col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .center()
        .padding(32.0)
        .child(details)
}

pub fn call_detail_view(s: &AppUiState, t: &WhatsAppTheme, cx: &mut Cx<AppUiState>) -> El {
    let scale = cx.env().scale;
    let has_visible_calls = s
        .calls
        .records
        .iter()
        .any(|call| !s.is_call_record_locked_hidden(call));
    let content = if !has_visible_calls {
        if s.calls.load.is_loaded() {
            empty_detail(
                t,
                "No recent calls yet",
                "Voice and video calls synced from your phone will appear here.",
            )
        } else {
            empty_detail(t, "Loading calls…", "Your call history will appear here.")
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
