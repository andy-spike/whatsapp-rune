use rune::{El, Icon, Key, TextEdit, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, IconButton, IconButtonVariant, TextInput, glyphs};

use crate::bridge::UiCommand;
use crate::domain::{
    ActiveCallParticipant, ActiveCallState, CallPhaseUi, ChatId, ContactInfo, UserId,
    parse_call_link_token,
};
use crate::theme::WhatsAppTheme;
use crate::ui::active_call_video;
use crate::ui::format::phone_display;
use crate::ui::state::{AppUiState, CallEvent};
use crate::ui::typo;
use crate::ui::widgets::initials_of;

pub static VOICE_CALL_ICON: Icon = Icon {
    name: "wa-voice-call",
    view: 16.0,
    body: r#"<path d="M4.2 2.3c.3-.3.9-.3 1.2.1l1.5 2.1c.3.4.2.9-.2 1.2l-.8.7a8.4 8.4 0 0 0 2.7 2.7l.7-.8c.3-.4.8-.5 1.2-.2l2.1 1.5c.4.3.4.9.1 1.2l-1 1c-.4.4-1 .6-1.5.5-4.4-.6-8-4.2-8.6-8.6-.1-.5.1-1.1.5-1.5l1.1-1Z" fill="currentColor"/>"#,
};

pub static VIDEO_CALL_ICON: Icon = Icon {
    name: "wa-video-call",
    view: 16.0,
    body: r#"<rect x="1.5" y="3.5" width="9" height="9" rx="2" fill="none" stroke="currentColor" stroke-width="1.5"/><path d="M10.5 7l4-2v6l-4-2" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"/>"#,
};

pub static CALL_LINK_ICON: Icon = Icon {
    name: "wa-call-link",
    view: 16.0,
    body: r#"<path d="M6.5 9.5a3 3 0 0 0 4.2 0l2.1-2.1a3 3 0 1 0-4.2-4.2l-.8.8M9.5 6.5a3 3 0 0 0-4.2 0L3.2 8.6a3 3 0 0 0 4.2 4.2l.8-.8" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>"#,
};

pub static HANGUP_ICON: Icon = Icon {
    name: "wa-call-hangup",
    view: 16.0,
    body: r#"<path d="M1.7 9.4c3.2-2.6 9.4-2.6 12.6 0l.3.3c.4.4.4 1 .1 1.4l-1.2 1.2c-.3.3-.8.4-1.2.2l-1.6-.8c-.4-.2-.6-.6-.6-1v-.9c-1.4-.4-3-.4-4.4 0v.9c0 .4-.2.8-.6 1l-1.6.8c-.4.2-.9.1-1.2-.2L1.3 11.1c-.3-.4-.3-1 .1-1.4l.3-.3Z" fill="currentColor"/>"#,
};

static SPEAKER_ICON: Icon = Icon {
    name: "wa-call-speaker",
    view: 16.0,
    body: r#"<path d="M2 6h2.2L7.5 3.3v9.4L4.2 10H2a.8.8 0 0 1-.8-.8V6.8A.8.8 0 0 1 2 6ZM10.2 5.4a3.8 3.8 0 0 1 0 5.2M12.4 3.4a6.4 6.4 0 0 1 0 9.2" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub fn call_link_icon() -> &'static Icon {
    &CALL_LINK_ICON
}

pub fn open_call_link_dialog(s: &mut AppUiState) {
    s.close_new_chat();
    s.calls_step(CallEvent::OpenLinkDialog);
}

pub fn close_call_link_dialog(s: &mut AppUiState) {
    s.calls_step(CallEvent::CloseLinkDialog);
}

pub fn create_call_link(s: &mut AppUiState, is_video: bool) {
    s.calls_step(CallEvent::CreateCallLink { is_video });
}

pub fn submit_join_call_link(s: &mut AppUiState) {
    let Some(dialog) = s.calls.link_dialog.state() else {
        return;
    };
    let value = dialog.input.text.trim().to_owned();
    if value.is_empty() {
        s.push_toast("Paste a WhatsApp call link or token", true);
        return;
    }
    if parse_call_link_token(&value).is_none() {
        s.push_toast("Enter a valid WhatsApp call link", true);
        return;
    }
    s.dispatch(UiCommand::JoinCallLink {
        url_or_token: value,
    });
    close_call_link_dialog(s);
}

