mod channels;
mod chats;
mod groups;
mod messages;

use super::*;

impl Worker {
    pub(super) async fn command(&mut self, command: UiCommand) {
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
            UiCommand::Shutdown => {}
            other => self.command_chats(other, core, client).await,
        }
    }
}
