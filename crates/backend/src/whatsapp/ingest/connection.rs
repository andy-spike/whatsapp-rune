use super::*;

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
            core.linking_event(LinkingEvent::CodeFailed {
                already_linked: false,
            });
            auth(
                core,
                AuthPrompt::Error(format!("Pairing code failed: {text}")),
            );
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
            AuthPrompt::Error("Passkey verification is not supported yet.".into()),
        ),
        Event::PairSuccess(paired) => {
            core.set_own(Some(&paired.id), Some(&paired.lid));
            core.reset_linking();
            auth(core, AuthPrompt::None);
            state(core, ConnectionState::Connecting);
        }
        Event::PairError(failure) => auth(
            core,
            AuthPrompt::Error(format!("Linking failed: {}", failure.error)),
        ),
        Event::Connected(_) => {
            auth(core, AuthPrompt::None);
            state(core, ConnectionState::Connected);
            return Some(vec![Signal::Connected]);
        }
        Event::Disconnected(disconnected) => {
            state(
                core,
                ConnectionState::Disconnected {
                    reason: disconnected.reason.to_string(),
                },
            );
            return Some(vec![Signal::Disconnected]);
        }
        Event::LoggedOut(_) => return Some(vec![Signal::LoggedOut]),
        Event::StreamReplaced(_) => return Some(ended(core, "WhatsApp was opened somewhere else")),
        Event::ConnectFailure(failure) => {
            let reason = format!("Connection refused ({:?})", failure.reason);
            if failure.reason.should_reconnect() {
                state(core, ConnectionState::Disconnected { reason });
                return Some(vec![Signal::Disconnected]);
            } else {
                return Some(ended(core, reason));
            }
        }
        Event::TemporaryBan(ban) => {
            return Some(ended(
                core,
                format!(
                    "Account temporarily banned for {} hours ({})",
                    ban.expire.as_secs().div_ceil(3600),
                    ban.code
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
