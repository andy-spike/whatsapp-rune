use std::cell::RefCell;
use std::collections::HashMap;

use crate::ui::state::{DisclosureEvent, DisclosurePhase};

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Role {
    Owner,
    Admin,
    Member,
}

const PARTICIPANTS_PREVIEW_LIMIT: usize = 25;

thread_local! {
    static EXPANDED_GROUPS: RefCell<HashMap<ChatId, DisclosurePhase>> =
        RefCell::new(HashMap::new());
}

pub(super) fn reset_expanded_groups() {
    EXPANDED_GROUPS.with(|groups| groups.borrow_mut().clear());
}

fn expansion_phase(chat_id: &ChatId) -> DisclosurePhase {
    EXPANDED_GROUPS.with(|groups| groups.borrow().get(chat_id).copied().unwrap_or_default())
}

fn expand_group(chat_id: ChatId) {
    EXPANDED_GROUPS.with(|groups| {
        let mut phases = groups.borrow_mut();
        let phase = phases.entry(chat_id).or_default();
        let _ = phase.step(DisclosureEvent::Expand);
    });
}

pub fn participant_role(group: &GroupInfo, p: &GroupParticipant) -> Role {
    if p.is_super_admin || group.owner.as_ref() == Some(&p.id) {
        Role::Owner
    } else if p.is_admin {
        Role::Admin
    } else {
        Role::Member
    }
}

pub(super) fn participant_name(s: &AppUiState, p: &GroupParticipant) -> String {
    let name = p
        .name
        .clone()
        .filter(|n| !n.is_empty())
        .or_else(|| s.contacts.items.get(&p.id).map(ContactInfo::display_name))
        .unwrap_or_else(|| {
            let user = p.id.as_str().split('@').next().unwrap_or_default();
            if !user.is_empty() && user.bytes().all(|b| b.is_ascii_digit()) {
                format!("+{user}")
            } else {
                p.id.to_string()
            }
        });
    phone_display(&name)
}

