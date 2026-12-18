use rune::{Color, Cursor, Cx, El, Icon, Key, ScrollSpec, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{
    Button, ButtonVariant, Dialog, IconButton, IconButtonVariant, ScrollBar, TextInput, glyphs,
};

use crate::bridge::UiCommand;
use crate::domain::{
    ChannelPollOption, ChannelPost, ChannelPostKind, ChannelRole, ChannelSummary, ChatId,
};
use crate::theme::WhatsAppTheme;
use crate::ui::format::{format_date_divider, format_time, now_ts};
use crate::ui::state::{
    AppUiState, ChannelEditorDialogState, ChannelEditorTarget, ChannelJoinDialogState,
    ChannelPollDialogState,
};
use crate::ui::typo;
use crate::ui::widgets::{Toggle, formatted_body, initials_of, photo_avatar, setting_row};

static CHANNELS_ICON: Icon = Icon {
    name: "wa-channels-pane",
    view: 24.0,
    body: r#"<path d="M4 10.2v3.6c0 .6.4 1 1 1h2.2l2.8 3.6c.4.5 1.2.2 1.2-.4v-3.2l8.2 3.4c.6.3 1.6-.2 1.6-.9V6.7c0-.7-1-1.2-1.6-.9L10.2 9.2H5c-.6 0-1 .4-1 1Z" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/>"#,
};

static VERIFIED_ICON: Icon = Icon {
    name: "wa-channel-verified",
    view: 24.0,
    body: r#"<path d="M12 2.5l2.2 1.7 2.8-.1 1 2.6 2.4 1.5-.8 2.7.8 2.7-2.4 1.5-1 2.6-2.8-.1L12 21.5l-2.2-1.8-2.8.1-1-2.6-2.4-1.5.8-2.7-.8-2.7 2.4-1.5 1-2.6 2.8.1Z" fill="currentColor"/><path d="M8.5 12l2.3 2.3 4.7-4.9" fill="none" stroke="white" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static REFRESH_ICON: Icon = Icon {
    name: "wa-channel-refresh",
    view: 16.0,
    body: r#"<path d="M13 8a5 5 0 1 1-1.46-3.54M13 2.5V5h-2.5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

const QUICK_REACTIONS: [&str; 6] = ["👍", "❤️", "😂", "😮", "😢", "🙏"];

fn followers_text(count: u64) -> String {
    let amount = if count >= 1_000_000_000 {
        format!("{:.1}B", count as f64 / 1_000_000_000.0)
    } else if count >= 1_000_000 {
        format!("{:.1}M", count as f64 / 1_000_000.0)
    } else if count >= 1_000 {
        format!("{:.1}K", count as f64 / 1_000.0)
    } else {
        count.to_string()
    };
    if count == 1 {
        "1 follower".to_owned()
    } else {
        format!("{amount} followers")
    }
}

fn media_label(media_type: &str) -> String {
    match media_type {
        "" => "Media".to_owned(),
        "image" => "Photo".to_owned(),
        "gif" => "GIF".to_owned(),
        "video" | "ptv" | "motion_video" | "motion_photo" => "Video".to_owned(),
        "audio" | "ptt" => "Audio".to_owned(),
        "document" => "Document".to_owned(),
        "sticker" | "1p_sticker" | "avatar_sticker" | "genai_sticker"
        | "user_created_sticker" => "Sticker".to_owned(),
        other => other.replace('_', " ").to_uppercase(),
    }
}

pub fn open_join_channel_dialog(s: &mut AppUiState) {
    let mut input = TextEdit::default();
    input.focused = true;
    s.channels.channel_join_dialog.open(ChannelJoinDialogState { input });
}

pub fn close_join_channel_dialog(s: &mut AppUiState) {
    s.channels.channel_join_dialog.close();
}

pub fn open_create_channel_dialog(s: &mut AppUiState) {
    let mut name = TextEdit::default();
    name.focused = true;
    s.channels.channel_editor_dialog.open(ChannelEditorDialogState {
        target: ChannelEditorTarget::New,
        name,
        description: TextEdit::default(),
    });
}

pub fn open_edit_channel_dialog(s: &mut AppUiState, channel: &ChatId) {
    let Some(summary) = s.channels.items.iter().find(|summary| &summary.id == channel) else {
        return;
    };
    let mut name = TextEdit::new(summary.name.clone());
    name.focused = true;
    s.channels.channel_editor_dialog.open(ChannelEditorDialogState {
        target: ChannelEditorTarget::Existing(channel.clone()),
        name,
        description: TextEdit::new(summary.description.clone().unwrap_or_default()),
    });
}

pub fn close_channel_editor(s: &mut AppUiState) {
    s.channels.channel_editor_dialog.close();
}

pub fn open_channel_poll_dialog(s: &mut AppUiState) {
    if s.channels.selected_channel.is_none() {
        s.push_toast("Select a channel first", true);
        return;
    }
    let mut question = TextEdit::default();
    question.focused = true;
    s.channels.channel_poll_dialog.open(ChannelPollDialogState {
        question,
        options: vec![TextEdit::default(), TextEdit::default()],
        multiple: false,
    });
}

pub fn close_channel_poll_dialog(s: &mut AppUiState) {
    s.channels.channel_poll_dialog.close();
}

pub fn close_leave_channel(s: &mut AppUiState) {
    s.channels.confirm_leave_channel.close();
}

pub fn close_delete_channel(s: &mut AppUiState) {
    s.channels.confirm_delete_channel.close();
}

fn submit_join_channel(s: &mut AppUiState) {
    let Some(dialog) = s.channels.channel_join_dialog.as_ref() else {
        return;
    };
    let invite = dialog.input.text.trim().to_owned();
    if invite.is_empty() {
        s.push_toast("Paste a channel invite link or code", true);
        return;
    }
    s.channels.channel_join_dialog.close();
    s.dispatch(UiCommand::JoinChannelByInvite { invite });
}

fn submit_channel_editor(s: &mut AppUiState) {
    let Some(dialog) = s.channels.channel_editor_dialog.as_ref() else {
        return;
    };
    let name = dialog.name.text.trim().to_owned();
    if name.is_empty() {
        s.push_toast("Enter a channel name", true);
        return;
    }
    let description = dialog.description.text.trim().to_owned();
    let target = dialog.target.chat().cloned();
    s.channels.channel_editor_dialog.close();
    match target {
        Some(channel) => {
            s.dispatch(UiCommand::UpdateChannel {
                channel,
                name: Some(name),
                description: Some(description),
            });
        }
        None => {
            s.dispatch(UiCommand::CreateChannel {
                name,
                description: (!description.is_empty()).then_some(description),
            });
        }
    }
}

fn submit_channel_poll(s: &mut AppUiState) {
    let Some(dialog) = s.channels.channel_poll_dialog.as_ref() else {
        return;
    };
    let Some(channel) = s.channels.selected_channel.selected().cloned() else {
        s.push_toast("Select a channel first", true);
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
        .filter(|option| !option.is_empty())
        .collect();
    if options.len() < 2 {
        s.push_toast("Add at least two options", true);
        return;
    }
    if options.len() > 12 {
        s.push_toast("Add at most 12 options", true);
        return;
    }
    let max_selections = if dialog.multiple { 0 } else { 1 };
    s.channels.channel_poll_dialog.close();
    s.dispatch(UiCommand::SendChannelPoll {
        channel,
        question,
        options,
        max_selections,
    });
}

fn submit_channel_text(s: &mut AppUiState) {
    let Some(channel) = s.channels.selected_channel.selected().cloned() else {
        return;
    };
    let text = s.channels.channel_draft.text.trim().to_owned();
    if text.is_empty() {
        s.push_toast("Write a post first", true);
        return;
    }
    s.channels.channel_draft = TextEdit::default();
    s.dispatch(UiCommand::SendChannelText { channel, text });
}

fn confirm_leave_channel(s: &mut AppUiState) {
    let Some(channel) = s.channels.confirm_leave_channel.take() else {
        return;
    };
    s.dispatch(UiCommand::LeaveChannel { channel });
}

fn confirm_delete_channel(s: &mut AppUiState) {
    let Some(channel) = s.channels.confirm_delete_channel.take() else {
        return;
    };
    s.dispatch(UiCommand::DeleteChannel { channel });
}

fn channel_name(s: &AppUiState, channel: &ChatId) -> String {
    s.channels.items
        .iter()
        .find(|summary| &summary.id == channel)
        .map(|summary| summary.name.clone())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "this channel".to_owned())
}

fn channel_row(s: &AppUiState, t: &WhatsAppTheme, channel: &ChannelSummary, scale: f32) -> El {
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
                        .color(t.accent),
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

fn empty_channel_pane(t: &WhatsAppTheme) -> El {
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
                .child(icon(&CHANNELS_ICON, 40.0).color(t.accent)),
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

fn channel_header(s: &AppUiState, t: &WhatsAppTheme, channel: &ChannelSummary, scale: f32) -> El {
    let k = &t.kit;
    let initials = initials_of(&channel.name);
    let mut title = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(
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
    let identity = row()
        .key("channel-header-identity")
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .center_y()
        .gap(12.0)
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
    let mut actions = row()
        .key("channel-header-actions")
        .gap(6.0)
        .center_y()
        .flex_wrap()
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
                .on_press_tx(move |_s: &mut AppUiState, tx: &mut Tx| {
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
                        s.channels.confirm_delete_channel.open(delete_channel.clone());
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
        .fill(t.header)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.separator)
        .child(identity)
        .child(actions)
}

fn poll_progress_bar(fraction: f32, t: &WhatsAppTheme) -> El {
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

fn channel_poll_card(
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

fn channel_post_card(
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
                                    .color(t.accent),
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

fn channel_composer(s: &AppUiState, t: &WhatsAppTheme) -> El {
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
    let posts = s.channels.channel_posts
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
            older_row = older_row.child(
                text("Loading…")
                    .font(typo::META)
                    .color(t.text_secondary),
            );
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
        .scroll(ScrollSpec::stick_bottom())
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

fn dialog_field(t: &WhatsAppTheme, label: &str, input: El) -> El {
    col()
        .w_full()
        .gap(5.0)
        .child(
            text(label.to_owned())
                .font(typo::CAPTION_STRONG)
                .color(t.text_secondary),
        )
        .child(input)
}

pub fn overlays(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    join_channel_overlay(s, t, layer);
    channel_editor_overlay(s, t, layer);
    channel_poll_overlay(s, t, layer);
    confirm_leave_channel_overlay(s, t, layer);
    confirm_delete_channel_overlay(s, t, layer);
}

fn join_channel_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.channels.channel_join_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    let input = TextInput::new(&dialog.input)
        .placeholder("https://whatsapp.com/channel/...")
        .label("Invite link or code")
        .clear_button()
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.channels.channel_join_dialog
                .as_mut()
                .map(|dialog| &mut dialog.input)
        })
        .on_submit(|s: &mut AppUiState, _tx| submit_join_channel(s))
        .on_key(|s: &mut AppUiState, key, _tx| match key.key {
            Key::Escape => {
                close_join_channel_dialog(s);
                true
            }
            _ => false,
        })
        .build(k)
        .key("channel-join-input");
    let body = col()
        .w_full()
        .gap(10.0)
        .child(dialog_field(t, "Invite link or code", input).key("channel-join-input-field"))
        .child(
            text("Paste a https://whatsapp.com/channel/... invite link or enter its invite code. WhatsApp's linked-device API has no public channel directory search.")
                .key("channel-join-hint")
                .font(typo::CAPTION)
                .color(t.text_secondary)
                .wrap()
                .w_full(),
        );
    let can_join = !dialog.input.text.trim().is_empty();
    let footer = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(close_join_channel_dialog)
                .build(k)
                .key("channel-join-cancel"),
        )
        .child(
            Button::new("Follow channel")
                .variant(ButtonVariant::Submit)
                .disabled(!can_join)
                .on_press(submit_join_channel)
                .build(k)
                .key("channel-join-submit"),
        );
    Dialog::new("channel-join", "Follow channel by link")
        .open(true)
        .width(450.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(close_join_channel_dialog)
        .build(k, layer);
}

fn channel_editor_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.channels.channel_editor_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    let editing = dialog.target.is_existing();
    let name_input = TextInput::new(&dialog.name)
        .placeholder("Channel name")
        .label("Channel name")
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.channels.channel_editor_dialog
                .as_mut()
                .map(|dialog| &mut dialog.name)
        })
        .on_submit(|s: &mut AppUiState, _tx| submit_channel_editor(s))
        .build(k)
        .key("channel-editor-name");
    let description_input = TextInput::new(&dialog.description)
        .placeholder("Description (optional)")
        .label("Description")
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.channels.channel_editor_dialog
                .as_mut()
                .map(|dialog| &mut dialog.description)
        })
        .on_submit(|s: &mut AppUiState, _tx| submit_channel_editor(s))
        .build(k)
        .key("channel-editor-description");
    let body = col()
        .w_full()
        .gap(10.0)
        .child(dialog_field(t, "Channel name", name_input).key("channel-editor-name-field"))
        .child(
            dialog_field(t, "Description", description_input)
                .key("channel-editor-description-field"),
        );
    let can_save = !dialog.name.text.trim().is_empty();
    let footer = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(close_channel_editor)
                .build(k)
                .key("channel-editor-cancel"),
        )
        .child(
            Button::new(if editing { "Save changes" } else { "Create channel" })
                .variant(ButtonVariant::Submit)
                .disabled(!can_save)
                .on_press(submit_channel_editor)
                .build(k)
                .key("channel-editor-submit"),
        );
    Dialog::new(
        "channel-editor",
        if editing {
            "Edit channel"
        } else {
            "New channel"
        },
    )
    .open(true)
    .width(440.0)
    .fit()
    .body_padded(true)
    .child(body)
    .footer(footer)
    .on_close(close_channel_editor)
    .build(k, layer);
}

fn channel_poll_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.channels.channel_poll_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    let question_input = TextInput::new(&dialog.question)
        .placeholder("Question")
        .label("Question")
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.channels.channel_poll_dialog
                .as_mut()
                .map(|dialog| &mut dialog.question)
        })
        .build(k)
        .key("channel-poll-question");
    let mut options = col().w_full().gap(6.0);
    for index in 0..dialog.options.len() {
        let option_input = TextInput::new(&dialog.options[index])
            .placeholder(format!("Option {}", index + 1))
            .label(format!("Option {}", index + 1))
            .plain()
            .text_style(typo::BODY)
            .width(None)
            .on_edit_opt(move |s: &mut AppUiState| {
                s.channels.channel_poll_dialog
                    .as_mut()
                    .and_then(|dialog| dialog.options.get_mut(index))
            })
            .build(k)
            .key(format!("channel-poll-option-{index}"));
        let mut option_row = row()
            .w_full()
            .gap(6.0)
            .center_y()
            .child(el().grow(1.0).shrink().min_w(0.0).child(option_input));
        if dialog.options.len() > 2 {
            option_row = option_row.child(
                el().key(format!("channel-poll-option-remove-{index}"))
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
                        if let Some(dialog) = s.channels.channel_poll_dialog.as_mut()
                            && index < dialog.options.len()
                        {
                            dialog.options.remove(index);
                        }
                    })
                    .child(icon(&glyphs::CLOSE, 14.0).color(t.text_secondary)),
            );
        }
        options = options.child(option_row);
    }
    let mut body = col()
        .w_full()
        .gap(10.0)
        .child(dialog_field(t, "Question", question_input).key("channel-poll-question-field"))
        .child(dialog_field(t, "Options", options).key("channel-poll-options-field"));
    if dialog.options.len() < 12 {
        body = body.child(
            Button::new("Add option")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut AppUiState| {
                    if let Some(dialog) = s.channels.channel_poll_dialog.as_mut()
                        && dialog.options.len() < 12
                    {
                        dialog.options.push(TextEdit::default());
                    }
                })
                .build(k)
                .key("channel-poll-add"),
        );
    }
    let multiple = dialog.multiple;
    body = body.child(setting_row(
        t,
        "channel-poll-multiple",
        "Allow multiple answers",
        None,
        Toggle::new(multiple).on_toggle(|s: &mut AppUiState| {
            if let Some(dialog) = s.channels.channel_poll_dialog.as_mut() {
                dialog.multiple = !dialog.multiple;
            }
        }),
    ));
    let can_publish = !dialog.question.text.trim().is_empty()
        && dialog
            .options
            .iter()
            .filter(|option| !option.text.trim().is_empty())
            .count()
            >= 2;
    let footer = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(close_channel_poll_dialog)
                .build(k)
                .key("channel-poll-cancel"),
        )
        .child(
            Button::new("Publish poll")
                .variant(ButtonVariant::Submit)
                .disabled(!can_publish)
                .on_press(submit_channel_poll)
                .build(k)
                .key("channel-poll-submit"),
        );
    Dialog::new("channel-poll", "New channel poll")
        .open(true)
        .width(460.0)
        .fit()
        .body_padded(true)
        .body_scrollable(true)
        .child(body)
        .footer(footer)
        .on_close(close_channel_poll_dialog)
        .build(k, layer);
}

