use super::*;

pub fn event_card(msg: &MessageItem, s: &AppUiState, t: &WhatsAppTheme, max_w: f32) -> El {
    let MessageKind::Event {
        name,
        description,
        start_time,
        end_time,
        location_name,
        location_address,
        join_link,
        canceled,
        extra_guests_allowed,
        responses,
        ..
    } = &msg.kind
    else {
        return el();
    };
    let mut card = col()
        .key(format!("event/{}", msg.id))
        .w(max_w)
        .gap(8.0)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(icon(&glyphs::CALENDAR, 18.0).color(t.accent))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .gap(1.0)
                        .child(
                            text(name.clone())
                                .font(typo::UI_STRONG)
                                .color(if *canceled { t.text_secondary } else { t.text })
                                .wrap(),
                        )
                        .child(
                            text(if *canceled { "Canceled" } else { "Event" })
                                .font(typo::META)
                                .color(if *canceled {
                                    t.danger
                                } else {
                                    t.text_secondary
                                }),
                        ),
                ),
        )
        .child(
            text(format_event_range(*start_time, *end_time))
                .font(typo::CAPTION_STRONG)
                .color(t.text),
        );
    if let Some(description) = description
        .as_deref()
        .filter(|text| !text.trim().is_empty())
    {
        card = card.child(
            text(description.to_owned())
                .font(typo::BODY)
                .color(t.text)
                .wrap(),
        );
    }
    let location = [location_name.clone(), location_address.clone()]
        .into_iter()
        .flatten()
        .filter(|part| !part.trim().is_empty())
        .collect::<Vec<_>>();
    if !location.is_empty() {
        card = card.child(
            row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(icon(&LOCATION_ICON, 15.0).color(t.text_secondary))
                .child(
                    text(location.join(", "))
                        .font(typo::CAPTION)
                        .color(t.text_secondary)
                        .wrap()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0),
                ),
        );
    }
    if let Some(link) = join_link.clone().filter(|link| !link.trim().is_empty()) {
        let target = link.clone();
        card = card.child(
            row()
                .key(format!("event-link/{}", msg.id))
                .w_full()
                .gap(6.0)
                .center_y()
                .role("link")
                .label("Event link")
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .hover(t.tok.hover)
                .on_press(move |_s: &mut AppUiState| open_link(&target))
                .child(icon(&LINK_ICON, 15.0).color(t.link))
                .child(
                    text(link)
                        .font(typo::CAPTION_STRONG)
                        .color(t.link)
                        .truncate()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0),
                ),
        );
    }
    if *canceled {
        return card;
    }
    let own_response = s.session.own_user_id.as_ref().and_then(|own| {
        responses
            .iter()
            .find(|response| &response.user_id == own)
    });
    let own_status = own_response.map(|response| response.status);
    let own_extra = own_response.is_some_and(|response| response.extra_guests > 0);
    let plus_key = (msg.chat_id.clone(), msg.id.clone());
    let plus_one = s
        .chat
        .event_plus_ones
        .get(&plus_key)
        .copied()
        .unwrap_or(own_extra);
    let going_guests: u32 = responses
        .iter()
        .filter(|response| response.status == EventRsvpStatus::Going)
        .map(|response| response.extra_guests)
        .sum();
    if *extra_guests_allowed {
        let note = if going_guests > 0 {
            format!(
                "Guests can bring a plus one · {going_guests} {} coming",
                if going_guests == 1 { "guest" } else { "guests" }
            )
        } else {
            "Guests can bring a plus one".to_owned()
        };
        card = card.child(
            row()
                .key(format!("event-plus-one-note/{}", msg.id))
                .w_full()
                .gap(6.0)
                .center_y()
                .child(icon(&crate::ui::format::PERSON_ICON, 15.0).color(t.accent))
                .child(
                    text(note)
                        .font(typo::CAPTION)
                        .color(t.text_secondary),
                ),
        );
        let plus_chat = msg.chat_id.clone();
        let plus_msg = msg.id.clone();
        let toggle = row()
            .key(format!("event-plus-one/{}", msg.id))
            .role("checkbox")
            .label("Bring a plus one")
            .checked(plus_one)
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .w_full()
            .gap(8.0)
            .center_y()
            .py(4.0)
            .hover(t.tok.hover)
            .press(t.tok.press)
            .on_press(move |s: &mut AppUiState| {
                let next = !plus_one;
                s.chat
                    .event_plus_ones
                    .insert((plus_chat.clone(), plus_msg.clone()), next);
                if let Some(status) = own_status {
                    let extra_guests = if next && status != EventRsvpStatus::NotGoing {
                        1
                    } else {
                        0
                    };
                    s.dispatch(UiCommand::RespondEvent {
                        chat: plus_chat.clone(),
                        message_id: plus_msg.clone(),
                        status,
                        extra_guests,
                    });
                }
                s.bump_messages_version(&plus_chat);
            });
        let check = if plus_one {
            el().size(18.0, 18.0)
                .radius(9.0)
                .center()
                .a11y_hidden()
                .fill(t.accent)
                .child(icon(&glyphs::CHECK_SMALL, 12.0).color(t.on_accent))
        } else {
            el().size(18.0, 18.0)
                .radius(9.0)
                .center()
                .a11y_hidden()
                .border(1.5, t.text_secondary.alpha(0.7))
        };
        card = card.child(toggle.child(check).child(
            text("Bring a plus one")
                .font(typo::CAPTION_STRONG)
                .color(t.text),
        ));
    }
    let mut buttons = row().w_full().gap(6.0).flex_wrap();
    for status in [
        EventRsvpStatus::Going,
        EventRsvpStatus::Maybe,
        EventRsvpStatus::NotGoing,
    ] {
        let count = responses
            .iter()
            .filter(|response| response.status == status)
            .count();
        let label = if count > 0 {
            let guests = if status == EventRsvpStatus::Going && going_guests > 0 {
                format!(" (+{going_guests})")
            } else {
                String::new()
            };
            format!("{} · {count}{guests}", status.label())
        } else {
            status.label().to_owned()
        };
        let extra_guests = if *extra_guests_allowed
            && plus_one
            && status != EventRsvpStatus::NotGoing
        {
            1
        } else {
            0
        };
        let active = own_status == Some(status);
        let chat = msg.chat_id.clone();
        let message_id = msg.id.clone();
        let button = Button::new(label)
            .variant(if active {
                ButtonVariant::Submit
            } else {
                ButtonVariant::Outline
            })
            .on_press(move |s: &mut AppUiState| {
                s.dispatch(UiCommand::RespondEvent {
                    chat: chat.clone(),
                    message_id: message_id.clone(),
                    status,
                    extra_guests,
                });
            })
            .build(&t.kit)
            .key(format!("event-rsvp/{}/{status:?}", msg.id));
        buttons = buttons.child(button);
    }
    card.child(buttons)
}

