use rune::{Cursor, Cx, El, Icon, ScrollSpec, col, el, icon, row, text};
use rune_kit::{
    Button, ButtonVariant, Dialog, ScrollBar, Spinner, TextArea, TextInput, glyphs,
};

use crate::bridge::UiCommand;
use crate::domain::{ChatId, ChatKind, CommunitySubgroup, CommunitySummary};
use crate::theme::WhatsAppTheme;
use crate::ui::contacts::filtered_contacts;
use crate::ui::format::{format_time, phone_display};
use crate::ui::group_admin;
use crate::ui::state::AppUiState;
use crate::ui::typo;
use crate::ui::widgets::{Toggle, initials_of, photo_avatar, setting_row};

static COMMUNITY_ICON: Icon = Icon {
    name: "wa-community",
    view: 24.0,
    body: r#"<circle cx="9" cy="8" r="3" fill="none" stroke="currentColor" stroke-width="1.8"/><path d="M3.5 19c0-3 2.5-5.2 5.5-5.2s5.5 2.2 5.5 5.2" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/><circle cx="17" cy="9" r="2.3" fill="none" stroke="currentColor" stroke-width="1.7"/><path d="M16 14.2c2.4.4 4.2 2.1 4.2 4.4" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/>"#,
};

static MEGAPHONE_ICON: Icon = Icon {
    name: "wa-community-announcements",
    view: 24.0,
    body: r#"<path d="M4 10.2v3.6c0 .6.4 1 1 1h2.2l2.8 3.6c.4.5 1.2.2 1.2-.4v-3.2l8.2 3.4c.6.3 1.6-.2 1.6-.9V6.7c0-.7-1-1.2-1.6-.9L10.2 9.2H5c-.6 0-1 .4-1 1Z" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/>"#,
};

fn community_subgroups(s: &AppUiState, community: &CommunitySummary) -> Vec<CommunitySubgroup> {
    s.communities.community_subgroups
        .get(&community.id)
        .cloned()
        .unwrap_or_else(|| community.subgroups.clone())
}

fn linked_subgroup_ids(s: &AppUiState, community: &ChatId) -> Vec<ChatId> {
    if let Some(list) = s.communities.community_subgroups.get(community) {
        return list.iter().map(|subgroup| subgroup.id.clone()).collect();
    }
    s.communities.items
        .iter()
        .find(|summary| &summary.id == community)
        .map(|summary| {
            summary
                .subgroups
                .iter()
                .map(|subgroup| subgroup.id.clone())
                .collect()
        })
        .unwrap_or_default()
}

fn link_candidates<'a>(s: &'a AppUiState, community: &ChatId) -> Vec<&'a crate::domain::ChatSummary> {
    let linked = linked_subgroup_ids(s, community);
    let mut candidates: Vec<&crate::domain::ChatSummary> = s.chat_list.chats
        .iter()
        .filter(|chat| chat.kind == ChatKind::Group)
        .filter(|chat| &chat.id != community)
        .filter(|chat| !linked.contains(&chat.id))
        .filter(|chat| !s.communities.items.iter().any(|summary| summary.id == chat.id))
        .filter(|chat| {
            s.groups.group_info
                .get(&chat.id)
                .is_none_or(|group| group_admin::is_group_admin(s, group))
        })
        .collect();
    candidates.sort_by(|a, b| {
        a.title
            .to_lowercase()
            .cmp(&b.title.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    candidates
}

pub fn communities_sidebar_view(
    s: &AppUiState,
    t: &WhatsAppTheme,
    cx: &mut Cx<AppUiState>,
) -> El {
    let scale = cx.env().scale;
    let header = col()
        .key("communities-header")
        .w_full()
        .gap(10.0)
        .px(16.0)
        .py(14.0)
        .child(
            row()
                .w_full()
                .center_y()
                .gap(8.0)
                .child(
                    text("Communities")
                        .font(typo::TITLE)
                        .color(t.text)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0),
                )
                .child(
                    Button::new("Refresh")
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut AppUiState| s.dispatch(UiCommand::LoadCommunities))
                        .build(&t.kit)
                        .key("communities-refresh"),
                ),
        )
        .child(
            Button::new("New community")
                .variant(ButtonVariant::Submit)
                .on_press(|s: &mut AppUiState| s.open_create_community())
                .build(&t.kit)
                .key("communities-new"),
        );

    let mut list = col()
        .key("communities-list")
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .gap(2.0)
        .py(6.0)
        .scroll(ScrollSpec::default());
    if s.communities.items.is_empty() {
        let detail = if s.communities.load.is_loaded() {
            "You don't have any communities yet. Create one to bring your groups together."
        } else {
            "Loading your communities…"
        };
        list = list.child(
            col()
                .key("communities-empty")
                .w_full()
                .px(20.0)
                .py(28.0)
                .gap(8.0)
                .items_center()
                .child(
                    el().size(48.0, 48.0)
                        .radius(24.0)
                        .center()
                        .fill(t.row_selected)
                        .child(icon(&COMMUNITY_ICON, 24.0).color(t.accent)),
                )
                .child(
                    text(detail)
                        .font(typo::UI)
                        .color(t.text_secondary)
                        .align(rune::Align::Center)
                        .wrap()
                        .w_full(),
                ),
        );
    } else {
        for community in &s.communities.items {
            list = list.child(community_row(s, t, community, scale));
        }
    }

    col()
        .key("communities-sidebar")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(t.sidebar)
        .child(header)
        .child(el().w_full().h(1.0).fill(t.separator))
        .child(list.scroll_bar(&t.kit))
}

