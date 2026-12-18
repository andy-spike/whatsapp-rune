use super::*;

pub(super) fn channel_row(s: &AppUiState, t: &WhatsAppTheme, channel: &ChannelSummary, scale: f32) -> El {
    let selected = s.channels.selected_channel.is_selected(&channel.id);
    let initials = initials_of(&channel.name);
    let id = channel.id.clone();
    let mut title_row = row()
        .w_full()
        .gap(5.0)
        .center_y()
        .child(
            text(channel.name.clone())
                .font(typo::ROW_TITLE)
                .color(t.text)
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .truncate(),
        );
    if channel.verified {
        title_row = title_row.child(
            el().key(format!("channel-verified-{}", channel.id))
                .child(icon(&VERIFIED_ICON, 14.0).color(t.accent)),
        );
    }
    if channel.muted {
        title_row = title_row.child(
            el().key(format!("channel-muted-{}", channel.id))
                .child(icon(&crate::ui::sidebar::MUTED, 14.0).color(t.text_secondary)),
        );
    }
    let mut meta = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(
            text(followers_text(channel.subscriber_count))
                .font(typo::META)
                .color(t.text_secondary),
        );
    if matches!(channel.role, ChannelRole::Owner | ChannelRole::Admin) {
        meta = meta.child(
            el().key(format!("channel-role-{}", channel.id))
                .px(5.0)
                .py(1.0)
                .radius(5.0)
                .fill(t.accent.alpha(0.14))
                .child(
                    text(channel.role.label().to_owned())
                        .font(typo::BADGE)
                        .color(t.accent_ink),
                ),
        );
    }
    let mut info = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .child(title_row)
        .child(meta);
    if let Some(preview) = channel
        .preview_text
        .as_ref()
        .filter(|preview| !preview.trim().is_empty())
    {
        info = info.child(
            text(preview.clone())
                .font(typo::CAPTION)
                .color(t.text_secondary)
                .truncate(),
        );
    }
    row()
        .key(format!("channel-row-{}", channel.id))
        .role("button")
        .label(channel.name.clone())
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
        .on_press(move |s: &mut AppUiState| s.select_channel(id.clone()))
        .child(photo_avatar(
            s,
            t,
            channel.id.as_str(),
            &initials,
            channel.avatar_path.as_deref(),
            42.0,
            scale,
        ))
        .child(info)
}

pub fn channels_sidebar_view(s: &AppUiState, t: &WhatsAppTheme, cx: &mut Cx<AppUiState>) -> El {
    let scale = cx.env().scale;
    let k = &t.kit;
    let refresh = IconButton::new(&REFRESH_ICON)
        .variant(IconButtonVariant::GhostMuted)
        .label("Refresh channels")
        .help("Refresh channels")
        .on_press(|s: &mut AppUiState| s.request_channels())
        .build(k)
        .key("channel-refresh");
    let header = row()
        .key("channels-header")
        .w_full()
        .h(56.0)
        .pl(16.0)
        .pr(8.0)
        .gap(8.0)
        .center_y()
        .child(text("Channels").font(typo::TITLE).color(t.text))
        .child(el().grow(1.0))
        .child(refresh);
    let actions = row()
        .key("channels-actions")
        .w_full()
        .px(12.0)
        .pb(10.0)
        .gap(8.0)
        .center_y()
        .child(
            Button::new("Follow by link")
                .variant(ButtonVariant::Outline)
                .on_press(open_join_channel_dialog)
                .build(k)
                .key("channel-follow-link"),
        )
        .child(
            Button::new("New channel")
                .variant(ButtonVariant::Outline)
                .on_press(open_create_channel_dialog)
                .build(k)
                .key("channel-new"),
        );
    let body = if s.channels.items.is_empty() {
        let mut empty = col()
            .key("channels-empty")
            .w_full()
            .grow(1.0)
            .px(24.0)
            .gap(10.0)
            .center();
        if !s.channels.load.is_loaded() {
            empty = empty
                .child(
                    el().size(56.0, 56.0)
                        .radius(28.0)
                        .center()
                        .fill(t.row_selected)
                        .child(icon(&CHANNELS_ICON, 26.0).color(t.accent)),
                )
                .child(
                    text("Loading channels…")
                        .font(typo::HEADING)
                        .color(t.text),
                );
        } else {
            empty = empty
                .child(
                    el().size(56.0, 56.0)
                        .radius(28.0)
                        .center()
                        .fill(t.row_selected)
                        .child(icon(&CHANNELS_ICON, 26.0).color(t.accent)),
                )
                .child(
                    text("No channels yet")
                        .font(typo::HEADING)
                        .color(t.text),
                )
                .child(
                    text("Follow a channel using its invite link to see its updates here.")
                        .font(typo::UI)
                        .color(t.text_secondary)
                        .align(rune::Align::Center)
                        .wrap()
                        .w_full(),
                )
                .child(
                    Button::new("Follow by link")
                        .variant(ButtonVariant::Outline)
                        .on_press(open_join_channel_dialog)
                        .build(k)
                        .key("channels-empty-follow"),
                );
        }
        empty
    } else {
        let mut list = col().key("channels-list").w_full().py(4.0);
        for channel in &s.channels.items {
            list = list.child(channel_row(s, t, channel, scale));
        }
        col()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .child(list)
            .scroll_bar(k)
    };
    col()
        .key("channels-sidebar")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(t.sidebar)
        .child(header)
        .child(actions)
        .child(el().w_full().h(1.0).fill(t.separator))
        .child(body)
}
