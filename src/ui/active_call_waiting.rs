use rune::{Color, El, col, el, row, text};
use rune_kit::{Button, ButtonVariant};

use crate::bridge::UiCommand;
use crate::domain::{ActiveCallParticipant, ActiveCallState, CallLocalVideoState, CallMuteState};
use crate::theme::WhatsAppTheme;
use crate::ui::active_call::active_call_participant_name;
use crate::ui::active_call_view::{call_avatar, expanded_header, fullscreen_header};
use crate::ui::state::{AppUiState, CallEvent, CallViewMode};
use crate::ui::typo;
use crate::ui::widgets::{Toggle, setting_row};

pub(super) fn waiting_cancel(t: &WhatsAppTheme) -> El {
    Button::new("Cancel")
        .variant(ButtonVariant::Outline)
        .on_press(|s: &mut AppUiState| s.dispatch(UiCommand::HangUpCall))
        .build(&t.kit)
        .key("call-waiting-cancel")
}

pub(super) fn waiting_message(t: &WhatsAppTheme) -> El {
    col()
        .key("call-waiting-message")
        .center()
        .gap(8.0)
        .child(
            text("Waiting for someone to let you in")
                .key("call-waiting-title")
                .font(typo::HEADING)
                .color(t.text)
                .align(rune::Align::Center),
        )
        .child(
            text("The host needs to approve you before you can join.")
                .font(typo::CAPTION)
                .color(t.text_secondary)
                .align(rune::Align::Center),
        )
}

pub(super) fn waiting_room_section(s: &AppUiState, t: &WhatsAppTheme, call: &ActiveCallState) -> Option<El> {
    let _ = s;
    let room = call.waiting_room.as_ref()?;
    if !room.is_admin {
        return None;
    }
    let enabled = room.approval_required;
    let toggle = Toggle::new(enabled).on_toggle(move |s: &mut AppUiState| {
        s.dispatch(UiCommand::SetCallApprovalRequired(!enabled));
    });
    let mut section = col()
        .key("call-waiting-room")
        .w_full()
        .gap(6.0)
        .padding(8.0)
        .radius(10.0)
        .fill(t.text.alpha(if t.dark { 0.04 } else { 0.03 }))
        .child(setting_row(
            t,
            "call-approval-toggle",
            "Require approval",
            Some("People joining this link wait for a host."),
            toggle,
        ));
    if room.users.is_empty() {
        section = section.child(
            text("No one is waiting")
                .key("call-waiting-empty")
                .font(typo::META)
                .color(t.text_secondary),
        );
        return Some(section);
    }
    section = section.child(
        text(format!("{} waiting", room.users.len()))
            .key("call-waiting-count")
            .font(typo::CAPTION_STRONG)
            .color(t.text_secondary),
    );
    for user in &room.users {
        let admit_user = user.user_id.clone();
        let deny_user = user.user_id.clone();
        let name = active_call_participant_name(s, &ActiveCallParticipant {
            user_id: user.user_id.clone(),
            name: user.name.clone(),
            muted: CallMuteState::Unknown,
            hand_raised: false,
            connected: true,
            call_jid: Some(user.user_id.as_str().to_owned()),
        });
        section = section.child(
            row()
                .key(format!("call-waiting-user-{}", user.user_id))
                .w_full()
                .gap(6.0)
                .center_y()
                .child(
                    text(name)
                        .font(typo::UI)
                        .color(t.text)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .truncate(),
                )
                .child(
                    Button::new("Deny")
                        .variant(ButtonVariant::Ghost)
                        .on_press(move |s: &mut AppUiState| {
                            s.dispatch(UiCommand::DenyWaitingUser {
                                user: deny_user.clone(),
                            });
                        })
                        .build(&t.kit)
                        .key(format!("call-waiting-deny-{}", user.user_id)),
                )
                .child(
                    Button::new("Admit")
                        .variant(ButtonVariant::Outline)
                        .on_press(move |s: &mut AppUiState| {
                            s.dispatch(UiCommand::AdmitWaitingUser {
                                user: admit_user.clone(),
                            });
                        })
                        .build(&t.kit)
                        .key(format!("call-waiting-admit-{}", user.user_id)),
                ),
        );
    }
    Some(section)
}