fn community_row(
    s: &AppUiState,
    t: &WhatsAppTheme,
    community: &CommunitySummary,
    scale: f32,
) -> El {
    let selected = s.communities.selected_community.is_selected(&community.id);
    let subgroup_count = community.subgroups.len();
    let meta = match subgroup_count {
        0 => "No groups yet".to_owned(),
        1 => "1 group".to_owned(),
        count => format!("{count} groups"),
    };
    let id = community.id.clone();
    row()
        .key(format!("community-row-{}", community.id))
        .role("button")
        .label(community.subject.clone())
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
            rune::Color::default()
        })
        .hover(t.tok.hover)
        .press(t.tok.press)
        .on_press(move |s: &mut AppUiState| s.select_community(id.clone()))
        .child(photo_avatar(
            s,
            t,
            community.id.as_str(),
            &initials_of(&community.subject),
            community.avatar_path.as_deref(),
            40.0,
            scale,
        ))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(community.subject.clone())
                        .font(typo::ROW_TITLE)
                        .color(t.text)
                        .truncate(),
                )
                .child(
                    text(meta)
                        .font(typo::META)
                        .color(t.text_secondary)
                        .truncate(),
                ),
        )
        .child(if community.is_admin {
            el().px(6.0)
                .py(2.0)
                .radius(6.0)
                .fill(t.accent.alpha(0.14))
                .child(text("Admin").font(typo::BADGE).color(t.accent))
        } else {
            el()
        })
}

