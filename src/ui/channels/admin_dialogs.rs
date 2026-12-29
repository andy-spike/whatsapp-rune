use rune::{El, FileDialogOptions, ScrollSpec, Tx, col, row, text};
use crate::ui::widgets::A11yActions;
use super::overlays::dialog_field;
use rune_kit::{Button, ButtonVariant, Dialog, TextArea, TextInput};

use crate::bridge::UiCommand;
use crate::theme::WhatsAppTheme;
use crate::ui::state::AppUiState;
use crate::ui::typo;
use crate::ui::widgets::{initials_of, photo_avatar, setting_row, Toggle};

use super::*;
use super::actions::{
    confirm_demote_channel_admin, submit_channel_media, submit_edit_channel_post,
    submit_transfer_channel_ownership,
};

pub(super) fn overlays(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    followers_overlay(s, t, layer);
    admins_overlay(s, t, layer);
    demote_overlay(s, t, layer);
    transfer_overlay(s, t, layer);
    edit_post_overlay(s, t, layer);
    media_overlay(s, t, layer);
}

fn followers_list_rows(
    s: &AppUiState,
    t: &WhatsAppTheme,
    channel: &ChatId,
    query: &str,
    mut actions: impl FnMut(&ChannelFollower, El) -> El,
) -> El {
    let k = &t.kit;
    let query = query.trim().to_lowercase();
    let followers = s
        .channels
        .channel_followers
        .get(channel)
        .cloned()
        .unwrap_or_default();
    let loading = s
        .channels
        .channel_followers_load
        .get(channel)
        .is_some_and(|load| load.is_loading());
    let mut list = col().w_full().gap(2.0);
    let filtered: Vec<&ChannelFollower> = followers
        .iter()
        .filter(|follower| {
            query.is_empty()
                || follower.name.to_lowercase().contains(&query)
                || follower
                    .username
                    .as_deref()
                    .is_some_and(|name| name.to_lowercase().contains(&query))
        })
        .collect();
    if filtered.is_empty() {
        list = list.child(
            text(if loading {
                "Loading followers…"
            } else {
                "No followers found"
            })
            .key("channel-followers-empty")
            .font(typo::UI)
            .color(t.text_secondary)
            .w_full()
            .py(22.0)
            .align(rune::Align::Center),
        );
    }
    for follower in filtered {
        let initials = initials_of(&follower.name);
        let avatar_path = s
            .contacts
            .items
            .get(&follower.user_id)
            .and_then(|contact| contact.avatar_path.as_deref());
        let mut subtitle = follower.role.label().to_owned();
        if let Some(username) = follower
            .username
            .as_deref()
            .filter(|name| !name.trim().is_empty())
        {
            subtitle.push_str(&format!(" · @{username}"));
        }
        let row_el = row()
            .key(format!("channel-follower-row-{}", follower.user_id))
            .w_full()
            .gap(10.0)
            .center_y()
            .px(6.0)
            .py(6.0)
            .child(photo_avatar(
                s,
                t,
                follower.user_id.as_str(),
                &initials,
                avatar_path,
                34.0,
                2.0,
            ))
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .gap(1.0)
                    .child(
                        text(follower.name.clone())
                            .font(typo::UI_STRONG)
                            .color(t.text)
                            .truncate(),
                    )
                    .child(
                        text(subtitle)
                            .font(typo::META)
                            .color(t.text_secondary)
                            .truncate(),
                    ),
            );
        list = list.child(actions(follower, row_el));
    }
    let _ = k;
    list
}

