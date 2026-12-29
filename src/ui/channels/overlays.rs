use super::*;
use crate::ui::widgets::A11yActions;

pub(super) fn dialog_field(t: &WhatsAppTheme, label: &str, input: El) -> El {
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
    channel_info_overlay(s, t, layer);
    super::admin_dialogs::overlays(s, t, layer);
}

pub fn close_channel_info(s: &mut AppUiState) {
    s.channels.channel_info_dialog.close();
}

pub(super) fn join_channel_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.channels.channel_join_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    match &dialog.phase {
        ChannelJoinPhase::Input => {
            let input = TextInput::new(&dialog.input)
                .placeholder("https://whatsapp.com/channel/...")
                .label("Invite link or code")
                .clear_button()
                .width(None)
                .on_edit_opt(|s: &mut AppUiState| {
                    s.channels
                        .channel_join_dialog
                        .as_mut()
                        .map(|dialog| &mut dialog.input)
                })
                .on_action(|s: &mut AppUiState, _tx| {
                    if let Some(dialog) = s.channels.channel_join_dialog.as_mut() {
                        let focused = dialog.input.focused;
                        dialog.input = TextEdit::default();
                        dialog.input.focused = focused;
                    }
                })
                .on_submit(|s: &mut AppUiState, _tx| submit_join_channel(s))
                .on_key(|s: &mut AppUiState, key, _tx| match key.key {
                    Key::Escape => {
                        close_join_channel_dialog(s);
                        true
                    }
                    _ => false,
                })
                .build(k).with_a11y_actions()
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
                        .build(k).with_a11y_actions()
                        .key("channel-join-cancel"),
                )
                .child(
                    Button::new("Preview channel")
                        .variant(ButtonVariant::Submit)
                        .disabled(!can_join)
                        .on_press(submit_join_channel)
                        .build(k).with_a11y_actions()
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
        ChannelJoinPhase::Preview { preview } => {
            let initials = initials_of(&preview.name);
            let mut name_row = row().w_full().gap(6.0).center_y().child(
                text(preview.name.clone())
                    .key("channel-preview-name")
                    .font(typo::HEADING)
                    .color(t.text)
                    .shrink()
                    .min_w(0.0)
                    .truncate(),
            );
            if preview.verified {
                name_row = name_row.child(icon(&VERIFIED_ICON, 16.0).color(t.accent));
            }
            let header = row()
                .w_full()
                .gap(12.0)
                .center_y()
                .child(photo_avatar(
                    s,
                    t,
                    preview.id.as_str(),
                    &initials,
                    None,
                    52.0,
                    2.0,
                ))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .gap(2.0)
                        .child(name_row)
                        .child(
                            text(followers_text(preview.subscriber_count))
                                .font(typo::UI)
                                .color(t.text_secondary),
                        ),
                );
            let mut body = col().w_full().gap(12.0).child(header);
            if let Some(description) = preview
                .description
                .clone()
                .filter(|description| !description.trim().is_empty())
            {
                body = body.child(
                    text(description)
                        .key("channel-preview-description")
                        .font(typo::BODY)
                        .color(t.text)
                        .wrap_anywhere()
                        .w_full(),
                );
            }
            let footer = row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(
                    Button::new("Back")
                        .variant(ButtonVariant::Ghost)
                        .on_press(back_to_join_channel_input)
                        .build(k).with_a11y_actions()
                        .key("channel-preview-back"),
                )
                .child(
                    Button::new("Follow channel")
                        .variant(ButtonVariant::Submit)
                        .on_press(follow_channel_from_preview)
                        .build(k).with_a11y_actions()
                        .key("channel-preview-follow"),
                );
            Dialog::new("channel-join-preview", "Channel preview")
                .open(true)
                .width(460.0)
                .fit()
                .body_padded(true)
                .child(body)
                .footer(footer)
                .on_close(close_join_channel_dialog)
                .build(k, layer);
        }
    }
}