pub fn community_detail_view(
    s: &AppUiState,
    t: &WhatsAppTheme,
    cx: &mut Cx<AppUiState>,
) -> El {
    let scale = cx.env().scale;
    let Some(selected) = s.communities.selected_community.as_ref() else {
        return community_empty_state(
            t,
            "community-empty",
            "Select a community or create a new one",
            "Communities gather your announcement channel and related groups in one place.",
        );
    };
    let Some(community) = s.communities.items.iter().find(|summary| &summary.id == selected) else {
        return community_empty_state(
            t,
            "community-empty",
            "Select a community or create a new one",
            "Communities gather your announcement channel and related groups in one place.",
        );
    };
    let subgroups = community_subgroups(s, community);
    let member_groups: Vec<&CommunitySubgroup> =
        subgroups.iter().filter(|subgroup| subgroup.is_member).collect();
    let join_groups: Vec<&CommunitySubgroup> =
        subgroups.iter().filter(|subgroup| !subgroup.is_member).collect();

    let mut header = row()
        .key("community-detail-header")
        .w_full()
        .gap(16.0)
        .center_y()
        .child(photo_avatar(
            s,
            t,
            community.id.as_str(),
            &initials_of(&community.subject),
            community.avatar_path.as_deref(),
            64.0,
            scale,
        ))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(3.0)
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(
                            text(community.subject.clone())
                                .font(typo::TITLE)
                                .color(t.text)
                                .shrink()
                                .min_w(0.0)
                                .truncate(),
                        )
                        .child(if community.is_admin {
                            el().px(8.0)
                                .py(2.0)
                                .radius(8.0)
                                .fill(t.accent.alpha(0.14))
                                .child(text("Admin").font(typo::BADGE).color(t.accent))
                        } else {
                            el()
                        }),
                )
                .child(if let Some(description) = community
                    .description
                    .as_ref()
                    .filter(|description| !description.trim().is_empty())
                {
                    text(description.clone())
                        .font(typo::UI)
                        .color(t.text_secondary)
                        .wrap()
                        .w_full()
                } else {
                    text("Community")
                        .font(typo::UI)
                        .color(t.text_secondary)
                }),
        );
    if community.is_admin {
        let id = community.id.clone();
        header = header.child(
            Button::new("Deactivate community")
                .variant(ButtonVariant::Danger)
                .on_press(move |s: &mut AppUiState| {
                    s.request_deactivate_community(id.clone());
                })
                .build(&t.kit)
                .key("community-deactivate"),
        );
    }

    let mut body = col()
        .key("community-detail-scroll")
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .gap(14.0)
        .px(28.0)
        .py(24.0)
        .scroll(ScrollSpec::default())
        .child(header)
        .child(announcements_card(t, community, &subgroups))
        .child(subgroup_section(
            t,
            community,
            "Groups you're in",
            "community-member-groups",
            &member_groups,
            true,
        ))
        .child(subgroup_section(
            t,
            community,
            "Groups you can join",
            "community-join-groups",
            &join_groups,
            false,
        ));
    if community.is_admin {
        let community_id = community.id.clone();
        body = body.child(
            row()
                .key("community-admin-actions")
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    Button::new("+ Create group")
                        .variant(ButtonVariant::Outline)
                        .on_press(move |s: &mut AppUiState| {
                            s.open_create_subgroup(community_id.clone());
                        })
                        .build(&t.kit)
                        .key("community-create-group"),
                )
                .child(
                    Button::new("Link existing group")
                        .variant(ButtonVariant::Outline)
                        .on_press({
                            let community_id = community.id.clone();
                            move |s: &mut AppUiState| {
                                s.open_link_subgroup(community_id.clone());
                            }
                        })
                        .build(&t.kit)
                        .key("community-link-group"),
                ),
        );
    }

    col()
        .key("community-detail")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(t.chat_bg)
        .child(body.scroll_bar(&t.kit))
}

fn community_empty_state(
    t: &WhatsAppTheme,
    key: &str,
    title: &str,
    detail: &str,
) -> El {
    col()
        .key(key)
        .w_full()
        .h_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .gap(12.0)
        .center()
        .px(32.0)
        .fill(t.chat_bg)
        .child(
            el().size(72.0, 72.0)
                .radius(36.0)
                .center()
                .fill(t.row_selected)
                .child(icon(&COMMUNITY_ICON, 32.0).color(t.accent)),
        )
        .child(
            text(title.to_owned())
                .font(typo::HEADING)
                .color(t.text)
                .align(rune::Align::Center),
        )
        .child(
            text(detail.to_owned())
                .font(typo::UI)
                .color(t.text_secondary)
                .align(rune::Align::Center)
                .wrap()
                .max_w(380.0),
        )
}

fn announcements_card(
    t: &WhatsAppTheme,
    community: &CommunitySummary,
    subgroups: &[CommunitySubgroup],
) -> El {
    let mut card = col()
        .key("community-announcements")
        .w_full()
        .gap(8.0)
        .px(16.0)
        .py(14.0)
        .radius(12.0)
        .fill(t.header)
        .border(1.0, t.separator)
        .child(
            text("Announcements")
                .font(typo::SECTION)
                .color(t.text_secondary),
        );
    if let Some(chat_id) = community.announcement_chat_id.clone() {
        let title = subgroups
            .iter()
            .find(|subgroup| subgroup.id == chat_id)
            .map(|subgroup| subgroup.subject.clone())
            .filter(|subject| !subject.trim().is_empty())
            .unwrap_or_else(|| "Announcement group".to_owned());
        let target = chat_id.clone();
        card = card.child(
            row()
                .key("community-announcement")
                .w_full()
                .gap(10.0)
                .center_y()
                .px(8.0)
                .py(8.0)
                .radius(8.0)
                .hover(t.tok.hover)
                .press(t.tok.press)
                .role("button")
                .label(format!("Open {title}"))
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut AppUiState| {
                    s.open_community_chat(target.clone());
                })
                .child(
                    el().size(36.0, 36.0)
                        .radius(18.0)
                        .center()
                        .fill(t.accent.alpha(0.14))
                        .child(icon(&MEGAPHONE_ICON, 20.0).color(t.accent)),
                )
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .gap(1.0)
                        .child(
                            text(title)
                                .font(typo::UI_STRONG)
                                .color(t.text)
                                .truncate(),
                        )
                        .child(
                            text("Read-only channel for community updates")
                                .font(typo::META)
                                .color(t.text_secondary)
                                .truncate(),
                        ),
                )
                .child(icon(&glyphs::CHEVRON_RIGHT, 16.0).color(t.text_secondary)),
        );
    } else {
        card = card.child(
            text("No announcement group is linked yet")
                .font(typo::UI)
                .color(t.text_secondary),
        );
    }
    card
}

