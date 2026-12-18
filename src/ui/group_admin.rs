use std::collections::HashSet;

use rune::{
    Cursor, El, FileDialogOptions, Icon, Key, ScrollSpec, TextEdit, Tx, col, el, icon, row, text,
};
use rune_kit::{
    Button, ButtonVariant, Dialog, Placement, Popover, ScrollBar, TextArea, TextInput, glyphs,
};

use crate::bridge::UiCommand;
use crate::domain::{
    ChatId, ContactInfo, GroupInfo, GroupJoinRequest, GroupParticipant, GroupParticipantAction,
    UserId,
};
use crate::theme::WhatsAppTheme;
use crate::ui::contacts::filtered_contacts;
use crate::ui::format::{format_date_divider, now_ts, phone_display};
use crate::ui::info_drawer::close_info_drawer;
use crate::ui::state::{
    AddParticipantsDialogState, AppUiState, CreateGroupDialogState, JoinGroupDialogState,
};
use crate::ui::typo;
use crate::ui::widgets::{Toggle, initials_of, photo_avatar, setting_row};

static GROUP_ICON: Icon = Icon {
    name: "wa-group-admin",
    view: 24.0,
    body: r#"<circle cx="9" cy="9" r="3" fill="none" stroke="currentColor" stroke-width="1.7"/><path d="M3.5 19c0-3 2.5-5 5.5-5s5.5 2 5.5 5" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/><path d="M15.5 7.2a2.8 2.8 0 0 1 0 5.6M17 14.3c2 .7 3.5 2.4 3.5 4.7" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>"#,
};

static LINK_ICON: Icon = Icon {
    name: "wa-link-admin",
    view: 24.0,
    body: r#"<path d="M10 14a4 4 0 0 0 5.7 0l3-3A4 4 0 0 0 13 5.3l-1 1M14 10a4 4 0 0 0-5.7 0l-3 3A4 4 0 0 0 11 18.7l1-1" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/>"#,
};

pub fn group_icon() -> &'static Icon {
    &GROUP_ICON
}

pub fn link_icon() -> &'static Icon {
    &LINK_ICON
}

pub fn open_create_group(s: &mut AppUiState) {
    s.close_new_chat();
    let mut name = TextEdit::default();
    name.focused = true;
    s.create_group_dialog = Some(CreateGroupDialogState {
        name,
        query: TextEdit::default(),
        avatar_path: None,
        selected: HashSet::new(),
    });
    s.dispatch(UiCommand::LoadContacts);
}

pub fn close_create_group(s: &mut AppUiState) {
    s.create_group_dialog = None;
}

pub fn open_join_group_dialog(s: &mut AppUiState) {
    s.close_new_chat();
    let mut input = TextEdit::default();
    input.focused = true;
    s.join_group_dialog = Some(JoinGroupDialogState { input });
}

pub fn close_join_group(s: &mut AppUiState) {
    s.join_group_dialog = None;
}

pub fn open_add_participants(s: &mut AppUiState, chat: ChatId) {
    s.participant_menu = None;
    s.add_participants_dialog = Some(AddParticipantsDialogState {
        chat,
        query: TextEdit::default(),
        selected: HashSet::new(),
    });
    s.dispatch(UiCommand::LoadContacts);
}

pub fn close_add_participants(s: &mut AppUiState) {
    s.add_participants_dialog = None;
}

pub fn close_leave_group(s: &mut AppUiState) {
    s.confirm_leave_group = None;
}

pub fn is_own_participant(s: &AppUiState, participant: &GroupParticipant) -> bool {
    s.own_user_id
        .as_ref()
        .is_some_and(|own| own == &participant.id)
        || participant.name.as_deref() == Some("You")
}

pub fn is_group_admin(s: &AppUiState, group: &GroupInfo) -> bool {
    if s.own_user_id
        .as_ref()
        .is_some_and(|own| group.owner.as_ref() == Some(own))
    {
        return true;
    }
    group
        .participants
        .iter()
        .find(|participant| is_own_participant(s, participant))
        .is_some_and(|participant| {
            participant.is_admin
                || participant.is_super_admin
                || group.owner.as_ref() == Some(&participant.id)
        })
}

pub fn can_edit_group_info(s: &AppUiState, group: &GroupInfo) -> bool {
    !group.locked || is_group_admin(s, group)
}

pub fn can_add_participants(s: &AppUiState, group: &GroupInfo) -> bool {
    group.member_add_mode_all || is_group_admin(s, group)
}

pub fn contact_is_member(contact: &ContactInfo, group: Option<&GroupInfo>) -> bool {
    let Some(group) = group else {
        return false;
    };
    let phone_id = contact
        .phone
        .as_ref()
        .map(|phone| format!("{phone}@s.whatsapp.net"));
    group.participants.iter().any(|participant| {
        participant.id == contact.id || phone_id.as_deref() == Some(participant.id.as_str())
    })
}

pub fn selectable_contacts<'a>(
    contacts: &'a [ContactInfo],
    query: &str,
    group: Option<&GroupInfo>,
    own: Option<&UserId>,
) -> Vec<&'a ContactInfo> {
    filtered_contacts(contacts, query)
        .into_iter()
        .filter(|contact| own != Some(&contact.id) && !contact_is_member(contact, group))
        .collect()
}

fn ordered_selected(contacts: &[ContactInfo], selected: &HashSet<UserId>) -> Vec<UserId> {
    let mut users: Vec<UserId> = contacts
        .iter()
        .filter(|contact| selected.contains(&contact.id))
        .map(|contact| contact.id.clone())
        .collect();
    let mut rest: Vec<UserId> = selected
        .iter()
        .filter(|id| !users.contains(id))
        .cloned()
        .collect();
    rest.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    users.extend(rest);
    users
}

