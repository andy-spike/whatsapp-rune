use std::borrow::Cow;
use crate::ui::widgets::A11yActions;
use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use rune::{Cursor, El, GrowthSpec, ScrollSpec, TextEdit, col, el, icon, memo, row, text};
use rune_kit::{Dialog, ScrollBar, TextInput, glyphs};

use crate::bridge::UiCommand;
use crate::domain::{ChatId, ContactInfo};
use crate::theme::WhatsAppTheme;
use crate::ui::format::phone_display;
use crate::ui::contacts_username::username_lookup_rows;
use crate::ui::state::AppUiState;
use crate::ui::typo;
use crate::ui::widgets::{initials_of, photo_avatar};

fn digits_of(text: &str) -> String {
    text.chars().filter(char::is_ascii_digit).collect()
}

pub fn looks_like_phone(query: &str) -> Option<String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return None;
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_digit() || "+-() ".contains(c))
    {
        return None;
    }
    let digits = digits_of(trimmed);
    (digits.len() >= 7).then_some(digits)
}

fn contact_phone_digits_match(contact: &ContactInfo, digits: &str, exact: bool) -> bool {
    let matches = |candidate: String| {
        !candidate.is_empty()
            && if exact {
                candidate == digits
            } else {
                candidate.contains(digits)
            }
    };
    contact
        .phone
        .as_deref()
        .is_some_and(|phone| matches(digits_of(phone)))
        || contact
            .id
            .as_str()
            .split('@')
            .next()
            .is_some_and(|local| matches(digits_of(local)))
        || matches(digits_of(&contact.display_name()))
}

fn contact_matches_phone_digits(contact: &ContactInfo, digits: &str) -> bool {
    contact_phone_digits_match(contact, digits, false)
}

fn contact_has_exact_phone(contact: &ContactInfo, digits: &str) -> bool {
    contact_phone_digits_match(contact, digits, true)
}

fn filter_contact_indices(contacts: &[ContactInfo], query_lower: &str) -> Vec<usize> {
    let digits = digits_of(query_lower);
    let phone_query = !digits.is_empty()
        && query_lower
            .chars()
            .all(|c| c.is_ascii_digit() || "+-() ".contains(c));
    contacts
        .iter()
        .enumerate()
        .filter_map(|(index, contact)| {
            if query_lower.is_empty() {
                return Some(index);
            }
            if contact.display_name().to_lowercase().contains(query_lower) {
                return Some(index);
            }
            if contact
                .push_name
                .as_deref()
                .is_some_and(|name| name.to_lowercase().contains(query_lower))
            {
                return Some(index);
            }
            (phone_query && contact_matches_phone_digits(contact, &digits)).then_some(index)
        })
        .collect()
}

fn sort_contact_indices(contacts: &[ContactInfo], indices: &mut [usize]) {
    indices.sort_by_cached_key(|&index| {
        let contact = &contacts[index];
        let name = contact.display_name();
        (
            name.starts_with('+'),
            name.to_lowercase(),
            contact.id.clone(),
        )
    });
}

struct ContactFilterCache {
    len: usize,
    fingerprint: u64,
    query: String,
    indices: Rc<Vec<usize>>,
}

thread_local! {
    static CONTACT_FILTER_CACHE: RefCell<Option<ContactFilterCache>> = const { RefCell::new(None) };
}

fn contact_directory_fingerprint(contacts: &[ContactInfo]) -> u64 {
    let mut hasher = DefaultHasher::new();
    contacts.len().hash(&mut hasher);
    for contact in contacts {
        contact.id.as_str().hash(&mut hasher);
        contact.name.hash(&mut hasher);
        contact.push_name.hash(&mut hasher);
        contact.phone.hash(&mut hasher);
    }
    hasher.finish()
}