pub fn format_call_elapsed(secs: u64) -> String {
    format!("{:02}:{:02}", secs / 60, secs % 60)
}

pub fn call_status_label(call: &ActiveCallState, elapsed_secs: u64) -> String {
    match call.phase {
        CallPhaseUi::Dialing => "Calling…".to_owned(),
        CallPhaseUi::Ringing => "Ringing…".to_owned(),
        CallPhaseUi::Connecting => "Connecting…".to_owned(),
        CallPhaseUi::Connected => format_call_elapsed(elapsed_secs),
        CallPhaseUi::Reconnecting => "Reconnecting…".to_owned(),
        CallPhaseUi::Ended => "Call ended".to_owned(),
    }
}

fn is_unknown_label(name: &str) -> bool {
    let trimmed = name.trim();
    trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("unknown")
        || trimmed.eq_ignore_ascii_case("unknown caller")
}

fn is_raw_lid_label(jid: &str, label: &str) -> bool {
    let trimmed = label.trim();
    let local = jid.split('@').next().unwrap_or(jid);
    if jid.ends_with("@lid") && (trimmed.is_empty() || trimmed == local) {
        return true;
    }
    trimmed.len() >= 10 && trimmed.bytes().all(|byte| byte.is_ascii_digit())
}

fn is_raw_phone_label(label: &str, phone: Option<&str>) -> bool {
    let trimmed = label.trim();
    if trimmed.is_empty() {
        return false;
    }
    let digits: String = trimmed.chars().filter(char::is_ascii_digit).collect();
    let phone_chars = trimmed
        .chars()
        .all(|ch| ch.is_ascii_digit() || matches!(ch, '+' | ' ' | '-' | '(' | ')' | '.'));
    if !phone_chars || digits.len() < 7 {
        return false;
    }
    if let Some(phone) = phone {
        let phone_digits: String = phone.chars().filter(char::is_ascii_digit).collect();
        if !phone_digits.is_empty()
            && (phone_digits == digits
                || phone_digits.ends_with(&digits)
                || digits.ends_with(&phone_digits))
        {
            return true;
        }
    }
    trimmed.starts_with('+') || digits.len() >= 10
}

fn prefixed_push_name(name: &str) -> Option<String> {
    let trimmed = name.trim().trim_start_matches('~').trim();
    (!trimmed.is_empty()).then(|| format!("~ {trimmed}"))
}

fn phone_from_label(label: &str) -> Option<String> {
    let trimmed = label.trim();
    if !trimmed.starts_with('+') {
        return None;
    }
    let digits: String = trimmed.chars().filter(char::is_ascii_digit).collect();
    let phone_chars = trimmed
        .chars()
        .all(|ch| ch.is_ascii_digit() || matches!(ch, '+' | ' ' | '-' | '(' | ')' | '.'));
    (phone_chars && (7..=15).contains(&digits.len())).then(|| phone_display(&format!("+{digits}")))
}

fn active_call_phone(chat: &ChatId, contact: Option<&ContactInfo>) -> Option<String> {
    if let Some(local) = chat.as_str().strip_suffix("@s.whatsapp.net")
        && !local.is_empty()
        && local.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Some(phone_display(&format!("+{local}")));
    }
    contact
        .and_then(|contact| contact.phone.as_deref())
        .map(str::trim)
        .filter(|phone| !phone.is_empty())
        .map(|phone| phone_display(&format!("+{}", phone.trim_start_matches('+'))))
}