fn user_display_name(s: &AppUiState, user: &UserId, fallback: Option<&str>) -> String {
    if let Some(name) = fallback.filter(|name| !name.trim().is_empty()) {
        return phone_display(name);
    }
    if let Some(contact) = s.contacts.get(user) {
        return phone_display(&contact.display_name());
    }
    let user_part = user.as_str().split('@').next().unwrap_or_default();
    if !user_part.is_empty() && user_part.bytes().all(|b| b.is_ascii_digit()) {
        phone_display(&format!("+{user_part}"))
    } else {
        user.to_string()
    }
}

pub fn apply_participant_action(
    s: &mut AppUiState,
    chat: &ChatId,
    action: GroupParticipantAction,
    users: &[UserId],
) {
    let names: Vec<(UserId, String)> = match action {
        GroupParticipantAction::Add => users
            .iter()
            .map(|user| (user.clone(), user_display_name(s, user, None)))
            .collect(),
        _ => Vec::new(),
    };
    let Some(group) = s.group_info.get_mut(chat) else {
        return;
    };
    match action {
        GroupParticipantAction::Add => {
            for (user, name) in names {
                if !group.participants.iter().any(|p| p.id == user) {
                    group.participants.push(GroupParticipant {
                        id: user,
                        name: Some(name),
                        is_admin: false,
                        is_super_admin: false,
                        wire: None,
                    });
                }
            }
        }
        GroupParticipantAction::Remove => {
            group.participants.retain(|p| !users.contains(&p.id));
        }
        GroupParticipantAction::Promote => {
            for participant in &mut group.participants {
                if users.contains(&participant.id) {
                    participant.is_admin = true;
                }
            }
        }
        GroupParticipantAction::Demote => {
            for participant in &mut group.participants {
                if users.contains(&participant.id) {
                    participant.is_admin = false;
                    participant.is_super_admin = false;
                }
            }
        }
    }
}

fn update_cached_group(s: &mut AppUiState, chat: &ChatId, change: impl FnOnce(&mut GroupInfo)) {
    if let Some(group) = s.group_info.get_mut(chat) {
        change(group);
    }
}

#[derive(Clone, Copy)]
enum SelectionTarget {
    CreateGroup,
    AddParticipants,
}

fn toggle_selection_for(s: &mut AppUiState, target: SelectionTarget, user: &UserId) {
    match target {
        SelectionTarget::CreateGroup => {
            if let Some(dialog) = s.create_group_dialog.as_mut()
                && !dialog.selected.remove(user)
            {
                dialog.selected.insert(user.clone());
            }
        }
        SelectionTarget::AddParticipants => {
            if let Some(dialog) = s.add_participants_dialog.as_mut()
                && !dialog.selected.remove(user)
            {
                dialog.selected.insert(user.clone());
            }
        }
    }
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

fn panel(t: &WhatsAppTheme, key: &str) -> El {
    col()
        .key(key)
        .w_full()
        .px(20.0)
        .py(14.0)
        .gap(8.0)
        .fill(t.sidebar)
}

fn contact_checklist_row(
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
        .border(1.5, if selected { t.accent } else { t.text.alpha(0.28) })
        .fill(if selected { t.accent } else { t.accent.alpha(0.0) })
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

fn checklist_list(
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
            el().w_full()
                .py(28.0)
                .center()
                .child(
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
        .scroll(ScrollSpec::default())
        .child(list)
        .scroll_bar(k)
}

fn selected_chips(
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
                        .color(t.accent)
                        .truncate(),
                )
                .child(icon(&glyphs::CLOSE, 12.0).color(t.accent)),
        );
    }
    Some(chips)
}

fn open_create_avatar_picker(tx: &mut Tx) {
    let mut options =
        FileDialogOptions::new().filter("Images", &["jpg", "jpeg", "png", "webp", "gif"]);
    options.title = "Choose group photo".into();
    tx.open_file(options, |s: &mut AppUiState, result, _tx| {
        if let Ok(Some(path)) = result
            && let Some(dialog) = s.create_group_dialog.as_mut()
        {
            dialog.avatar_path = Some(path);
        }
    });
}

fn open_group_avatar_picker(tx: &mut Tx, chat: ChatId) {
    let mut options =
        FileDialogOptions::new().filter("Images", &["jpg", "jpeg", "png", "webp", "gif"]);
    options.title = "Choose group photo".into();
    tx.open_file(options, move |s: &mut AppUiState, result, _tx| {
        if let Ok(Some(path)) = result {
            s.dispatch(UiCommand::SetGroupAvatar {
                chat: chat.clone(),
                path: Some(path),
            });
        }
    });
}

fn submit_create_group(s: &mut AppUiState) {
    let Some(dialog) = s.create_group_dialog.as_ref() else {
        return;
    };
    let subject = dialog.name.text.trim().to_owned();
    let selected = dialog.selected.clone();
    let avatar_path = dialog.avatar_path.clone();
    if subject.is_empty() {
        s.push_toast("Enter a group name", true);
        return;
    }
    if selected.is_empty() {
        s.push_toast("Choose at least one participant", true);
        return;
    }
    let participants = ordered_selected(&s.contact_directory, &selected);
    s.create_group_dialog = None;
    s.dispatch(UiCommand::CreateGroup {
        subject,
        participants,
        avatar_path,
    });
}

fn submit_join_group(s: &mut AppUiState) {
    let Some(dialog) = s.join_group_dialog.as_ref() else {
        return;
    };
    let code_or_url = dialog.input.text.trim().to_owned();
    if code_or_url.is_empty() {
        s.push_toast("Paste an invite link or code", true);
        return;
    }
    s.join_group_dialog = None;
    s.dispatch(UiCommand::JoinGroupByLink { code_or_url });
}

fn submit_add_participants(s: &mut AppUiState) {
    let Some(dialog) = s.add_participants_dialog.as_ref() else {
        return;
    };
    let chat = dialog.chat.clone();
    let selected = dialog.selected.clone();
    if selected.is_empty() {
        s.push_toast("Choose at least one contact", true);
        return;
    }
    let users = ordered_selected(&s.contact_directory, &selected);
    s.add_participants_dialog = None;
    apply_participant_action(s, &chat, GroupParticipantAction::Add, &users);
    s.dispatch(UiCommand::UpdateGroupParticipants {
        chat,
        action: GroupParticipantAction::Add,
        users,
    });
}

