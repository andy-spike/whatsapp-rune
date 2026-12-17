use std::collections::HashSet;

use rune::{Cursor, El, Icon, TextEdit, col, el, icon, row, text};
use rune_kit::{
    Button, ButtonVariant, Dialog, SegmentedControl, TextArea, TextInput, glyphs,
};

use crate::bridge::UiCommand;
use crate::domain::{
    EventRsvpStatus, MessageItem, MessageKind, PollVote, SharedContact,
};
use crate::theme::WhatsAppTheme;
use crate::ui::format::{PERSON_ICON, now_ts, open_link, phone_display};
use crate::ui::state::{
    AppUiState, ContactDialogState, EventDialogState, PollDialogState,
};
use crate::ui::typo;
use crate::ui::widgets::{Toggle, initials_of, photo_avatar, setting_row};

pub static POLL_ICON: Icon = Icon {
    name: "wa-poll",
    view: 24.0,
    body: r#"<path d="M6 19V11M12 19V5M18 19V14" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/><path d="M4 21h16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>"#,
};

static LOCATION_ICON: Icon = Icon {
    name: "wa-location",
    view: 24.0,
    body: r#"<path d="M12 21s6.5-5.4 6.5-10.5A6.5 6.5 0 0 0 5.5 10.5C5.5 15.6 12 21 12 21Z" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/><circle cx="12" cy="10.5" r="2.4" fill="none" stroke="currentColor" stroke-width="1.7"/>"#,
};

static GROUP_ICON: Icon = Icon {
    name: "wa-group",
    view: 24.0,
    body: r#"<circle cx="9" cy="9" r="3" fill="none" stroke="currentColor" stroke-width="1.7"/><path d="M3.5 19c0-3 2.5-5 5.5-5s5.5 2 5.5 5" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/><path d="M15.5 7.2a2.8 2.8 0 0 1 0 5.6M17 14.3c2 .7 3.5 2.4 3.5 4.7" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>"#,
};

static LINK_ICON: Icon = Icon {
    name: "wa-link",
    view: 24.0,
    body: r#"<path d="M10 14a4 4 0 0 0 5.7 0l3-3A4 4 0 0 0 13 5.3l-1 1M14 10a4 4 0 0 0-5.7 0l-3 3A4 4 0 0 0 11 18.7l1-1" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/>"#,
};