fn followers_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.channels.channel_followers_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    let query = TextInput::new(&dialog.query)
        .placeholder("Search followers")
        .label("Search followers")
        .clear_button()
        .plain()
        .text_style(typo::BODY)
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.channels
                .channel_followers_dialog
                .as_mut()
                .map(|dialog| &mut dialog.query)
        })
        .build(k).with_a11y_actions()
        .key("channel-followers-search");
    let list = followers_list_rows(s, t, &dialog.channel, &dialog.query.text, |_, el| el);
    let body = col()
        .w_full()
        .gap(10.0)
        .child(dialog_field(t, "Search", query).key("channel-followers-search-field"))
        .child(
            col()
                .w_full()
                .max_h(320.0)
                .scroll(ScrollSpec::default()).on_scroll_offset(|_| crate::ui::widgets::note_scroll_activity())
                .child(list)
                .scroll_bar(k),
        );
    let footer = row().w_full().justify_end().child(
        Button::new("Close")
            .variant(ButtonVariant::Ghost)
            .on_press(close_channel_followers)
            .build(k).with_a11y_actions()
            .key("channel-followers-close"),
    );
    Dialog::new("channel-followers", "Channel followers")
        .open(true)
        .width(460.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(close_channel_followers)
        .build(k, layer);
}

fn admins_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.channels.channel_admins_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    let Some(channel) = s
        .channels
        .items
        .iter()
        .find(|summary| summary.id == dialog.channel)
    else {
        return;
    };
    let info = s
        .channels
        .channel_admin_info
        .get(&dialog.channel)
        .cloned()
        .unwrap_or_default();
    let is_owner = channel.role == ChannelRole::Owner;
    let own_id = s.session.own_user_id.as_ref();
    let mut body = col().w_full().gap(12.0);
    let admin_count = info
        .admin_count
        .map(|count| format!("{count} admin{}", if count == 1 { "" } else { "s" }))
        .unwrap_or_else(|| "Admin info not loaded yet".to_owned());
    let mut info_card = col()
        .key("channel-admins-info")
        .w_full()
        .gap(4.0)
        .padding(12.0)
        .radius(10.0)
        .fill(t.tok.card)
        .border(1.0, t.separator)
        .child(text(admin_count).font(typo::UI_STRONG).color(t.text));
    if let Some(profile) = info
        .admin_profile_name
        .clone()
        .filter(|name| !name.trim().is_empty())
    {
        info_card = info_card.child(
            text(format!("Your admin profile: {profile}"))
                .font(typo::META)
                .color(t.text_secondary),
        );
    }
    if let Some(enabled) = info.admin_profiles_enabled {
        info_card = info_card.child(
            text(if enabled {
                "Admin profiles are shown on posts"
            } else {
                "Admin profiles are hidden"
            })
            .font(typo::META)
            .color(t.text_secondary),
        );
    }
    if channel.role.can_manage() {
        let muted = info.follower_activity_muted.unwrap_or(false);
        let mute_channel = dialog.channel.clone();
        info_card = info_card.child(setting_row(
            t,
            "channel-follower-activity-mute",
            "Mute follower activity",
            Some("Hide notifications when people follow or react"),
            Toggle::new(muted).on_toggle(move |s: &mut AppUiState| {
                if let Some(info) = s.channels.channel_admin_info.get_mut(&mute_channel) {
                    info.follower_activity_muted = Some(!muted);
                }
                s.dispatch(UiCommand::SetChannelFollowerMuted {
                    channel: mute_channel.clone(),
                    muted: !muted,
                });
            }),
        ));
    }
    body = body.child(info_card);
    let query = TextInput::new(&dialog.query)
        .placeholder("Search admins and followers")
        .label("Search admins and followers")
        .clear_button()
        .plain()
        .text_style(typo::BODY)
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.channels
                .channel_admins_dialog
                .as_mut()
                .map(|dialog| &mut dialog.query)
        })
        .build(k).with_a11y_actions()
        .key("channel-admins-search");
    body = body.child(query);
    let list = followers_list_rows(s, t, &dialog.channel, &dialog.query.text, |follower, row_el| {
        if is_owner && follower.role == ChannelRole::Admin {
            let channel_id = dialog.channel.clone();
            let user = follower.user_id.clone();
            let name = follower.name.clone();
            let transfer_channel = channel_id.clone();
            let transfer_user = user.clone();
            let transfer_name = name.clone();
            return row_el
                .child(
                    Button::new("Demote")
                        .variant(ButtonVariant::Ghost)
                        .on_press(move |s: &mut AppUiState| {
                            request_demote_channel_admin(
                                s,
                                channel_id.clone(),
                                user.clone(),
                                name.clone(),
                            );
                        })
                        .build(k).with_a11y_actions()
                        .key(format!("channel-demote-{}", follower.user_id)),
                )
                .child(
                    Button::new("Transfer")
                        .variant(ButtonVariant::Outline)
                        .on_press(move |s: &mut AppUiState| {
                            open_transfer_channel_ownership(
                                s,
                                transfer_channel.clone(),
                                transfer_user.clone(),
                                transfer_name.clone(),
                            );
                        })
                        .build(k).with_a11y_actions()
                        .key(format!("channel-transfer-{}", follower.user_id)),
                );
        }
        if is_owner
            && follower.role == ChannelRole::Admin
            && own_id == Some(&follower.user_id)
        {
            return row_el;
        }
        row_el
    });
    body = body.child(
        col()
            .w_full()
            .max_h(300.0)
            .scroll(ScrollSpec::default()).on_scroll_offset(|_| crate::ui::widgets::note_scroll_activity())
            .child(list)
            .scroll_bar(k),
    );
    let footer = row().w_full().justify_end().child(
        Button::new("Close")
            .variant(ButtonVariant::Ghost)
            .on_press(close_channel_admins)
            .build(k).with_a11y_actions()
            .key("channel-admins-close"),
    );
    Dialog::new("channel-admins", "Channel admins")
        .open(true)
        .width(500.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(close_channel_admins)
        .build(k, layer);
}

