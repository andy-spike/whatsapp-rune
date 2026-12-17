use rune::{Cursor, El, ScrollSpec, col, el, icon, row, text};
use rune_kit::{Dialog, ScrollBar, TextInput, glyphs};

use crate::bridge::UiCommand;
use crate::domain::ContactInfo;
use crate::theme::WhatsAppTheme;
use crate::ui::format::phone_display;
use crate::ui::state::AppUiState;
use crate::ui::typo;
use crate::ui::widgets::{initials_of, photo_avatar};

pub fn looks_like_phone(query: &str) -> Option<String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return None;
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_digit() || "+-() .".contains(c))
    {
        return None;
    }
    let digits: String = trimmed.chars().filter(char::is_ascii_digit).collect();
    (digits.len() >= 7).then_some(digits)
}

pub fn filtered_contacts<'a>(contacts: &'a [ContactInfo], query: &str) -> Vec<&'a ContactInfo> {
    let q = query.trim().to_lowercase();
    let digits: String = q.chars().filter(char::is_ascii_digit).collect();
    let phone_query = !digits.is_empty()
        && q.chars()
            .all(|c| c.is_ascii_digit() || "+-() .".contains(c));
    let mut list: Vec<&ContactInfo> = contacts
        .iter()
        .filter(|contact| {
            if q.is_empty() {
                return true;
            }
            if contact.display_name().to_lowercase().contains(&q) {
                return true;
            }
            if contact
                .push_name
                .as_deref()
                .is_some_and(|name| name.to_lowercase().contains(&q))
            {
                return true;
            }
            if phone_query {
                let phone_digits: String = contact
                    .phone
                    .as_deref()
                    .unwrap_or("")
                    .chars()
                    .filter(char::is_ascii_digit)
                    .collect();
                if phone_digits.contains(&digits) {
                    return true;
                }
                let id_digits: String = contact
                    .id
                    .as_str()
                    .split('@')
                    .next()
                    .unwrap_or("")
                    .chars()
                    .filter(char::is_ascii_digit)
                    .collect();
                if id_digits.contains(&digits) {
                    return true;
                }
            }
            false
        })
        .collect();
    list.sort_by(|a, b| {
        let (a_name, b_name) = (a.display_name(), b.display_name());
        a_name
            .starts_with('+')
            .cmp(&b_name.starts_with('+'))
            .then_with(|| a_name.to_lowercase().cmp(&b_name.to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });
    list
}

pub fn open_new_chat(s: &mut AppUiState) {
    s.open_new_chat();
}

pub fn close_new_chat(s: &mut AppUiState) {
    s.close_new_chat();
}

fn start_chat_with_phone(s: &mut AppUiState, phone: String) {
    s.close_new_chat();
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
        .chats
        .iter()
        .find(|chat| {
            chat.id.as_str() == contact.id.as_str()
                || phone.as_ref().is_some_and(|phone| {
                    chat.id.as_str() == format!("{phone}@s.whatsapp.net")
                })
        })
        .map(|chat| chat.id.clone());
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
    let Some(own) = s.own_user_id.clone() else {
        return;
    };
    if let Some(chat) = s
        .chats
        .iter()
        .find(|chat| chat.id.as_str() == own.as_str())
        .map(|chat| chat.id.clone())
    {
        s.close_new_chat();
        s.select_chat(chat);
        return;
    }
    let phone = own
        .as_str()
        .strip_suffix("@s.whatsapp.net")
        .map(str::to_owned)
        .or_else(|| {
            s.contacts
                .get(&own)
                .and_then(contact_phone)
        });
    match phone {
        Some(phone) => start_chat_with_phone(s, phone),
        None => {
            s.close_new_chat();
            s.push_toast("Can't start a chat with this account yet", true);
        }
    }
}

fn submit_new_chat(s: &mut AppUiState) {
    let query = s.new_chat_query.text.trim().to_owned();
    if let Some(digits) = looks_like_phone(&query) {
        start_chat_with_phone(s, digits);
        return;
    }
    let matches: Vec<ContactInfo> = filtered_contacts(&s.contact_directory, &query)
        .into_iter()
        .cloned()
        .collect();
    if matches.len() == 1
        && let Some(contact) = matches.into_iter().next()
    {
        start_chat_with_contact(s, contact);
    }
}

fn self_entry_visible(s: &AppUiState, query: &str) -> bool {
    let Some(own) = s.own_user_id.as_ref() else {
        return false;
    };
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    if "message yourself".contains(&q) || "you".contains(&q) {
        return true;
    }
    if let Some(contact) = s.contacts.get(own)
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

fn entry_row(
    key: String,
    title: String,
    subtitle: Option<String>,
    avatar: El,
    accent: bool,
    t: &WhatsAppTheme,
    on_press: impl Fn(&mut AppUiState) + 'static,
) -> El {
    let mut copy = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .child(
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
    let own_id = s.own_user_id.clone();
    let own = own_id
        .as_ref()
        .map(|id| id.as_str().to_owned())
        .unwrap_or_default();
    let display = own_id
        .as_ref()
        .and_then(|id| s.contacts.get(id))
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
        .child(icon(glyph, 18.0).color(t.accent));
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
    let label = phone_display(&format!("+{digits}"));
    let icon_el = el()
        .size(38.0, 38.0)
        .radius(19.0)
        .center()
        .fill(t.accent.alpha(if t.dark { 0.18 } else { 0.12 }))
        .child(icon(&glyphs::PLUS, 18.0).color(t.accent));
    let phone = digits.to_owned();
    entry_row(
        "new-chat-phone".to_owned(),
        format!("Start chat with {label}"),
        Some("Check this number on WhatsApp".to_owned()),
        icon_el,
        true,
        t,
        move |s| start_chat_with_phone(s, phone.clone()),
    )
}

fn contact_row(s: &AppUiState, contact: &ContactInfo, t: &WhatsAppTheme) -> El {
    let display = phone_display(&contact.display_name());
    let phone = contact
        .phone
        .as_deref()
        .map(|phone| phone_display(&format!("+{phone}")));
    let subtitle = phone.filter(|phone| phone != &display);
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

pub fn new_chat_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    if !s.new_chat_open {
        return;
    }
    let k = &t.kit;
    let search = TextInput::new(&s.new_chat_query)
        .placeholder("Search name or number")
        .label("Search contacts or enter a phone number")
        .clear_button()
        .plain()
        .text_style(typo::BODY)
        .width(None)
        .on_edit(|s: &mut AppUiState| &mut s.new_chat_query)
        .on_submit(|s: &mut AppUiState, _tx| submit_new_chat(s))
        .on_key(|s: &mut AppUiState, key, _tx| match key.key {
            rune::Key::Escape => {
                s.close_new_chat();
                true
            }
            _ => false,
        })
        .build(k)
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

    let query = s.new_chat_query.text.trim().to_owned();
    let phone_query = looks_like_phone(&query);
    let show_self = self_entry_visible(s, &query);
    let contacts = filtered_contacts(&s.contact_directory, &query);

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
    if show_self {
        list = list.child(self_row(s, t));
    }
    if let Some(digits) = &phone_query {
        list = list.child(phone_row(digits, t));
    }
    if !contacts.is_empty() {
        list = list.child(section_label("Contacts", t));
        for contact in contacts {
            list = list.child(contact_row(s, contact, t));
        }
    } else if phone_query.is_none() && !show_self {
        list = list.child(
            el().key("new-chat-empty")
                .w_full()
                .py(40.0)
                .center()
                .child(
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
                .scroll(ScrollSpec::default())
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::UserId;

    fn contact(id: &str, name: Option<&str>, phone: Option<&str>) -> ContactInfo {
        ContactInfo {
            id: UserId::new(id),
            name: name.map(str::to_owned),
            push_name: None,
            phone: phone.map(str::to_owned),
            about: None,
            avatar_path: None,
        }
    }

    #[test]
    fn phone_queries_require_seven_digits_and_only_phone_characters() {
        assert_eq!(looks_like_phone("+57 300 123 4567"), Some("573001234567".into()));
        assert_eq!(looks_like_phone("(555) 123-4567"), Some("5551234567".into()));
        assert_eq!(looks_like_phone("123456"), None);
        assert_eq!(looks_like_phone("Ada 1234567"), None);
        assert_eq!(looks_like_phone("   "), None);
    }

    #[test]
    fn contacts_filter_by_name_and_number_and_stay_alphabetical() {
        let list = vec![
            contact("zoe@s.whatsapp.net", Some("Zoe"), Some("15550003333")),
            contact("ana@s.whatsapp.net", Some("Ana María"), Some("573001234567")),
            contact("bob@s.whatsapp.net", None, Some("15550002222")),
        ];
        let names: Vec<String> = filtered_contacts(&list, "")
            .into_iter()
            .map(|c| c.display_name())
            .collect();
        assert_eq!(names, ["Ana María", "Zoe", "+15550002222"]);
        let matched: Vec<&str> = filtered_contacts(&list, "maría")
            .into_iter()
            .map(|c| c.id.as_str())
            .collect();
        assert_eq!(matched, ["ana@s.whatsapp.net"]);
        let by_number: Vec<&str> = filtered_contacts(&list, "+57 300 123")
            .into_iter()
            .map(|c| c.id.as_str())
            .collect();
        assert_eq!(by_number, ["ana@s.whatsapp.net"]);
        let by_id: Vec<&str> = filtered_contacts(&list, "5550002222")
            .into_iter()
            .map(|c| c.id.as_str())
            .collect();
        assert_eq!(by_id, ["bob@s.whatsapp.net"]);
        assert!(filtered_contacts(&list, "nobody").is_empty());
    }
}
