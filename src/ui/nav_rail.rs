use std::hash::{Hash, Hasher};

use rune::{Color, Cursor, Cx, El, Icon, Side, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, glyphs};

use crate::domain::{ChatFilter, ContactInfo};
use crate::theme::WhatsAppTheme;
use crate::ui::state::{AppUiState, NavSection};
use crate::ui::typo;
use crate::ui::widgets::{initials_of, photo_avatar};

pub const NAV_RAIL_WIDTH: f32 = 52.0;

static CHATS_ICON: Icon = Icon {
    name: "wa-nav-chats",
    view: 24.0,
    body: r#"<path d="M5.5 4.5h13A2.5 2.5 0 0 1 21 7v8a2.5 2.5 0 0 1-2.5 2.5H10l-4.5 3.2v-3.2H5.5A2.5 2.5 0 0 1 3 15V7a2.5 2.5 0 0 1 2.5-2.5Z" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/>"#,
};

static CALLS_ICON: Icon = Icon {
    name: "wa-nav-calls",
    view: 24.0,
    body: r#"<path d="M6.6 3.6 9.4 3c.5-.1 1 .2 1.2.7l1.3 3.3c.2.5.1 1-.3 1.3L9.9 9.5a14.2 14.2 0 0 0 4.6 4.6l1.2-1.7c.3-.4.8-.5 1.3-.3l3.3 1.3c.5.2.8.7.7 1.2l-.6 2.8c-.1.6-.7 1-1.3 1C11 18.9 5.1 13 3.6 4.9c-.1-.6.3-1.2.9-1.3Z" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round"/>"#,
};

static STATUS_ICON: Icon = Icon {
    name: "wa-nav-status",
    view: 24.0,
    body: r#"<circle cx="12" cy="12" r="8.5" fill="none" stroke="currentColor" stroke-width="1.8" stroke-dasharray="4.4 2.6"/><circle cx="12" cy="12" r="3" fill="none" stroke="currentColor" stroke-width="1.8"/>"#,
};

static CHANNELS_ICON: Icon = Icon {
    name: "wa-nav-channels",
    view: 24.0,
    body: r#"<path d="M4 10.2v3.6c0 .6.4 1 1 1h2.2l2.8 3.6c.4.5 1.2.2 1.2-.4v-3.2l8.2 3.4c.6.3 1.6-.2 1.6-.9V6.7c0-.7-1-1.2-1.6-.9L10.2 9.2H5c-.6 0-1 .4-1 1Z" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/>"#,
};

static COMMUNITIES_ICON: Icon = Icon {
    name: "wa-nav-communities",
    view: 24.0,
    body: r#"<circle cx="9" cy="8" r="3" fill="none" stroke="currentColor" stroke-width="1.8"/><path d="M3.5 19c0-3 2.5-5.2 5.5-5.2s5.5 2.2 5.5 5.2" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/><circle cx="17" cy="9" r="2.3" fill="none" stroke="currentColor" stroke-width="1.7"/><path d="M16 14.2c2.4.4 4.2 2.1 4.2 4.4" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/>"#,
};

static ARCHIVED_ICON: Icon = Icon {
    name: "wa-nav-archived",
    view: 24.0,
    body: r#"<path d="M4 8h16v10.5a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 4 18.5V8Z" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/><path d="M3.5 4h17v4h-17z" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/><path d="M9.5 12h5" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/>"#,
};

static MEDIA_ICON: Icon = Icon {
    name: "wa-nav-media",
    view: 24.0,
    body: r#"<rect x="3.5" y="5" width="17" height="14" rx="2" fill="none" stroke="currentColor" stroke-width="1.7"/><circle cx="8.5" cy="10" r="1.5" fill="currentColor"/><path d="M4 17l4.5-4.5 3.5 3.5 3-2.7L20 17" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/>"#,
};

fn section_key(section: NavSection) -> &'static str {
    match section {
        NavSection::Chats => "chats",
        NavSection::Calls => "calls",
        NavSection::Status => "status",
        NavSection::Channels => "channels",
        NavSection::Communities => "communities",
        NavSection::Media => "media",
    }
}

fn section_icon(section: NavSection) -> &'static Icon {
    match section {
        NavSection::Chats => &CHATS_ICON,
        NavSection::Calls => &CALLS_ICON,
        NavSection::Status => &STATUS_ICON,
        NavSection::Channels => &CHANNELS_ICON,
        NavSection::Communities => &COMMUNITIES_ICON,
        NavSection::Media => &MEDIA_ICON,
    }
}