pub fn poll_card(msg: &MessageItem, s: &AppUiState, t: &WhatsAppTheme, max_w: f32) -> El {
    let MessageKind::Poll {
        question,
        options,
        selectable_count,
        is_quiz,
        votes,
        ..
    } = &msg.kind
    else {
        return el();
    };
    let mine: Vec<String> = s
        .own_user_id
        .as_ref()
        .and_then(|own| votes.iter().find(|vote| &vote.voter_id == own))
        .map(|vote| vote.selected.clone())
        .unwrap_or_default();
    let total = votes.len();
    let max_choices = (*selectable_count).max(1) as usize;
    let multiple = max_choices > 1 && !*is_quiz;
    let subtitle = if *is_quiz {
        "Quiz"
    } else if *selectable_count > 1 {
        "Select one or more"
    } else {
        "Select one"
    };
    let expanded = s
        .poll_votes_open
        .contains(&(msg.chat_id.clone(), msg.id.clone()));
    let mut card = col()
        .key(format!("poll/{}", msg.id))
        .w(max_w)
        .gap(8.0)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(icon(&POLL_ICON, 18.0).color(t.accent))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .gap(1.0)
                        .child(
                            text(question.clone())
                                .font(typo::UI_STRONG)
                                .color(t.text)
                                .wrap(),
                        )
                        .child(
                            text(subtitle.to_owned())
                                .font(typo::META)
                                .color(t.text_secondary),
                        ),
                ),
        );
    for (index, option) in options.iter().enumerate() {
        let count = votes
            .iter()
            .filter(|vote| vote.selected.iter().any(|name| name == &option.name))
            .count();
        let selected = mine.iter().any(|name| name == &option.name);
        let fraction = if total > 0 {
            count as f32 / total as f32
        } else {
            0.0
        };
        let chat = msg.chat_id.clone();
        let message_id = msg.id.clone();
        let name = option.name.clone();
        let current = mine.clone();
        let allow_multiple = multiple;
        let choice_limit = max_choices;
        let option_fill = if selected {
            t.accent.alpha(if t.dark { 0.16 } else { 0.10 })
        } else {
            t.chat_bg
        };
        let option_border = if selected {
            t.accent.alpha(0.75)
        } else {
            t.separator
        };
        let option_row = el()
            .key(format!("poll-option/{}/{}", msg.id, index))
            .w_full()
            .radius(10.0)
            .fill(option_fill)
            .border(1.0, option_border)
            .clip_rounded(10.0)
            .role(if multiple { "checkbox" } else { "radio" })
            .label(option.name.clone())
            .checked(selected)
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .hover(t.tok.hover)
            .press(t.tok.press)
            .on_press(move |s: &mut AppUiState| {
                let selected_options = if allow_multiple {
                    let mut next = current.clone();
                    if let Some(pos) = next.iter().position(|entry| entry == &name) {
                        next.remove(pos);
                    } else if next.len() < choice_limit {
                        next.push(name.clone());
                    }
                    next
                } else if current.iter().any(|entry| entry == &name) {
                    Vec::new()
                } else {
                    vec![name.clone()]
                };
                s.dispatch(UiCommand::VotePoll {
                    chat: chat.clone(),
                    message_id: message_id.clone(),
                    selected_options,
                });
            })
            .child(
                col()
                    .w_full()
                    .gap(7.0)
                    .px(10.0)
                    .py(8.0)
                    .child(
                        row()
                            .w_full()
                            .gap(8.0)
                            .center_y()
                            .child(choice_marker(selected, multiple, t))
                            .child(
                                text(option.name.clone())
                                    .font(typo::BODY)
                                    .color(t.text)
                                    .grow(1.0)
                                    .shrink()
                                    .min_w(0.0)
                                    .wrap(),
                            )
                            .child(
                                text(count.to_string())
                                    .font(typo::META_STRONG)
                                    .color(t.text_secondary),
                            ),
                    )
                    .child(progress_bar(fraction, t)),
            );
        card = card.child(option_row);
    }
    if options.is_empty() {
        card = card.child(
            text("No options")
                .font(typo::CAPTION)
                .color(t.text_secondary),
        );
    }
    let chat = msg.chat_id.clone();
    let message_id = msg.id.clone();
    let vote_label = if total == 1 {
        "1 vote".to_owned()
    } else {
        format!("{total} votes")
    };
    let toggle_label = if expanded { "Hide votes" } else { "View votes" };
    card = card.child(
        row()
            .w_full()
            .center_y()
            .gap(8.0)
            .child(
                text(vote_label)
                    .font(typo::META)
                    .color(t.text_secondary)
                    .grow(1.0),
            )
            .child(
                el()
                    .key(format!("poll-votes-toggle/{}", msg.id))
                    .role("button")
                    .label(toggle_label)
                    .focusable(true)
                    .press_on_return()
                    .cursor(Cursor::Pointer)
                    .hover(t.tok.hover)
                    .press(t.tok.press)
                    .px(6.0)
                    .py(2.0)
                    .radius(6.0)
                    .on_press(move |s: &mut AppUiState| {
                        s.toggle_poll_votes(&chat, &message_id);
                    })
                    .child(
                        text(toggle_label)
                            .font(typo::CAPTION_STRONG)
                            .color(t.accent),
                    ),
            ),
    );
    if expanded {
        let mut breakdown = col()
            .key(format!("poll-votes/{}", msg.id))
            .w_full()
            .gap(6.0)
            .pt(2.0);
        for option in options {
            let names: Vec<String> = votes
                .iter()
                .filter(|vote| vote.selected.iter().any(|name| name == &option.name))
                .map(|vote| vote_name(s, vote))
                .collect();
            let who = if names.is_empty() {
                "No votes".to_owned()
            } else {
                names.join(", ")
            };
            breakdown = breakdown.child(
                col()
                    .w_full()
                    .gap(1.0)
                    .child(
                        text(option.name.clone())
                            .font(typo::CAPTION_STRONG)
                            .color(t.text)
                            .wrap(),
                    )
                    .child(
                        text(who)
                            .font(typo::META)
                            .color(t.text_secondary)
                            .wrap(),
                    ),
            );
        }
        card = card.child(breakdown);
    }
    card
}

fn vote_name(s: &AppUiState, vote: &PollVote) -> String {
    if let Some(name) = vote.voter_name.clone().filter(|name| !name.trim().is_empty()) {
        return name;
    }
    if s.own_user_id.as_ref() == Some(&vote.voter_id) {
        return "You".to_owned();
    }
    let raw = vote.voter_id.as_str();
    if let Some(digits) = raw.strip_suffix("@s.whatsapp.net")
        && !digits.is_empty()
        && digits.bytes().all(|byte| byte.is_ascii_digit())
    {
        return phone_display(&format!("+{digits}"));
    }
    raw.split('@').next().unwrap_or(raw).to_owned()
}

fn choice_marker(selected: bool, multiple: bool, t: &WhatsAppTheme) -> El {
    let mut marker = el()
        .size(18.0, 18.0)
        .radius(if multiple { 4.0 } else { 9.0 })
        .center();
    if selected {
        marker = marker
            .fill(t.accent)
            .child(icon(&glyphs::CHECK_SMALL, 12.0).color(t.on_accent));
    } else {
        marker = marker.border(1.5, t.text_secondary.alpha(0.7));
    }
    marker
}