fn confirm_leave_group(s: &mut AppUiState) {
    let Some(chat) = s.confirm_leave_group.take() else {
        return;
    };
    close_info_drawer(s);
    s.dispatch(UiCommand::LeaveGroup { chat });
}

fn save_group_subject(s: &mut AppUiState) {
    let Some(chat) = s.active_chat.clone() else {
        return;
    };
    let subject = s.group_subject_input.text.trim().to_owned();
    if subject.is_empty() {
        s.push_toast("Enter a group name", true);
        return;
    }
    s.group_subject_editing = false;
    s.group_subject_input = TextEdit::default();
    update_cached_group(s, &chat, |group| group.subject = subject.clone());
    if let Some(summary) = s.chat_mut(&chat) {
        summary.title = subject.clone();
        summary.initials = initials_of(&subject);
    }
    s.dispatch(UiCommand::SetGroupSubject { chat, subject });
}

fn save_group_description(s: &mut AppUiState) {
    let Some(chat) = s.active_chat.clone() else {
        return;
    };
    let raw = s.group_description_input.text.trim().to_owned();
    let description = (!raw.is_empty()).then_some(raw);
    s.group_description_editing = false;
    s.group_description_input = TextEdit::default();
    update_cached_group(s, &chat, |group| group.description = description.clone());
    s.dispatch(UiCommand::SetGroupDescription { chat, description });
}

fn open_dm_with_participant(s: &mut AppUiState, user: &UserId) {
    let phone = user
        .as_str()
        .strip_suffix("@s.whatsapp.net")
        .map(str::to_owned)
        .or_else(|| s.contacts.get(user).and_then(|contact| contact.phone.clone()));
    if let Some(existing) = s
        .chats
        .iter()
        .find(|chat| {
            chat.id.as_str() == user.as_str()
                || phone.as_ref().is_some_and(|phone| {
                    chat.id.as_str() == format!("{phone}@s.whatsapp.net")
                })
        })
        .map(|chat| chat.id.clone())
    {
        s.select_chat(existing);
        return;
    }
    let digits: String = phone
        .unwrap_or_default()
        .chars()
        .filter(char::is_ascii_digit)
        .collect();
    if digits.is_empty() {
        s.push_toast("Can't message this participant yet", true);
        return;
    }
    s.dispatch(UiCommand::StartChatByPhone { phone: digits });
}

fn menu_action_row(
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

pub fn overlays(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    participant_menu_overlay(s, t, layer);
    create_group_overlay(s, t, layer);
    join_group_overlay(s, t, layer);
    add_participants_overlay(s, t, layer);
    confirm_leave_overlay(s, t, layer);
}

fn create_group_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.create_group_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    let name_input = TextInput::new(&dialog.name)
        .placeholder("Group name")
        .label("Group name")
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.create_group_dialog.as_mut().map(|dialog| &mut dialog.name)
        })
        .on_submit(|s: &mut AppUiState, _tx| submit_create_group(s))
        .build(k)
        .key("create-group-name");
    let query_input = TextInput::new(&dialog.query)
        .placeholder("Search contacts")
        .label("Search contacts")
        .clear_button()
        .plain()
        .text_style(typo::BODY)
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.create_group_dialog
                .as_mut()
                .map(|dialog| &mut dialog.query)
        })
        .build(k)
        .key("create-group-search");
    let photo_label = dialog
        .avatar_path
        .as_ref()
        .and_then(|path| path.file_name())
        .map(|name| name.to_string_lossy().into_owned());
    let photo_button_label = if photo_label.is_some() {
        "Change photo"
    } else {
        "Choose photo"
    };
    let mut photo_row = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            Button::new(photo_button_label)
                .variant(ButtonVariant::Outline)
                .on_press(|_s: &mut AppUiState, tx: &mut Tx| open_create_avatar_picker(tx))
                .build(k)
                .key("create-group-photo"),
        );
    if let Some(label) = photo_label {
        photo_row = photo_row
            .child(
                text(label)
                    .key("create-group-photo-label")
                    .font(typo::CAPTION)
                    .color(t.text_secondary)
                    .truncate()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0),
            )
            .child(
                Button::new("Remove")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut AppUiState| {
                        if let Some(dialog) = s.create_group_dialog.as_mut() {
                            dialog.avatar_path = None;
                        }
                    })
                    .build(k)
                    .key("create-group-photo-remove"),
            );
    }
    let contacts = selectable_contacts(
        &s.contact_directory,
        &dialog.query.text,
        None,
        s.own_user_id.as_ref(),
    );
    let list = checklist_list(
        s,
        t,
        contacts,
        &dialog.selected,
        "create-group-contact",
        SelectionTarget::CreateGroup,
    );
    let mut body = col()
        .w_full()
        .gap(12.0)
        .child(field(t, "Group name", name_input).key("create-group-name-field"))
        .child(photo_row.key("create-group-photo-row"));
    if let Some(chips) = selected_chips(
        s,
        t,
        &dialog.selected,
        "create-group",
        SelectionTarget::CreateGroup,
    ) {
        body = body.child(chips);
    }
    body = body.child(
        field(
            t,
            "Participants",
            col()
                .w_full()
                .gap(6.0)
                .child(query_input)
                .child(list.key("create-group-contact-list")),
        )
        .key("create-group-participants-field"),
    );
    let can_create = !dialog.name.text.trim().is_empty() && !dialog.selected.is_empty();
    let footer = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(close_create_group)
                .build(k)
                .key("create-group-cancel"),
        )
        .child(
            Button::new("Create group")
                .variant(ButtonVariant::Submit)
                .disabled(!can_create)
                .on_press(submit_create_group)
                .build(k)
                .key("create-group-submit"),
        );
    Dialog::new("create-group", "New group")
        .open(true)
        .width(460.0)
        .fit()
        .body_padded(true)
        .body_scrollable(true)
        .child(body)
        .footer(footer)
        .on_close(close_create_group)
        .build(k, layer);
}

