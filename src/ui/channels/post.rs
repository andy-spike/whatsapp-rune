use super::*;

pub(super) fn poll_progress_bar(fraction: f32, t: &WhatsAppTheme) -> El {
    let fraction = if fraction.is_finite() {
        fraction.clamp(0.0, 1.0)
    } else {
        0.0
    };
    el().w_full()
        .h(5.0)
        .radius(2.5)
        .fill(t.text.alpha(0.10))
        .child(
            el().w_frac(fraction)
                .h_full()
                .radius(2.5)
                .fill(t.accent),
        )
}

pub(super) fn channel_poll_card(
    t: &WhatsAppTheme,
    channel: &ChatId,
    server_id: u64,
    question: &str,
    options: &[ChannelPollOption],
    my_votes: &[String],
) -> El {
    let total: u64 = options.iter().map(|option| option.vote_count).sum();
    let mut card = col()
        .key(format!("channel-poll-{server_id}"))
        .w_full()
        .gap(8.0)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(icon(&crate::ui::rich_cards::POLL_ICON, 18.0).color(t.accent))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .gap(1.0)
                        .child(
                            text(question.to_owned())
                                .font(typo::UI_STRONG)
                                .color(t.text)
                                .wrap(),
                        )
                        .child(
                            text(if my_votes.is_empty() {
                                "Select an option".to_owned()
                            } else {
                                "Voted".to_owned()
                            })
                            .font(typo::META)
                            .color(t.text_secondary),
                        ),
                ),
        );
    for (index, option) in options.iter().enumerate() {
        let selected = my_votes.iter().any(|name| name == &option.name);
        let fraction = if total > 0 {
            option.vote_count as f32 / total as f32
        } else {
            0.0
        };
        let percent = (fraction * 100.0).round() as u32;
        let next = if selected {
            Vec::new()
        } else {
            vec![option.name.clone()]
        };
        let channel_id = channel.clone();
        let mark = if selected {
            el().size(18.0, 18.0)
                .radius(9.0)
                .center()
                .fill(t.accent)
                .child(icon(&glyphs::CHECK_SMALL, 12.0).color(t.on_accent))
        } else {
            el().size(18.0, 18.0)
                .radius(9.0)
                .border(1.5, t.text_secondary.alpha(0.7))
        };
        card = card.child(
            el().key(format!("channel-poll-option-{server_id}-{index}"))
                .w_full()
                .radius(10.0)
                .fill(if selected {
                    t.accent.alpha(if t.dark { 0.16 } else { 0.10 })
                } else {
                    t.chat_bg
                })
                .border(
                    1.0,
                    if selected {
                        t.accent.alpha(0.75)
                    } else {
                        t.separator
                    },
                )
                .clip_rounded(10.0)
                .role("button")
                .label(option.name.clone())
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .hover(t.tok.hover)
                .press(t.tok.press)
                .on_press(move |s: &mut AppUiState| {
                    s.vote_channel_poll(channel_id.clone(), server_id, next.clone());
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
                                .child(mark)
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
                                    text(format!("{} · {percent}%", option.vote_count))
                                        .font(typo::META_STRONG)
                                        .color(t.text_secondary),
                                ),
                        )
                        .child(poll_progress_bar(fraction, t)),
                ),
        );
    }
    card.child(
        text(if total == 1 {
            "1 vote".to_owned()
        } else {
            format!("{total} votes")
        })
        .font(typo::META)
        .color(t.text_secondary),
    )
}