fn cached_filtered_contact_indices(contacts: &[ContactInfo], query: &str) -> (Rc<Vec<usize>>, u64) {
    let query_lower = query.trim().to_lowercase();
    let fingerprint = contact_directory_fingerprint(contacts);
    let cached = CONTACT_FILTER_CACHE.with(|cache| {
        let cache = cache.borrow();
        cache.as_ref().and_then(|entry| {
            (entry.len == contacts.len()
                && entry.fingerprint == fingerprint
                && entry.query == query_lower)
                .then(|| Rc::clone(&entry.indices))
        })
    });
    if let Some(indices) = cached {
        return (indices, fingerprint);
    }
    let mut indices = filter_contact_indices(contacts, &query_lower);
    sort_contact_indices(contacts, &mut indices);
    let indices = Rc::new(indices);
    CONTACT_FILTER_CACHE.with(|cache| {
        *cache.borrow_mut() = Some(ContactFilterCache {
            len: contacts.len(),
            fingerprint,
            query: query_lower,
            indices: Rc::clone(&indices),
        });
    });
    (indices, fingerprint)
}

pub fn filtered_contacts<'a>(contacts: &'a [ContactInfo], query: &str) -> Vec<&'a ContactInfo> {
    let query_lower = query.trim().to_lowercase();
    let mut indices = filter_contact_indices(contacts, &query_lower);
    sort_contact_indices(contacts, &mut indices);
    indices.into_iter().map(|index| &contacts[index]).collect()
}

pub fn open_new_chat(s: &mut AppUiState) {
    crate::ui::root::close_transient_popovers(s);
    s.open_new_chat();
}

pub fn close_new_chat(s: &mut AppUiState) {
    s.close_new_chat();
}

fn start_chat_with_phone(s: &mut AppUiState, phone: String) {
    let digits = digits_of(&phone);
    let phone = if digits.is_empty() { phone } else { digits };
    let id = ChatId::new(format!("{phone}@s.whatsapp.net"));
    s.close_new_chat();
    if let Some(existing) = s.chat_by_id(&id).map(|chat| chat.id.clone()) {
        s.select_chat(existing);
        return;
    }
    s.dispatch(UiCommand::StartChatByPhone { phone });
}

fn contact_phone(contact: &ContactInfo) -> Option<String> {
    contact
        .phone
        .clone()
        .filter(|phone| !phone.trim().is_empty())
        .or_else(|| {
            contact
                .id
                .as_str()
                .strip_suffix("@s.whatsapp.net")
                .map(str::to_owned)
        })
}

fn start_chat_with_contact(s: &mut AppUiState, contact: ContactInfo) {
    let phone = contact_phone(&contact);
    let existing = s
        .chat_by_str(contact.id.as_str())
        .map(|chat| chat.id.clone())
        .or_else(|| {
            phone.as_ref().and_then(|phone| {
                let id = format!("{phone}@s.whatsapp.net");
                s.chat_by_str(&id).map(|chat| chat.id.clone())
            })
        });
    if let Some(chat) = existing {
        s.close_new_chat();
        s.select_chat(chat);
        return;
    }
    match phone {
        Some(phone) => start_chat_with_phone(s, phone),
        None => {
            s.close_new_chat();
            s.push_toast("This contact has no phone number", true);
        }
    }
}

fn start_chat_with_self(s: &mut AppUiState) {
    let Some(own) = s.session.own_user_id.clone() else {
        return;
    };
    if let Some(chat) = s.chat_by_str(own.as_str()).map(|chat| chat.id.clone()) {
        s.close_new_chat();
        s.select_chat(chat);
        return;
    }
    let phone = own
        .as_str()
        .strip_suffix("@s.whatsapp.net")
        .map(str::to_owned)
        .or_else(|| s.contacts.items.get(&own).and_then(contact_phone));
    match phone {
        Some(phone) => start_chat_with_phone(s, phone),
        None => {
            s.close_new_chat();
            s.push_toast("Can't start a chat with this account yet", true);
        }
    }
}

fn submit_new_chat(s: &mut AppUiState) {
    let query = s.contacts.new_chat_query.text.trim().to_owned();
    if query.is_empty() {
        return;
    }
    if let Some(digits) = looks_like_phone(&query) {
        if let Some(contact) = s
            .contacts
            .contact_directory
            .iter()
            .find(|contact| contact_has_exact_phone(contact, &digits))
            .cloned()
        {
            start_chat_with_contact(s, contact);
        } else {
            start_chat_with_phone(s, digits);
        }
        return;
    }
    let matches: Vec<ContactInfo> = filtered_contacts(&s.contacts.contact_directory, &query)
        .into_iter()
        .cloned()
        .collect();
    if matches.len() == 1
        && let Some(contact) = matches.into_iter().next()
    {
        start_chat_with_contact(s, contact);
    } else if query.starts_with('@') {
        s.lookup_username(query, None);
    }
}

