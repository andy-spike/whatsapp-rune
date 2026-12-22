use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use super::*;

const MAX_GROUP_SUBJECT_CHARS: usize = 100;

fn save_group_subject_checked(s: &mut AppUiState) {
    if s.groups.group_subject_input.text.trim().chars().count() > MAX_GROUP_SUBJECT_CHARS {
        s.push_toast("Group name must be 100 characters or fewer", true);
        return;
    }
    save_group_subject(s);
}

pub fn edit_section(s: &AppUiState, t: &WhatsAppTheme, chat: &ChatId, group: &GroupInfo) -> El {
    let version = {
        let mut h = DefaultHasher::new();
        t.dark.hash(&mut h);
        t.increase_contrast.hash(&mut h);
        chat.hash(&mut h);
        group.subject.hash(&mut h);
        group.description.hash(&mut h);
        group.locked.hash(&mut h);
        group.owner.hash(&mut h);
        s.session.own_user_id.hash(&mut h);
        for p in &group.participants {
            p.id.hash(&mut h);
            p.name.hash(&mut h);
            p.is_admin.hash(&mut h);
            p.is_super_admin.hash(&mut h);
        }
        let subject_editing = s.groups.group_subject_editing.is_editing();
        subject_editing.hash(&mut h);
        if subject_editing {
            s.groups.group_subject_input.hash(&mut h);
        }
        let description_editing = s.groups.group_description_editing.is_editing();
        description_editing.hash(&mut h);
        if description_editing {
            s.groups.group_description_input.hash(&mut h);
        }
        if let Some(summary) = s.chat_by_id(chat) {
            summary.avatar_path.hash(&mut h);
            if let Some(path) = summary.avatar_path.as_ref() {
                crate::ui::widgets::path_is_file_cached(path).hash(&mut h);
            }
        }
        h.finish()
    };
    rune::memo("group-edit", version, || {
        edit_section_body(s, t, chat, group)
    })
}