pub(super) fn channel_post_card(
    t: &WhatsAppTheme,
    channel: &ChatId,
    post: &ChannelPost,
    can_manage: bool,
) -> El {
    let server_id = post.server_id;
    let mut card = col()
        .key(format!("channel-post-{server_id}"))
        .w_full()
        .gap(10.0)
        .radius(14.0)
        .fill(t.bubble_incoming)
        .border(1.0, t.bubble_border)
        .px(16.0)
        .py(14.0);
    match &post.kind {
        ChannelPostKind::Text(body) => {
            if body.trim().is_empty() {
                card = card.child(
                    text("Empty post")
                        .font(typo::CAPTION)
                        .color(t.text_secondary),
                );
            } else {
                card = card.child(formatted_body(t, body, &[]).w_full());
            }
        }
        ChannelPostKind::Media {
            media_type,
            caption,
        } => {
            card = card.child(
                row()
                    .key(format!("channel-media-{server_id}"))
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(
                        el().px(8.0)
                            .py(3.0)
                            .radius(6.0)
                            .fill(t.accent.alpha(0.14))
                            .child(
                                text(media_label(media_type))
                                    .font(typo::CAPTION_STRONG)
                                    .color(t.accent_ink),
                            ),
                    )
                    .child(
                        text(media_type.clone())
                            .font(typo::META)
                            .color(t.text_secondary),
                    ),
            );
            if let Some(caption) = caption
                .as_ref()
                .filter(|caption| !caption.trim().is_empty())
            {
                card = card.child(formatted_body(t, caption, &[]).w_full());
            }
        }
        ChannelPostKind::Poll {
            question,
            options,
            my_votes,
        } => {
            card = card.child(channel_poll_card(
                t, channel, server_id, question, options, my_votes,
            ));
        }
        ChannelPostKind::Revoked => {
            card = card.child(
                row()
                    .key(format!("channel-revoked-{server_id}"))
                    .gap(8.0)
                    .center_y()
                    .child(icon(&glyphs::CLOSE, 14.0).color(t.text_secondary))
                    .child(
                        text("This post was deleted")
                            .font(typo::UI)
                            .color(t.text_secondary),
                    ),
            );
        }
    }
    let now = now_ts();
    let mut timestamp = format!(
        "{} · {}",
        format_date_divider(post.timestamp, now),
        format_time(post.timestamp)
    );
    if post.edited {
        timestamp.push_str(" · edited");
    }
    let views_label = if post.views_count == 1 {
        "1 view".to_owned()
    } else {
        format!("{} views", post.views_count)
    };
    let mut meta = row()
        .key(format!("channel-post-meta-{server_id}"))
        .w_full()
        .gap(8.0)
        .center_y()
        .flex_wrap()
        .child(
            text(timestamp)
                .font(typo::META)
                .color(t.text_secondary),
        )
        .child(
            el().key(format!("channel-views-{server_id}")).child(
                text(views_label)
                    .font(typo::META)
                    .color(t.text_secondary),
            ),
        )
        .child(el().grow(1.0));
    if can_manage && !matches!(post.kind, ChannelPostKind::Revoked) {
        let channel_id = channel.clone();
        meta = meta.child(
            Button::new("Delete")
                .variant(ButtonVariant::Ghost)
                .on_press(move |s: &mut AppUiState| {
                    s.dispatch(UiCommand::RevokeChannelPost {
                        channel: channel_id.clone(),
                        server_id,
                    });
                })
                .build(&t.kit)
                .key(format!("channel-revoke-{server_id}")),
        );
    }
    card = card.child(meta);
    if matches!(post.kind, ChannelPostKind::Revoked) {
        return card;
    }
    let mut reactions = row()
        .key(format!("channel-reactions-{server_id}"))
        .w_full()
        .gap(6.0)
        .center_y()
        .flex_wrap();
    for reaction in &post.reactions {
        let mine = post.my_reaction.as_deref() == Some(reaction.emoji.as_str());
        let channel_id = channel.clone();
        let emoji = reaction.emoji.clone();
        reactions = reactions.child(
            el().key(format!(
                "channel-reaction-{server_id}-{}",
                reaction.emoji
            ))
            .role("button")
            .label(format!("{} {}", reaction.emoji, reaction.count))
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .h(28.0)
            .px(8.0)
            .center_y()
            .radius(14.0)
            .fill(if mine {
                t.accent.alpha(0.16)
            } else {
                t.tok.card
            })
            .border(
                1.0,
                if mine {
                    t.accent.alpha(0.55)
                } else {
                    t.separator
                },
            )
            .hover(t.tok.hover)
            .press(t.tok.press)
            .on_press(move |s: &mut AppUiState| {
                s.toggle_channel_reaction(channel_id.clone(), server_id, &emoji);
            })
            .child(
                text(format!("{} {}", reaction.emoji, reaction.count))
                    .font(typo::CAPTION_STRONG)
                    .color(if mine { t.accent } else { t.text }),
            ),
        );
    }
    let mut quick = row()
        .key(format!("channel-quick-reactions-{server_id}"))
        .gap(2.0)
        .center_y()
        .child(text("+").font(typo::CAPTION_STRONG).color(t.text_secondary));
    for (index, emoji) in QUICK_REACTIONS.iter().enumerate() {
        let channel_id = channel.clone();
        let value = (*emoji).to_owned();
        quick = quick.child(
            el().key(format!("channel-quick-react-{server_id}-{index}"))
                .size(26.0, 26.0)
                .center()
                .radius(13.0)
                .role("button")
                .label(format!("React with {emoji}"))
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .hover(t.tok.hover)
                .press(t.tok.press)
                .on_press(move |s: &mut AppUiState| {
                    s.toggle_channel_reaction(channel_id.clone(), server_id, &value);
                })
                .child(text((*emoji).to_owned()).font(typo::UI)),
        );
    }
    card.child(reactions.child(quick))
}
