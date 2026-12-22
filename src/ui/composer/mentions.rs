use rune::{El, Key, col, row, text};

use crate::domain::{GroupParticipant, Mention, UserId};
use crate::theme::WhatsAppTheme;
use crate::ui::format::{mention_query, phone_display};
use crate::ui::state::{AppUiState, ComposerEvent};
use crate::ui::typo;
use crate::ui::widgets::{initials_of, photo_avatar};

use super::actions::note_draft_changed;

pub const MENTION_PICKER_KEY: &str = "composer/mentions";
const MENTION_LIMIT: usize = 8;
const MENTION_ROW_H: f32 = 44.0;
const MENTION_VISIBLE_ROWS: f32 = 6.0;
const MENTION_PICKER_PADDING: f32 = 4.0;

#[derive(Clone)]
pub struct MentionCandidate {
    pub label: String,
    pub token: String,
    pub mention: Mention,
}

fn active_mention(s: &AppUiState) -> Option<(usize, String)> {
    if !s.is_active_chat_group() || s.composer.is_editing() {
        return None;
    }
    let draft = &s.composer.composer_draft;
    if draft.anchor != draft.focus {
        return None;
    }
    let (at, query) = mention_query(&draft.text, draft.focus)?;
    s.composer
        .mention_dismissal
        .allows(at)
        .then(|| (at, query.to_owned()))
}

fn participant_label(s: &AppUiState, p: &GroupParticipant) -> String {
    let name = p
        .name
        .clone()
        .filter(|n| !n.is_empty())
        .or_else(|| {
            s.contacts
                .items
                .get(&p.id)
                .map(crate::domain::ContactInfo::display_name)
        })
        .unwrap_or_else(|| match p.id.as_str().split_once('@') {
            Some((digits, "s.whatsapp.net")) => format!("+{digits}"),
            _ => p.id.to_string(),
        });
    phone_display(&name)
}

pub fn mention_candidates(s: &AppUiState) -> Vec<MentionCandidate> {
    let Some((_, query)) = active_mention(s) else {
        return Vec::new();
    };
    let Some(group) = s
        .chat
        .active_chat
        .as_ref()
        .and_then(|c| s.groups.group_info.get(c))
    else {
        return Vec::new();
    };
    let needle = query.to_lowercase();
    let digits: String = query.chars().filter(char::is_ascii_digit).collect();
    let mut found: Vec<(bool, String, MentionCandidate)> = group
        .participants
        .iter()
        .filter(|p| p.name.as_deref() != Some("You"))
        .filter_map(|p| {
            let label = participant_label(s, p);
            let lower = label.to_lowercase();
            let wire = p.wire.clone().unwrap_or_else(|| p.id.0.clone());
            let token = wire.split('@').next().unwrap_or_default().to_owned();
            let by_name = lower.contains(&needle);
            let by_number = !digits.is_empty() && p.id.as_str().contains(&digits);
            if !(needle.is_empty() || by_name || by_number) || token.is_empty() {
                return None;
            }
            let starts = lower.starts_with(&needle)
                || lower.split_whitespace().any(|w| w.starts_with(&needle));
            Some((
                starts,
                lower,
                MentionCandidate {
                    mention: Mention {
                        token: token.clone(),
                        user: Some(UserId::new(p.id.as_str())),
                        wire: Some(wire),
                    },
                    label,
                    token,
                },
            ))
        })
        .collect();
    found.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.2.label.starts_with('+').cmp(&b.2.label.starts_with('+')))
            .then_with(|| a.1.cmp(&b.1))
    });
    found
        .into_iter()
        .take(MENTION_LIMIT)
        .map(|(_, _, c)| c)
        .collect()
}

pub fn pick_mention(s: &mut AppUiState, index: usize) -> bool {
    let Some((at, _)) = active_mention(s) else {
        return false;
    };
    let Some(candidate) = mention_candidates(s).into_iter().nth(index) else {
        return false;
    };
    let caret = s.composer.composer_draft.focus;
    s.composer.composer_draft.set_selection(at, caret);
    s.composer
        .composer_draft
        .insert(&format!("@{} ", candidate.label));
    s.composer_step(ComposerEvent::MentionPicked {
        label: candidate.label,
        token: candidate.token,
        mention: candidate.mention,
    });
    note_draft_changed(s);
    true
}

pub(super) fn mention_key(s: &mut AppUiState, key: &rune::KeyEvent, tx: &mut rune::Tx) -> bool {
    let count = mention_candidates(s).len();
    if count == 0 {
        return false;
    }
    match key.key {
        Key::Down => {
            if s.composer_step(ComposerEvent::MoveMentionIndex { delta: 1, count }) {
                let selected = s.composer.mention_index.min(count - 1);
                tx.scroll_into_view(format!("{MENTION_PICKER_KEY}/{selected}"));
            }
            true
        }
        Key::Up => {
            if s.composer_step(ComposerEvent::MoveMentionIndex { delta: -1, count }) {
                let selected = s.composer.mention_index.min(count - 1);
                tx.scroll_into_view(format!("{MENTION_PICKER_KEY}/{selected}"));
            }
            true
        }
        Key::Enter | Key::Tab => pick_mention(s, s.composer.mention_index.min(count - 1)),
        Key::Escape => {
            s.composer_step(ComposerEvent::SetMentionDismissal(
                active_mention(s).map(|(at, _)| at),
            ));
            true
        }
        _ => false,
    }
}

pub(super) fn mention_picker(s: &AppUiState, t: &WhatsAppTheme) -> Option<El> {
    let candidates = mention_candidates(s);
    if candidates.is_empty() {
        return None;
    }
    let selected = s.composer.mention_index.min(candidates.len() - 1);
    let mut list = col().w_full();
    for (i, candidate) in candidates.iter().enumerate() {
        let user = candidate
            .mention
            .user
            .clone()
            .unwrap_or_else(|| UserId::new(""));
        let avatar = s
            .contacts
            .items
            .get(&user)
            .and_then(|c| c.avatar_path.as_deref());
        let on = i == selected;
        list = list.child(
            row()
                .key(format!("{MENTION_PICKER_KEY}/{i}"))
                .w_full()
                .h(MENTION_ROW_H)
                .px(12.0)
                .gap(12.0)
                .center_y()
                .radius(8.0)
                .fill(if on {
                    t.row_selected
                } else {
                    rune::Color::default()
                })
                .hover(t.tok.hover)
                .role("option")
                .a11y_selected(on)
                .label(candidate.label.clone())
                .focusable(true)
                .press_on_return()
                .cursor(rune::Cursor::Pointer)
                .preserve_focus_on_press(true)
                .on_press(move |s: &mut AppUiState| {
                    pick_mention(s, i);
                })
                .child(photo_avatar(
                    s,
                    t,
                    user.as_str(),
                    &initials_of(&candidate.label),
                    avatar,
                    30.0,
                    2.0,
                ))
                .child(
                    text(candidate.label.clone())
                        .font(typo::BODY)
                        .color(t.text)
                        .truncate()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0),
                ),
        );
    }
    let max_h = MENTION_ROW_H * MENTION_VISIBLE_ROWS + MENTION_PICKER_PADDING * 2.0;
    Some(
        col()
            .key(MENTION_PICKER_KEY)
            .role("listbox")
            .label("Mention someone")
            .w_full()
            .max_h(max_h)
            .padding(MENTION_PICKER_PADDING)
            .radius(10.0)
            .fill(t.tok.card)
            .border(1.0, t.separator)
            .scroll(rune::ScrollSpec::default()).on_scroll_offset(|_| crate::ui::widgets::note_scroll_activity())
            .child(list),
    )
}