fn active_call_direct_title(
    s: &AppUiState,
    peer_chat: Option<&ChatId>,
    fallback_name: &str,
    unknown_label: &str,
) -> String {
    let peer_jid = peer_chat.map_or("", ChatId::as_str);
    let peer_user = peer_chat.map(|chat| UserId::new(chat.as_str()));
    if let Some(user) = peer_user.as_ref()
        && s.session.own_user_id.as_ref() == Some(user)
    {
        return "You".to_owned();
    }
    let contact = peer_user
        .as_ref()
        .and_then(|user| s.contacts.items.get(user));
    if let Some(saved_name) = contact
        .and_then(|contact| contact.name.as_deref())
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        return phone_display(saved_name);
    }
    let phone = peer_chat.and_then(|chat| active_call_phone(chat, contact));
    let push_name = contact
        .and_then(|contact| contact.push_name.as_deref())
        .map(str::trim)
        .filter(|name| {
            !is_unknown_label(name)
                && !is_raw_lid_label(peer_jid, name)
                && !is_raw_phone_label(name, phone.as_deref())
        })
        .and_then(prefixed_push_name);
    if let Some(name) = push_name {
        return name;
    }
    if let Some(chat) = peer_chat
        && let Some(title) = s
            .chat_by_id(chat)
            .map(|summary| summary.title.trim())
            .filter(|title| {
                !is_unknown_label(title)
                    && !is_raw_lid_label(peer_jid, title)
                    && !is_raw_phone_label(title, phone.as_deref())
            })
    {
        return phone_display(title);
    }
    let fallback = fallback_name.trim();
    if let Some(phone) = phone_from_label(fallback) {
        return phone;
    }
    if !is_unknown_label(fallback)
        && !is_raw_lid_label(peer_jid, fallback)
        && !is_raw_phone_label(fallback, phone.as_deref())
        && let Some(name) = prefixed_push_name(fallback)
    {
        return name;
    }
    if let Some(phone) = phone {
        return phone;
    }
    unknown_label.to_owned()
}

pub fn active_call_title(s: &AppUiState, call: &ActiveCallState) -> String {
    let raw_title = call.title.trim();
    let peer_chat = call.peer_chat.as_ref();
    let peer_jid = peer_chat.map_or("", ChatId::as_str);
    if call.is_group {
        if let Some(chat) = peer_chat {
            if let Some(subject) = s
                .groups
                .group_info
                .get(chat)
                .map(|info| info.subject.trim())
                .filter(|subject| !subject.is_empty() && !is_raw_lid_label(chat.as_str(), subject))
            {
                return phone_display(subject);
            }
            if let Some(title) = s
                .chat_by_id(chat)
                .map(|summary| summary.title.trim())
                .filter(|title| !is_unknown_label(title) && !is_raw_lid_label(chat.as_str(), title))
            {
                return phone_display(title);
            }
        }
        if !is_unknown_label(raw_title) && !is_raw_lid_label(peer_jid, raw_title) {
            return phone_display(raw_title);
        }
        return "Group call".to_owned();
    }
    active_call_direct_title(s, peer_chat, raw_title, "Unknown caller")
}

fn active_call_participant_name(s: &AppUiState, participant: &ActiveCallParticipant) -> String {
    let user = &participant.user_id;
    if s.session.own_user_id.as_ref() == Some(user) {
        return "You".to_owned();
    }
    if let Some(saved_name) = s
        .contacts
        .items
        .get(user)
        .and_then(|contact| contact.name.as_deref())
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        return phone_display(saved_name);
    }
    let jid = user.as_str();
    let raw = participant.name.trim();
    if let Some(phone) = phone_from_label(raw) {
        return phone;
    }
    if !raw.is_empty() && !is_raw_lid_label(jid, raw) && !is_raw_phone_label(raw, None) {
        return phone_display(raw);
    }
    let chat = ChatId::new(jid);
    let resolved = active_call_direct_title(s, Some(&chat), "", "Unknown");
    if resolved != "Unknown" {
        resolved
    } else if raw.eq_ignore_ascii_case("you") {
        "You".to_owned()
    } else {
        "Unknown".to_owned()
    }
}

fn field(t: &WhatsAppTheme, label: &str, input: El) -> El {
    col()
        .w_full()
        .gap(5.0)
        .child(
            text(label.to_owned())
                .font(typo::CAPTION_STRONG)
                .color(t.text_secondary),
        )
        .child(input)
}

pub fn overlays(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    call_link_overlay(s, t, layer);
}

