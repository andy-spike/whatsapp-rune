use super::super::*;
use super::super::core::sanitize_ui_error;

#[allow(clippy::large_enum_variant)]
pub enum CallEventOutcome {
    Handled(bool),
    Unhandled(BackendEvent),
}

pub fn handle_call_event(state: &mut AppUiState, event: BackendEvent) -> CallEventOutcome {
    let changed = match event {
        BackendEvent::CallLogsLoaded(calls) => state.calls_step(CallEvent::RecordsLoaded {
            calls,
            in_calls_section: state.chat_list.nav_section == NavSection::Calls,
        }),
        BackendEvent::IncomingCallRinging(alert) => {
            state.calls_step(CallEvent::IncomingRinging(alert))
        }
        BackendEvent::IncomingCallEnded { call_id, reason } => {
            state.calls_step(CallEvent::IncomingEnded {
                call_id,
                reason,
                in_calls_section: state.chat_list.nav_section == NavSection::Calls,
            })
        }
        BackendEvent::ActiveCallUpdated(call) => {
            state.calls_step(CallEvent::ActiveUpdated(call))
        }
        BackendEvent::CallReaction {
            call_id,
            participant,
            name,
            emoji,
        } => state.calls_step(CallEvent::Reaction {
            call_id,
            participant,
            name,
            emoji,
        }),
        BackendEvent::CallCamerasLoaded(cameras) => {
            state.calls_step(CallEvent::CamerasLoaded(cameras))
        }
        BackendEvent::CallLinkCreated { url, is_video } => {
            state.calls_step(CallEvent::CallLinkCreated { url, is_video })
        }
        BackendEvent::CallLinkPreviewFinished { preview } => {
            state.calls_step(CallEvent::CallLinkPreviewFinished { preview })
        }
        BackendEvent::Notify(_) => false,
        BackendEvent::Toast { message, is_error } => {
            if message == "No messages on or after that date" {
                let _ = state
                    .chat
                    .pending_jump
                    .step(PendingJumpEvent::ClearDateJump);
            }
            let message = if is_error {
                sanitize_ui_error(message)
            } else {
                message
            };
            state.push_toast(message, is_error);
            true
        }
        BackendEvent::Error { chat, message } => {
            state.fail_unacknowledged_card_answers(chat.as_ref());
            state.push_toast(sanitize_ui_error(message), true);
            true
        }
        other => return CallEventOutcome::Unhandled(other),
    };
    CallEventOutcome::Handled(changed)
}
