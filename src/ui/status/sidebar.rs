use super::*;
use super::archive::archived_section;

#[allow(clippy::too_many_arguments)]
pub(super) fn status_ring_avatar(
    s: &AppUiState,
    t: &WhatsAppTheme,
    author: &str,
    name: &str,
    avatar_path: Option<&Path>,
    unviewed: bool,
    muted: bool,
    scale: f32,
) -> El {
    let avatar = photo_avatar(s, t, author, &initials_of(name), avatar_path, 40.0, scale);
    let ring = if unviewed && !muted {
        t.accent
    } else if muted {
        t.text_secondary.alpha(0.28)
    } else {
        t.text_secondary.alpha(0.45)
    };
    let ring_el = el()
        .size(54.0, 54.0)
        .radius(27.0)
        .center()
        .border(2.5, ring);
    let ring_el = if unviewed && !muted {
        ring_el.border_dash(4.4, 2.4)
    } else {
        ring_el
    };
    ring_el.child(
        el().size(46.0, 46.0)
            .radius(23.0)
            .center()
            .fill(t.sidebar)
            .child(avatar),
    )
}

pub(super) fn own_identity(s: &AppUiState) -> (String, String, Option<std::path::PathBuf>) {
    let id = s
        .session
        .own_user_id
        .as_ref()
        .map(|user| user.0.clone())
        .unwrap_or_else(|| "own-status".to_owned());
    let name = s
        .profile
        .own_profile
        .as_ref()
        .map(|profile| profile.push_name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .or_else(|| {
            s.session
                .own_user_id
                .as_ref()
                .and_then(|user| s.contacts.items.get(user))
                .map(|contact| contact.display_name())
        })
        .unwrap_or_else(|| "You".to_owned());
    let avatar = s
        .profile
        .own_profile
        .as_ref()
        .and_then(|profile| profile.avatar_path.clone())
        .or_else(|| {
            s.session
                .own_user_id
                .as_ref()
                .and_then(|user| s.contacts.items.get(user))
                .and_then(|contact| contact.avatar_path.clone())
        });
    (id, name, avatar)
}

pub(super) fn own_status_row(
    s: &AppUiState,
    t: &WhatsAppTheme,
    own: Option<&StatusAuthorGroup>,
    scale: f32,
    now: i64,
) -> El {
    let (id, fallback_name, fallback_avatar) = own_identity(s);
    let name = own
        .map(|group| group.author_name.clone())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or(fallback_name);
    let avatar = own
        .and_then(|group| group.avatar_path.clone())
        .or(fallback_avatar);
    let detail = match own {
        Some(group) => format!(
            "{} · {}",
            updates_label(group.items.len()),
            relative_time(group.latest_timestamp, now)
        ),
        None => "Tap to add a status update".to_owned(),
    };
    let row_el = row()
        .key("status-own")
        .w_full()
        .px(10.0)
        .py(7.0)
        .gap(12.0)
        .center_y()
        .radius(12.0)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .role("button")
        .label(format!("My status. {detail}"))
        .focusable(true)
        .press_on_return()
        .press_on_down()
        .cursor(Cursor::Pointer)
        .on_press(open_own_status)
        .child(status_ring_avatar(
            s,
            t,
            &id,
            &name,
            avatar.as_deref(),
            own.is_some(),
            false,
            scale,
        ))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text("My status")
                        .font(typo::ROW_TITLE)
                        .color(t.text)
                        .truncate(),
                )
                .child(
                    text(detail)
                        .font(typo::CAPTION)
                        .color(t.text_secondary)
                        .truncate(),
                ),
        );
    if own.is_some() {
        row_el
            .child(
                Button::new("Viewers")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut AppUiState| open_own_status_viewers(s))
                    .build(&t.kit)
                    .key("status-own-viewers"),
            )
            .child(
            el().size(34.0, 34.0)
                .radius(17.0)
                .center()
                .fill(t.accent)
                .role("button")
                .label("Add to my status")
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .on_press(|s: &mut AppUiState| open_post_status(s))
                .child(icon(&ADD_ICON, 18.0).color(t.on_accent)),
        )
    } else {
        row_el
    }
}