fn join_group_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.join_group_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    let input = TextInput::new(&dialog.input)
        .placeholder("https://chat.whatsapp.com/...")
        .label("Invite link or code")
        .clear_button()
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.join_group_dialog
                .as_mut()
                .map(|dialog| &mut dialog.input)
        })
        .on_submit(|s: &mut AppUiState, _tx| submit_join_group(s))
        .on_key(|s: &mut AppUiState, key, _tx| match key.key {
            Key::Escape => {
                close_join_group(s);
                true
            }
            _ => false,
        })
        .build(k)
        .key("join-group-input");
    let body = col()
        .w_full()
        .gap(10.0)
        .child(field(t, "Invite link or code", input).key("join-group-input-field"))
        .child(
            text("Paste a WhatsApp group invite link or enter its invite code")
                .key("join-group-hint")
                .font(typo::CAPTION)
                .color(t.text_secondary)
                .wrap()
                .w_full(),
        );
    let can_join = !dialog.input.text.trim().is_empty();
    let footer = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(close_join_group)
                .build(k)
                .key("join-group-cancel"),
        )
        .child(
            Button::new("Join group")
                .variant(ButtonVariant::Submit)
                .disabled(!can_join)
                .on_press(submit_join_group)
                .build(k)
                .key("join-group-submit"),
        );
    Dialog::new("join-group", "Join group by link")
        .open(true)
        .width(440.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(close_join_group)
        .build(k, layer);
}

fn add_participants_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.add_participants_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    let group = s.group_info.get(&dialog.chat);
    let query_input = TextInput::new(&dialog.query)
        .placeholder("Search contacts")
        .label("Search contacts")
        .clear_button()
        .plain()
        .text_style(typo::BODY)
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.add_participants_dialog
                .as_mut()
                .map(|dialog| &mut dialog.query)
        })
        .build(k)
        .key("add-participants-search");
    let contacts = selectable_contacts(
        &s.contact_directory,
        &dialog.query.text,
        group,
        s.own_user_id.as_ref(),
    );
    let list = checklist_list(
        s,
        t,
        contacts,
        &dialog.selected,
        "add-participants-contact",
        SelectionTarget::AddParticipants,
    );
    let mut body = col()
        .w_full()
        .gap(10.0)
        .child(field(t, "Search", query_input).key("add-participants-search-field"));
    if let Some(chips) = selected_chips(
        s,
        t,
        &dialog.selected,
        "add-participants",
        SelectionTarget::AddParticipants,
    ) {
        body = body.child(chips);
    }
    body = body.child(list.key("add-participants-contact-list"));
    let can_add = !dialog.selected.is_empty();
    let footer = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(close_add_participants)
                .build(k)
                .key("add-participants-cancel"),
        )
        .child(
            Button::new("Add")
                .variant(ButtonVariant::Submit)
                .disabled(!can_add)
                .on_press(submit_add_participants)
                .build(k)
                .key("add-participants-submit"),
        );
    Dialog::new("add-participants", "Add participants")
        .open(true)
        .width(440.0)
        .fit()
        .body_padded(true)
        .body_scrollable(true)
        .child(body)
        .footer(footer)
        .on_close(close_add_participants)
        .build(k, layer);
}