fn edit_section_body(s: &AppUiState, t: &WhatsAppTheme, chat: &ChatId, group: &GroupInfo) -> El {
    let k = &t.kit;
    let mut card = panel(t, "group-edit");
    let can_edit = can_edit_group_info(s, group);
    if !can_edit {
        let description = group
            .description
            .clone()
            .filter(|description| !description.trim().is_empty())
            .unwrap_or_else(|| "No description".to_owned());
        return card
            .child(
                text("Description")
                    .key("group-locked-description-label")
                    .font(typo::SECTION)
                    .color(t.text_secondary),
            )
            .child(
                text(description)
                    .key("group-locked-description")
                    .font(typo::BODY)
                    .color(t.text)
                    .wrap_anywhere()
                    .w_full(),
            )
            .child(
                text("Only admins can edit group info")
                    .key("group-locked-hint")
                    .font(typo::CAPTION)
                    .color(t.text_secondary),
            );
    }
    let subject_block = if s.groups.group_subject_editing.is_editing() {
        let input = TextInput::new(&s.groups.group_subject_input)
            .placeholder("Group name")
            .label("Group name")
            .width(None)
            .on_edit_opt(|s: &mut AppUiState| Some(&mut s.groups.group_subject_input))
            .on_submit(|s: &mut AppUiState, _tx| save_group_subject_checked(s))
            .build(k)
            .key("group-subject-input");
        let buttons = row()
            .key("group-subject-buttons")
            .w_full()
            .justify_end()
            .gap(8.0)
            .child(
                Button::new("Cancel")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut AppUiState| {
                        let _ = s.groups.group_subject_editing.step(EditEvent::Stop);
                        s.groups.group_subject_input = TextEdit::default();
                    })
                    .build(k)
                    .key("group-subject-cancel"),
            )
            .child(
                Button::new("Save")
                    .variant(ButtonVariant::Submit)
                    .disabled(s.groups.group_subject_input.text.trim().is_empty())
                    .on_press(save_group_subject_checked)
                    .build(k)
                    .key("group-subject-save"),
            );
        col()
            .key("group-subject-block")
            .w_full()
            .gap(8.0)
            .child(field(t, "Group name", input).key("group-subject-field"))
            .child(buttons)
    } else {
        let subject = group.subject.clone();
        row()
            .key("group-subject-block")
            .w_full()
            .gap(8.0)
            .center_y()
            .child(
                col()
                    .key("group-subject-view-copy")
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .gap(2.0)
                    .child(
                        text("Group name")
                            .font(typo::CAPTION_STRONG)
                            .color(t.text_secondary),
                    )
                    .child(
                        text(subject.clone())
                            .font(typo::BODY)
                            .color(t.text)
                            .truncate(),
                    ),
            )
            .child(
                Button::new("Edit")
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |s: &mut AppUiState| {
                        let _ = s.groups.group_subject_editing.step(EditEvent::Start);
                        s.groups.group_subject_input = TextEdit::new(subject.clone());
                        s.groups.group_subject_input.focused = true;
                        let _ = s.groups.group_description_editing.step(EditEvent::Stop);
                    })
                    .build(k)
                    .key("group-subject-edit"),
            )
    };
    card = card.child(subject_block);
    let description_block = if s.groups.group_description_editing.is_editing() {
        let area = TextArea::new(&s.groups.group_description_input)
            .placeholder("Add a group description")
            .label("Description")
            .width(None)
            .auto_grow(2, 5)
            .on_edit_opt(|s: &mut AppUiState| Some(&mut s.groups.group_description_input))
            .build(k)
            .key("group-description-input");
        let buttons = row()
            .key("group-description-buttons")
            .w_full()
            .justify_end()
            .gap(8.0)
            .child(
                Button::new("Cancel")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut AppUiState| {
                        let _ = s.groups.group_description_editing.step(EditEvent::Stop);
                        s.groups.group_description_input = TextEdit::default();
                    })
                    .build(k)
                    .key("group-description-cancel"),
            )
            .child(
                Button::new("Save")
                    .variant(ButtonVariant::Submit)
                    .on_press(save_group_description)
                    .build(k)
                    .key("group-description-save"),
            );
        col()
            .key("group-description-block")
            .w_full()
            .gap(8.0)
            .child(field(t, "Description", area).key("group-description-field"))
            .child(buttons)
    } else {
        let description = group
            .description
            .clone()
            .filter(|description| !description.trim().is_empty());
        let edit_description = group.description.clone().unwrap_or_default();
        row()
            .key("group-description-block")
            .w_full()
            .gap(8.0)
            .center_y()
            .child(
                col()
                    .key("group-description-view-copy")
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .gap(2.0)
                    .child(
                        text("Description")
                            .font(typo::CAPTION_STRONG)
                            .color(t.text_secondary),
                    )
                    .child(
                        text(description.unwrap_or_else(|| "No description".to_owned()))
                            .font(typo::BODY)
                            .color(if group.description.is_some() {
                                t.text
                            } else {
                                t.text_secondary
                            })
                            .wrap_anywhere()
                            .w_full(),
                    ),
            )
            .child(
                Button::new("Edit")
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |s: &mut AppUiState| {
                        let _ = s.groups.group_description_editing.step(EditEvent::Start);
                        s.groups.group_description_input = TextEdit::new(edit_description.clone());
                        s.groups.group_description_input.focused = true;
                        let _ = s.groups.group_subject_editing.step(EditEvent::Stop);
                    })
                    .build(k)
                    .key("group-description-edit"),
            )
    };
    card = card.child(description_block);
    let has_photo = s
        .chat_list
        .chats
        .iter()
        .find(|summary| &summary.id == chat)
        .and_then(|summary| summary.avatar_path.as_ref())
        .is_some_and(|path| crate::ui::widgets::path_is_file_cached(path));
    let pick_chat = chat.clone();
    let remove_chat = chat.clone();
    card = card.child(
        row()
            .key("group-photo-row")
            .w_full()
            .gap(8.0)
            .child(
                Button::new("Change photo")
                    .variant(ButtonVariant::Outline)
                    .on_press(move |_s: &mut AppUiState, tx: &mut Tx| {
                        open_group_avatar_picker(tx, pick_chat.clone());
                    })
                    .build(k)
                    .key("group-photo-change"),
            )
            .child(
                Button::new("Remove photo")
                    .variant(ButtonVariant::Ghost)
                    .disabled(!has_photo)
                    .on_press(move |s: &mut AppUiState| {
                        s.dispatch(UiCommand::SetGroupAvatar {
                            chat: remove_chat.clone(),
                            path: None,
                        });
                    })
                    .build(k)
                    .key("group-photo-remove"),
            ),
    );
    card
}

pub fn settings_section(
    s: &AppUiState,
    t: &WhatsAppTheme,
    chat: &ChatId,
    group: &GroupInfo,
) -> Option<El> {
    if !is_group_admin(s, group) {
        return None;
    }
    let version = {
        let mut h = DefaultHasher::new();
        t.dark.hash(&mut h);
        t.increase_contrast.hash(&mut h);
        chat.hash(&mut h);
        group.admins_only.hash(&mut h);
        group.locked.hash(&mut h);
        group.membership_approval.hash(&mut h);
        group.member_add_mode_all.hash(&mut h);
        group.member_link_mode_all.hash(&mut h);
        group.member_share_history_all.hash(&mut h);
        group.allow_admin_reports.hash(&mut h);
        group.limit_sharing.hash(&mut h);
        h.finish()
    };
    Some(rune::memo("group-settings", version, || {
        settings_section_body(t, chat, group)
    }))
}