pub fn sorted_participants<'a>(
    s: &AppUiState,
    group: &'a GroupInfo,
) -> Vec<(&'a GroupParticipant, Role, String)> {
    let mut list: Vec<(&'a GroupParticipant, Role, String, String)> = group
        .participants
        .iter()
        .map(|p| {
            let name = participant_name(s, p);
            let key = name.to_lowercase();
            (p, participant_role(group, p), name, key)
        })
        .collect();
    list.sort_by(|a, b| {
        a.1.cmp(&b.1)
            .then_with(|| a.2.starts_with('+').cmp(&b.2.starts_with('+')))
            .then_with(|| a.3.cmp(&b.3))
    });
    list.into_iter()
        .map(|(p, role, name, _)| (p, role, name))
        .collect()
}

pub(super) fn participants(s: &AppUiState, t: &WhatsAppTheme, group: Option<&GroupInfo>) -> El {
    let k = &t.kit;
    let Some(group) = group else {
        return section(t, "group-info-loading").child(
            row()
                .w_full()
                .gap(10.0)
                .py(6.0)
                .center_y()
                .child(Spinner::new().size(16.0).build(k))
                .child(
                    text("Loading group info...")
                        .font(BODY)
                        .color(t.text_secondary),
                ),
        );
    };
    let expansion = expansion_phase(&group.id);
    let expanded = expansion.is_expanded();
    let version = version_of(|h| {
        hash_theme(t, h);
        group.id.hash(h);
        group.owner.hash(h);
        group.admins_only.hash(h);
        group.member_add_mode_all.hash(h);
        s.session.own_user_id.hash(h);
        s.runtime.image_cache.is_some().hash(h);
        expanded.hash(h);
        for p in &group.participants {
            p.id.hash(h);
            p.name.hash(h);
            p.is_admin.hash(h);
            p.is_super_admin.hash(h);
            if let Some(contact) = s.contacts.items.get(&p.id) {
                contact.name.hash(h);
                contact.push_name.hash(h);
                contact.phone.hash(h);
                contact.avatar_path.hash(h);
                if let Some(path) = contact.avatar_path.as_ref() {
                    crate::ui::widgets::path_is_file_cached(path).hash(h);
                }
            }
        }
    });
    rune::memo("info-participants", version, || {
        participants_card(s, t, group, expanded)
    })
}

fn participants_card(s: &AppUiState, t: &WhatsAppTheme, group: &GroupInfo, expanded: bool) -> El {
    let k = &t.kit;
    let n = group.participants.len();
    let mut header = row()
        .key("group-participants-header")
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            text(format!("{n} participant{}", if n == 1 { "" } else { "s" }))
                .font(LABEL)
                .color(t.text_secondary)
                .grow(1.0),
        );
    if group_admin::can_add_participants(s, group) {
        let chat_id = group.id.clone();
        header = header.child(
            Button::new("Add participant")
                .variant(ButtonVariant::Ghost)
                .on_press(move |s: &mut AppUiState| {
                    group_admin::open_add_participants(s, chat_id.clone());
                })
                .build(k)
                .key("group-add-participant"),
        );
    }
    let mut card = section(t, "info-participants").child(header);
    if group.admins_only {
        card = card.child(
            text("Only admins can send messages")
                .key("group-admins-only")
                .font(META)
                .color(t.text_secondary),
        );
    }
    let collapsed = !expanded && n > PARTICIPANTS_PREVIEW_LIMIT;
    let items = sorted_participants(s, group);
    let shown = if collapsed {
        PARTICIPANTS_PREVIEW_LIMIT
    } else {
        items.len()
    };
    for (p, role, name) in items.into_iter().take(shown) {
        let initials = initials_of(&name);
        let avatar_path = s
            .contacts
            .items
            .get(&p.id)
            .and_then(|c| c.avatar_path.as_deref());
        let row_version = version_of(|h| {
            hash_theme(t, h);
            group.id.hash(h);
            p.id.hash(h);
            name.hash(h);
            initials.hash(h);
            role.hash(h);
            avatar_path.hash(h);
            if let Some(path) = avatar_path {
                crate::ui::widgets::path_is_file_cached(path).hash(h);
            }
            s.runtime.image_cache.is_some().hash(h);
        });
        let row_el = rune::memo(format!("participant-{}", p.id), row_version, || {
            let chat_id = group.id.clone();
            let target = p.id.clone();
            let mut line = row()
                .key(format!("participant-{}", p.id))
                .role("button")
                .label(format!("Participant actions for {name}"))
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .w_full()
                .py(6.0)
                .px(6.0)
                .gap(12.0)
                .center_y()
                .radius(8.0)
                .hover(t.tok.hover)
                .press(t.tok.press)
                .on_press(move |s: &mut AppUiState| {
                    s.groups
                        .participant_menu
                        .open((chat_id.clone(), target.clone()));
                })
                .child(photo_avatar(
                    s,
                    t,
                    p.id.as_str(),
                    &initials,
                    avatar_path,
                    36.0,
                    2.0,
                ))
                .child(
                    text(name.clone())
                        .font(BODY)
                        .color(t.text)
                        .truncate()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0),
                );
            let badge = match role {
                Role::Owner => Some(("Owner", BadgeVariant::Subtle)),
                Role::Admin => Some(("Admin", BadgeVariant::Subtle)),
                Role::Member => None,
            };
            if let Some((label, variant)) = badge {
                line = line.child(
                    el().key(format!("badge-{}", p.id))
                        .child(Badge::new(label).variant(variant).build(k)),
                );
            }
            line
        });
        card = card.child(row_el);
    }
    if collapsed {
        let chat_id = group.id.clone();
        let remaining = n - PARTICIPANTS_PREVIEW_LIMIT;
        card = card.child(
            row()
                .key("group-participants-show-all")
                .role("button")
                .label(format!("Show all {n} participants"))
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .w_full()
                .py(8.0)
                .px(6.0)
                .center()
                .radius(8.0)
                .hover(t.tok.hover)
                .press(t.tok.press)
                .on_press(move |_s: &mut AppUiState| {
                    expand_group(chat_id.clone());
                })
                .child(
                    text(format!("Show {remaining} more participants"))
                        .font(LABEL)
                        .color(t.accent),
                ),
        );
    }
    card
}