fn confirm_leave_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(chat) = s.confirm_leave_group.as_ref() else {
        return;
    };
    let k = &t.kit;
    let name = s
        .group_info
        .get(chat)
        .map(|group| group.subject.clone())
        .filter(|name| !name.trim().is_empty())
        .or_else(|| {
            s.chats
                .iter()
                .find(|summary| &summary.id == chat)
                .map(|summary| summary.title.clone())
        })
        .unwrap_or_else(|| "this group".to_owned());
    let body = col().w_full().gap(8.0).child(
        text(format!(
            "Leave \"{name}\"? You won't receive new messages from this group."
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
                .on_press(close_leave_group)
                .build(k)
                .key("leave-group-cancel"),
        )
        .child(
            Button::new("Leave group")
                .variant(ButtonVariant::Danger)
                .on_press(confirm_leave_group)
                .build(k)
                .key("leave-group-confirm"),
        );
    Dialog::new("leave-group", "Leave group")
        .open(true)
        .width(400.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(close_leave_group)
        .build(k, layer);
}

fn participant_menu_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some((chat, user)) = s.participant_menu.as_ref() else {
        return;
    };
    let Some(group) = s.group_info.get(chat) else {
        return;
    };
    let Some(participant) = group.participants.iter().find(|p| &p.id == user) else {
        return;
    };
    let admin = is_group_admin(s, group);
    let own = is_own_participant(s, participant);
    let target_admin = participant.is_admin || participant.is_super_admin;
    let owner = participant.is_super_admin || group.owner.as_ref() == Some(&participant.id);
    let mut body = col().w_full().gap(2.0);
    let user_message = user.clone();
    body = body.child(menu_action_row(
        t,
        "participant-action-message",
        "Message",
        false,
        move |s| {
            s.participant_menu = None;
            open_dm_with_participant(s, &user_message);
        },
    ));
    if admin && !own {
        if target_admin && !owner {
            let chat = chat.clone();
            let user = user.clone();
            body = body.child(menu_action_row(
                t,
                "participant-action-admin",
                "Dismiss as admin",
                false,
                move |s| {
                    s.participant_menu = None;
                    apply_participant_action(
                        s,
                        &chat,
                        GroupParticipantAction::Demote,
                        std::slice::from_ref(&user),
                    );
                    s.dispatch(UiCommand::UpdateGroupParticipants {
                        chat: chat.clone(),
                        action: GroupParticipantAction::Demote,
                        users: vec![user.clone()],
                    });
                },
            ));
        } else if !target_admin {
            let chat = chat.clone();
            let user = user.clone();
            body = body.child(menu_action_row(
                t,
                "participant-action-admin",
                "Make admin",
                false,
                move |s| {
                    s.participant_menu = None;
                    apply_participant_action(
                        s,
                        &chat,
                        GroupParticipantAction::Promote,
                        std::slice::from_ref(&user),
                    );
                    s.dispatch(UiCommand::UpdateGroupParticipants {
                        chat: chat.clone(),
                        action: GroupParticipantAction::Promote,
                        users: vec![user.clone()],
                    });
                },
            ));
        }
        let chat = chat.clone();
        let user = user.clone();
        body = body.child(menu_action_row(
            t,
            "participant-action-remove",
            "Remove from group",
            true,
            move |s| {
                s.participant_menu = None;
                apply_participant_action(
                    s,
                    &chat,
                    GroupParticipantAction::Remove,
                    std::slice::from_ref(&user),
                );
                s.dispatch(UiCommand::UpdateGroupParticipants {
                    chat: chat.clone(),
                    action: GroupParticipantAction::Remove,
                    users: vec![user.clone()],
                });
            },
        ));
    }
    Popover::new("participant-menu")
        .open(true)
        .anchor_key(format!("participant-{}", participant.id))
        .placement(Placement::BottomStart)
        .min_width(200.0)
        .label("Participant actions")
        .on_close(|s: &mut AppUiState| s.participant_menu = None)
        .child(body)
        .build_overlay(&t.kit, layer);
}

pub fn edit_section(
    s: &AppUiState,
    t: &WhatsAppTheme,
    chat: &ChatId,
    group: &GroupInfo,
) -> El {
    let k = &t.kit;
    let mut card = panel(t, "group-edit");
    let can_edit = can_edit_group_info(s, group);
    if !can_edit {
        let description = group
            .description
            .clone()
            .filter(|description| !description.trim().is_empty())
            .unwrap_or_else(|| "No description".to_owned());
        return card
            .child(
                text("Description")
                    .key("group-locked-description-label")
                    .font(typo::SECTION)
                    .color(t.text_secondary),
            )
            .child(
                text(description)
                    .key("group-locked-description")
                    .font(typo::BODY)
                    .color(t.text)
                    .wrap_anywhere()
                    .w_full(),
            )
            .child(
                text("Only admins can edit group info")
                    .key("group-locked-hint")
                    .font(typo::CAPTION)
                    .color(t.text_secondary),
            );
    }
    let subject_block = if s.group_subject_editing {
        let input = TextInput::new(&s.group_subject_input)
            .placeholder("Group name")
            .label("Group name")
            .width(None)
            .on_edit_opt(|s: &mut AppUiState| Some(&mut s.group_subject_input))
            .on_submit(|s: &mut AppUiState, _tx| save_group_subject(s))
            .build(k)
            .key("group-subject-input");
        let buttons = row()
            .key("group-subject-buttons")
            .w_full()
            .justify_end()
            .gap(8.0)
            .child(
                Button::new("Cancel")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut AppUiState| {
                        s.group_subject_editing = false;
                        s.group_subject_input = TextEdit::default();
                    })
                    .build(k)
                    .key("group-subject-cancel"),
            )
            .child(
                Button::new("Save")
                    .variant(ButtonVariant::Submit)
                    .disabled(s.group_subject_input.text.trim().is_empty())
                    .on_press(save_group_subject)
                    .build(k)
                    .key("group-subject-save"),
            );
        col()
            .key("group-subject-block")
            .w_full()
            .gap(8.0)
            .child(
                field(t, "Group name", input).key("group-subject-field"),
            )
            .child(buttons)
    } else {
        let subject = group.subject.clone();
        row()
            .key("group-subject-block")
            .w_full()
            .gap(8.0)
            .center_y()
            .child(
                col()
                    .key("group-subject-view-copy")
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .gap(2.0)
                    .child(
                        text("Group name")
                            .font(typo::CAPTION_STRONG)
                            .color(t.text_secondary),
                    )
                    .child(
                        text(subject.clone())
                            .font(typo::BODY)
                            .color(t.text)
                            .truncate(),
                    ),
            )
            .child(
                Button::new("Edit")
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |s: &mut AppUiState| {
                        s.group_subject_editing = true;
                        s.group_subject_input = TextEdit::new(subject.clone());
                        s.group_subject_input.focused = true;
                        s.group_description_editing = false;
                    })
                    .build(k)
                    .key("group-subject-edit"),
            )
    };
    card = card.child(subject_block);
    let description_block = if s.group_description_editing {
        let area = TextArea::new(&s.group_description_input)
            .placeholder("Add a group description")
            .label("Description")
            .width(None)
            .auto_grow(2, 5)
            .on_edit_opt(|s: &mut AppUiState| Some(&mut s.group_description_input))
            .build(k)
            .key("group-description-input");
        let buttons = row()
            .key("group-description-buttons")
            .w_full()
            .justify_end()
            .gap(8.0)
            .child(
                Button::new("Cancel")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut AppUiState| {
                        s.group_description_editing = false;
                        s.group_description_input = TextEdit::default();
                    })
                    .build(k)
                    .key("group-description-cancel"),
            )
            .child(
                Button::new("Save")
                    .variant(ButtonVariant::Submit)
                    .on_press(save_group_description)
                    .build(k)
                    .key("group-description-save"),
            );
        col()
            .key("group-description-block")
            .w_full()
            .gap(8.0)
            .child(
                field(t, "Description", area).key("group-description-field"),
            )
            .child(buttons)
    } else {
        let description = group
            .description
            .clone()
            .filter(|description| !description.trim().is_empty());
        let edit_description = group.description.clone().unwrap_or_default();
        row()
            .key("group-description-block")
            .w_full()
            .gap(8.0)
            .center_y()
            .child(
                col()
                    .key("group-description-view-copy")
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .gap(2.0)
                    .child(
                        text("Description")
                            .font(typo::CAPTION_STRONG)
                            .color(t.text_secondary),
                    )
                    .child(
                        text(
                            description
                                .unwrap_or_else(|| "No description".to_owned()),
                        )
                        .font(typo::BODY)
                        .color(if group.description.is_some() {
                            t.text
                        } else {
                            t.text_secondary
                        })
                        .wrap_anywhere()
                        .w_full(),
                    ),
            )
            .child(
                Button::new("Edit")
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |s: &mut AppUiState| {
                        s.group_description_editing = true;
                        s.group_description_input = TextEdit::new(edit_description.clone());
                        s.group_description_input.focused = true;
                        s.group_subject_editing = false;
                    })
                    .build(k)
                    .key("group-description-edit"),
            )
    };
    card = card.child(description_block);
    let has_photo = s
        .chats
        .iter()
        .find(|summary| &summary.id == chat)
        .and_then(|summary| summary.avatar_path.as_ref())
        .is_some_and(|path| path.is_file());
    let pick_chat = chat.clone();
    let remove_chat = chat.clone();
    card = card.child(
        row()
            .key("group-photo-row")
            .w_full()
            .gap(8.0)
            .child(
                Button::new("Change photo")
                    .variant(ButtonVariant::Outline)
                    .on_press(move |_s: &mut AppUiState, tx: &mut Tx| {
                        open_group_avatar_picker(tx, pick_chat.clone());
                    })
                    .build(k)
                    .key("group-photo-change"),
            )
            .child(
                Button::new("Remove photo")
                    .variant(ButtonVariant::Ghost)
                    .disabled(!has_photo)
                    .on_press(move |s: &mut AppUiState| {
                        s.dispatch(UiCommand::SetGroupAvatar {
                            chat: remove_chat.clone(),
                            path: None,
                        });
                    })
                    .build(k)
                    .key("group-photo-remove"),
            ),
    );
    card
}