fn clear_new_chat_query(s: &mut AppUiState) {
    let focused = s.contacts.new_chat_query.focused;
    s.contacts.new_chat_query = TextEdit::default();
    s.contacts.new_chat_query.focused = focused;
}

fn self_entry_visible(s: &AppUiState, query: &str) -> bool {
    let Some(own) = s.session.own_user_id.as_ref() else {
        return false;
    };
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    if "message yourself".contains(&q) || "you".contains(&q) {
        return true;
    }
    if let Some(contact) = s.contacts.items.get(own)
        && contact.display_name().to_lowercase().contains(&q)
    {
        return true;
    }
    let digits: String = q.chars().filter(char::is_ascii_digit).collect();
    if digits.len() >= 3 {
        let own_digits: String = own
            .as_str()
            .split('@')
            .next()
            .unwrap_or("")
            .chars()
            .filter(char::is_ascii_digit)
            .collect();
        if own_digits.contains(&digits) {
            return true;
        }
    }
    false
}

fn section_label(label: &str, t: &WhatsAppTheme) -> El {
    el().w_full().px(10.0).pt(10.0).pb(6.0).child(
        text(label.to_owned())
            .font(typo::SECTION)
            .color(t.text_secondary),
    )
}

pub(super) fn entry_row(
    key: String,
    title: String,
    subtitle: Option<String>,
    avatar: El,
    accent: bool,
    t: &WhatsAppTheme,
    on_press: impl Fn(&mut AppUiState) + 'static,
) -> El {
    let mut copy = col().grow(1.0).shrink().min_w(0.0).gap(2.0).child(
        text(title)
            .font(typo::ROW_TITLE)
            .color(if accent { t.accent } else { t.text })
            .truncate(),
    );
    if let Some(subtitle) = subtitle.filter(|s| !s.is_empty()) {
        copy = copy.child(
            text(subtitle)
                .font(typo::UI)
                .color(t.text_secondary)
                .truncate(),
        );
    }
    row()
        .key(key)
        .role("button")
        .focusable(true)
        .press_on_return()
        .press_on_down()
        .cursor(Cursor::Pointer)
        .w_full()
        .h(56.0)
        .px(10.0)
        .gap(12.0)
        .center_y()
        .radius(10.0)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .on_press(on_press)
        .child(avatar)
        .child(copy)
}

fn self_row(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let own_id = s.session.own_user_id.clone();
    let own = own_id
        .as_ref()
        .map(|id| id.as_str().to_owned())
        .unwrap_or_default();
    let display = own_id
        .as_ref()
        .and_then(|id| s.contacts.items.get(id))
        .map(ContactInfo::display_name)
        .unwrap_or_else(|| "You".to_owned());
    let subtitle = own
        .strip_suffix("@s.whatsapp.net")
        .map(|phone| phone_display(&format!("+{phone}")));
    let avatar = photo_avatar(s, t, &own, "You", None, 38.0, 2.0);
    entry_row(
        "new-chat-self".to_owned(),
        "Message yourself".to_owned(),
        subtitle.or(Some(display)),
        avatar,
        false,
        t,
        start_chat_with_self,
    )
}

fn group_action_row(
    key: &str,
    title: &str,
    subtitle: &str,
    glyph: &'static rune::Icon,
    t: &WhatsAppTheme,
    on_press: impl Fn(&mut AppUiState) + 'static,
) -> El {
    let icon_el = el()
        .size(38.0, 38.0)
        .radius(19.0)
        .center()
        .fill(t.accent.alpha(if t.dark { 0.18 } else { 0.12 }))
        .child(icon(glyph, 18.0).color(t.accent_ink));
    entry_row(
        key.to_owned(),
        title.to_owned(),
        Some(subtitle.to_owned()),
        icon_el,
        false,
        t,
        on_press,
    )
}

fn phone_row(digits: &str, t: &WhatsAppTheme) -> El {
    let label = format!(
        "Start chat with {}",
        phone_display(&format!("+{digits}"))
    );
    let icon_el = el()
        .size(38.0, 38.0)
        .radius(19.0)
        .center()
        .fill(t.accent.alpha(if t.dark { 0.18 } else { 0.12 }))
        .child(icon(&glyphs::PLUS, 18.0).color(t.accent_ink));
    let phone = digits.to_owned();
    entry_row(
        "new-chat-phone-row".to_owned(),
        label,
        Some("Check this number on WhatsApp".to_owned()),
        icon_el,
        true,
        t,
        move |s| start_chat_with_phone(s, phone.clone()),
    )
}

