use super::*;
use crate::ui::widgets::A11yActions;

pub fn close_topmost_overlay(s: &mut AppUiState) -> bool {
    if s.communities.confirm_remove_member.is_some() {
        s.cancel_remove_community_member();
    } else if s.communities.members_dialog.is_some() {
        s.close_community_members();
    } else if s.communities.comments_dialog.is_some() {
        s.close_comments_dialog();
    } else if s.communities.create_subgroup_dialog.is_some() {
        s.close_create_subgroup();
    } else if s.communities.link_subgroup_dialog.is_some() {
        s.close_link_subgroup();
    } else if s.communities.confirm_deactivate_community.is_some() {
        s.cancel_deactivate_community();
    } else if s.communities.create_community_dialog.is_some() {
        s.close_create_community();
    } else {
        return false;
    }
    true
}

pub fn overlays(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    create_community_overlay(s, t, layer);
    deactivate_community_overlay(s, t, layer);
    create_subgroup_overlay(s, t, layer);
    link_subgroup_overlay(s, t, layer);
    if s.communities.comments_dialog.as_ref().is_some_and(|dialog| {
        !s.is_community_id_locked_hidden(&dialog.chat)
            && !s.communities.items.iter().any(|summary| {
                summary.announcement_chat_id.as_ref() == Some(&dialog.chat)
                    && s.is_community_locked_hidden(summary)
            })
    }) {
        comments_dialog_overlay(s, t, layer);
    }
    super::members::members_overlay(s, t, layer);
    super::members::confirm_remove_member_overlay(s, t, layer);
}

pub(super) fn field(t: &WhatsAppTheme, label: &str, input: El) -> El {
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

pub(super) fn create_community_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.communities.create_community_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    let name_input = TextInput::new(&dialog.name)
        .placeholder("Community name")
        .label("Community name")
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.communities
                .create_community_dialog
                .as_mut()
                .map(|dialog| &mut dialog.name)
        })
        .on_submit(|s: &mut AppUiState, _tx| s.submit_create_community())
        .build(k).with_a11y_actions()
        .key("create-community-name");
    let description_input = TextArea::new(&dialog.description)
        .placeholder("Add a description (optional)")
        .label("Description")
        .width(None)
        .auto_grow(2, 4)
        .on_edit_opt(|s: &mut AppUiState| {
            s.communities
                .create_community_dialog
                .as_mut()
                .map(|dialog| &mut dialog.description)
        })
        .build(k).with_a11y_actions()
        .key("create-community-description");
    let general_toggle = setting_row(
        t,
        "create-community-general",
        "Create a general chat",
        Some("Include a group for everyday conversation"),
        Toggle::new(dialog.create_general_chat).on_toggle(|s: &mut AppUiState| {
            if let Some(dialog) = s.communities.create_community_dialog.as_mut() {
                dialog.create_general_chat = !dialog.create_general_chat;
            }
        }),
    );
    let body = col()
        .w_full()
        .gap(12.0)
        .child(field(t, "Community name", name_input).key("create-community-name-field"))
        .child(field(t, "Description", description_input).key("create-community-description-field"))
        .child(general_toggle);
    let can_create = !dialog.name.text.trim().is_empty();
    let footer = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut AppUiState| s.close_create_community())
                .build(k).with_a11y_actions()
                .key("create-community-cancel"),
        )
        .child(
            Button::new("Create community")
                .variant(ButtonVariant::Submit)
                .disabled(!can_create)
                .on_press(|s: &mut AppUiState| s.submit_create_community())
                .build(k).with_a11y_actions()
                .key("create-community-submit"),
        );
    Dialog::new("create-community", "New community")
        .open(true)
        .width(440.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(|s: &mut AppUiState| s.close_create_community())
        .build(k, layer);
}