fn progress_bar(fraction: f32, t: &WhatsAppTheme) -> El {
    let fraction = if fraction.is_finite() {
        fraction.clamp(0.0, 1.0)
    } else {
        0.0
    };
    el().w_full()
        .h(4.0)
        .radius(2.0)
        .fill(t.text.alpha(0.10))
        .child(
            el().w_frac(fraction)
                .h_full()
                .radius(2.0)
                .fill(t.accent),
        )
}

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
                                .color(if *canceled { t.danger } else { t.text_secondary }),
                        ),
                ),
        )
        .child(
            text(format_event_range(*start_time, *end_time))
                .font(typo::CAPTION_STRONG)
                .color(t.text),
        );
    if let Some(description) = description.as_deref().filter(|text| !text.trim().is_empty()) {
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
    if let Some(link) = join_link
        .clone()
        .filter(|link| !link.trim().is_empty())
    {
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
    let own_status = s.own_user_id.as_ref().and_then(|own| {
        responses
            .iter()
            .find(|response| &response.user_id == own)
            .map(|response| response.status)
    });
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
            format!("{} · {count}", status.label())
        } else {
            status.label().to_owned()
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

pub fn location_card(msg: &MessageItem, _s: &AppUiState, t: &WhatsAppTheme, max_w: f32) -> El {
    let MessageKind::Location {
        latitude,
        longitude,
        name,
        address,
        live,
    } = &msg.kind
    else {
        return el();
    };
    let title = if *live {
        "Live location".to_owned()
    } else {
        name.clone()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| "Location".to_owned())
    };
    let subtitle = address
        .clone()
        .filter(|address| !address.trim().is_empty());
    let (lat, lng) = (*latitude, *longitude);
    let coordinates = format!("{lat:.5}, {lng:.5}");
    let url = format!(
        "https://www.openstreetmap.org/?mlat={lat:.6}&mlon={lng:.6}#map=16/{lat:.6}/{lng:.6}"
    );
    let mut card = col()
        .key(format!("location/{}", msg.id))
        .w(max_w)
        .gap(8.0)
        .child(
            row()
                .w_full()
                .gap(10.0)
                .center_y()
                .child(
                    el().size(38.0, 38.0)
                        .radius(19.0)
                        .center()
                        .fill(t.accent.alpha(if t.dark { 0.18 } else { 0.12 }))
                        .child(icon(&LOCATION_ICON, 20.0).color(t.accent)),
                )
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            text(title)
                                .font(typo::UI_STRONG)
                                .color(t.text)
                                .wrap(),
                        )
                        .child(
                            text(coordinates)
                                .font(typo::META)
                                .color(t.text_secondary),
                        ),
                ),
        );
    if let Some(subtitle) = subtitle {
        card = card.child(
            text(subtitle)
                .font(typo::CAPTION)
                .color(t.text_secondary)
                .wrap(),
        );
    }
    card.child(
        Button::new("Open in Maps")
            .variant(ButtonVariant::Outline)
            .on_press(move |_s: &mut AppUiState| open_link(&url))
            .build(&t.kit)
            .key(format!("location-open/{}", msg.id)),
    )
}

pub fn contact_card(msg: &MessageItem, s: &AppUiState, t: &WhatsAppTheme, max_w: f32) -> El {
    let MessageKind::ContactCard { contacts } = &msg.kind else {
        return el();
    };
    let mut card = col()
        .key(format!("contact-card/{}", msg.id))
        .w(max_w)
        .gap(8.0);
    if contacts.is_empty() {
        return card.child(
            text("Contact card")
                .font(typo::BODY)
                .color(t.text_secondary),
        );
    }
    for (index, contact) in contacts.iter().enumerate() {
        if index > 0 {
            card = card.child(rune::rule(1.0, t.separator));
        }
        card = card.child(contact_row(
            msg,
            contact,
            index,
            s,
            t,
        ));
    }
    card
}