fn own_name(s: &AppUiState) -> String {
    s.profile
        .own_profile
        .as_ref()
        .map(|profile| profile.push_name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .or_else(|| {
            s.session
                .own_user_id
                .as_ref()
                .and_then(|id| s.contacts.items.get(id))
                .map(ContactInfo::display_name)
                .filter(|name| !name.trim().is_empty())
        })
        .unwrap_or_else(|| "You".to_owned())
}

#[allow(clippy::too_many_arguments)]
fn rail_button(
    t: &WhatsAppTheme,
    key: &str,
    glyph: &'static Icon,
    label: &str,
    selected: bool,
    badge: Option<u32>,
    dot: Option<(&'static str, &'static str)>,
    on_press: impl Fn(&mut AppUiState) + 'static,
) -> El {
    let a11y = match badge {
        Some(count) => format!("{label} {count} unread"),
        None if dot.is_some() => format!("{label}{}", dot.map_or("", |dot| dot.1)),
        None => label.to_owned(),
    };
    let mut button = el()
        .key(key)
        .size(40.0, 40.0)
        .radius(10.0)
        .center()
        .fill(if selected {
            t.row_selected
        } else {
            Color::default()
        })
        .role("button")
        .label(a11y)
        .help(label.to_owned())
        .help_side(Side::Right)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .press_on_down()
        .on_press(on_press)
        .child(icon(glyph, 22.0).color(if selected { t.accent } else { t.text_secondary }));
    if let Some(count) = badge {
        button = button.child(
            el().absolute(21.0, 2.0)
                .h(15.0)
                .min_w(15.0)
                .px(4.0)
                .center()
                .radius(7.5)
                .fill(t.accent)
                .child(
                    text(if count > 99 {
                        "99+".to_owned()
                    } else {
                        count.to_string()
                    })
                    .font(typo::BADGE)
                    .color(t.on_accent),
                ),
        );
    } else if let Some((dot_key, _)) = dot {
        button = button.child(
            el().key(dot_key)
                .absolute(21.0, 6.0)
                .size(8.0, 8.0)
                .radius(4.0)
                .fill(t.accent)
                .border(1.5, t.sidebar),
        );
    }
    button
}

pub fn nav_rail_view(s: &AppUiState, t: &WhatsAppTheme, cx: &mut Cx<AppUiState>) -> El {
    let scale = cx.env().scale;
    let name = own_name(s);
    let avatar_path = s
        .profile
        .own_profile
        .as_ref()
        .and_then(|profile| profile.avatar_path.clone())
        .or_else(|| {
            s.session
                .own_user_id
                .as_ref()
                .and_then(|id| s.contacts.items.get(id))
                .and_then(|contact| contact.avatar_path.clone())
        });
    let avatar_id = s
        .session
        .own_user_id
        .as_ref()
        .map_or("own-profile", |id| id.as_str());
    let total_unread = s.total_unread();
    let version = {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        section_key(s.chat_list.nav_section).hash(&mut h);
        (s.chat_list.filter == ChatFilter::Archived).hash(&mut h);
        total_unread.hash(&mut h);
        s.calls.missed.is_unseen().hash(&mut h);
        (s.status_unviewed_count() > 0).hash(&mut h);
        s.starred.is_all().hash(&mut h);
        s.settings_ui.is_open().hash(&mut h);
        s.profile.panel.is_open().hash(&mut h);
        name.hash(&mut h);
        avatar_id.hash(&mut h);
        avatar_path.hash(&mut h);
        t.dark.hash(&mut h);
        t.increase_contrast.hash(&mut h);
        scale.to_bits().hash(&mut h);
        s.runtime.image_cache.is_some().hash(&mut h);
        h.finish()
    };

    rune::memo("nav-rail", version, move || {
        let initials = initials_of(&name);
        let avatar = photo_avatar(
            s,
            t,
            avatar_id,
            &initials,
            avatar_path.as_deref(),
            34.0,
            scale,
        );

        let top = col()
            .w_full()
            .items_center()
            .gap(6.0)
            .child(rail_button(
                t,
                "nav-chats",
                &CHATS_ICON,
                "Chats",
                s.chat_list.nav_section == NavSection::Chats
                    && s.chat_list.filter != ChatFilter::Archived,
                Some(total_unread).filter(|count| *count > 0),
                None,
                |s| s.go_to_chats(),
            ))
            .child(rail_button(
                t,
                "nav-media",
                &MEDIA_ICON,
                "Media",
                s.chat_list.nav_section == NavSection::Media,
                None,
                None,
                |s| s.open_global_media(),
            ))
            .child(rail_button(
                t,
                "nav-calls",
                &CALLS_ICON,
                "Calls",
                s.chat_list.nav_section == NavSection::Calls,
                None,
                s.calls
                    .missed
                    .is_unseen()
                    .then_some(("nav-calls-dot", ", new missed calls")),
                |s| s.nav_to(NavSection::Calls),
            ))
            .child(rail_button(
                t,
                "nav-status",
                &STATUS_ICON,
                "Status",
                s.chat_list.nav_section == NavSection::Status,
                None,
                (s.status_unviewed_count() > 0)
                    .then_some(("nav-status-dot", ", unviewed status updates")),
                |s| s.nav_to(NavSection::Status),
            ))
            .child(rail_button(
                t,
                "nav-channels",
                &CHANNELS_ICON,
                "Channels",
                s.chat_list.nav_section == NavSection::Channels,
                None,
                None,
                |s| s.nav_to(NavSection::Channels),
            ))
            .child(rail_button(
                t,
                "nav-communities",
                &COMMUNITIES_ICON,
                "Communities",
                s.chat_list.nav_section == NavSection::Communities,
                None,
                None,
                |s| s.nav_to(NavSection::Communities),
            ));

        let profile_button = el()
            .key("nav-profile")
            .size(40.0, 40.0)
            .radius(20.0)
            .center()
            .fill(if s.profile.panel.is_open() {
                t.row_selected
            } else {
                Color::default()
            })
            .role("button")
            .label("Your profile")
            .help("Profile")
            .help_side(Side::Right)
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .hover(t.tok.hover)
            .press(t.tok.press)
            .press_on_down()
            .on_press(|s: &mut AppUiState| s.open_own_profile())
            .child(avatar);

        let bottom = col()
            .w_full()
            .items_center()
            .gap(6.0)
            .child(rail_button(
                t,
                "nav-starred",
                &glyphs::STAR,
                "Starred messages",
                s.starred.is_all(),
                None,
                None,
                |s: &mut AppUiState| {
                    if s.starred.is_all() {
                        crate::ui::starred::close_starred(s);
                    } else {
                        s.open_starred(None);
                    }
                },
            ))
            .child(rail_button(
                t,
                "nav-archived",
                &ARCHIVED_ICON,
                "Archived chats",
                s.chat_list.filter == ChatFilter::Archived,
                None,
                None,
                |s| s.toggle_archived_chats(),
            ))
            .child(rail_button(
                t,
                "nav-settings",
                &crate::ui::sidebar::GEAR,
                "Settings",
                s.settings_ui.is_open(),
                None,
                None,
                |s| {
                    if s.settings_ui.is_open() {
                        s.close_settings();
                    } else {
                        crate::ui::root::close_transient_popovers(s);
                        s.open_settings();
                    }
                },
            ))
            .child(profile_button);

        col()
            .key("nav-rail")
            .w(NAV_RAIL_WIDTH)
            .h_full()
            .min_h(0.0)
            .fill(t.sidebar)
            .px(6.0)
            .py(10.0)
            .items_center()
            .justify_between()
            .child(top)
            .child(bottom)
    })
}

pub fn section_view(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let section = s.chat_list.nav_section;
    let glyph = section_icon(section);
    col()
        .key("nav-section")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(t.sidebar)
        .child(
            row()
                .key("nav-section-header")
                .w_full()
                .h(56.0)
                .px(18.0)
                .center_y()
                .child(
                    text(section.label().to_owned())
                        .font(typo::TITLE)
                        .color(t.text),
                ),
        )
        .child(el().w_full().h(1.0).fill(t.separator))
        .child(
            col()
                .key(format!("nav-section-{}", section_key(section)))
                .w_full()
                .grow(1.0)
                .px(24.0)
                .gap(12.0)
                .center()
                .child(
                    el().size(56.0, 56.0)
                        .radius(28.0)
                        .center()
                        .fill(t.row_selected)
                        .child(icon(glyph, 26.0).color(t.accent)),
                )
                .child(
                    text(section.label().to_owned())
                        .font(typo::HEADING)
                        .color(t.text),
                )
                .child(
                    text(section.description().to_owned())
                        .font(typo::UI)
                        .color(t.text_secondary)
                        .align(rune::Align::Center)
                        .wrap()
                        .w_full(),
                )
                .child(
                    Button::new("Back to Chats")
                        .variant(ButtonVariant::Outline)
                        .on_press(|s: &mut AppUiState| s.go_to_chats())
                        .build(&t.kit)
                        .key("nav-section-back"),
                ),
        )
}