fn contact_row_version(s: &AppUiState, contact: &ContactInfo, t: &WhatsAppTheme) -> u64 {
    let mut hasher = DefaultHasher::new();
    contact.id.as_str().hash(&mut hasher);
    contact.name.hash(&mut hasher);
    contact.push_name.hash(&mut hasher);
    contact.phone.hash(&mut hasher);
    contact.username.hash(&mut hasher);
    contact.avatar_path.hash(&mut hasher);
    t.dark.hash(&mut hasher);
    t.increase_contrast.hash(&mut hasher);
    s.runtime.image_cache.is_some().hash(&mut hasher);
    hasher.finish()
}

fn contact_row(s: &AppUiState, contact: &ContactInfo, t: &WhatsAppTheme) -> El {
    let display = phone_display(&contact.display_name());
    let phone = contact
        .phone
        .as_deref()
        .map(|phone| phone_display(&format!("+{phone}")));
    let username = contact
        .username
        .as_deref()
        .filter(|name| !name.trim().is_empty())
        .map(|name| format!("@{}", name.trim_start_matches('@')));
    let subtitle = match (username, phone.filter(|phone| phone != &display)) {
        (Some(username), Some(phone)) => Some(format!("{username} · {phone}")),
        (Some(username), None) => Some(username),
        (None, phone) => phone,
    };
    let initials = initials_of(&display);
    let avatar = photo_avatar(
        s,
        t,
        contact.id.as_str(),
        &initials,
        contact.avatar_path.as_deref(),
        38.0,
        2.0,
    );
    let item = contact.clone();
    entry_row(
        format!("new-chat-contact-{}", contact.id),
        display,
        subtitle,
        avatar,
        false,
        t,
        move |s| start_chat_with_contact(s, item.clone()),
    )
}

fn new_chat_notices(s: &AppUiState, t: &WhatsAppTheme) -> Option<El> {
    let lines = s.account_notice_lines();
    if lines.is_empty() {
        return None;
    }
    let mut card = col()
        .key("new-chat-notices")
        .w_full()
        .gap(4.0)
        .mx(8.0)
        .my(6.0)
        .px(10.0)
        .py(8.0)
        .radius(8.0)
        .fill(t.warning.alpha(if t.dark { 0.10 } else { 0.12 }))
        .border(1.0, t.warning.alpha(0.30));
    for line in lines {
        card = card.child(
            text(line)
                .font(typo::CAPTION)
                .color(t.text)
                .wrap()
                .w_full(),
        );
    }
    Some(card)
}