fn contact_row(
    msg: &MessageItem,
    contact: &SharedContact,
    index: usize,
    s: &AppUiState,
    t: &WhatsAppTheme,
) -> El {
    let display = contact.display_name.trim();
    let title = if display.is_empty() {
        contact
            .phones
            .first()
            .map(|phone| phone_display(&format!("+{phone}")))
            .unwrap_or_else(|| "Contact".to_owned())
    } else {
        display.to_owned()
    };
    let initials = initials_of(&title);
    let avatar = photo_avatar(
        s,
        t,
        &format!("{}/{index}", msg.id),
        &initials,
        None,
        38.0,
        2.0,
    );
    let mut details = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .child(
            text(title)
                .font(typo::UI_STRONG)
                .color(t.text)
                .truncate(),
        );
    if contact.phones.is_empty() {
        details = details.child(
            text("No phone number")
                .font(typo::META)
                .color(t.text_secondary),
        );
    } else {
        for phone in &contact.phones {
            let shown = if phone.starts_with('+') {
                phone_display(phone)
            } else {
                phone_display(&format!("+{phone}"))
            };
            details = details.child(
                text(shown)
                    .font(typo::CAPTION)
                    .color(t.text_secondary),
            );
        }
    }
    let mut row_el = row().w_full().gap(10.0).center_y().child(avatar).child(details);
    if let Some(phone) = contact
        .phones
        .first()
        .filter(|phone| !phone.trim().is_empty())
        .cloned()
    {
        let button = Button::new("Message")
            .variant(ButtonVariant::Submit)
            .on_press(move |s: &mut AppUiState| {
                s.dispatch(UiCommand::StartChatByPhone {
                    phone: phone.clone(),
                });
            })
            .build(&t.kit)
            .key(format!("contact-message/{}/{index}", msg.id));
        row_el = row_el.child(button);
    } else {
        row_el = row_el.child(icon(&PERSON_ICON, 16.0).color(t.text_secondary));
    }
    row_el
}

pub fn group_invite_card(
    msg: &MessageItem,
    _s: &AppUiState,
    t: &WhatsAppTheme,
    max_w: f32,
) -> El {
    let MessageKind::GroupInvite {
        group_jid,
        group_name,
        invite_code,
        expiration,
        caption,
    } = &msg.kind
    else {
        return el();
    };
    let title = if group_name.trim().is_empty() {
        "Group invite".to_owned()
    } else {
        group_name.clone()
    };
    let expired = expiration.is_some_and(|ts| ts > 0 && ts < now_ts());
    let can_join = !expired && !invite_code.trim().is_empty();
    let chat = msg.chat_id.clone();
    let message_id = msg.id.clone();
    let group = group_jid.clone();
    let code = invite_code.clone();
    let expiration = *expiration;
    let mut card = col()
        .key(format!("group-invite/{}", msg.id))
        .w(max_w)
        .gap(8.0)
        .child(
            row()
                .w_full()
                .gap(10.0)
                .center_y()
                .child(
                    el().size(40.0, 40.0)
                        .radius(20.0)
                        .center()
                        .fill(t.accent.alpha(if t.dark { 0.18 } else { 0.12 }))
                        .child(icon(&GROUP_ICON, 21.0).color(t.accent)),
                )
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            text(title)
                                .font(typo::UI_STRONG)
                                .color(t.text)
                                .wrap(),
                        )
                        .child(
                            text(if expired {
                                "Invite expired".to_owned()
                            } else {
                                "Group invite".to_owned()
                            })
                            .font(typo::META)
                            .color(if expired { t.danger } else { t.text_secondary }),
                        ),
                ),
        );
    if let Some(caption) = caption.as_deref().filter(|caption| !caption.trim().is_empty()) {
        card = card.child(
            text(caption.to_owned())
                .font(typo::BODY)
                .color(t.text)
                .wrap(),
        );
    }
    card.child(
        Button::new(if expired { "Invite expired" } else { "Join group" })
            .variant(ButtonVariant::Submit)
            .disabled(!can_join)
            .on_press(move |s: &mut AppUiState| {
                s.dispatch(UiCommand::JoinGroupInvite {
                    chat: chat.clone(),
                    message_id: message_id.clone(),
                    group_jid: group.clone(),
                    invite_code: code.clone(),
                    expiration,
                });
            })
            .build(&t.kit)
            .key(format!("group-invite-join/{}", msg.id)),
    )
}

pub fn open_poll_dialog(s: &mut AppUiState) {
    if s.active_chat.is_none() {
        return;
    }
    s.attach_menu_open = false;
    s.emoji_picker_open = false;
    let mut question = TextEdit::default();
    question.focused = true;
    s.create_poll_dialog = Some(PollDialogState {
        question,
        options: vec![TextEdit::default(), TextEdit::default()],
        multiple: false,
        is_quiz: false,
        correct_option: None,
    });
}

pub fn close_poll_dialog(s: &mut AppUiState) {
    s.create_poll_dialog = None;
}

pub fn open_event_dialog(s: &mut AppUiState) {
    if s.active_chat.is_none() {
        return;
    }
    s.attach_menu_open = false;
    s.emoji_picker_open = false;
    let mut name = TextEdit::default();
    name.focused = true;
    s.create_event_dialog = Some(EventDialogState {
        name,
        description: TextEdit::default(),
        start: TextEdit::default(),
        end: TextEdit::default(),
        location: TextEdit::default(),
        join_link: TextEdit::default(),
    });
}

pub fn close_event_dialog(s: &mut AppUiState) {
    s.create_event_dialog = None;
}

pub fn open_contact_dialog(s: &mut AppUiState) {
    if s.active_chat.is_none() {
        return;
    }
    s.attach_menu_open = false;
    s.emoji_picker_open = false;
    let mut display_name = TextEdit::default();
    display_name.focused = true;
    s.create_contact_dialog = Some(ContactDialogState {
        display_name,
        phone: TextEdit::default(),
    });
}

