use super::*;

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

pub(super) fn panel(t: &WhatsAppTheme, key: &str) -> El {
    col()
        .key(key)
        .w_full()
        .px(20.0)
        .py(14.0)
        .gap(8.0)
        .fill(t.sidebar)
}

pub(super) fn contact_checklist_row(
    s: &AppUiState,
    t: &WhatsAppTheme,
    key: String,
    contact: &ContactInfo,
    selected: bool,
    on_toggle: impl Fn(&mut AppUiState) + 'static,
) -> El {
    let name = phone_display(&contact.display_name());
    let initials = initials_of(&name);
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
    row()
        .key(key)
        .role("checkbox")
        .label(name.clone())
        .checked(selected)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .h(48.0)
        .px(8.0)
        .gap(10.0)
        .center_y()
        .radius(8.0)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .on_press(on_toggle)
        .child(mark)
        .child(photo_avatar(
            s,
            t,
            contact.id.as_str(),
            &initials,
            contact.avatar_path.as_deref(),
            34.0,
            2.0,
        ))
        .child(
            text(name)
                .font(typo::BODY)
                .color(t.text)
                .truncate()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        )
}

pub(super) fn checklist_list(
    s: &AppUiState,
    t: &WhatsAppTheme,
    contacts: Vec<&ContactInfo>,
    selected: &HashSet<UserId>,
    key_prefix: &str,
    target: SelectionTarget,
) -> El {
    let k = &t.kit;
    let mut list = col().w_full().gap(2.0).pb(4.0);
    if contacts.is_empty() {
        list = list.child(
            el().w_full().py(28.0).center().child(
                text("No contacts found")
                    .font(typo::UI)
                    .color(t.text_secondary),
            ),
        );
    } else {
        for contact in contacts {
            let id = contact.id.clone();
            let is_selected = selected.contains(&id);
            list = list.child(contact_checklist_row(
                s,
                t,
                format!("{key_prefix}-{}", contact.id),
                contact,
                is_selected,
                move |s| toggle_selection_for(s, target, &id),
            ));
        }
    }
    col()
        .w_full()
        .h(200.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default()).on_scroll_offset(|_| crate::ui::widgets::note_scroll_activity())
        .child(list)
        .scroll_bar(k)
}

pub(super) fn selected_chips(
    s: &AppUiState,
    t: &WhatsAppTheme,
    selected: &HashSet<UserId>,
    key_prefix: &str,
    target: SelectionTarget,
) -> Option<El> {
    if selected.is_empty() {
        return None;
    }
    let mut ids: Vec<&UserId> = selected.iter().collect();
    ids.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    let mut chips = row()
        .key(format!("{key_prefix}-chips"))
        .w_full()
        .gap(6.0)
        .flex_wrap();
    for id in ids {
        let name = user_display_name(s, id, None);
        let user = id.to_owned();
        chips = chips.child(
            row()
                .key(format!("{key_prefix}-chip-{}", id))
                .role("button")
                .label(format!("Remove {name}"))
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .h(26.0)
                .px(8.0)
                .gap(6.0)
                .center_y()
                .radius(13.0)
                .fill(t.accent.alpha(0.14))
                .hover(t.tok.hover)
                .press(t.tok.press)
                .on_press(move |s: &mut AppUiState| toggle_selection_for(s, target, &user))
                .child(
                    text(name)
                        .font(typo::CAPTION_STRONG)
                        .color(t.accent_ink)
                        .truncate(),
                )
                .child(icon(&glyphs::CLOSE, 12.0).color(t.accent)),
        );
    }
    Some(chips)
}

pub(super) fn menu_action_row(
    t: &WhatsAppTheme,
    key: &str,
    label: &str,
    danger: bool,
    on_press: impl Fn(&mut AppUiState) + 'static,
) -> El {
    let ink = if danger { t.danger } else { t.text };
    row()
        .key(key)
        .role("button")
        .label(label.to_owned())
        .focusable(true)
        .press_on_return()
        .press_on_down()
        .cursor(Cursor::Pointer)
        .w_full()
        .py(8.0)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .radius(8.0)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .on_press(on_press)
        .child(
            text(label.to_owned())
                .font(typo::BODY)
                .color(ink)
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        )
}