pub fn settings_section(
    s: &AppUiState,
    t: &WhatsAppTheme,
    chat: &ChatId,
    group: &GroupInfo,
) -> Option<El> {
    if !is_group_admin(s, group) {
        return None;
    }
    let (announce, locked, approval, member_add_all) = (
        group.admins_only,
        group.locked,
        group.membership_approval,
        group.member_add_mode_all,
    );
    let chat_announce = chat.clone();
    let chat_locked = chat.clone();
    let chat_approval = chat.clone();
    let chat_member_add = chat.clone();
    Some(
        panel(t, "group-settings")
            .child(
                text("Group settings")
                    .key("group-settings-label")
                    .font(typo::SECTION)
                    .color(t.text_secondary),
            )
            .child(setting_row(
                t,
                "group-setting-announce",
                "Only admins can send messages",
                None,
                Toggle::new(announce).on_toggle(move |s: &mut AppUiState| {
                    let next = !announce;
                    update_cached_group(s, &chat_announce, |group| group.admins_only = next);
                    s.dispatch(UiCommand::SetGroupSettings {
                        chat: chat_announce.clone(),
                        announce: Some(next),
                        locked: None,
                        approval: None,
                        member_add_all: None,
                    });
                }),
            ))
            .child(setting_row(
                t,
                "group-setting-locked",
                "Only admins can edit group settings",
                None,
                Toggle::new(locked).on_toggle(move |s: &mut AppUiState| {
                    let next = !locked;
                    update_cached_group(s, &chat_locked, |group| group.locked = next);
                    s.dispatch(UiCommand::SetGroupSettings {
                        chat: chat_locked.clone(),
                        announce: None,
                        locked: Some(next),
                        approval: None,
                        member_add_all: None,
                    });
                }),
            ))
            .child(setting_row(
                t,
                "group-setting-approval",
                "Approve new members",
                None,
                Toggle::new(approval).on_toggle(move |s: &mut AppUiState| {
                    let next = !approval;
                    update_cached_group(s, &chat_approval, |group| {
                        group.membership_approval = next;
                    });
                    s.dispatch(UiCommand::SetGroupSettings {
                        chat: chat_approval.clone(),
                        announce: None,
                        locked: None,
                        approval: Some(next),
                        member_add_all: None,
                    });
                }),
            ))
            .child(setting_row(
                t,
                "group-setting-member-add",
                "Allow members to add others",
                None,
                Toggle::new(member_add_all).on_toggle(move |s: &mut AppUiState| {
                    let next = !member_add_all;
                    update_cached_group(s, &chat_member_add, |group| {
                        group.member_add_mode_all = next;
                    });
                    s.dispatch(UiCommand::SetGroupSettings {
                        chat: chat_member_add.clone(),
                        announce: None,
                        locked: None,
                        approval: None,
                        member_add_all: Some(next),
                    });
                }),
            )),
    )
}