fn subgroup_section(
    t: &WhatsAppTheme,
    community: &CommunitySummary,
    title: &str,
    key: &str,
    subgroups: &[&CommunitySubgroup],
    member_section: bool,
) -> El {
    let mut card = col()
        .key(key)
        .w_full()
        .gap(6.0)
        .px(16.0)
        .py(14.0)
        .radius(12.0)
        .fill(t.header)
        .border(1.0, t.separator)
        .child(
            text(title.to_owned())
                .font(typo::SECTION)
                .color(t.text_secondary),
        );
    if subgroups.is_empty() {
        let empty = if member_section {
            "You haven't joined any groups in this community yet"
        } else {
            "No other groups to join right now"
        };
        card = card.child(
            text(empty)
                .font(typo::UI)
                .color(t.text_secondary),
        );
        return card;
    }
    for subgroup in subgroups {
        if member_section {
            let target = subgroup.id.clone();
            let mut item = row()
                .key(format!("community-subgroup-row-{}", subgroup.id))
                .w_full()
                .gap(10.0)
                .center_y()
                .px(8.0)
                .py(8.0)
                .radius(8.0)
                .hover(t.tok.hover)
                .press(t.tok.press)
                .role("button")
                .label(subgroup.subject.clone())
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut AppUiState| {
                    s.open_community_chat(target.clone());
                })
                .child(icon(group_admin::group_icon(), 18.0).color(t.text_secondary))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .gap(1.0)
                        .child(
                            text(subgroup.subject.clone())
                                .font(typo::UI_STRONG)
                                .color(t.text)
                                .truncate(),
                        )
                        .child(
                            text(subgroup_meta(subgroup))
                                .font(typo::META)
                                .color(t.text_secondary)
                                .truncate(),
                        ),
                );
            if community.is_admin && !subgroup.is_announcement {
                let community_id = community.id.clone();
                let subgroup_id = subgroup.id.clone();
                item = item.child(
                    Button::new("Unlink")
                        .variant(ButtonVariant::Ghost)
                        .on_press(move |s: &mut AppUiState| {
                            s.unlink_subgroup(community_id.clone(), subgroup_id.clone());
                        })
                        .build(&t.kit)
                        .key(format!("community-unlink-{}", subgroup.id)),
                );
            }
            card = card.child(item);
        } else {
            let community_id = community.id.clone();
            let subgroup_id = subgroup.id.clone();
            card = card.child(
                row()
                    .key(format!("community-subgroup-join-row-{}", subgroup.id))
                    .w_full()
                    .gap(10.0)
                    .center_y()
                    .px(8.0)
                    .py(8.0)
                    .radius(8.0)
                    .child(icon(group_admin::group_icon(), 18.0).color(t.text_secondary))
                    .child(
                        col()
                            .grow(1.0)
                            .shrink()
                            .min_w(0.0)
                            .gap(1.0)
                            .child(
                                text(subgroup.subject.clone())
                                    .font(typo::UI_STRONG)
                                    .color(t.text)
                                    .truncate(),
                            )
                            .child(
                                text(subgroup_meta(subgroup))
                                    .font(typo::META)
                                    .color(t.text_secondary)
                                    .truncate(),
                            ),
                    )
                    .child(
                        Button::new("Join")
                            .variant(ButtonVariant::Submit)
                            .on_press(move |s: &mut AppUiState| {
                                s.join_subgroup(community_id.clone(), subgroup_id.clone());
                            })
                            .build(&t.kit)
                            .key(format!("community-join-{}", subgroup.id)),
                    ),
            );
        }
    }
    card
}