pub(super) fn deactivate_community_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(community) = s.communities.confirm_deactivate_community.as_ref() else {
        return;
    };
    if s.is_community_id_locked_hidden(community) {
        return;
    }
    let k = &t.kit;
    let name = s
        .communities
        .items
        .iter()
        .find(|summary| &summary.id == community)
        .map(|summary| summary.subject.clone())
        .unwrap_or_else(|| "this community".to_owned());
    let body = col().w_full().gap(8.0).child(
        text(format!(
            "Deactivate \"{name}\"? Its groups stay on WhatsApp but are unlinked from the community."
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
                .on_press(|s: &mut AppUiState| s.cancel_deactivate_community())
                .build(k).with_a11y_actions()
                .key("deactivate-community-cancel"),
        )
        .child(
            Button::new("Deactivate")
                .variant(ButtonVariant::Danger)
                .on_press(|s: &mut AppUiState| s.confirm_deactivate_community())
                .build(k).with_a11y_actions()
                .key("deactivate-community-confirm"),
        );
    Dialog::new("deactivate-community", "Deactivate community")
        .open(true)
        .width(400.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(|s: &mut AppUiState| s.cancel_deactivate_community())
        .build(k, layer);
}

pub(super) fn create_subgroup_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.communities.create_subgroup_dialog.as_ref() else {
        return;
    };
    if s.is_community_id_locked_hidden(&dialog.community) {
        return;
    }
    let k = &t.kit;
    let name_input = TextInput::new(&dialog.name)
        .placeholder("Group name")
        .label("Group name")
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.communities
                .create_subgroup_dialog
                .as_mut()
                .map(|dialog| &mut dialog.name)
        })
        .on_submit(|s: &mut AppUiState, _tx| s.submit_create_subgroup())
        .build(k).with_a11y_actions()
        .key("create-subgroup-name");
    let query_input = TextInput::new(&dialog.query)
        .placeholder("Search contacts")
        .label("Search contacts")
        .clear_button()
        .plain()
        .text_style(typo::BODY)
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.communities
                .create_subgroup_dialog
                .as_mut()
                .map(|dialog| &mut dialog.query)
        })
        .on_action(|s: &mut AppUiState, _tx| {
            if let Some(dialog) = s.communities.create_subgroup_dialog.as_mut() {
                let focused = dialog.query.focused;
                dialog.query = rune::TextEdit::default();
                dialog.query.focused = focused;
            }
        })
        .build(k).with_a11y_actions()
        .key("create-subgroup-search");
    let contacts = filtered_contacts(&s.contacts.contact_directory, &dialog.query.text);
    let mut list = col()
        .key("create-subgroup-contact-list")
        .w_full()
        .max_h(190.0)
        .gap(2.0)
        .scroll(ScrollSpec::default()).on_scroll_offset(|_| crate::ui::widgets::note_scroll_activity());
    if contacts.is_empty() {
        list = list.child(
            text("No contacts available")
                .font(typo::UI)
                .color(t.text_secondary),
        );
    }
    for contact in contacts {
        if s.session.own_user_id.as_ref() == Some(&contact.id) {
            continue;
        }
        let selected = dialog.selected.contains(&contact.id);
        let user = contact.id.clone();
        let display = phone_display(&contact.display_name());
        let mark = el()
            .size(18.0, 18.0)
            .radius(5.0)
            .border(
                1.5,
                if selected {
                    t.accent
                } else {
                    t.text.alpha(0.28)
                },
            )
            .fill(if selected {
                t.accent
            } else {
                t.accent.alpha(0.0)
            })
            .center()
            .child(
                icon(&glyphs::CHECK, 12.0)
                    .color(t.on_accent)
                    .opacity(if selected { 1.0 } else { 0.0 }),
            );
        list = list.child(
            row()
                .key(format!("create-subgroup-contact-{}", contact.id))
                .role("checkbox")
                .label(display.clone())
                .checked(selected)
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .w_full()
                .h(42.0)
                .px(8.0)
                .gap(10.0)
                .center_y()
                .radius(8.0)
                .hover(t.tok.hover)
                .press(t.tok.press)
                .on_press(move |s: &mut AppUiState| {
                    if let Some(dialog) = s.communities.create_subgroup_dialog.as_mut()
                        && !dialog.selected.remove(&user)
                    {
                        dialog.selected.insert(user.clone());
                    }
                })
                .child(mark)
                .child(
                    text(display)
                        .font(typo::UI)
                        .color(t.text)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .truncate(),
                ),
        );
    }
    let body = col()
        .w_full()
        .gap(12.0)
        .child(field(t, "Group name", name_input).key("create-subgroup-name-field"))
        .child(
            field(
                t,
                "Add people (optional)",
                col()
                    .w_full()
                    .gap(6.0)
                    .child(query_input)
                    .child(list.scroll_bar(k)),
            )
            .key("create-subgroup-members-field"),
        );
    let body = body.child(setting_row(
        t,
        "create-subgroup-hidden",
        "Hide from non-members",
        Some("Only members can see this group in the community"),
        Toggle::new(dialog.hidden).on_toggle(|s: &mut AppUiState| {
            if let Some(dialog) = s.communities.create_subgroup_dialog.as_mut() {
                dialog.hidden = !dialog.hidden;
            }
        }),
    ));
    let can_create = !dialog.name.text.trim().is_empty();
    let footer = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut AppUiState| s.close_create_subgroup())
                .build(k).with_a11y_actions()
                .key("create-subgroup-cancel"),
        )
        .child(
            Button::new("Create group")
                .variant(ButtonVariant::Submit)
                .disabled(!can_create)
                .on_press(|s: &mut AppUiState| s.submit_create_subgroup())
                .build(k).with_a11y_actions()
                .key("create-subgroup-submit"),
        );
    Dialog::new("create-subgroup", "New group")
        .open(true)
        .width(460.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(|s: &mut AppUiState| s.close_create_subgroup())
        .build(k, layer);
}