fn call_link_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.calls.link_dialog.state() else {
        return;
    };
    let k = &t.kit;
    let input = TextInput::new(&dialog.input)
        .placeholder("https://call.whatsapp.com/voice/...")
        .label("Call link or token")
        .clear_button()
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| s.calls.link_dialog.input_mut())
        .on_submit(|s: &mut AppUiState, _tx| submit_join_call_link(s))
        .on_action(|s: &mut AppUiState, _tx| {
            if let Some(input) = s.calls.link_dialog.input_mut() {
                *input = TextEdit::default();
            }
        })
        .on_key(|s: &mut AppUiState, key, _tx| match key.key {
            Key::Escape => {
                close_call_link_dialog(s);
                true
            }
            _ => false,
        })
        .build(k)
        .key("call-link-input");
    let create_row = row()
        .w_full()
        .gap(8.0)
        .child(
            Button::new("Voice call link")
                .variant(ButtonVariant::Outline)
                .icon(&VOICE_CALL_ICON)
                .on_press(|s: &mut AppUiState| create_call_link(s, false))
                .build(k)
                .key("call-link-create-voice"),
        )
        .child(
            Button::new("Video call link")
                .variant(ButtonVariant::Outline)
                .icon(&VIDEO_CALL_ICON)
                .on_press(|s: &mut AppUiState| create_call_link(s, true))
                .build(k)
                .key("call-link-create-video"),
        );
    let mut body = col()
        .w_full()
        .gap(12.0)
        .child(
            text("Start a call link")
                .font(typo::SECTION)
                .color(t.text_secondary),
        )
        .child(
            text("Create a reusable link anyone on WhatsApp can use to join.")
                .font(typo::CAPTION)
                .color(t.text_secondary)
                .wrap()
                .w_full(),
        )
        .child(create_row);
    if let Some(url) = &dialog.created_url {
        let copy_url = url.clone();
        let ready = if dialog.created_is_video {
            "Video call link ready"
        } else {
            "Voice call link ready"
        };
        body = body.child(
            col()
                .key("call-link-created")
                .w_full()
                .gap(6.0)
                .padding(10.0)
                .radius(10.0)
                .fill(t.accent.alpha(0.10))
                .child(text(ready).font(typo::CAPTION_STRONG).color(t.accent_ink))
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(
                            text(url.clone())
                                .key("call-link-created-url")
                                .font(typo::UI)
                                .color(t.text)
                                .grow(1.0)
                                .shrink()
                                .min_w(0.0)
                                .truncate(),
                        )
                        .child(
                            Button::new("Copy")
                                .variant(ButtonVariant::Outline)
                                .icon(&glyphs::COPY)
                                .on_press(move |_s: &mut AppUiState, tx: &mut Tx| {
                                    tx.copy(copy_url.clone());
                                })
                                .build(k)
                                .key("call-link-copy"),
                        ),
                ),
        );
    }
    body = body
        .child(rune::rule(1.0, t.separator))
        .child(
            text("Join a call")
                .font(typo::SECTION)
                .color(t.text_secondary),
        )
        .child(field(t, "Call link or token", input).key("call-link-input-field"))
        .child(
            text("Paste a WhatsApp voice or video call link, or its token")
                .key("call-link-hint")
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
                .on_press(close_call_link_dialog)
                .build(k)
                .key("call-link-cancel"),
        )
        .child(
            Button::new("Join call")
                .variant(ButtonVariant::Submit)
                .disabled(!can_join)
                .on_press(submit_join_call_link)
                .build(k)
                .key("call-link-join"),
        );
    Dialog::new("call-link", "Call link")
        .open(true)
        .width(460.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(close_call_link_dialog)
        .build(k, layer);
}