fn demote_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some((channel, user, name)) = s.channels.confirm_demote_admin.as_ref() else {
        return;
    };
    let k = &t.kit;
    let pending = s.is_destructive_pending(
        &crate::ui::state::DestructiveAction::DemoteChannelAdmin(
            channel.clone(),
            user.clone(),
        ),
    );
    let body = col().w_full().gap(8.0).child(
        text(format!("Remove {name} as a channel admin? They will become a follower again."))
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
                .on_press(close_demote_channel_admin)
                .build(k).with_a11y_actions()
                .key("channel-demote-cancel"),
        )
        .child(
            Button::new(if pending { "Removing…" } else { "Demote admin" })
                .variant(ButtonVariant::Danger)
                .disabled(pending)
                .on_press(confirm_demote_channel_admin)
                .build(k).with_a11y_actions()
                .key("channel-demote-confirm"),
        );
    Dialog::new("channel-demote", "Remove admin")
        .open(true)
        .width(420.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(close_demote_channel_admin)
        .build(k, layer);
}

fn transfer_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.channels.channel_transfer_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    let input = TextInput::new(&dialog.confirmation)
        .placeholder(dialog.expected_name.clone())
        .label("Channel name")
        .clear_button()
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.channels
                .channel_transfer_dialog
                .as_mut()
                .map(|dialog| &mut dialog.confirmation)
        })
        .on_submit(|s: &mut AppUiState, _tx| submit_transfer_channel_ownership(s))
        .build(k).with_a11y_actions()
        .key("channel-transfer-confirmation");
    let pending = s.is_destructive_pending(
        &crate::ui::state::DestructiveAction::TransferChannelOwnership(
            dialog.channel.clone(),
            dialog.user.clone(),
        ),
    );
    let confirmed = dialog.confirmation.text.trim() == dialog.expected_name.trim();
    let body = col()
        .w_full()
        .gap(10.0)
        .child(
            text(format!(
                "Give full ownership of \"{}\" to {}? You will become an admin and lose owner-only controls.",
                dialog.expected_name, dialog.user_name
            ))
            .font(typo::BODY)
            .color(t.text)
            .wrap()
            .w_full(),
        )
        .child(dialog_field(t, "Type the channel name to confirm", input))
        .child(
            text("This action can't be undone from this app.")
                .font(typo::CAPTION)
                .color(t.text_secondary),
        );
    let footer = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .disabled(pending)
                .on_press(close_transfer_channel_ownership)
                .build(k).with_a11y_actions()
                .key("channel-transfer-cancel"),
        )
        .child(
            Button::new(if pending {
                "Transferring…"
            } else {
                "Transfer ownership"
            })
            .variant(ButtonVariant::Danger)
            .disabled(!confirmed || pending)
            .on_press(submit_transfer_channel_ownership)
            .build(k).with_a11y_actions()
            .key("channel-transfer-confirm"),
        );
    Dialog::new("channel-transfer", "Transfer channel ownership")
        .open(true)
        .width(470.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(close_transfer_channel_ownership)
        .build(k, layer);
}