pub fn close_contact_dialog(s: &mut AppUiState) {
    s.create_contact_dialog = None;
}

fn field(t: &WhatsAppTheme, label: &str, input: El) -> El {
    col()
        .w_full()
        .gap(4.0)
        .child(
            text(label.to_owned())
                .font(typo::CAPTION_STRONG)
                .color(t.text_secondary),
        )
        .child(input)
}

fn submit_poll_dialog(s: &mut AppUiState) {
    let Some(chat) = s.active_chat.clone() else {
        return;
    };
    let Some(dialog) = s.create_poll_dialog.as_ref() else {
        return;
    };
    let question = dialog.question.text.trim().to_owned();
    if question.is_empty() {
        s.push_toast("Enter a question for the poll", true);
        return;
    }
    let options: Vec<String> = dialog
        .options
        .iter()
        .map(|option| option.text.trim().to_owned())
        .collect();
    if options.len() < 2 {
        s.push_toast("Add at least two options", true);
        return;
    }
    if options.iter().any(|option| option.is_empty()) {
        s.push_toast("Fill in every option or remove it", true);
        return;
    }
    let unique: HashSet<&str> = options.iter().map(String::as_str).collect();
    if unique.len() != options.len() {
        s.push_toast("Poll options must be unique", true);
        return;
    }
    let correct_option = if dialog.is_quiz {
        let Some(index) = dialog
            .correct_option
            .filter(|index| *index < options.len())
        else {
            s.push_toast("Pick the correct answer", true);
            return;
        };
        Some(index)
    } else {
        None
    };
    let selectable_count = if dialog.is_quiz {
        1
    } else if dialog.multiple {
        options.len() as u32
    } else {
        1
    };
    s.create_poll_dialog = None;
    s.prepare_for_send(&chat);
    s.dispatch(UiCommand::CreatePoll {
        chat,
        question,
        options,
        selectable_count,
        correct_option,
    });
}

pub(crate) fn parse_local_datetime(input: &str) -> Option<i64> {
    let words: Vec<&str> = input.split_whitespace().collect();
    let normalized = if words.len() == 1 {
        words[0].replace('T', " ")
    } else {
        words.join(" ")
    };
    let normalized = normalized.trim();
    if normalized.is_empty() {
        return None;
    }
    let pattern = if normalized.matches('T').count() == 1 {
        "%Y-%m-%dT%H:%M"
    } else if normalized.matches(' ').count() == 1 {
        "%Y-%m-%d %H:%M"
    } else {
        "%Y-%m-%d"
    };
    let datetime = jiff::civil::DateTime::strptime(pattern, normalized).ok()?;
    let zoned = datetime.to_zoned_datetime(jiff::tz::TimeZone::system()).ok()?;
    Some(zoned.timestamp().as_second())
}

