use rune::{El, ScrollSpec, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, ScrollBar, Spinner};

use crate::domain::{ChatId, MessageReceiptEntry, MessageKind};
use crate::theme::WhatsAppTheme;
use crate::ui::format::{format_date_divider, format_time, now_ts, phone_display};
use crate::ui::state::AppUiState;
use crate::ui::typo;
use crate::ui::widgets::{initials_of, photo_avatar};

pub(crate) fn remaining_participants(
    s: &AppUiState,
    chat: &ChatId,
    receipts: &[MessageReceiptEntry],
) -> Option<(usize, usize)> {
    let group = s.group_info.get(chat)?;
    let own = s
        .own_user_id
        .clone()
        .or_else(|| s.messages.get(chat).and_then(|list| crate::ui::chat::own_user_id(list)));
    let participants: Vec<_> = group
        .participants
        .iter()
        .filter(|participant| own.as_ref() != Some(&participant.id))
        .collect();
    let remaining = participants
        .iter()
        .filter(|participant| {
            !receipts.iter().any(|receipt| {
                (receipt.user_id == participant.id
                    || participant.wire.as_deref() == Some(receipt.user_id.as_str()))
                    && (receipt.delivered_at.is_some()
                        || receipt.read_at.is_some()
                        || receipt.played_at.is_some())
            })
        })
        .count();
    Some((remaining, participants.len()))
}

fn receipt_name(s: &AppUiState, entry: &MessageReceiptEntry) -> String {
    if let Some(name) = entry
        .user_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        return phone_display(name);
    }
    if let Some(contact) = s.contacts.get(&entry.user_id) {
        return phone_display(&contact.display_name());
    }
    let raw = entry.user_id.as_str();
    let user = raw.split('@').next().unwrap_or(raw);
    if raw.ends_with("@s.whatsapp.net") {
        format!("+{user}")
    } else {
        user.to_owned()
    }
}

fn timestamp_label(ts: i64, now: i64) -> String {
    format!(
        "{} at {}",
        format_date_divider(ts, now),
        format_time(ts)
    )
}

fn receipt_section(
    s: &AppUiState,
    t: &WhatsAppTheme,
    key: &str,
    title: &str,
    mut entries: Vec<(&MessageReceiptEntry, i64)>,
) -> Option<El> {
    if entries.is_empty() {
        return None;
    }
    let now = now_ts();
    entries.sort_by(|a, b| {
        a.1.cmp(&b.1)
            .then_with(|| receipt_name(s, a.0).cmp(&receipt_name(s, b.0)))
    });
    let count = entries.len();
    let mut list = col().w_full().gap(2.0);
    for (entry, ts) in &entries {
        let name = receipt_name(s, entry);
        let avatar_path = s
            .contacts
            .get(&entry.user_id)
            .and_then(|contact| contact.avatar_path.as_deref());
        list = list.child(
            row()
                .key(format!("message-info/{key}/{}", entry.user_id))
                .w_full()
                .min_h(46.0)
                .px(8.0)
                .py(5.0)
                .gap(10.0)
                .center_y()
                .child(photo_avatar(
                    s,
                    t,
                    entry.user_id.as_str(),
                    &initials_of(&name),
                    avatar_path,
                    32.0,
                    2.0,
                ))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            text(name)
                                .font(typo::ROW_TITLE)
                                .color(t.text)
                                .truncate(),
                        )
                        .child(
                            text(timestamp_label(*ts, now))
                                .font(typo::META)
                                .color(t.text_secondary)
                                .truncate(),
                        ),
                ),
        );
    }
    Some(
        col()
            .key(format!("message-info-section/{key}"))
            .w_full()
            .gap(4.0)
            .px(8.0)
            .py(10.0)
            .child(
                row()
                    .w_full()
                    .px(8.0)
                    .gap(6.0)
                    .center_y()
                    .child(
                        text(title.to_owned())
                            .font(typo::SECTION)
                            .color(t.text_secondary),
                    )
                    .child(
                        text(count.to_string())
                            .font(typo::CAPTION)
                            .color(t.accent),
                    ),
            )
            .child(list),
    )
}

fn preview_block(
    s: &AppUiState,
    t: &WhatsAppTheme,
    chat: &ChatId,
    message_id: &crate::domain::MessageId,
) -> El {
    let msg = s.message(chat, message_id);
    let preview = msg
        .map(|message| {
            if message.deleted {
                "This message was deleted".to_owned()
            } else {
                message.kind.preview()
            }
        })
        .unwrap_or_else(|| "Message unavailable".to_owned());
    let mut block = col()
        .key("message-info-preview")
        .w_full()
        .gap(3.0)
        .px(9.0)
        .py(6.0)
        .radius(8.0)
        .fill(t.bubble_outgoing)
        .child(
            text(preview)
                .key("message-info-preview-text")
                .font(typo::BODY)
                .color(t.text)
                .wrap_anywhere()
                .w_full()
                .max_lines(4),
        );
    if let Some(msg) = msg
        && !msg.deleted
    {
        let now = now_ts();
        block = block.child(
            text(format!("Sent {}", timestamp_label(msg.timestamp, now)))
                .key("message-info-sent")
                .font(typo::META)
                .color(t.bubble_meta),
        );
    }
    block
}