pub(super) fn waiting_overlay(
    s: &AppUiState,
    t: &WhatsAppTheme,
    call: &ActiveCallState,
    title: &str,
    status: &str,
    status_color: Color,
    layer: &mut Vec<El>,
) {
    match s.calls.active.view_mode() {
        CallViewMode::Compact => {
            let card = row()
                .w(360.0)
                .padding(10.0)
                .radius(16.0)
                .gap(8.0)
                .center_y()
                .fill(t.tok.card)
                .border(1.0, t.separator)
                .shadow(8.0, 28.0, Color::BLACK.alpha(0.32))
                .child(call_avatar(t, title, 34.0))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .gap(1.0)
                        .child(
                            text(title.to_owned())
                                .key("active-call-title")
                                .font(typo::ROW_TITLE)
                                .color(t.text)
                                .truncate(),
                        )
                        .child(
                            text(status.to_owned())
                                .key("call-status")
                                .font(typo::CAPTION)
                                .color(status_color)
                                .truncate(),
                        ),
                )
                .child(waiting_cancel(t));
            layer.push(
                el().key("active-call-overlay")
                    .pin(None, None, Some(24.0), Some(24.0))
                    .child(card),
            );
        }
        CallViewMode::Expanded => {
            let body = col()
                .w_full()
                .gap(12.0)
                .child(expanded_header(t, title, status, status_color))
                .child(waiting_message(t))
                .child(row().w_full().justify_center().child(waiting_cancel(t)));
            layer.push(
                el().key("active-call-overlay")
                    .pin(None, None, Some(24.0), Some(24.0))
                    .child(
                        col()
                            .key("active-call-expanded")
                            .w(360.0)
                            .padding(14.0)
                            .radius(16.0)
                            .gap(10.0)
                            .fill(t.tok.card)
                            .border(1.0, t.separator)
                            .shadow(8.0, 28.0, Color::BLACK.alpha(0.32))
                            .child(body),
                    ),
            );
        }
        CallViewMode::Fullscreen => {
            let body = col()
                .key("active-call-fullscreen")
                .w_full()
                .h_full()
                .min_h(0.0)
                .padding(16.0)
                .gap(10.0)
                .fill(t.chat_bg)
                .child(fullscreen_header(t, title, status, status_color))
                .child(
                    col()
                        .w_full()
                        .grow(1.0)
                        .min_h(0.0)
                        .center()
                        .gap(16.0)
                        .child(waiting_message(t))
                        .child(waiting_cancel(t)),
                );
            layer.push(
                el().key("active-call-overlay")
                    .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                    .w_full()
                    .h_full()
                    .child(body),
            );
        }
    }
    let _ = call;
}


pub(super) fn sharing_banner(t: &WhatsAppTheme, call: &ActiveCallState) -> Option<El> {
    let (message, action) = match call.local_video_state {
        CallLocalVideoState::Screen => ("You're sharing your screen", "Stop sharing"),
        CallLocalVideoState::StartingScreen { .. } => ("Starting screen share…", "Cancel"),
        _ => return None,
    };
    Some(
        row()
            .key("call-sharing-banner")
            .w_full()
            .gap(8.0)
            .center_y()
            .padding(8.0)
            .radius(10.0)
            .fill(t.accent.alpha(0.18))
            .border(1.0, t.accent.alpha(0.35))
            .child(
                text(message)
                    .key("call-sharing-banner-text")
                    .font(typo::CAPTION_STRONG)
                    .color(t.text)
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .truncate(),
            )
            .child(
                Button::new(action)
                    .variant(ButtonVariant::Outline)
                    .on_press(|s: &mut AppUiState| {
                        s.calls_step(CallEvent::StopScreenShare);
                    })
                    .build(&t.kit)
                    .key("call-sharing-stop"),
            ),
    )
}