fn subgroup_meta(subgroup: &CommunitySubgroup) -> String {
    let mut parts = Vec::new();
    if subgroup.is_announcement {
        parts.push("Announcements".to_owned());
    } else if subgroup.is_general {
        parts.push("General".to_owned());
    }
    if let Some(count) = subgroup.participant_count {
        parts.push(match count {
            1 => "1 member".to_owned(),
            count => format!("{count} members"),
        });
    }
    if parts.is_empty() {
        "Group".to_owned()
    } else {
        parts.join(" · ")
    }
}

pub fn close_topmost_overlay(s: &mut AppUiState) -> bool {
    if s.communities.comments_dialog.is_some() {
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
    comments_dialog_overlay(s, t, layer);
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

fn create_community_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.communities.create_community_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    let name_input = TextInput::new(&dialog.name)
        .placeholder("Community name")
        .label("Community name")
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.communities.create_community_dialog
                .as_mut()
                .map(|dialog| &mut dialog.name)
        })
        .on_submit(|s: &mut AppUiState, _tx| s.submit_create_community())
        .build(k)
        .key("create-community-name");
    let description_input = TextArea::new(&dialog.description)
        .placeholder("Add a description (optional)")
        .label("Description")
        .width(None)
        .auto_grow(2, 4)
        .on_edit_opt(|s: &mut AppUiState| {
            s.communities.create_community_dialog
                .as_mut()
                .map(|dialog| &mut dialog.description)
        })
        .build(k)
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
        .child(
            field(t, "Description", description_input)
                .key("create-community-description-field"),
        )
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
                .build(k)
                .key("create-community-cancel"),
        )
        .child(
            Button::new("Create community")
                .variant(ButtonVariant::Submit)
                .disabled(!can_create)
                .on_press(|s: &mut AppUiState| s.submit_create_community())
                .build(k)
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

fn deactivate_community_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(community) = s.communities.confirm_deactivate_community.as_ref() else {
        return;
    };
    let k = &t.kit;
    let name = s.communities.items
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
                .build(k)
                .key("deactivate-community-cancel"),
        )
        .child(
            Button::new("Deactivate")
                .variant(ButtonVariant::Danger)
                .on_press(|s: &mut AppUiState| s.confirm_deactivate_community())
                .build(k)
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

fn create_subgroup_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.communities.create_subgroup_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    let name_input = TextInput::new(&dialog.name)
        .placeholder("Group name")
        .label("Group name")
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.communities.create_subgroup_dialog
                .as_mut()
                .map(|dialog| &mut dialog.name)
        })
        .on_submit(|s: &mut AppUiState, _tx| s.submit_create_subgroup())
        .build(k)
        .key("create-subgroup-name");
    let query_input = TextInput::new(&dialog.query)
        .placeholder("Search contacts")
        .label("Search contacts")
        .clear_button()
        .plain()
        .text_style(typo::BODY)
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.communities.create_subgroup_dialog
                .as_mut()
                .map(|dialog| &mut dialog.query)
        })
        .build(k)
        .key("create-subgroup-search");
    let contacts = filtered_contacts(&s.contacts.contact_directory, &dialog.query.text);
    let mut list = col()
        .key("create-subgroup-contact-list")
        .w_full()
        .max_h(190.0)
        .gap(2.0)
        .scroll(ScrollSpec::default());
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
            .border(1.5, if selected { t.accent } else { t.text.alpha(0.28) })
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
    let can_create = !dialog.name.text.trim().is_empty();
    let footer = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut AppUiState| s.close_create_subgroup())
                .build(k)
                .key("create-subgroup-cancel"),
        )
        .child(
            Button::new("Create group")
                .variant(ButtonVariant::Submit)
                .disabled(!can_create)
                .on_press(|s: &mut AppUiState| s.submit_create_subgroup())
                .build(k)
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

fn link_subgroup_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.communities.link_subgroup_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    let candidates = link_candidates(s, &dialog.community);
    let mut list = col()
        .key("link-subgroup-list")
        .w_full()
        .max_h(260.0)
        .gap(2.0)
        .scroll(ScrollSpec::default());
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
                        .build(k)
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
        .child(list.scroll_bar(k));
    let footer = row()
        .w_full()
        .justify_end()
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut AppUiState| s.close_link_subgroup())
                .build(k)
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