pub(super) fn edit_post_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.channels.channel_edit_post_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    let input = TextArea::new(&dialog.text)
        .placeholder("Write a post")
        .label("Post text")
        .width(None)
        .auto_grow(3, 8)
        .on_edit_opt(|s: &mut AppUiState| {
            s.channels
                .channel_edit_post_dialog
                .as_mut()
                .map(|dialog| &mut dialog.text)
        })
        .build(k).with_a11y_actions()
        .key("channel-edit-post-input");
    let body = col()
        .w_full()
        .gap(10.0)
        .child(dialog_field(t, "Post text", input));
    let footer = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(close_edit_channel_post)
                .build(k).with_a11y_actions()
                .key("channel-edit-post-cancel"),
        )
        .child(
            Button::new("Save changes")
                .variant(ButtonVariant::Submit)
                .disabled(dialog.text.text.trim().is_empty())
                .on_press(submit_edit_channel_post)
                .build(k).with_a11y_actions()
                .key("channel-edit-post-save"),
        );
    Dialog::new("channel-edit-post", "Edit post")
        .open(true)
        .width(480.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(close_edit_channel_post)
        .build(k, layer);
}

pub(super) fn media_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.channels.channel_media_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    let filename = dialog
        .path
        .as_ref()
        .and_then(|path| path.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "No file selected".to_owned());
    let picker = Button::new("Choose photo or video")
        .variant(ButtonVariant::Outline)
        .on_press(|_s: &mut AppUiState, tx: &mut Tx| {
            let mut options = FileDialogOptions::new().filter(
                "Photos and videos",
                &[
                    "jpg", "jpeg", "png", "webp", "gif", "mp4", "m4v", "mov", "3gp", "webm", "mkv",
                ],
            );
            options.title = "Choose post media".into();
            tx.open_file(options, |s: &mut AppUiState, result, _tx| {
                if s.is_app_lock_locked() {
                    return;
                }
                if let Ok(Some(path)) = result
                    && let Some(dialog) = s.channels.channel_media_dialog.as_mut()
                {
                    dialog.path = Some(path);
                }
            });
        })
        .build(k).with_a11y_actions()
        .key("channel-media-choose");
    let caption = TextInput::new(&dialog.caption)
        .placeholder("Add a caption (optional)")
        .label("Caption")
        .spellcheck(s.settings.spell_check_enabled)
        .clear_button()
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.channels
                .channel_media_dialog
                .as_mut()
                .map(|dialog| &mut dialog.caption)
        })
        .build(k).with_a11y_actions()
        .key("channel-media-caption");
    let body = col()
        .w_full()
        .gap(12.0)
        .child(picker)
        .child(
            row()
                .key("channel-media-file")
                .w_full()
                .gap(8.0)
                .center_y()
                .padding(12.0)
                .radius(10.0)
                .fill(t.tok.card)
                .border(1.0, t.separator)
                .child(
                    text(filename)
                        .font(typo::UI)
                        .color(if dialog.path.is_some() {
                            t.text
                        } else {
                            t.text_secondary
                        })
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .truncate(),
                ),
        )
        .child(dialog_field(t, "Caption", caption));
    let can_publish = dialog.path.is_some();
    let footer = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(close_channel_media_dialog)
                .build(k).with_a11y_actions()
                .key("channel-media-cancel"),
        )
        .child(
            Button::new("Publish")
                .variant(ButtonVariant::Submit)
                .disabled(!can_publish)
                .on_press(submit_channel_media)
                .build(k).with_a11y_actions()
                .key("channel-media-publish"),
        );
    Dialog::new("channel-media", "New photo or video post")
        .open(true)
        .width(460.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(close_channel_media_dialog)
        .build(k, layer);
}
