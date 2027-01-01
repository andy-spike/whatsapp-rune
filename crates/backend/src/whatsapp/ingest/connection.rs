use super::*;
use crate::whatsapp::errors;

pub fn handle_connection_event(core: &Core, event: &Event) -> Option<Vec<Signal>> {
    match event {
        Event::PairingQrCode(qr) => {
            state(core, ConnectionState::Linking);
            core.linking_event(LinkingEvent::QrCode {
                data: qr.code.clone(),
                expires_at: now() + qr.timeout.as_secs() as i64,
            });
        }
        Event::PairingCode(pairing) => {
            state(core, ConnectionState::Linking);
            core.linking_event(LinkingEvent::PromptCode {
                code: pairing.code.clone(),
            });
        }
        Event::PairingCodeError(failure) => {
            let text = failure.error.to_string();
            if text.to_ascii_lowercase().contains("already") {
                return Some(Vec::new());
            }
            tracing::warn!(error = %text, "pairing code request failed");
            core.linking_event(LinkingEvent::CodeFailed {
                already_linked: false,
            });
            auth(
                core,
                AuthPrompt::Error(errors::friendly_action_error(
                    "Couldn't get a pairing code. Try again.",
                    &text,
                )),
            );
        }
        Event::PairingCodeRefresh(refresh) => {
            core.linking_event(LinkingEvent::CancelCode);
            state(core, ConnectionState::Linking);
            return Some(vec![Signal::PairingCodeRefresh {
                force_manual: refresh.force_manual,
            }]);
        }
        Event::PairingQrCodesExhausted(_) => {
            auth(
                core,
                AuthPrompt::Error("The QR code expired. Try linking again.".into()),
            );
            state(core, ConnectionState::Unlinked);
            return Some(vec![Signal::Ended]);
        }
        Event::QrScannedWithoutMultidevice(_) => auth(
            core,
            AuthPrompt::Error("Update WhatsApp on your phone to link this device.".into()),
        ),
        Event::PairPasskeyRequest(_) => auth(
            core,
            AuthPrompt::Error(
                "This account uses a passkey, which this app can't verify yet. Link with the QR code or phone number code instead."
                    .into(),
            ),
        ),
        Event::PairPasskeyConfirmation(_) | Event::PairPasskeyError(_) => auth(
            core,
            AuthPrompt::Error(
                "Passkey verification didn't complete. Link with the QR code or phone number code instead."
                    .into(),
            ),
        ),
        Event::PairSuccess(paired) => {
            match core.account_owner_mismatch(Some(&paired.id), Some(&paired.lid)) {
                Err(()) => {
                    core.set_quarantined(true);
                    core.error(
                        None,
                        "Couldn't verify the existing local account. Disconnecting to keep accounts separate.",
                    );
                    return Some(ended(core, "Couldn't verify local account owner"));
                }
                Ok(Some(prompt)) => {
                    core.set_quarantined(true);
                    return Some(vec![Signal::AccountSwitchConfirmRequired {
                        pn: Some(paired.id.to_non_ad_string()),
                        lid: Some(paired.lid.to_non_ad_string()),
                        prompt,
                    }]);
                }
                Ok(None) => match core.ensure_account_owner(Some(&paired.id), Some(&paired.lid)) {
                    core::AccountOwnerOutcome::WipeFailed => {
                        core.error(
                            None,
                            "Couldn't erase the previous account's data. Disconnecting to keep accounts separate.",
                        );
                        return Some(ended(core, "Couldn't switch accounts safely"));
                    }
                    core::AccountOwnerOutcome::Switched => {
                        core.reset_linking();
                        auth(core, AuthPrompt::None);
                        return Some(vec![Signal::AccountSwitched, Signal::Paired]);
                    }
                    core::AccountOwnerOutcome::Matched => {
                        core.reset_linking();
                        auth(core, AuthPrompt::None);
                        return Some(vec![Signal::Paired]);
                    }
                },
            }
        }
        Event::PairError(failure) => {
            let text = failure.error.to_string();
            tracing::warn!(error = %text, "linking failed");
            auth(
                core,
                AuthPrompt::Error(errors::friendly_action_error(
                    "Linking failed. Try again.",
                    &text,
                )),
            );
        }
        Event::Connected(_) => {
            tracing::info!("connected to WhatsApp");
            auth(core, AuthPrompt::None);
            return Some(vec![Signal::Connected]);
        }
        Event::Disconnected(disconnected) => {
            let raw = disconnected.reason.to_string();
            tracing::warn!(reason = %raw, "connection dropped");
            state(
                core,
                ConnectionState::Disconnected {
                    reason: errors::friendly_disconnect_reason(&raw),
                },
            );
            return Some(vec![Signal::Disconnected]);
        }
        Event::LoggedOut(info) => {
            use whatsapp_rust::types::events::ConnectFailureReason;
            let (remove_session, reason) = match info.reason {
                ConnectFailureReason::AccountLocked => (
                    false,
                    "Your WhatsApp account is temporarily restricted. Your local chats were kept.",
                ),
                ConnectFailureReason::UnknownLogout => (
                    false,
                    "WhatsApp closed this session. Try reconnecting or linking again; your local chats were kept.",
                ),
                _ => (
                    true,
                    "This device was unlinked from WhatsApp. Link again to resume; your local chats were kept.",
                ),
            };
            return Some(vec![Signal::ServerLoggedOut {
                reason: reason.to_owned(),
                remove_session,
            }]);
        }
        Event::StreamReplaced(_) => return Some(ended(core, "WhatsApp was opened somewhere else")),
        Event::ConnectFailure(failure) => {
            let raw = format!("Connection refused ({:?})", failure.reason);
            tracing::warn!(reason = %raw, "could not connect to WhatsApp");
            let reason = errors::friendly_disconnect_reason(&raw);
            if failure.reason.should_reconnect() {
                state(core, ConnectionState::Disconnected { reason });
                return Some(vec![Signal::Disconnected]);
            } else {
                return Some(ended(core, reason));
            }
        }
        Event::TemporaryBan(ban) => {
            tracing::warn!(code = %ban.code, "account temporarily banned");
            return Some(ended(
                core,
                format!(
                    "Your account is temporarily restricted. Try again in {} hours.",
                    ban.expire.as_secs().div_ceil(3600)
                ),
            ));
        }
        Event::ClientOutdated(_) => {
            return Some(ended(
                core,
                "This app is out of date. Update it to connect.",
            ));
        }
        _ => return None,
    }
    Some(Vec::new())
}
