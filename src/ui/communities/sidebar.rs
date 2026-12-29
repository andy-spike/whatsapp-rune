use super::*;

pub fn communities_sidebar_view(s: &AppUiState, t: &WhatsAppTheme, cx: &mut Cx<AppUiState>) -> El {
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
        .scroll(ScrollSpec::default()).on_scroll_offset(|_| crate::ui::widgets::note_scroll_activity());
    let visible: Vec<&CommunitySummary> = s
        .communities
        .items
        .iter()
        .filter(|community| !s.is_community_locked_hidden(community))
        .collect();
    if visible.is_empty() {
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
        for community in visible {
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

pub(super) fn community_row(
    s: &AppUiState,
    t: &WhatsAppTheme,
    community: &CommunitySummary,
    scale: f32,
) -> El {
    let selected = s.communities.selected_community.is_selected(&community.id);
    let subgroup_count = community
        .subgroups
        .iter()
        .filter(|subgroup| !s.is_chat_locked_hidden(&subgroup.id))
        .count();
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
                .child(text("Admin").font(typo::BADGE).color(t.accent_ink))
        } else {
            el()
        })
}