pub(super) fn link_subgroup_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.communities.link_subgroup_dialog.as_ref() else {
        return;
    };
    if s.is_community_id_locked_hidden(&dialog.community) {
        return;
    }
    let k = &t.kit;
    let candidates = link_candidates(s, &dialog.community);
    let mut list = col()
        .key("link-subgroup-list")
        .w_full()
        .max_h(260.0)
        .gap(2.0)
        .scroll(ScrollSpec::default()).on_scroll_offset(|_| crate::ui::widgets::note_scroll_activity());
    if candidates.is_empty() {
        list = list.child(
            text("No groups available to link")
                .font(typo::UI)
                .color(t.text_secondary),
        );
    }
    for chat in candidates {
        let community = dialog.community.clone();
        let target = chat.id.clone();
        list = list.child(
            row()
                .key(format!("link-subgroup-row-{}", chat.id))
                .w_full()
                .gap(10.0)
                .center_y()
                .px(8.0)
                .py(8.0)
                .radius(8.0)
                .hover(t.tok.hover)
                .child(icon(group_admin::group_icon(), 18.0).color(t.text_secondary))
                .child(
                    text(chat.title.clone())
                        .font(typo::UI_STRONG)
                        .color(t.text)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .truncate(),
                )
                .child(
                    Button::new("Link")
                        .variant(ButtonVariant::Submit)
                        .on_press(move |s: &mut AppUiState| {
                            s.link_subgroup(community.clone(), target.clone());
                        })
                        .build(k).with_a11y_actions()
                        .key(format!("link-subgroup-confirm-{}", chat.id)),
                ),
        );
    }
    let body = col()
        .w_full()
        .gap(10.0)
        .child(
            text("Choose an existing group you administer to link to this community")
                .font(typo::UI)
                .color(t.text_secondary)
                .wrap()
                .w_full(),
        )
        .child(list.scroll_bar(k))
        .child(setting_row(
            t,
            "link-subgroup-hidden",
            "Hide from non-members",
            Some("Only members can see the linked group"),
            Toggle::new(dialog.hidden).on_toggle(|s: &mut AppUiState| {
                if let Some(dialog) = s.communities.link_subgroup_dialog.as_mut() {
                    dialog.hidden = !dialog.hidden;
                }
            }),
        ));
    let footer = row().w_full().justify_end().child(
        Button::new("Cancel")
            .variant(ButtonVariant::Ghost)
            .on_press(|s: &mut AppUiState| s.close_link_subgroup())
            .build(k).with_a11y_actions()
            .key("link-subgroup-cancel"),
    );
    Dialog::new("link-subgroup", "Link existing group")
        .open(true)
        .width(440.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(|s: &mut AppUiState| s.close_link_subgroup())
        .build(k, layer);
}