pub(super) fn channel_editor_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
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
            s.channels
                .channel_editor_dialog
                .as_mut()
                .map(|dialog| &mut dialog.name)
        })
        .on_submit(|s: &mut AppUiState, _tx| submit_channel_editor(s))
        .build(k).with_a11y_actions()
        .key("channel-editor-name");
    let description_input = TextInput::new(&dialog.description)
        .placeholder("Description (optional)")
        .label("Description")
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.channels
                .channel_editor_dialog
                .as_mut()
                .map(|dialog| &mut dialog.description)
        })
        .on_submit(|s: &mut AppUiState, _tx| submit_channel_editor(s))
        .build(k).with_a11y_actions()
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
                .build(k).with_a11y_actions()
                .key("channel-editor-cancel"),
        )
        .child(
            Button::new(if editing {
                "Save changes"
            } else {
                "Create channel"
            })
            .variant(ButtonVariant::Submit)
            .disabled(!can_save)
            .on_press(submit_channel_editor)
            .build(k).with_a11y_actions()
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

pub(super) fn channel_poll_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.channels.channel_poll_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    let question_input = TextInput::new(&dialog.question)
        .placeholder("Question")
        .label("Question")
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.channels
                .channel_poll_dialog
                .as_mut()
                .map(|dialog| &mut dialog.question)
        })
        .build(k).with_a11y_actions()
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
                s.channels
                    .channel_poll_dialog
                    .as_mut()
                    .and_then(|dialog| dialog.options.get_mut(index))
            })
            .build(k).with_a11y_actions()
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
                .build(k).with_a11y_actions()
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
                .build(k).with_a11y_actions()
                .key("channel-poll-cancel"),
        )
        .child(
            Button::new("Publish poll")
                .variant(ButtonVariant::Submit)
                .disabled(!can_publish)
                .on_press(submit_channel_poll)
                .build(k).with_a11y_actions()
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

pub(super) fn confirm_leave_channel_overlay(
    s: &AppUiState,
    t: &WhatsAppTheme,
    layer: &mut Vec<El>,
) {
    let Some(channel) = s.channels.confirm_leave_channel.as_ref() else {
        return;
    };
    let k = &t.kit;
    let pending = s.is_destructive_pending(&crate::ui::state::DestructiveAction::LeaveChannel(
        channel.clone(),
    ));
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
                .disabled(pending)
                .on_press(close_leave_channel)
                .build(k).with_a11y_actions()
                .key("channel-leave-cancel"),
        )
        .child(
            Button::new(if pending { "Unfollowing…" } else { "Unfollow" })
                .variant(ButtonVariant::Danger)
                .disabled(pending)
                .on_press(confirm_leave_channel)
                .build(k).with_a11y_actions()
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

pub(super) fn confirm_delete_channel_overlay(
    s: &AppUiState,
    t: &WhatsAppTheme,
    layer: &mut Vec<El>,
) {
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
                .build(k).with_a11y_actions()
                .key("channel-delete-cancel"),
        )
        .child(
            Button::new("Delete channel")
                .variant(ButtonVariant::Danger)
                .on_press(confirm_delete_channel)
                .build(k).with_a11y_actions()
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

pub(super) fn channel_info_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(channel_id) = s.channels.channel_info_dialog.as_ref() else {
        return;
    };
    let Some(channel) = s
        .channels
        .items
        .iter()
        .find(|summary| &summary.id == channel_id)
    else {
        return;
    };
    let k = &t.kit;
    let initials = initials_of(&channel.name);
    let mut name_row = row().w_full().gap(6.0).center_y().child(
        text(channel.name.clone())
            .font(typo::HEADING)
            .color(t.text)
            .shrink()
            .min_w(0.0)
            .truncate(),
    );
    if channel.verified {
        name_row = name_row.child(icon(&VERIFIED_ICON, 16.0).color(t.accent));
    }
    let header = row()
        .w_full()
        .gap(12.0)
        .center_y()
        .child(photo_avatar(
            s,
            t,
            channel.id.as_str(),
            &initials,
            channel.avatar_path.as_deref(),
            56.0,
            2.0,
        ))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(name_row)
                .child(
                    text(followers_text(channel.subscriber_count))
                        .font(typo::UI)
                        .color(t.text_secondary),
                ),
        );
    let description = channel
        .description
        .clone()
        .filter(|description| !description.trim().is_empty())
        .unwrap_or_else(|| "No description".to_owned());
    let mut body = col().w_full().gap(14.0).child(header).child(
        col()
            .w_full()
            .gap(4.0)
            .child(
                text("Description")
                    .font(typo::CAPTION_STRONG)
                    .color(t.text_secondary),
            )
            .child(
                text(description)
                    .key("channel-info-description")
                    .font(typo::BODY)
                    .color(t.text)
                    .wrap()
                    .w_full(),
            ),
    );
    if let Some(link) = channel.invite_link() {
        let copy_link = link.clone();
        body = body.child(
            col()
                .w_full()
                .gap(4.0)
                .child(
                    text("Invite link")
                        .font(typo::CAPTION_STRONG)
                        .color(t.text_secondary),
                )
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(
                            el().grow(1.0)
                                .shrink()
                                .min_w(0.0)
                                .px(10.0)
                                .py(7.0)
                                .radius(8.0)
                                .fill(t.tok.card)
                                .border(1.0, t.separator)
                                .child(
                                    text(link)
                                        .key("channel-info-invite")
                                        .font(typo::UI)
                                        .color(t.text)
                                        .truncate(),
                                ),
                        )
                        .child(
                            Button::new("Copy")
                                .variant(ButtonVariant::Outline)
                                .on_press(move |_s: &mut AppUiState, tx: &mut Tx| {
                                    tx.copy(copy_link.clone());
                                })
                                .build(k).with_a11y_actions()
                                .key("channel-info-copy"),
                        ),
                ),
        );
    }
    if channel.role.can_manage() {
        let change_channel = channel.id.clone();
        let remove_channel = channel.id.clone();
        let has_photo = channel.avatar_path.is_some();
        let followers_channel = channel.id.clone();
        let admins_channel = channel.id.clone();
        let mut manager_actions = row()
            .key("channel-info-manage")
            .w_full()
            .gap(8.0)
            .flex_wrap()
            .child(
                Button::new("Change photo")
                    .variant(ButtonVariant::Outline)
                    .on_press(move |_s: &mut AppUiState, tx: &mut Tx| {
                        let mut options = FileDialogOptions::new()
                            .filter("Images", &["jpg", "jpeg", "png", "webp", "gif"]);
                        options.title = "Choose channel photo".into();
                        let target = change_channel.clone();
                        tx.open_file(options, move |s: &mut AppUiState, result, _tx| {
                            if s.is_app_lock_locked() || s.is_chat_locked_hidden(&target) {
                                return;
                            }
                            if let Ok(Some(path)) = result {
                                s.dispatch(UiCommand::SetChannelAvatar {
                                    channel: target.clone(),
                                    path: Some(path),
                                });
                            }
                        });
                    })
                    .build(k).with_a11y_actions()
                    .key("channel-info-photo-change"),
            );
        if has_photo {
            manager_actions = manager_actions.child(
                Button::new("Remove photo")
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |s: &mut AppUiState| {
                        s.dispatch(UiCommand::SetChannelAvatar {
                            channel: remove_channel.clone(),
                            path: None,
                        });
                    })
                    .build(k).with_a11y_actions()
                    .key("channel-info-photo-remove"),
            );
        }
        manager_actions = manager_actions
            .child(
                Button::new("Followers")
                    .variant(ButtonVariant::Outline)
                    .on_press(move |s: &mut AppUiState| {
                        open_channel_followers(s, followers_channel.clone());
                    })
                    .build(k).with_a11y_actions()
                    .key("channel-info-followers"),
            )
            .child(
                Button::new("Admins")
                    .variant(ButtonVariant::Outline)
                    .on_press(move |s: &mut AppUiState| {
                        open_channel_admins(s, admins_channel.clone());
                    })
                    .build(k).with_a11y_actions()
                    .key("channel-info-admins"),
            );
        body = body.child(manager_actions);
    }
    let footer = row().w_full().justify_end().child(
        Button::new("Close")
            .variant(ButtonVariant::Ghost)
            .on_press(close_channel_info)
            .build(k).with_a11y_actions()
            .key("channel-info-close"),
    );
    Dialog::new("channel-info", "Channel info")
        .open(true)
        .width(460.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(close_channel_info)
        .build(k, layer);
}