pub fn active_call_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(call) = s.calls.active.call() else {
        return;
    };
    let k = &t.kit;
    let title = active_call_title(s, call);
    let status = call_status_label(call, s.calls.active.elapsed_secs());
    let status_color = if call.phase == CallPhaseUi::Connected {
        t.accent
    } else {
        t.text_secondary
    };
    let avatar = el()
        .size(34.0, 34.0)
        .radius(17.0)
        .center()
        .fill(t.accent.alpha(if t.dark { 0.20 } else { 0.14 }))
        .child(
            text(initials_of(&title))
                .font(typo::META_STRONG)
                .color(t.accent_ink),
        );
    let muted = call.muted;
    let speaker_muted = call.speaker_muted;
    let group = call.is_group;
    let link_url = call.call_link_url.clone();
    let participants = call.participants.clone();
    let call_video = active_call_video::shows_video(call);
    let toggle_button = || {
        IconButton::new(if s.calls.active.is_expanded() {
            &glyphs::CHEVRON_DOWN
        } else {
            &glyphs::CHEVRON_UP
        })
        .variant(IconButtonVariant::GhostMuted)
        .label(if s.calls.active.is_expanded() {
            "Minimize call"
        } else {
            "Expand call"
        })
        .on_press(|s: &mut AppUiState| {
            s.calls_step(CallEvent::ToggleExpanded);
        })
        .build(k)
        .key("call-toggle-expand")
    };
    if s.calls.active.is_expanded() {
        let mic_button = Button::new(if muted { "Unmute mic" } else { "Mute mic" })
            .variant(if muted {
                ButtonVariant::Submit
            } else {
                ButtonVariant::Ghost
            })
            .on_press(move |s: &mut AppUiState| {
                s.dispatch(UiCommand::SetCallMuted(!muted));
            })
            .build(k)
            .key("call-toggle-mute");
        let speaker_button = Button::new(if speaker_muted {
            "Unmute speaker"
        } else {
            "Mute speaker"
        })
        .variant(if speaker_muted {
            ButtonVariant::Submit
        } else {
            ButtonVariant::Ghost
        })
        .on_press(move |s: &mut AppUiState| {
            s.dispatch(UiCommand::SetCallSpeakerMuted(!speaker_muted));
        })
        .build(k)
        .key("call-toggle-speaker");
        let hangup = Button::new("Hang Up")
            .variant(ButtonVariant::Danger)
            .icon(&HANGUP_ICON)
            .on_press(|s: &mut AppUiState| s.dispatch(UiCommand::HangUpCall))
            .build(k)
            .key("call-hangup");
        let header = row()
            .w_full()
            .gap(10.0)
            .center_y()
            .child(avatar)
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .gap(2.0)
                    .child(
                        text(title.clone())
                            .key("active-call-title")
                            .font(typo::ROW_TITLE)
                            .color(t.text)
                            .truncate(),
                    )
                    .child(
                        text(status.clone())
                            .key("call-status")
                            .font(typo::CAPTION)
                            .color(status_color)
                            .truncate(),
                    ),
            )
            .child(toggle_button());
        let mut body = col().w_full().gap(10.0).child(header);
        if call_video {
            body = body.child(active_call_video::remote_stage(s, t, call, &title));
        }
        if group {
            let mut list = col()
                .key("call-participants")
                .w_full()
                .gap(4.0)
                .padding(8.0)
                .radius(10.0)
                .fill(t.text.alpha(if t.dark { 0.04 } else { 0.03 }));
            if participants.is_empty() {
                list = list.child(
                    text("Waiting for participants…")
                        .font(typo::CAPTION)
                        .color(t.text_secondary),
                );
            } else {
                for participant in &participants {
                    let name = active_call_participant_name(s, participant);
                    let note = if participant.muted {
                        "Muted"
                    } else if !participant.connected {
                        "Connecting"
                    } else {
                        ""
                    };
                    let mut line = row()
                        .key(format!("call-participant-{}", participant.user_id))
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(
                            el().size(8.0, 8.0)
                                .radius(4.0)
                                .fill(if participant.connected {
                                    t.accent
                                } else {
                                    t.text_secondary.alpha(0.5)
                                }),
                        )
                        .child(
                            text(name)
                                .font(typo::UI)
                                .color(t.text)
                                .grow(1.0)
                                .shrink()
                                .min_w(0.0)
                                .truncate(),
                        );
                    if !note.is_empty() {
                        line = line.child(
                            text(note.to_owned())
                                .font(typo::META)
                                .color(t.text_secondary),
                        );
                    }
                    list = list.child(line);
                }
            }
            body = body.child(list);
        }
        if let Some(url) = link_url {
            body = body.child(
                text(url)
                    .key("active-call-link-url")
                    .font(typo::CAPTION)
                    .color(t.link)
                    .truncate(),
            );
        }
        if let Some(prompt) = active_call_video::upgrade_prompt(s, t, call) {
            body = body.child(prompt);
        }
        body = body
            .child(
                row()
                    .w_full()
                    .gap(6.0)
                    .center_y()
                    .child(mic_button)
                    .child(speaker_button)
                    .child(hangup),
            );
        if let Some(camera) = active_call_video::expanded_camera_button(s, t, call) {
            body = body.child(row().w_full().child(camera));
        }
        body = body.child(
            row().w_full().child(
                Button::new("Create / Join call link")
                    .variant(ButtonVariant::Ghost)
                    .icon(&CALL_LINK_ICON)
                    .on_press(open_call_link_dialog)
                    .build(k)
                    .key("active-call-link"),
            ),
        );
        layer.push(
            el().key("active-call-overlay")
                .pin(None, None, Some(24.0), Some(24.0))
                .child(
                    col()
                        .key("active-call-expanded")
                        .w(if call_video { 420.0 } else { 360.0 })
                        .padding(14.0)
                        .radius(16.0)
                        .gap(10.0)
                        .fill(t.tok.card)
                        .border(1.0, t.separator)
                        .shadow(8.0, 28.0, rune::Color::BLACK.alpha(0.32))
                        .child(body),
                ),
        );
    } else {
        let mic_button = IconButton::new(&glyphs::MIC)
            .variant(if muted {
                IconButtonVariant::Submit
            } else {
                IconButtonVariant::GhostMuted
            })
            .pressed(muted)
            .label(if muted {
                "Unmute microphone"
            } else {
                "Mute microphone"
            })
            .on_press(move |s: &mut AppUiState| {
                s.dispatch(UiCommand::SetCallMuted(!muted));
            })
            .build(k)
            .key("call-toggle-mute");
        let speaker_button = IconButton::new(&SPEAKER_ICON)
            .variant(if speaker_muted {
                IconButtonVariant::Submit
            } else {
                IconButtonVariant::GhostMuted
            })
            .pressed(speaker_muted)
            .label(if speaker_muted {
                "Unmute speaker"
            } else {
                "Mute speaker"
            })
            .on_press(move |s: &mut AppUiState| {
                s.dispatch(UiCommand::SetCallSpeakerMuted(!speaker_muted));
            })
            .build(k)
            .key("call-toggle-speaker");
        let hangup = IconButton::new(&HANGUP_ICON)
            .variant(IconButtonVariant::Danger)
            .label("Hang Up")
            .on_press(|s: &mut AppUiState| s.dispatch(UiCommand::HangUpCall))
            .build(k)
            .key("call-hangup");
        let mut compact = row()
            .key("active-call-compact")
            .w(if call_video { 400.0 } else { 360.0 })
            .padding(10.0)
            .radius(16.0)
            .gap(8.0)
            .center_y()
            .fill(t.tok.card)
            .border(1.0, t.separator)
            .shadow(8.0, 28.0, rune::Color::BLACK.alpha(0.32))
            .child(avatar)
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .gap(1.0)
                    .child(
                        text(title)
                            .key("active-call-title")
                            .font(typo::ROW_TITLE)
                            .color(t.text)
                            .truncate(),
                    )
                    .child(
                        text(active_call_video::compact_status(call, &status))
                            .key("call-status")
                            .font(typo::CAPTION)
                            .color(status_color)
                            .truncate(),
                    ),
            )
            .child(mic_button)
            .child(speaker_button);
        if let Some(camera) = active_call_video::compact_camera_button(s, t, call) {
            compact = compact.child(camera);
        }
        compact = compact.child(toggle_button()).child(hangup);
        layer.push(
            el().key("active-call-overlay")
                .pin(None, None, Some(24.0), Some(24.0))
                .child(compact),
        );
    }
}