pub(super) fn section_header(label: &str, key: &str, t: &WhatsAppTheme) -> El {
    el().key(key).w_full().px(12.0).pt(10.0).pb(4.0).child(
        text(label.to_owned())
            .font(typo::SECTION)
            .color(t.text_secondary),
    )
}

pub(super) fn author_row(
    s: &AppUiState,
    t: &WhatsAppTheme,
    group: &StatusAuthorGroup,
    scale: f32,
    now: i64,
    muted_section: bool,
) -> El {
    let unviewed = group.unviewed_count > 0 && !group.muted;
    let detail = if muted_section {
        format!("Muted · {}", updates_label(group.items.len()))
    } else {
        format!(
            "{} · {}",
            updates_label(group.items.len()),
            relative_time(group.latest_timestamp, now)
        )
    };
    let author = group.author.clone();
    let mut main = row()
        .key(format!("status-row-{}", group.author))
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .px(10.0)
        .py(7.0)
        .gap(12.0)
        .center_y()
        .radius(12.0)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .role("button")
        .label(format!("{} status, {detail}", group.author_name))
        .focusable(true)
        .press_on_return()
        .press_on_down()
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut AppUiState| open_status_viewer(s, author.clone()))
        .child(status_ring_avatar(
            s,
            t,
            group.author.as_str(),
            &group.author_name,
            group.avatar_path.as_deref(),
            unviewed,
            group.muted,
            scale,
        ))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(group.author_name.clone())
                        .font(if unviewed {
                            typo::ROW_TITLE_UNREAD
                        } else {
                            typo::ROW_TITLE
                        })
                        .color(t.text)
                        .truncate(),
                )
                .child(
                    text(detail)
                        .font(typo::CAPTION)
                        .color(if unviewed { t.accent } else { t.text_secondary })
                        .truncate(),
                ),
        );
    if unviewed {
        main = main.child(
            el().h(20.0)
                .min_w(20.0)
                .px(6.0)
                .radius(10.0)
                .center()
                .fill(t.accent)
                .child(
                    text(group.unviewed_count.to_string())
                        .font(typo::META_STRONG)
                        .color(t.on_accent),
                ),
        );
    }
    if muted_section {
        let unmute_user = group.author.clone();
        row()
            .key(format!("status-muted-row-{}", group.author))
            .w_full()
            .gap(4.0)
            .center_y()
            .child(el().grow(1.0).shrink().min_w(0.0).child(main))
            .child(
                Button::new("Unmute")
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |s: &mut AppUiState| {
                        s.dispatch(UiCommand::SetStatusMuted {
                            user: unmute_user.clone(),
                            muted: false,
                        });
                    })
                    .build(&t.kit)
                    .key(format!("status-unmute-{}", group.author)),
            )
    } else {
        main
    }
}