pub fn overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(info) = s.message_info.as_ref() else {
        return;
    };
    let msg = s.message(&info.chat, &info.message_id);
    let is_audio = msg
        .is_some_and(|message| matches!(message.kind, MessageKind::Audio { .. }));
    let mut content = col()
        .key("message-info-card")
        .w_full()
        .gap(0.0)
        .child(
            el().w_full().px(18.0).pt(14.0).pb(10.0).child(preview_block(
                s,
                t,
                &info.chat,
                &info.message_id,
            )),
        )
        .child(el().w_full().h(1.0).fill(t.separator));

    let body = if !info.loaded {
        el().key("message-info-loading")
            .w_full()
            .py(36.0)
            .center()
            .child(Spinner::new().build(&t.kit))
    } else {
        let mut sections = col().w_full().gap(0.0);
        let mut any = false;
        if is_audio {
            let played: Vec<(&MessageReceiptEntry, i64)> = info
                .receipts
                .iter()
                .filter_map(|entry| entry.played_at.map(|ts| (entry, ts)))
                .collect();
            if let Some(section) = receipt_section(s, t, "played", "Played by", played) {
                sections = sections.child(section);
                any = true;
            }
        }
        let read: Vec<(&MessageReceiptEntry, i64)> = info
            .receipts
            .iter()
            .filter_map(|entry| entry.read_at.map(|ts| (entry, ts)))
            .collect();
        if let Some(section) = receipt_section(s, t, "read", "Read by", read) {
            sections = sections.child(section);
            any = true;
        }
        let delivered: Vec<(&MessageReceiptEntry, i64)> = info
            .receipts
            .iter()
            .filter_map(|entry| entry.delivered_at.map(|ts| (entry, ts)))
            .collect();
        if let Some(section) = receipt_section(s, t, "delivered", "Delivered to", delivered) {
            sections = sections.child(section);
            any = true;
        }
        if let Some((remaining, total)) = remaining_participants(s, &info.chat, &info.receipts) {
            sections = sections.child(
                row()
                    .key("message-info-remaining")
                    .w_full()
                    .px(16.0)
                    .py(12.0)
                    .gap(8.0)
                    .center_y()
                    .child(
                        text("Remaining".to_owned())
                            .font(typo::SECTION)
                            .color(t.text_secondary),
                    )
                    .child(el().grow(1.0))
                    .child(
                        text(format!("{remaining} of {total}"))
                            .font(typo::HEADING)
                            .color(if remaining == 0 {
                                t.accent
                            } else {
                                t.text
                            }),
                    ),
            );
            any = true;
        }
        if !any {
            sections = sections.child(
                el().key("message-info-empty")
                    .w_full()
                    .py(36.0)
                    .center()
                    .child(
                        text("No receipt details yet")
                            .font(typo::UI)
                            .color(t.text_secondary),
                    ),
            );
        }
        el().key("message-info-scroll")
            .w_full()
            .max_h(360.0)
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .scroll_bar(&t.kit)
            .child(sections)
    };
    content = content.child(body);

    let footer = row()
        .w_full()
        .gap(8.0)
        .child(el().grow(1.0))
        .child(
            el().key("message-info-close").child(
                Button::new("Close")
                    .variant(ButtonVariant::Outline)
                    .on_press(|s: &mut AppUiState| s.close_message_info())
                    .build(&t.kit),
            ),
        );

    Dialog::new("message-info", "Message info")
        .open(true)
        .width(420.0)
        .fit()
        .body_padded(false)
        .child(content)
        .footer(footer)
        .on_close(|s: &mut AppUiState| s.close_message_info())
        .build(&t.kit, layer);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{GroupInfo, GroupParticipant, UserId};

    #[test]
    fn remaining_counts_group_participants_excluding_self_and_reached() {
        let chat = ChatId::new("1203630000@g.us");
        let mut s = AppUiState {
            own_user_id: Some(UserId::new("me@s.whatsapp.net")),
            ..AppUiState::default()
        };
        let member = |id: &str, wire: Option<&str>| GroupParticipant {
            id: UserId::new(id),
            name: None,
            is_admin: false,
            is_super_admin: false,
            wire: wire.map(Into::into),
        };
        s.group_info.insert(
            chat.clone(),
            GroupInfo {
                id: chat.clone(),
                subject: "Team".into(),
                description: None,
                owner: None,
                created_at: None,
                participants: vec![
                    member("me@s.whatsapp.net", None),
                    member("bob@s.whatsapp.net", None),
                    member("carol@s.whatsapp.net", Some("carol@lid")),
                ],
                admins_only: false,
                ephemeral_expiration: 0,
                locked: false,
                membership_approval: false,
                member_add_mode_all: false,
                invite_link: None,
                is_community: false,
                is_announcement_group: false,
                linked_parent_id: None,
            },
        );
        let receipts = vec![MessageReceiptEntry {
            user_id: UserId::new("bob@s.whatsapp.net"),
            user_name: None,
            delivered_at: Some(100),
            read_at: None,
            played_at: None,
        }];
        assert_eq!(remaining_participants(&s, &chat, &receipts), Some((1, 2)));
        let receipts = vec![
            MessageReceiptEntry {
                user_id: UserId::new("bob@s.whatsapp.net"),
                user_name: None,
                delivered_at: Some(100),
                read_at: Some(110),
                played_at: None,
            },
            MessageReceiptEntry {
                user_id: UserId::new("carol@lid"),
                user_name: None,
                delivered_at: Some(120),
                read_at: None,
                played_at: None,
            },
        ];
        assert_eq!(remaining_participants(&s, &chat, &receipts), Some((0, 2)));
        assert_eq!(
            remaining_participants(&s, &ChatId::new("other@g.us"), &receipts),
            None
        );
    }
}