fn event_zoned(ts: i64) -> Option<jiff::ZonedDateTime> {
    jiff::Timestamp::from_second(ts)
        .ok()
        .map(|timestamp| timestamp.to_zoned_datetime(jiff::tz::TimeZone::system()))
}

fn format_event_date(zoned: &jiff::ZonedDateTime) -> String {
    let year = jiff::Timestamp::now()
        .to_zoned_datetime(jiff::tz::TimeZone::system())
        .year();
    let pattern = if zoned.year() == year {
        "%a, %b %-d"
    } else {
        "%a, %b %-d, %Y"
    };
    zoned.strftime(pattern).to_string()
}

fn format_event_range(start: i64, end: Option<i64>) -> String {
    let Some(start_zoned) = event_zoned(start) else {
        return "Time not set".to_owned();
    };
    let date = format_event_date(&start_zoned);
    let start_time = start_zoned.strftime("%H:%M").to_string();
    match end
        .and_then(event_zoned)
        .filter(|end| end.timestamp() > start_zoned.timestamp())
    {
        Some(end_zoned) if end_zoned.date() == start_zoned.date() => {
            format!("{date} · {start_time} – {}", end_zoned.strftime("%H:%M"))
        }
        Some(end_zoned) => format!(
            "{date} {start_time} – {} {}",
            format_event_date(&end_zoned),
            end_zoned.strftime("%H:%M")
        ),
        None => format!("{date} · {start_time}"),
    }
}