fn confirm_leave_channel_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(channel) = s.channels.confirm_leave_channel.as_ref() else {
        return;
    };
    let k = &t.kit;
    let name = channel_name(s, channel);
    let body = col().w_full().gap(8.0).child(
        text(format!(
            "Unfollow \"{name}\"? You won't see new posts from this channel."
        ))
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
                .on_press(close_leave_channel)
                .build(k)
                .key("channel-leave-cancel"),
        )
        .child(
            Button::new("Unfollow")
                .variant(ButtonVariant::Danger)
                .on_press(confirm_leave_channel)
                .build(k)
                .key("channel-leave-confirm"),
        );
    Dialog::new("channel-leave", "Unfollow channel")
        .open(true)
        .width(400.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(close_leave_channel)
        .build(k, layer);
}

fn confirm_delete_channel_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(channel) = s.channels.confirm_delete_channel.as_ref() else {
        return;
    };
    let k = &t.kit;
    let name = channel_name(s, channel);
    let body = col().w_full().gap(8.0).child(
        text(format!(
            "Delete \"{name}\"? This permanently deletes the channel for all followers."
        ))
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
                .on_press(close_delete_channel)
                .build(k)
                .key("channel-delete-cancel"),
        )
        .child(
            Button::new("Delete channel")
                .variant(ButtonVariant::Danger)
                .on_press(confirm_delete_channel)
                .build(k)
                .key("channel-delete-confirm"),
        );
    Dialog::new("channel-delete", "Delete channel")
        .open(true)
        .width(400.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(close_delete_channel)
        .build(k, layer);
}
