use super::*;

pub(super) fn empty_channel_pane(t: &WhatsAppTheme) -> El {
    col()
        .key("channel-empty")
        .w_full()
        .h_full()
        .grow(1.0)
        .shrink()
        .fill(t.chat_bg)
        .center()
        .gap(12.0)
        .padding(32.0)
        .child(
            el().size(88.0, 88.0)
                .radius(44.0)
                .center()
                .fill(t.accent.alpha(0.12))
                .child(icon(&CHANNELS_ICON, 40.0).color(t.accent_ink)),
        )
        .child(
            text("Select a channel")
                .font(typo::HEADING)
                .color(t.text),
        )
        .child(
            text("Follow channels with their invite link to see updates from people and organizations you care about.")
                .font(typo::UI)
                .color(t.text_secondary)
                .align(rune::Align::Center)
                .max_w(420.0)
                .wrap(),
        )
}

pub(super) fn channel_header(
    s: &AppUiState,
    t: &WhatsAppTheme,
    channel: &ChannelSummary,
    scale: f32,
) -> El {
    let k = &t.kit;
    let initials = initials_of(&channel.name);
    let mut title = row().w_full().gap(6.0).center_y().child(
        text(channel.name.clone())
            .font(typo::TITLE)
            .color(t.text)
            .shrink()
            .min_w(0.0)
            .truncate(),
    );
    if channel.verified {
        title = title.child(icon(&VERIFIED_ICON, 16.0).color(t.accent));
    }
    let followers = followers_text(channel.subscriber_count);
    let subtitle = match channel
        .description
        .as_deref()
        .map(str::trim)
        .filter(|description| !description.is_empty())
    {
        Some(description) => format!(
            "{followers} · {}",
            description.lines().next().unwrap_or(description)
        ),
        None => followers,
    };
    let info_channel = channel.id.clone();
    let identity = row()
        .key("channel-header-identity")
        .role("button")
        .label(format!("{} info", channel.name))
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .grow(1.0)
        .shrink()
        .min_w(200.0)
        .center_y()
        .gap(12.0)
        .radius(8.0)
        .hover(t.tok.hover)
        .on_press(move |s: &mut AppUiState| {
            s.channels.channel_info_dialog.open(info_channel.clone());
        })
        .child(photo_avatar(
            s,
            t,
            channel.id.as_str(),
            &initials,
            channel.avatar_path.as_deref(),
            42.0,
            scale,
        ))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(1.0)
                .child(title)
                .child(
                    text(subtitle)
                        .font(typo::CAPTION)
                        .color(t.text_secondary)
                        .truncate(),
                ),
        );
    let muted = channel.muted;
    let mute_channel = channel.id.clone();
    let notify_on = s
        .settings
        .channel_notifications_enabled(channel.id.as_str());
    let notify_channel = channel.id.clone();
    let mut actions = row()
        .key("channel-header-actions")
        .gap(6.0)
        .center_y()
        .flex_wrap()
        .child(
            Button::new(if notify_on { "Notifications on" } else { "Notify me" })
                .variant(if notify_on {
                    ButtonVariant::Outline
                } else {
                    ButtonVariant::Ghost
                })
                .on_press(move |s: &mut AppUiState| {
                    let next = !notify_on;
                    if next {
                        s.settings.notification_channels = true;
                        if !s.settings.channel_notifications.iter().any(|id| id == notify_channel.as_str()) {
                            s.settings.channel_notifications.push(notify_channel.as_str().to_owned());
                        }
                    } else {
                        s.settings
                            .channel_notifications
                            .retain(|id| id != notify_channel.as_str());
                    }
                    s.dispatch(UiCommand::SetChannelNotify {
                        channel: notify_channel.clone(),
                        notify: next,
                    });
                })
                .build(k)
                .key("channel-notify"),
        )
        .child(
            Button::new(if muted { "Unmute" } else { "Mute" })
                .variant(ButtonVariant::Outline)
                .on_press(move |s: &mut AppUiState| {
                    s.set_channel_muted_local(&mute_channel, !muted);
                    s.dispatch(UiCommand::SetChannelMuted {
                        channel: mute_channel.clone(),
                        muted: !muted,
                    });
                })
                .build(k)
                .key("channel-mute"),
        );
    if let Some(link) = channel.invite_link() {
        actions = actions.child(
            Button::new("Copy invite link")
                .variant(ButtonVariant::Ghost)
                .on_press(move |_s: &mut AppUiState, tx: &mut Tx| {
                    tx.copy(link.clone());
                })
                .build(k)
                .key("channel-copy-invite"),
        );
    }
    if channel.role.can_manage() {
        let edit_channel = channel.id.clone();
        let delete_channel = channel.id.clone();
        actions = actions
            .child(
                Button::new("Edit")
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |s: &mut AppUiState| open_edit_channel_dialog(s, &edit_channel))
                    .build(k)
                    .key("channel-edit"),
            )
            .child(
                Button::new("Delete")
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |s: &mut AppUiState| {
                        s.channels
                            .confirm_delete_channel
                            .open(delete_channel.clone());
                    })
                    .build(k)
                    .key("channel-delete"),
            );
    } else {
        let leave_channel = channel.id.clone();
        actions = actions.child(
            Button::new("Unfollow")
                .variant(ButtonVariant::Ghost)
                .on_press(move |s: &mut AppUiState| {
                    s.channels.confirm_leave_channel.open(leave_channel.clone());
                })
                .build(k)
                .key("channel-unfollow"),
        );
    }
    row()
        .key("channel-header")
        .w_full()
        .px(18.0)
        .py(12.0)
        .gap(12.0)
        .center_y()
        .flex_wrap()
        .fill(t.header)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.separator)
        .child(identity)
        .child(actions)
}