fn trimmed_edit(edit: &TextEdit) -> Option<String> {
    let value = edit.text.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

fn submit_event_dialog(s: &mut AppUiState) {
    let Some(chat) = s.active_chat.clone() else {
        return;
    };
    let Some(dialog) = s.create_event_dialog.as_ref() else {
        return;
    };
    let name = dialog.name.text.trim().to_owned();
    if name.is_empty() {
        s.push_toast("Enter a name for the event", true);
        return;
    }
    let Some(start_time) = parse_local_datetime(&dialog.start.text) else {
        s.push_toast("Enter the start as YYYY-MM-DD HH:MM", true);
        return;
    };
    let end_input = dialog.end.text.trim();
    let end_time = if end_input.is_empty() {
        None
    } else {
        let Some(end) = parse_local_datetime(end_input) else {
            s.push_toast("Enter the end as YYYY-MM-DD HH:MM", true);
            return;
        };
        if end <= start_time {
            s.push_toast("The event must end after it starts", true);
            return;
        }
        Some(end)
    };
    let description = trimmed_edit(&dialog.description);
    let location_name = trimmed_edit(&dialog.location);
    let join_link = trimmed_edit(&dialog.join_link);
    s.create_event_dialog = None;
    s.prepare_for_send(&chat);
    s.dispatch(UiCommand::CreateEvent {
        chat,
        name,
        description,
        start_time,
        end_time,
        location_name,
        join_link,
    });
}

fn submit_contact_dialog(s: &mut AppUiState) {
    let Some(chat) = s.active_chat.clone() else {
        return;
    };
    let Some(dialog) = s.create_contact_dialog.as_ref() else {
        return;
    };
    let display_name = dialog.display_name.text.trim().to_owned();
    if display_name.is_empty() {
        s.push_toast("Enter a name for the contact", true);
        return;
    }
    let phone: String = dialog
        .phone
        .text
        .chars()
        .filter(char::is_ascii_digit)
        .collect();
    if !(7..=15).contains(&phone.len()) {
        s.push_toast("Enter the phone number with its country code", true);
        return;
    }
    s.create_contact_dialog = None;
    s.prepare_for_send(&chat);
    s.dispatch(UiCommand::SendContactCard {
        chat,
        display_name,
        phone,
    });
}

pub fn overlays(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    poll_dialog_overlay(s, t, layer);
    event_dialog_overlay(s, t, layer);
    contact_dialog_overlay(s, t, layer);
}

fn poll_dialog_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.create_poll_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    let labels = ["Poll", "Quiz"];
    let selected = if dialog.is_quiz { 1 } else { 0 };
    let modes = SegmentedControl::new(&labels, Some(selected))
        .label("Poll type")
        .on_pick(|s: &mut AppUiState, index: usize, _tx| {
            if let Some(dialog) = s.create_poll_dialog.as_mut() {
                dialog.is_quiz = index == 1;
                if dialog.is_quiz {
                    dialog.multiple = false;
                    if dialog.correct_option.is_none() && !dialog.options.is_empty() {
                        dialog.correct_option = Some(0);
                    }
                }
            }
        })
        .build(k);
    let question = TextInput::new(&dialog.question)
        .placeholder("Ask a question")
        .label("Question")
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.create_poll_dialog.as_mut().map(|dialog| &mut dialog.question)
        })
        .build(k)
        .key("poll-dialog-question");
    let mut options_list = col().w_full().gap(8.0);
    for index in 0..dialog.options.len() {
        let mut option_row = row().w_full().gap(8.0).center_y();
        if dialog.is_quiz {
            let selected = dialog.correct_option == Some(index);
            let correct = el()
                .key(format!("poll-dialog-correct/{index}"))
                .size(26.0, 26.0)
                .center()
                .radius(13.0)
                .role("radio")
                .label(format!("Mark option {} as correct", index + 1))
                .checked(selected)
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .hover(t.tok.hover)
                .on_press(move |s: &mut AppUiState| {
                    if let Some(dialog) = s.create_poll_dialog.as_mut() {
                        dialog.correct_option = Some(index);
                    }
                })
                .child(choice_marker(selected, false, t));
            option_row = option_row.child(correct);
        }
        let input = TextInput::new(&dialog.options[index])
            .placeholder(format!("Option {}", index + 1))
            .label(format!("Option {}", index + 1))
            .width(None)
            .on_edit_opt(move |s: &mut AppUiState| {
                s.create_poll_dialog
                    .as_mut()
                    .and_then(|dialog| dialog.options.get_mut(index))
            })
            .build(k)
            .key(format!("poll-dialog-option/{index}"));
        option_row = option_row.child(el().grow(1.0).shrink().min_w(0.0).child(input));
        if dialog.options.len() > 2 {
            let remove = el()
                .key(format!("poll-dialog-remove/{index}"))
                .size(28.0, 28.0)
                .radius(14.0)
                .center()
                .role("button")
                .label(format!("Remove option {}", index + 1))
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .hover(t.tok.hover)
                .press(t.tok.press)
                .on_press(move |s: &mut AppUiState| {
                    if let Some(dialog) = s.create_poll_dialog.as_mut()
                        && index < dialog.options.len()
                    {
                        dialog.options.remove(index);
                        if let Some(correct) = dialog.correct_option {
                            if correct == index {
                                dialog.correct_option = (!dialog.options.is_empty())
                                    .then(|| index.min(dialog.options.len() - 1));
                            } else if correct > index {
                                dialog.correct_option = Some(correct - 1);
                            }
                        }
                    }
                })
                .child(icon(&glyphs::CLOSE, 14.0).color(t.text_secondary));
            option_row = option_row.child(remove);
        }
        options_list = options_list.child(option_row);
    }
    let mut body = col()
        .w_full()
        .gap(12.0)
        .child(modes)
        .child(field(t, "Question", question))
        .child(field(t, "Options", options_list));
    if dialog.options.len() < 12 {
        body = body.child(
            Button::new("Add option")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut AppUiState| {
                    if let Some(dialog) = s.create_poll_dialog.as_mut()
                        && dialog.options.len() < 12
                    {
                        dialog.options.push(TextEdit::default());
                    }
                })
                .build(k)
                .key("poll-dialog-add"),
        );
    }
    if !dialog.is_quiz {
        body = body.child(setting_row(
            t,
            "poll-dialog-multiple",
            "Allow multiple answers",
            Some("Let people pick more than one option"),
            Toggle::new(dialog.multiple).on_toggle(|s: &mut AppUiState| {
                if let Some(dialog) = s.create_poll_dialog.as_mut() {
                    dialog.multiple = !dialog.multiple;
                }
            }),
        ));
    }
    let footer = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(close_poll_dialog)
                .build(k)
                .key("poll-dialog-cancel"),
        )
        .child(
            Button::new(if dialog.is_quiz {
                "Create quiz"
            } else {
                "Create poll"
            })
            .variant(ButtonVariant::Submit)
            .on_press(submit_poll_dialog)
            .build(k)
            .key("poll-dialog-submit"),
        );
    Dialog::new(
        "create-poll-dialog",
        if dialog.is_quiz {
            "Create quiz"
        } else {
            "Create poll"
        },
    )
    .open(true)
    .width(460.0)
    .fit()
    .body_padded(true)
    .body_scrollable(true)
    .child(body)
    .footer(footer)
    .on_close(close_poll_dialog)
    .build(k, layer);
}