fn comments_dialog_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.communities.comments_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    let parent_preview = if dialog.parent_preview.trim().is_empty() {
        "Announcement".to_owned()
    } else {
        dialog.parent_preview.clone()
    };
    let parent_card = col()
        .key("comments-parent")
        .w_full()
        .gap(4.0)
        .px(12.0)
        .py(10.0)
        .radius(10.0)
        .fill(t.header)
        .border(1.0, t.separator)
        .child(
            text("Announcement")
                .font(typo::SECTION)
                .color(t.text_secondary),
        )
        .child(
            text(parent_preview)
                .font(typo::UI)
                .color(t.text)
                .wrap()
                .w_full(),
        );
    let mut list = col()
        .key("comments-list")
        .w_full()
        .h(260.0)
        .gap(10.0)
        .py(4.0)
        .scroll(ScrollSpec::default());
    if dialog.is_loading() && dialog.comments.is_empty() {
        list = list.child(
            row()
                .key("comments-loading")
                .w_full()
                .py(24.0)
                .center()
                .child(Spinner::new().build(k)),
        );
    } else if dialog.comments.is_empty() {
        list = list.child(
            col()
                .key("comments-empty")
                .w_full()
                .py(28.0)
                .center()
                .child(
                    text("No comments yet")
                        .font(typo::UI)
                        .color(t.text_secondary),
                ),
        );
    } else {
        for comment in &dialog.comments {
            list = list.child(comment_row(s, t, comment));
        }
    }
    let input = TextInput::new(&dialog.input)
        .placeholder("Add a comment…")
        .label("Add a comment")
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.communities.comments_dialog.as_mut().map(|dialog| &mut dialog.input)
        })
        .on_submit(|s: &mut AppUiState, _tx| s.submit_comment_dialog())
        .build(k)
        .key("comment-input");
    let can_send = !dialog.input.text.trim().is_empty();
    let reply = row()
        .key("comments-reply")
        .w_full()
        .gap(8.0)
        .center_y()
        .child(el().grow(1.0).shrink().min_w(0.0).child(input))
        .child(
            Button::new("Send")
                .variant(ButtonVariant::Submit)
                .disabled(!can_send)
                .on_press(|s: &mut AppUiState| s.submit_comment_dialog())
                .build(k)
                .key("comment-send"),
        );
    let body = col()
        .w_full()
        .gap(10.0)
        .child(parent_card)
        .child(el().w_full().h(1.0).fill(t.separator))
        .child(list.scroll_bar(k))
        .child(reply);
    let footer = row()
        .w_full()
        .justify_end()
        .child(
            Button::new("Close")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut AppUiState| s.close_comments_dialog())
                .build(k)
                .key("comments-close"),
        );
    Dialog::new("comments", "Comments")
        .open(true)
        .width(460.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(|s: &mut AppUiState| s.close_comments_dialog())
        .build(k, layer);
}

fn comment_row(s: &AppUiState, t: &WhatsAppTheme, comment: &crate::domain::CommentItem) -> El {
    let name = if comment.outgoing {
        "You".to_owned()
    } else {
        comment.sender_name.clone()
    };
    row()
        .key(format!("comment-{}", comment.id))
        .w_full()
        .gap(8.0)
        .items_start()
        .child(photo_avatar(
            s,
            t,
            comment.sender_id.as_str(),
            &initials_of(&name),
            None,
            28.0,
            1.0,
        ))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(
                    row()
                        .w_full()
                        .gap(6.0)
                        .center_y()
                        .child(
                            text(name)
                                .font(typo::CAPTION_STRONG)
                                .color(t.text)
                                .truncate(),
                        )
                        .child(
                            text(format_time(comment.timestamp))
                                .font(typo::META)
                                .color(t.text_secondary),
                        ),
                )
                .child(
                    text(comment.text.clone())
                        .font(typo::BODY)
                        .color(t.text)
                        .wrap()
                        .w_full(),
                ),
        )
}