pub fn status_sidebar_view(s: &AppUiState, t: &WhatsAppTheme, cx: &mut Cx<AppUiState>) -> El {
    let scale = cx.env().scale;
    let now = now_ts();
    let k = &t.kit;
    let new_button = Button::new("+ New status")
        .variant(ButtonVariant::Ghost)
        .on_press(|s: &mut AppUiState| open_post_status(s))
        .build(k)
        .key("status-new");
    let refresh = IconButton::new(&REFRESH_ICON)
        .variant(IconButtonVariant::GhostMuted)
        .label("Refresh statuses")
        .help("Refresh statuses")
        .on_press(|s: &mut AppUiState| s.dispatch(UiCommand::LoadStatuses))
        .build(k)
        .key("status-refresh");
    let header = row()
        .key("status-header")
        .w_full()
        .h(56.0)
        .pl(16.0)
        .pr(8.0)
        .gap(4.0)
        .center_y()
        .child(text("Status").font(typo::TITLE).color(t.text))
        .child(el().grow(1.0))
        .child(new_button)
        .child(refresh);

    let mut list = col().key("status-list").w_full().gap(1.0).py(4.0);
    let own = s.status.statuses.iter().find(|group| group.is_own);
    list = list.child(own_status_row(s, t, own, scale, now));

    let recent: Vec<&StatusAuthorGroup> = s
        .status
        .statuses
        .iter()
        .filter(|group| !group.is_own && !group.muted && group.unviewed_count > 0)
        .collect();
    if !recent.is_empty() {
        list = list.child(section_header("Recent", "status-section-recent", t));
        for group in recent {
            list = list.child(author_row(s, t, group, scale, now, false));
        }
    }
    let viewed: Vec<&StatusAuthorGroup> = s
        .status
        .statuses
        .iter()
        .filter(|group| !group.is_own && !group.muted && group.unviewed_count == 0)
        .collect();
    if !viewed.is_empty() {
        list = list.child(section_header("Viewed", "status-section-viewed", t));
        for group in viewed {
            list = list.child(author_row(s, t, group, scale, now, false));
        }
    }
    let muted: Vec<&StatusAuthorGroup> = s
        .status
        .statuses
        .iter()
        .filter(|group| !group.is_own && group.muted)
        .collect();
    if !muted.is_empty() {
        let mut toggle = row()
            .key("status-muted-toggle")
            .w_full()
            .px(12.0)
            .pt(10.0)
            .pb(4.0)
            .gap(6.0)
            .center_y()
            .role("button")
            .label("Muted statuses")
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .hover(t.tok.hover)
            .press(t.tok.press)
            .on_press(|s: &mut AppUiState| {
                let _ = s.status.muted_expanded.step(DisclosureEvent::Toggle);
            })
            .child(
                icon(
                    if s.status.muted_expanded.is_expanded() {
                        &glyphs::CHEVRON_DOWN
                    } else {
                        &glyphs::CHEVRON_RIGHT
                    },
                    12.0,
                )
                .color(t.text_secondary),
            )
            .child(text("Muted").font(typo::SECTION).color(t.text_secondary))
            .child(
                text(muted.len().to_string())
                    .font(typo::META)
                    .color(t.text_secondary),
            );
        if s.status.muted_expanded.is_expanded() {
            for group in muted {
                list = list.child(author_row(s, t, group, scale, now, true));
            }
        } else {
            toggle = toggle.child(el().grow(1.0));
        }
        list = list.child(toggle);
    }
    if let Some(archived) = archived_section(s, t, now) {
        list = list.child(archived);
    }
    if !s.status.load.is_loaded() && s.status.statuses.is_empty() {
        list = list.child(
            col()
                .key("status-loading")
                .w_full()
                .py(36.0)
                .gap(6.0)
                .center()
                .child(Spinner::new().size(20.0).build(k))
                .child(
                    text("Loading statuses…")
                        .font(typo::UI)
                        .color(t.text_secondary),
                ),
        );
    } else if s.status.statuses.is_empty() && s.status.archived.is_empty() {
        list = list.child(
            col()
                .key("status-sidebar-empty")
                .w_full()
                .px(16.0)
                .py(30.0)
                .gap(6.0)
                .center()
                .child(
                    text("No status updates")
                        .font(typo::UI_STRONG)
                        .color(t.text),
                )
                .child(
                    text("Status updates from your contacts appear here for 24 hours.")
                        .font(typo::CAPTION)
                        .color(t.text_secondary)
                        .align(rune::Align::Center)
                        .wrap(),
                ),
        );
    }

    col()
        .key("status-sidebar")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(t.sidebar)
        .child(header)
        .child(el().w_full().h(1.0).fill(t.separator))
        .child(
            col()
                .key("status-list-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default()).on_scroll_offset(|_| crate::ui::widgets::note_scroll_activity())
                .child(list)
                .scroll_bar(k),
        )
}