fn settings_section_body(t: &WhatsAppTheme, chat: &ChatId, group: &GroupInfo) -> El {
    let (announce, locked, approval, member_add_all) = (
        group.admins_only,
        group.locked,
        group.membership_approval,
        group.member_add_mode_all,
    );
    let chat_announce = chat.clone();
    let chat_locked = chat.clone();
    let chat_approval = chat.clone();
    let chat_member_add = chat.clone();
    panel(t, "group-settings")
        .child(
            text("Group settings")
                .key("group-settings-label")
                .font(typo::SECTION)
                .color(t.text_secondary),
        )
        .child(setting_row(
            t,
            "group-setting-announce",
            "Only admins can send messages",
            None,
            Toggle::new(announce).on_toggle(move |s: &mut AppUiState| {
                let next = !announce;
                update_cached_group(s, &chat_announce, |group| group.admins_only = next);
                s.dispatch(UiCommand::SetGroupSettings {
                    chat: chat_announce.clone(),
                    announce: Some(next),
                    locked: None,
                    approval: None,
                    member_add_all: None,
                });
            }),
        ))
        .child(setting_row(
            t,
            "group-setting-locked",
            "Only admins can edit group settings",
            None,
            Toggle::new(locked).on_toggle(move |s: &mut AppUiState| {
                let next = !locked;
                update_cached_group(s, &chat_locked, |group| group.locked = next);
                s.dispatch(UiCommand::SetGroupSettings {
                    chat: chat_locked.clone(),
                    announce: None,
                    locked: Some(next),
                    approval: None,
                    member_add_all: None,
                });
            }),
        ))
        .child(setting_row(
            t,
            "group-setting-approval",
            "Approve new members",
            None,
            Toggle::new(approval).on_toggle(move |s: &mut AppUiState| {
                let next = !approval;
                update_cached_group(s, &chat_approval, |group| {
                    group.membership_approval = next;
                });
                s.dispatch(UiCommand::SetGroupSettings {
                    chat: chat_approval.clone(),
                    announce: None,
                    locked: None,
                    approval: Some(next),
                    member_add_all: None,
                });
            }),
        ))
        .child(setting_row(
            t,
            "group-setting-member-add",
            "Allow members to add others",
            None,
            Toggle::new(member_add_all).on_toggle(move |s: &mut AppUiState| {
                let next = !member_add_all;
                update_cached_group(s, &chat_member_add, |group| {
                    group.member_add_mode_all = next;
                });
                s.dispatch(UiCommand::SetGroupSettings {
                    chat: chat_member_add.clone(),
                    announce: None,
                    locked: None,
                    approval: None,
                    member_add_all: Some(next),
                });
            }),
        ))
        .child(setting_row(
            t,
            "group-setting-link-mode",
            "Let members share the invite link",
            None,
            Toggle::new(group.member_link_mode_all).on_toggle({
                let chat = chat.clone();
                let next = !group.member_link_mode_all;
                move |s: &mut AppUiState| {
                    update_cached_group(s, &chat, |group| {
                        group.member_link_mode_all = next;
                    });
                    s.dispatch(UiCommand::SetGroupMemberLinkMode {
                        chat: chat.clone(),
                        all_members: next,
                    });
                }
            }),
        ))
        .child(setting_row(
            t,
            "group-setting-share-history-mode",
            "Let members share chat history",
            Some("When they add new members"),
            Toggle::new(group.member_share_history_all).on_toggle({
                let chat = chat.clone();
                let next = !group.member_share_history_all;
                move |s: &mut AppUiState| {
                    update_cached_group(s, &chat, |group| {
                        group.member_share_history_all = next;
                    });
                    s.dispatch(UiCommand::SetGroupMemberShareHistoryMode {
                        chat: chat.clone(),
                        all_members: next,
                    });
                }
            }),
        ))
        .child(setting_row(
            t,
            "group-setting-admin-reports",
            "Let members report messages to admins",
            None,
            Toggle::new(group.allow_admin_reports).on_toggle({
                let chat = chat.clone();
                let next = !group.allow_admin_reports;
                move |s: &mut AppUiState| {
                    update_cached_group(s, &chat, |group| {
                        group.allow_admin_reports = next;
                    });
                    s.dispatch(UiCommand::SetGroupAllowAdminReports {
                        chat: chat.clone(),
                        allow: next,
                    });
                }
            }),
        ))
        .child(setting_row(
            t,
            "group-setting-limit-sharing",
            "Advanced chat privacy",
            Some("Limit sharing group info outside this chat"),
            Toggle::new(group.limit_sharing).on_toggle({
                let chat = chat.clone();
                let next = !group.limit_sharing;
                move |s: &mut AppUiState| {
                    update_cached_group(s, &chat, |group| group.limit_sharing = next);
                    s.dispatch(UiCommand::SetGroupLimitSharing {
                        chat: chat.clone(),
                        enabled: next,
                    });
                }
            }),
        ))
}