fn event_dialog_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.create_event_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    let name = TextInput::new(&dialog.name)
        .placeholder("Event name")
        .label("Event name")
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.create_event_dialog.as_mut().map(|dialog| &mut dialog.name)
        })
        .build(k)
        .key("event-dialog-name");
    let description = TextArea::new(&dialog.description)
        .placeholder("Add details (optional)")
        .label("Description")
        .width(None)
        .auto_grow(2, 4)
        .on_edit_opt(|s: &mut AppUiState| {
            s.create_event_dialog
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
            s.create_event_dialog.as_mut().map(|dialog| &mut dialog.start)
        })
        .build(k)
        .key("event-dialog-start");
    let end = TextInput::new(&dialog.end)
        .placeholder("Optional end")
        .label("End")
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.create_event_dialog.as_mut().map(|dialog| &mut dialog.end)
        })
        .build(k)
        .key("event-dialog-end");
    let location = TextInput::new(&dialog.location)
        .placeholder("Add location (optional)")
        .label("Location")
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.create_event_dialog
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
            s.create_event_dialog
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

fn contact_dialog_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.create_contact_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    let display_name = TextInput::new(&dialog.display_name)
        .placeholder("Contact name")
        .label("Name")
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.create_contact_dialog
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
            s.create_contact_dialog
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{
        ChatId, ChatKind, ChatSummary, EventRsvp, MessageId, MessageItem, PollOption, ReceiptState,
        UserId,
    };
    use rune::{Env, Runtime};

    fn chat(id: &str) -> ChatSummary {
        ChatSummary {
            id: ChatId::new(id),
            kind: ChatKind::Direct,
            title: "Design Team".into(),
            avatar_path: None,
            initials: "DT".into(),
            last_message_preview: String::new(),
            last_sender: None,
            last_media: None,
            last_message_ts: 1_700_000_000,
            last_message_outgoing: false,
            last_receipt: None,
            unread_count: 0,
            pinned: false,
            muted_until: None,
            archived: false,
            typing_users: Vec::new(),
            ephemeral_expiration: 0,
            pinned_message_id: None,
            pinned_until: None,
            favorite: false,
            locked: false,
            label_ids: Vec::new(),
        }
    }

    fn message(id: &str, kind: MessageKind) -> MessageItem {
        MessageItem {
            id: MessageId::new(id),
            chat_id: ChatId::new("c"),
            sender_id: UserId::new("ana"),
            sender_name: "Ana".into(),
            outgoing: false,
            timestamp: 1_700_000_000,
            kind,
            reply_to: None,
            reactions: Vec::new(),
            receipt: ReceiptState::Read,
            edited: false,
            deleted: false,
            starred: false,
            forwarded: false,
            mentions: Vec::new(),
            view_once: false,
            view_once_opened: false,
            kept: false,
            ephemeral_expiration: 0,
            link_preview: None,
        }
    }

    #[test]
    fn all_rich_cards_render_in_a_chat() {
        let mut s = AppUiState {
            chats: vec![chat("c")],
            active_chat: Some(ChatId::new("c")),
            own_user_id: Some(UserId::new("me")),
            ..Default::default()
        };
        s.messages.insert(
            ChatId::new("c"),
            vec![
                message(
                    "poll",
                    MessageKind::Poll {
                        question: "Lunch?".into(),
                        options: vec![
                            PollOption { name: "Yes".into() },
                            PollOption { name: "No".into() },
                        ],
                        selectable_count: 1,
                        is_quiz: false,
                        correct_option: None,
                        votes: vec![PollVote {
                            voter_id: UserId::new("me"),
                            voter_name: Some("You".into()),
                            selected: vec!["Yes".into()],
                            timestamp: 10,
                        }],
                    },
                ),
                message(
                    "event",
                    MessageKind::Event {
                        name: "Launch".into(),
                        description: Some("Demo day".into()),
                        start_time: 1_700_000_000,
                        end_time: Some(1_700_003_600),
                        location_name: Some("Studio".into()),
                        location_address: None,
                        join_link: Some("https://meet.example/launch".into()),
                        canceled: false,
                        extra_guests_allowed: false,
                        responses: vec![EventRsvp {
                            user_id: UserId::new("me"),
                            user_name: Some("You".into()),
                            status: EventRsvpStatus::Going,
                            extra_guests: 0,
                            timestamp: 11,
                        }],
                    },
                ),
                message(
                    "loc",
                    MessageKind::Location {
                        latitude: 4.711,
                        longitude: -74.0721,
                        name: Some("Bogotá".into()),
                        address: Some("Candelaria".into()),
                        live: false,
                    },
                ),
                message(
                    "contact",
                    MessageKind::ContactCard {
                        contacts: vec![SharedContact::new(
                            "Ada Lovelace",
                            "BEGIN:VCARD\r\nVERSION:3.0\r\nTEL:+15551234567\r\nEND:VCARD\r\n",
                        )],
                    },
                ),
                message(
                    "invite",
                    MessageKind::GroupInvite {
                        group_jid: "123@g.us".into(),
                        group_name: "Team".into(),
                        invite_code: "CODE".into(),
                        expiration: None,
                        caption: Some("Join us".into()),
                    },
                ),
            ],
        );
        let mut rt = Runtime::new(
            s,
            crate::ui::root_view,
            (1280.0, 800.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let keys: Vec<String> = rt
            .elements()
            .iter()
            .filter_map(|element| element.key.clone())
            .collect();
        for expected in [
            "poll/poll",
            "poll-option/poll/0",
            "poll-votes-toggle/poll",
            "event/event",
            "event-rsvp/event/Going",
            "location/loc",
            "location-open/loc",
            "contact-message/contact/0",
            "group-invite-join/invite",
        ] {
            assert!(
                keys.iter().any(|key| key == expected),
                "missing {expected}"
            );
        }
    }

    #[test]
    fn creation_dialogs_dispatch_commands() {
        let mut s = AppUiState {
            chats: vec![chat("c")],
            active_chat: Some(ChatId::new("c")),
            ..Default::default()
        };
        open_poll_dialog(&mut s);
        {
            let dialog = s.create_poll_dialog.as_mut().unwrap();
            dialog.question = TextEdit::new("Lunch?");
            dialog.options = vec![TextEdit::new("Yes"), TextEdit::new("No")];
            dialog.multiple = true;
        }
        submit_poll_dialog(&mut s);
        assert!(s.create_poll_dialog.is_none());
        assert_eq!(
            s.dispatched_commands.last(),
            Some(&UiCommand::CreatePoll {
                chat: ChatId::new("c"),
                question: "Lunch?".into(),
                options: vec!["Yes".into(), "No".into()],
                selectable_count: 2,
                correct_option: None,
            })
        );
        s.dispatched_commands.clear();

        open_event_dialog(&mut s);
        {
            let dialog = s.create_event_dialog.as_mut().unwrap();
            dialog.name = TextEdit::new("Launch");
            dialog.start = TextEdit::new("2024-07-14 21:14");
            dialog.end = TextEdit::new("2024-07-14 22:14");
            dialog.location = TextEdit::new("Studio");
        }
        submit_event_dialog(&mut s);
        assert!(s.create_event_dialog.is_none());
        let Some(UiCommand::CreateEvent {
            chat,
            name,
            start_time,
            end_time,
            location_name,
            ..
        }) = s.dispatched_commands.last()
        else {
            panic!("expected create event");
        };
        assert_eq!(chat, &ChatId::new("c"));
        assert_eq!(name, "Launch");
        assert_eq!(location_name.as_deref(), Some("Studio"));
        let expected_start = parse_local_datetime("2024-07-14 21:14").unwrap();
        let expected_end = parse_local_datetime("2024-07-14 22:14").unwrap();
        assert_eq!(*start_time, expected_start);
        assert_eq!(*end_time, Some(expected_end));
        s.dispatched_commands.clear();

        open_contact_dialog(&mut s);
        {
            let dialog = s.create_contact_dialog.as_mut().unwrap();
            dialog.display_name = TextEdit::new("Ada Lovelace");
            dialog.phone = TextEdit::new("+1 (555) 123-4567");
        }
        submit_contact_dialog(&mut s);
        assert_eq!(
            s.dispatched_commands.last(),
            Some(&UiCommand::SendContactCard {
                chat: ChatId::new("c"),
                display_name: "Ada Lovelace".into(),
                phone: "15551234567".into(),
            })
        );
    }

    #[test]
    fn parses_local_event_datetimes() {
        let parsed = parse_local_datetime("2024-07-14 21:14").unwrap();
        let zoned = jiff::Timestamp::from_second(parsed)
            .unwrap()
            .to_zoned_datetime(jiff::tz::TimeZone::system());
        assert_eq!(zoned.strftime("%Y-%m-%d %H:%M").to_string(), "2024-07-14 21:14");
        assert_eq!(parse_local_datetime(""), None);
        assert_eq!(parse_local_datetime("not a date"), None);
    }
}
