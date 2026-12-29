use super::*;

pub fn escape_vcard(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            ';' => out.push_str("\\;"),
            ',' => out.push_str("\\,"),
            '\n' | '\r' => out.push_str("\\n"),
            _ => out.push(ch),
        }
    }
    out
}
pub fn contact_vcard(display_name: &str, digits: &str) -> String {
    let name = display_name.trim();
    let words: Vec<&str> = name.split_whitespace().collect();
    let first = words.first().copied().unwrap_or(name);
    let last = if words.len() > 1 {
        words[1..].join(" ")
    } else {
        String::new()
    };
    let full = escape_vcard(name);
    let family = escape_vcard(if last.is_empty() { name } else { last.as_str() });
    let given = escape_vcard(if last.is_empty() { "" } else { first });
    format!(
        "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:{full}\r\nN:{family};{given};;;\r\nTEL;TYPE=CELL:+{digits}\r\nEND:VCARD\r\n"
    )
}
pub fn contact_card(
    core: &Core,
    chat: &ChatId,
    display_name: String,
    phone: String,
) -> Option<Delivery> {
    let display_name = display_name.trim().to_owned();
    if display_name.is_empty() {
        core.error(Some(chat.clone()), "Enter a name for the contact");
        return None;
    }
    let digits: String = phone.chars().filter(char::is_ascii_digit).collect();
    if !(7..=15).contains(&digits.len()) {
        core.error(
            Some(chat.clone()),
            "Enter the phone number with its country code",
        );
        return None;
    }
    let vcard = contact_vcard(&display_name, &digits);
    let phones = extract_vcard_phones(&vcard);
    let mut contact = wa::message::ContactMessage::default();
    contact.display_name = Some(display_name.clone());
    contact.vcard = Some(vcard.clone());
    let mut message = wa::Message::default();
    message.contact_message = MessageField::some(contact);
    let item = pending(
        core,
        chat,
        MessageKind::ContactCard {
            contacts: vec![SharedContact {
                display_name,
                vcard,
                phones,
            }],
        },
        None,
        None,
    );
    let saved_chat = record(core, &item, Some(&message))?;
    Some(Delivery {
        chat: saved_chat,
        id: item.id,
        message,
        mode: DeliveryMode::Initial,
    })
}