pub fn invite_section(
    s: &AppUiState,
    t: &WhatsAppTheme,
    chat: &ChatId,
    group: &GroupInfo,
) -> Option<El> {
    let admin = is_group_admin(s, group);
    let link = s
        .group_invite_links
        .get(chat)
        .cloned()
        .or_else(|| group.invite_link.clone());
    if !admin && link.is_none() {
        return None;
    }
    let k = &t.kit;
    let mut card = panel(t, "group-invite").child(
        text("Invite via link")
            .key("group-invite-label")
            .font(typo::SECTION)
            .color(t.text_secondary),
    );
    match link {
        Some(link) => {
            let copy_link = link.clone();
            let reset_chat = chat.clone();
            card = card
                .child(
                    text(link)
                        .key("group-invite-link")
                        .font(typo::BODY)
                        .color(t.link)
                        .wrap_anywhere()
                        .selectable(true)
                        .selection_color(t.selection)
                        .w_full(),
                )
                .child(
                    row()
                        .key("group-invite-buttons")
                        .w_full()
                        .gap(8.0)
                        .child(
                            Button::new("Copy link")
                                .variant(ButtonVariant::Outline)
                                .on_press(move |_s: &mut AppUiState, tx: &mut Tx| {
                                    tx.copy(copy_link.clone());
                                })
                                .build(k)
                                .key("group-invite-copy"),
                        )
                        .child(
                            Button::new("Reset link")
                                .variant(ButtonVariant::Ghost)
                                .on_press(move |s: &mut AppUiState| {
                                    s.dispatch(UiCommand::FetchGroupInviteLink {
                                        chat: reset_chat.clone(),
                                        reset: true,
                                    });
                                })
                                .build(k)
                                .key("group-invite-reset"),
                        ),
                );
        }
        None => {
            let fetch_chat = chat.clone();
            card = card.child(
                Button::new("Get invite link")
                    .variant(ButtonVariant::Outline)
                    .on_press(move |s: &mut AppUiState| {
                        s.dispatch(UiCommand::FetchGroupInviteLink {
                            chat: fetch_chat.clone(),
                            reset: false,
                        });
                    })
                    .build(k)
                    .key("group-invite-fetch"),
            );
        }
    }
    Some(card)
}

fn request_row(
    s: &AppUiState,
    t: &WhatsAppTheme,
    chat: &ChatId,
    request: &GroupJoinRequest,
) -> El {
    let k = &t.kit;
    let name = user_display_name(s, &request.user_id, request.name.as_deref());
    let initials = initials_of(&name);
    let avatar_path = s
        .contacts
        .get(&request.user_id)
        .and_then(|contact| contact.avatar_path.as_deref());
    let approve_chat = chat.clone();
    let approve_user = request.user_id.clone();
    let reject_chat = chat.clone();
    let reject_user = request.user_id.clone();
    let requested = if request.requested_at > 0 {
        Some(format_date_divider(request.requested_at, now_ts()))
    } else {
        None
    };
    let mut copy = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(1.0)
        .child(
            text(name)
                .font(typo::BODY)
                .color(t.text)
                .truncate(),
        );
    if let Some(requested) = requested {
        copy = copy.child(
            text(requested)
                .font(typo::CAPTION)
                .color(t.text_secondary),
        );
    }
    row()
        .key(format!("group-join-request-{}", request.user_id))
        .w_full()
        .gap(8.0)
        .center_y()
        .child(photo_avatar(
            s,
            t,
            request.user_id.as_str(),
            &initials,
            avatar_path,
            32.0,
            2.0,
        ))
        .child(copy)
        .child(
            Button::new("Approve")
                .variant(ButtonVariant::Submit)
                .on_press(move |s: &mut AppUiState| {
                    if let Some(list) = s.group_join_requests.get_mut(&approve_chat) {
                        list.retain(|request| request.user_id != approve_user);
                    }
                    apply_participant_action(
                        s,
                        &approve_chat,
                        GroupParticipantAction::Add,
                        std::slice::from_ref(&approve_user),
                    );
                    s.dispatch(UiCommand::HandleGroupJoinRequest {
                        chat: approve_chat.clone(),
                        user: approve_user.clone(),
                        approve: true,
                    });
                })
                .build(k)
                .key(format!("group-join-approve-{}", request.user_id)),
        )
        .child(
            Button::new("Reject")
                .variant(ButtonVariant::Ghost)
                .on_press(move |s: &mut AppUiState| {
                    if let Some(list) = s.group_join_requests.get_mut(&reject_chat) {
                        list.retain(|request| request.user_id != reject_user);
                    }
                    s.dispatch(UiCommand::HandleGroupJoinRequest {
                        chat: reject_chat.clone(),
                        user: reject_user.clone(),
                        approve: false,
                    });
                })
                .build(k)
                .key(format!("group-join-reject-{}", request.user_id)),
        )
}

pub fn join_requests_section(
    s: &AppUiState,
    t: &WhatsAppTheme,
    chat: &ChatId,
    group: &GroupInfo,
) -> Option<El> {
    if !is_group_admin(s, group) {
        return None;
    }
    let k = &t.kit;
    let refresh_chat = chat.clone();
    let mut card = panel(t, "group-join-requests").child(
        row()
            .key("group-join-header")
            .w_full()
            .gap(8.0)
            .center_y()
            .child(
                text("Pending join requests")
                    .font(typo::SECTION)
                    .color(t.text_secondary)
                    .grow(1.0),
            )
            .child(
                Button::new("Refresh")
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |s: &mut AppUiState| {
                        s.dispatch(UiCommand::FetchGroupJoinRequests {
                            chat: refresh_chat.clone(),
                        });
                    })
                    .build(k)
                    .key("group-join-refresh"),
            ),
    );
    if let Some(list) = s.group_join_requests.get(chat) {
        if list.is_empty() {
            card = card.child(
                text("No pending requests")
                    .key("group-join-empty")
                    .font(typo::CAPTION)
                    .color(t.text_secondary),
            );
        } else {
            for request in list {
                card = card.child(request_row(s, t, chat, request));
            }
        }
    }
    Some(card)
}

