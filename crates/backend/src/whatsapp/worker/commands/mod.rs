mod channels;
mod chats;
mod groups;
mod messages;

use super::*;

impl Worker {
    pub(super) async fn command(&mut self, command: UiCommand) {
        if self.core.is_quarantined() {
            match command {
                UiCommand::Connect
                | UiCommand::Logout
                | UiCommand::ReloadSettings
                | UiCommand::ResolveAccountSwitch { .. }
                | UiCommand::ResetWhatsAppSession
                | UiCommand::LoadDatabaseHealth
                | UiCommand::CheckDatabaseIntegrity
                | UiCommand::CreateDatabaseBackup
                | UiCommand::Shutdown => {}
                _ => return,
            }
        }
        let core = self.core.clone();
        let client = self.client();
        match command {
            UiCommand::Connect => self.connect().await,
            UiCommand::RequestPairingCode { phone } => self.request_pairing_code(phone).await,
            UiCommand::CancelPairingCode => {
                self.pairing_phone = None;
                if let Some(client) = client {
                    client.cancel_pair_code().await;
                }
                core.linking_event(LinkingEvent::CancelCode);
            }
            UiCommand::Logout => self.logout().await,
            UiCommand::ReloadSettings if self.core.is_quarantined() => {
                match self.core.store.get_wipe_flags() {
                    Ok(flags) if !flags.any() && self.pending_account_switch.is_some() => {}
                    Ok(flags) if !flags.any() => {
                        if let Err(error) = self.core.reload_settings() {
                            self.core.emit(BackendEvent::SettingsLoadFailed {
                                message: errors::friendly_action_error(
                                    "Couldn't load your settings. Try again.",
                                    &error,
                                ),
                            });
                        }
                    }
                    _ => {
                        let _ = self.retry_pending_wipe_and_finalize(false).await;
                    }
                }
            }
            UiCommand::LoadDatabaseHealth => self.spawn_blocking_read_unquarantined(move || {
                actions::load_database_health(&core);
            }),
            UiCommand::CheckDatabaseIntegrity => self.spawn_blocking_read_unquarantined(move || {
                actions::check_database_integrity(&core);
            }),
            UiCommand::CreateDatabaseBackup => {
                if self.core.is_quarantined() {
                    self.spawn_blocking_read_unquarantined(move || {
                        actions::load_database_health(&core);
                        core.emit(BackendEvent::Toast {
                            message: "Finish erasing the previous account before creating a backup."
                                .to_owned(),
                            is_error: true,
                        });
                    });
                } else {
                    self.spawn_blocking_read(move || {
                        actions::create_database_backup(&core);
                    });
                }
            }
            UiCommand::ResetWhatsAppSession => self.reset_whatsapp_session().await,
            UiCommand::ResolveAccountSwitch { confirm_replace } => {
                self.resolve_account_switch(confirm_replace).await;
            }
            UiCommand::Shutdown => {}
            other => self.command_chats(other, core, client).await,
        }
    }
}