pub fn new_chat_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    if !s.contacts.new_chat_phase.is_open() {
        return;
    }
    let k = &t.kit;
    let search = TextInput::new(&s.contacts.new_chat_query)
        .placeholder("Search name or number")
        .label("Search contacts or enter a phone number")
        .clear_button()
        .plain()
        .text_style(typo::BODY)
        .width(None)
        .on_edit(|s: &mut AppUiState| &mut s.contacts.new_chat_query)
        .on_change(|s: &mut AppUiState, _tx| {
            if !matches!(s.contacts.username_lookup, crate::ui::state::UsernameLookupPhase::Idle) {
                s.contacts.username_lookup.reset();
            }
        })
        .on_action(|s: &mut AppUiState, _tx| clear_new_chat_query(s))
        .on_submit(|s: &mut AppUiState, _tx| submit_new_chat(s))
        .on_key(|s: &mut AppUiState, key, _tx| match key.key {
            rune::Key::Escape => {
                s.close_new_chat();
                true
            }
            _ => false,
        })
        .build(k).with_a11y_actions()
        .key("new-chat-search");
    let search_row = row()
        .key("new-chat-search-row")
        .w_full()
        .h(52.0)
        .px(18.0)
        .gap(10.0)
        .center_y()
        .child(icon(&glyphs::SEARCH, 16.0).color(t.text_secondary))
        .child(el().grow(1.0).shrink().min_w(0.0).child(search));

    let query = s.contacts.new_chat_query.text.trim().to_owned();
    let phone_query = looks_like_phone(&query);
    let show_self = self_entry_visible(s, &query);
    let (contacts, directory_fingerprint) =
        cached_filtered_contact_indices(&s.contacts.contact_directory, &query);
    let theme: &'static WhatsAppTheme =
        WhatsAppTheme::cached_with_prefs(t.dark, t.increase_contrast);

    let mut list = col().key("new-chat-list").w_full().gap(2.0).px(8.0).pb(8.0);
    list = list
        .child(group_action_row(
            "new-chat-new-group",
            "New group",
            "Create a group with your contacts",
            crate::ui::group_admin::group_icon(),
            t,
            crate::ui::group_admin::open_create_group,
        ))
        .child(group_action_row(
            "new-chat-join-group",
            "Join group by link",
            "Use an invite link or code",
            crate::ui::group_admin::link_icon(),
            t,
            crate::ui::group_admin::open_join_group_dialog,
        ))
        .child(group_action_row(
            "new-chat-call-link",
            "Create / Join call link",
            "Start or join a call with a link",
            crate::ui::active_call::call_link_icon(),
            t,
            crate::ui::active_call::open_call_link_dialog,
        ));
    if let Some(row) = username_lookup_rows(s, t, &query) {
        list = list.child(row);
    }
    if let Some(notices) = new_chat_notices(s, t) {
        list = list.child(notices);
    }
    if show_self {
        list = list.child(self_row(s, t));
    }
    let exact_phone_contact = phone_query.as_deref().is_some_and(|digits| {
        s.contacts
            .contact_directory
            .iter()
            .any(|contact| contact_has_exact_phone(contact, digits))
    });
    if let Some(digits) = &phone_query
        && !exact_phone_contact
    {
        list = list.child(phone_row(digits, t));
    }
    if !contacts.is_empty() {
        list = list.child(section_label("Contacts", t));
        let contact_count = contacts.len();
        let mut version_hasher = DefaultHasher::new();
        contact_count.hash(&mut version_hasher);
        directory_fingerprint.hash(&mut version_hasher);
        query.hash(&mut version_hasher);
        let version = version_hasher.finish();
        let key_contacts = Rc::clone(&contacts);
        let build_contacts = contacts;
        list = list.child(
            col()
                .key("new-chat-contacts")
                .w_full()
                .gap(2.0)
                .growth(GrowthSpec::default())
                .virtual_rows_version(version)
                .virtual_rows(
                    contact_count,
                    58.0,
                    move |s: &AppUiState, index| -> Cow<'_, str> {
                        match key_contacts.get(index).and_then(|&contact_index| {
                            s.contacts.contact_directory.get(contact_index)
                        }) {
                            Some(contact) => Cow::Owned(format!("new-chat-contact-{}", contact.id)),
                            None => Cow::Owned(format!("new-chat-contact-missing-{index}")),
                        }
                    },
                    move |s: &AppUiState, index| match build_contacts
                        .get(index)
                        .and_then(|&contact_index| s.contacts.contact_directory.get(contact_index))
                    {
                        Some(contact) => {
                            let row_key = format!("new-chat-contact-{}", contact.id);
                            let row_version = contact_row_version(s, contact, theme);
                            memo(row_key, row_version, || contact_row(s, contact, theme))
                        }
                        None => el().h(58.0),
                    },
                ),
        );
    } else if phone_query.is_none() && !show_self {
        list = list.child(
            el().key("new-chat-empty").w_full().py(40.0).center().child(
                text("No contacts found")
                    .font(typo::UI)
                    .color(t.text_secondary),
            ),
        );
    }

    let body = col()
        .w_full()
        .child(rune::rule(1.0, t.separator))
        .child(search_row)
        .child(rune::rule(1.0, t.separator))
        .child(
            col()
                .key("new-chat-scroll")
                .w_full()
                .h(380.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default()).on_scroll_offset(|_| crate::ui::widgets::note_scroll_activity())
                .child(list)
                .scroll_bar(k),
        );

    Dialog::new("new-chat", "New chat")
        .open(true)
        .width(440.0)
        .fit()
        .body_padded(false)
        .child(body)
        .on_close(close_new_chat)
        .build(k, layer);
}