pub(super) fn channel_composer(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let k = &t.kit;
    let can_send = !s.channels.channel_draft.text.trim().is_empty();
    let input = TextInput::new(&s.channels.channel_draft)
        .placeholder("Write a post")
        .label("Write a post")
        .plain()
        .text_style(typo::BODY)
        .width(None)
        .on_edit(|s: &mut AppUiState| &mut s.channels.channel_draft)
        .on_submit(|s: &mut AppUiState, _tx| submit_channel_text(s))
        .build(k)
        .key("channel-composer-input");
    row()
        .key("channel-composer")
        .w_full()
        .fill(t.header)
        .border_sides([1.0, 0.0, 0.0, 0.0], t.separator)
        .px(12.0)
        .py(8.0)
        .gap(8.0)
        .center_y()
        .child(el().grow(1.0).shrink().min_w(0.0).child(input))
        .child(
            Button::new("Poll")
                .variant(ButtonVariant::Outline)
                .on_press(open_channel_poll_dialog)
                .build(k)
                .key("channel-new-poll"),
        )
        .child(
            Button::new("Send")
                .variant(ButtonVariant::Submit)
                .disabled(!can_send)
                .on_press(submit_channel_text)
                .build(k)
                .key("channel-send"),
        )
}

pub fn channel_feed_view(s: &AppUiState, t: &WhatsAppTheme, cx: &mut Cx<AppUiState>) -> El {
    let scale = cx.env().scale;
    let Some(channel) = s.selected_channel_summary() else {
        return empty_channel_pane(t);
    };
    let channel_id = channel.id.clone();
    let can_manage = channel.role.can_manage();
    let header = channel_header(s, t, channel, scale);
    let posts = s
        .channels
        .channel_posts
        .get(&channel_id)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let loading = s.channel_is_loading_initial(&channel_id);
    let loading_older = s.channel_is_loading_older(&channel_id);
    let mut content = col()
        .key("channel-feed-content")
        .w_full()
        .px(24.0)
        .py(16.0)
        .gap(14.0);
    if !posts.is_empty() {
        let mut older_row = row().w_full().gap(8.0).center_y();
        if let Some(before) = s.channel_oldest_server_id(&channel_id) {
            let target = channel_id.clone();
            older_row = older_row.child(
                Button::new("Load older posts")
                    .variant(ButtonVariant::Ghost)
                    .disabled(loading_older)
                    .on_press(move |s: &mut AppUiState| {
                        s.request_older_channel_posts(target.clone(), before);
                    })
                    .build(&t.kit)
                    .key("channel-load-older"),
            );
        }
        if loading_older {
            older_row = older_row.child(text("Loading…").font(typo::META).color(t.text_secondary));
        }
        content = content.child(older_row);
    }
    if posts.is_empty() {
        content = content.child(
            col()
                .key("channel-feed-empty")
                .w_full()
                .py(80.0)
                .gap(8.0)
                .center()
                .child(
                    text(if loading {
                        "Loading posts…"
                    } else {
                        "No posts yet"
                    })
                    .font(typo::HEADING)
                    .color(t.text),
                )
                .child(
                    text(if can_manage {
                        "Use the composer below to publish your first post."
                    } else {
                        "New posts from this channel will appear here."
                    })
                    .font(typo::UI)
                    .color(t.text_secondary)
                    .align(rune::Align::Center)
                    .wrap(),
                ),
        );
    } else {
        for post in posts {
            content = content.child(channel_post_card(t, &channel_id, post, can_manage));
        }
    }
    let feed = col()
        .key("channel-feed-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::stick_bottom()).on_scroll_offset(|_| crate::ui::widgets::note_scroll_activity())
        .child(content)
        .scroll_bar(&t.kit);
    let mut pane = col()
        .key("channel-feed")
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .grow(1.0)
        .shrink()
        .fill(t.chat_bg)
        .child(header)
        .child(feed);
    if can_manage {
        pane = pane.child(channel_composer(s, t));
    }
    pane
}
