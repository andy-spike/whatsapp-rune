use super::*;

pub fn poll_card(msg: &MessageItem, s: &AppUiState, t: &WhatsAppTheme, max_w: f32) -> El {
    let MessageKind::Poll {
        question,
        options,
        selectable_count,
        is_quiz,
        correct_option,
        votes,
    } = &msg.kind
    else {
        return el();
    };
    let mine: Vec<String> = s
        .session
        .own_user_id
        .as_ref()
        .and_then(|own| votes.iter().find(|vote| &vote.voter_id == own))
        .map(|vote| vote.selected.clone())
        .unwrap_or_default();
    let total = votes.len();
    let max_choices = if *selectable_count == 0 {
        options.len().max(1)
    } else {
        *selectable_count as usize
    };
    let multiple = !*is_quiz && (*selectable_count == 0 || *selectable_count > 1);
    let subtitle = if *is_quiz {
        "Quiz"
    } else if multiple {
        "Select one or more"
    } else {
        "Select one"
    };
    let expanded = s
        .composer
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
    if *is_quiz && !mine.is_empty() {
        let (feedback, color) = match correct_option.as_deref() {
            Some(answer) if mine.iter().any(|choice| choice == answer) => {
                (format!("Correct! The answer is {answer}."), t.accent_ink)
            }
            Some(answer) => (
                format!("Not quite. The correct answer is {answer}."),
                t.danger,
            ),
            None => ("Voted".to_owned(), t.text_secondary),
        };
        card = card.child(
            row()
                .key(format!("poll-quiz-result/{}", msg.id))
                .role("status")
                .w_full()
                .px(10.0)
                .py(7.0)
                .radius(8.0)
                .fill(color.alpha(0.10))
                .border(1.0, color.alpha(0.30))
                .child(
                    text(feedback)
                        .font(typo::META_STRONG)
                        .color(color)
                        .wrap(),
                ),
        );
    }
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
                el().key(format!("poll-votes-toggle/{}", msg.id))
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
                    .child(text(who).font(typo::META).color(t.text_secondary).wrap()),
            );
        }
        card = card.child(breakdown);
    }
    card
}

fn vote_name(s: &AppUiState, vote: &PollVote) -> String {
    if let Some(name) = vote
        .voter_name
        .clone()
        .filter(|name| !name.trim().is_empty())
    {
        return name;
    }
    if s.session.own_user_id.as_ref() == Some(&vote.voter_id) {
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

pub(super) fn choice_marker(selected: bool, multiple: bool, t: &WhatsAppTheme) -> El {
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
        .child(el().w_frac(fraction).h_full().radius(2.0).fill(t.accent))
}