pub fn leave_group_section(t: &WhatsAppTheme, chat: &ChatId) -> El {
    let chat_id = chat.clone();
    panel(t, "group-danger")
        .gap(2.0)
        .child(
            row()
                .key("group-leave")
                .role("button")
                .label("Leave group")
                .focusable(true)
                .press_on_return()
                .press_on_down()
                .cursor(Cursor::Pointer)
                .w_full()
                .py(8.0)
                .px(6.0)
                .gap(12.0)
                .center_y()
                .radius(8.0)
                .hover(t.tok.hover)
                .press(t.tok.press)
                .on_press(move |s: &mut AppUiState| {
                    s.participant_menu = None;
                    s.confirm_leave_group = Some(chat_id.clone());
                })
                .child(icon(&glyphs::CIRCLE_X, 18.0).color(t.danger))
                .child(
                    text("Leave group")
                        .font(typo::BODY)
                        .color(t.danger)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contact(id: &str, name: &str, phone: Option<&str>) -> ContactInfo {
        ContactInfo {
            id: UserId::new(id),
            name: Some(name.into()),
            push_name: None,
            phone: phone.map(str::to_owned),
            about: None,
            avatar_path: None,
        }
    }

    fn participant(id: &str, admin: bool, name: Option<&str>) -> GroupParticipant {
        GroupParticipant {
            id: UserId::new(id),
            name: name.map(str::to_owned),
            is_admin: admin,
            is_super_admin: false,
            wire: None,
        }
    }

    fn group(participants: Vec<GroupParticipant>) -> GroupInfo {
        GroupInfo {
            id: ChatId::new("120363@g.us"),
            subject: "Team".into(),
            description: None,
            owner: None,
            created_at: None,
            participants,
            admins_only: false,
            ephemeral_expiration: 0,
            locked: false,
            membership_approval: false,
            member_add_mode_all: false,
            invite_link: None,
            is_community: false,
            is_announcement_group: false,
            linked_parent_id: None,
        }
    }

    #[test]
    fn admin_permissions_follow_role_and_group_settings() {
        let s = AppUiState {
            own_user_id: Some(UserId::new("me@s.whatsapp.net")),
            ..AppUiState::default()
        };
        let admin_group = group(vec![
            participant("me@s.whatsapp.net", true, Some("You")),
            participant("other@s.whatsapp.net", false, Some("Other")),
        ]);
        assert!(is_group_admin(&s, &admin_group));
        assert!(can_edit_group_info(&s, &admin_group));
        assert!(can_add_participants(&s, &admin_group));

        let mut member_group = group(vec![
            participant("me@s.whatsapp.net", false, Some("You")),
            participant("other@s.whatsapp.net", true, Some("Other")),
        ]);
        assert!(!is_group_admin(&s, &member_group));
        assert!(can_edit_group_info(&s, &member_group));
        assert!(!can_add_participants(&s, &member_group));
        member_group.locked = true;
        assert!(!can_edit_group_info(&s, &member_group));
        member_group.member_add_mode_all = true;
        assert!(can_add_participants(&s, &member_group));
    }

    #[test]
    fn ownership_and_you_fallback_identify_own_admin() {
        let mut s = AppUiState::default();
        let mut demo = group(vec![participant("me@s.whatsapp.net", true, Some("You"))]);
        assert!(is_group_admin(&s, &demo));
        demo.participants[0].is_admin = false;
        assert!(!is_group_admin(&s, &demo));
        demo.owner = Some(UserId::new("me@s.whatsapp.net"));
        assert!(is_group_admin(&s, &demo));
        s.own_user_id = Some(UserId::new("me@s.whatsapp.net"));
        assert!(is_group_admin(&s, &demo));
    }

    #[test]
    fn selectable_contacts_filter_members_own_and_query() {
        let contacts = vec![
            contact("ada@s.whatsapp.net", "Ada", Some("15550000001")),
            contact("bob@s.whatsapp.net", "Bob", Some("15550000002")),
            contact("own@s.whatsapp.net", "Me", Some("15550000003")),
        ];
        let own = UserId::new("own@s.whatsapp.net");
        let all = selectable_contacts(&contacts, "", None, Some(&own));
        let ids: Vec<&str> = all.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["ada@s.whatsapp.net", "bob@s.whatsapp.net"]);
        let filtered = selectable_contacts(&contacts, "bo", None, Some(&own));
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].id.as_str(), "bob@s.whatsapp.net");

        let team = group(vec![participant("15550000001@s.whatsapp.net", false, None)]);
        let existing = selectable_contacts(&contacts, "", Some(&team), Some(&own));
        let ids: Vec<&str> = existing.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["bob@s.whatsapp.net"]);
    }

    #[test]
    fn selected_users_follow_directory_order_and_apply_actions() {
        let contacts = vec![
            contact("bob@s.whatsapp.net", "Bob", None),
            contact("ada@s.whatsapp.net", "Ada", None),
        ];
        let selected: HashSet<UserId> = [
            UserId::new("ada@s.whatsapp.net"),
            UserId::new("bob@s.whatsapp.net"),
        ]
        .into_iter()
        .collect();
        let ordered = ordered_selected(&contacts, &selected);
        let ids: Vec<&str> = ordered.iter().map(UserId::as_str).collect();
        assert_eq!(ids, ["bob@s.whatsapp.net", "ada@s.whatsapp.net"]);

        let mut s = AppUiState::default();
        let chat = ChatId::new("120363@g.us");
        s.group_info.insert(
            chat.clone(),
            group(vec![participant("ada@s.whatsapp.net", false, None)]),
        );
        apply_participant_action(
            &mut s,
            &chat,
            GroupParticipantAction::Promote,
            &[UserId::new("ada@s.whatsapp.net")],
        );
        assert!(s.group_info[&chat].participants[0].is_admin);
        apply_participant_action(
            &mut s,
            &chat,
            GroupParticipantAction::Demote,
            &[UserId::new("ada@s.whatsapp.net")],
        );
        assert!(!s.group_info[&chat].participants[0].is_admin);
        apply_participant_action(
            &mut s,
            &chat,
            GroupParticipantAction::Add,
            &[UserId::new("bob@s.whatsapp.net")],
        );
        assert_eq!(s.group_info[&chat].participants.len(), 2);
        apply_participant_action(
            &mut s,
            &chat,
            GroupParticipantAction::Remove,
            &[UserId::new("ada@s.whatsapp.net")],
        );
        assert_eq!(s.group_info[&chat].participants.len(), 1);
        assert_eq!(
            s.group_info[&chat].participants[0].id.as_str(),
            "bob@s.whatsapp.net"
        );
    }
}
