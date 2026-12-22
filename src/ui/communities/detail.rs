use super::*;

pub fn community_detail_view(s: &AppUiState, t: &WhatsAppTheme, cx: &mut Cx<AppUiState>) -> El {
    let scale = cx.env().scale;
    let Some(selected) = s.communities.selected_community.as_ref() else {
        return community_empty_state(
            t,
            "community-empty",
            "Select a community or create a new one",
            "Communities gather your announcement channel and related groups in one place.",
        );
    };
    let Some(community) = s
        .communities
        .items
        .iter()
        .find(|summary| &summary.id == selected)
    else {
        return community_empty_state(
            t,
            "community-empty",
            "Select a community or create a new one",
            "Communities gather your announcement channel and related groups in one place.",
        );
    };
    let subgroups = community_subgroups(s, community);
    let member_groups: Vec<&CommunitySubgroup> = subgroups
        .iter()
        .filter(|subgroup| subgroup.is_member)
        .collect();
    let join_groups: Vec<&CommunitySubgroup> = subgroups
        .iter()
        .filter(|subgroup| !subgroup.is_member)
        .collect();

    let mut header = row()
        .key("community-detail-header")
        .w_full()
        .gap(16.0)
        .center_y()
        .flex_wrap()
        .child(
            row()
                .grow(1.0)
                .shrink()
                .min_w(260.0)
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
                                        .child(text("Admin").font(typo::BADGE).color(t.accent_ink))
                                } else {
                                    el()
                                }),
                        )
                        .child(
                            if let Some(description) = community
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
                                text("Community").font(typo::UI).color(t.text_secondary)
                            },
                        ),
                ),
        );
    let members_id = community.id.clone();
    header = header.child(
        Button::new("View members")
            .variant(ButtonVariant::Outline)
            .on_press(move |s: &mut AppUiState| {
                s.open_community_members(members_id.clone());
            })
            .build(&t.kit)
            .key("community-members"),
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
        .scroll(ScrollSpec::default()).on_scroll_offset(|_| crate::ui::widgets::note_scroll_activity())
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

pub(super) fn community_empty_state(t: &WhatsAppTheme, key: &str, title: &str, detail: &str) -> El {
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

pub(super) fn announcements_card(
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
                        .child(icon(&MEGAPHONE_ICON, 20.0).color(t.accent_ink)),
                )
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .gap(1.0)
                        .child(text(title).font(typo::UI_STRONG).color(t.text).truncate())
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

pub(super) fn subgroup_section(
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
        card = card.child(text(empty).font(typo::UI).color(t.text_secondary));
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

pub(super) fn subgroup_meta(subgroup: &CommunitySubgroup) -> String {
    let mut parts = Vec::new();
    if subgroup.is_announcement {
        parts.push("Announcements".to_owned());
    } else if subgroup.is_general {
        parts.push("General".to_owned());
    }
    if subgroup.is_hidden {
        parts.push("Hidden".to_owned());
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
