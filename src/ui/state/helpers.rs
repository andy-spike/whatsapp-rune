use super::*;

pub(crate) fn remove_file_async(path: PathBuf) {
    let _ = std::thread::spawn(move || {
        let _ = std::fs::remove_file(path);
    });
}

pub(crate) fn merge_draft_strings(a: String, b: String) -> String {
    match (a.is_empty(), b.is_empty()) {
        (true, _) => b,
        (_, true) => a,
        (false, false) => format!("{a}\n{b}"),
    }
}

pub(crate) fn upsert_chat_vec(chats: &mut Vec<ChatSummary>, chat: ChatSummary) {
    if let Some(existing) = chats.iter_mut().find(|c| c.id == chat.id) {
        let typing = std::mem::take(&mut existing.typing_users);
        *existing = chat;
        if existing.typing_users.is_empty() {
            existing.typing_users = typing;
        }
    } else {
        chats.push(chat);
    }
}

pub(crate) fn upsert_message_vec(messages: &mut Vec<MessageItem>, msg: MessageItem) {
    if let Some(existing) = messages.iter_mut().find(|m| m.id == msg.id) {
        *existing = msg;
    } else {
        messages.push(msg);
    }
}

pub(crate) fn sort_contacts(contacts: &mut [ContactInfo]) {
    contacts.sort_by(|a, b| {
        let (a_name, b_name) = (a.display_name(), b.display_name());
        a_name
            .starts_with('+')
            .cmp(&b_name.starts_with('+'))
            .then_with(|| a_name.to_lowercase().cmp(&b_name.to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });
}
