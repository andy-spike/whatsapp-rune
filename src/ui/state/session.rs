use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PairingPhase {
    #[default]
    Qr,
    Phone,
}

impl PairingPhase {
    pub fn is_phone(self) -> bool {
        matches!(self, Self::Phone)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LinkNotice {
    #[default]
    Unread,
    Accepted,
}

pub enum SessionEvent {
    AcceptLinkNotice,
    ConnectionChanged(ConnectionState),
    AuthUpdated(AuthPrompt),
    OwnUserLoaded(UserId),
    ChoosePhone,
    ChooseQr,
    PhoneInputEdited,
    SubmitPhone,
    Connect,
    ClearAuthAndConnect,
    LoggedOut,
}

pub struct SessionState {
    pub connection: ConnectionState,
    pub auth: AuthPrompt,
    pub own_user_id: Option<UserId>,
    pub pairing: PairingPhase,
    pub link_notice: LinkNotice,
    pub phone_input: TextEdit,
    pub reachout_timelock: Option<String>,
}

impl Default for SessionState {
    fn default() -> Self {
        Self {
            connection: ConnectionState::Unlinked,
            auth: AuthPrompt::None,
            own_user_id: None,
            pairing: PairingPhase::Qr,
            link_notice: LinkNotice::Unread,
            phone_input: TextEdit::default(),
            reachout_timelock: None,
        }
    }
}

impl SessionState {
    pub fn is_pairing_phone(&self) -> bool {
        self.pairing.is_phone()
    }

    pub fn step(&mut self, event: SessionEvent) -> Effect {
        match event {
            SessionEvent::AcceptLinkNotice => {
                self.link_notice = LinkNotice::Accepted;
                if matches!(self.auth, AuthPrompt::Error(_)) {
                    return self.step(SessionEvent::ClearAuthAndConnect);
                }
                Effect::changed(true)
            }
            SessionEvent::ConnectionChanged(state) => {
                let auth_cleared = matches!(state, ConnectionState::Connected)
                    && !matches!(self.auth, AuthPrompt::None);
                if auth_cleared {
                    self.auth = AuthPrompt::None;
                }
                let changed = self.connection != state || auth_cleared;
                self.connection = state;
                Effect::changed(changed)
            }
            SessionEvent::AuthUpdated(prompt) => {
                self.auth = prompt;
                Effect::changed(true)
            }
            SessionEvent::OwnUserLoaded(user) => {
                let changed = self.own_user_id.as_ref() != Some(&user);
                self.own_user_id = Some(user);
                Effect::changed(changed)
            }
            SessionEvent::ChoosePhone => {
                self.pairing = PairingPhase::Phone;
                self.phone_input.focused = true;
                Effect::changed(true)
            }
            SessionEvent::ChooseQr => {
                self.pairing = PairingPhase::Qr;
                self.phone_input = TextEdit::default();
                if matches!(self.auth, AuthPrompt::PairingCode { .. }) {
                    self.auth = AuthPrompt::None;
                }
                Effect::changed(true).command(UiCommand::CancelPairingCode)
            }
            SessionEvent::PhoneInputEdited => {
                if !self.pairing.is_phone() {
                    return Effect::none();
                }
                let kept: String = self
                    .phone_input
                    .text
                    .chars()
                    .filter(|c| c.is_ascii_digit() || " +-().".contains(*c))
                    .collect();
                let mut changed = false;
                if kept != self.phone_input.text {
                    self.phone_input = TextEdit::new(kept);
                    self.phone_input.focused = true;
                    changed = true;
                }
                if matches!(self.auth, AuthPrompt::Error(_)) {
                    self.auth = AuthPrompt::None;
                    changed = true;
                }
                Effect::changed(changed)
            }
            SessionEvent::SubmitPhone => {
                let phone: String = self
                    .phone_input
                    .text
                    .chars()
                    .filter(char::is_ascii_digit)
                    .take(15)
                    .collect();
                if phone.len() < 7 {
                    self.auth = AuthPrompt::Error(
                        "Enter a valid phone number with country code (at least 7 digits)."
                            .to_owned(),
                    );
                    return Effect::changed(true);
                }
                self.auth = AuthPrompt::None;
                Effect::changed(true).command(UiCommand::RequestPairingCode { phone })
            }
            SessionEvent::Connect => Effect::none().command(UiCommand::Connect),
            SessionEvent::ClearAuthAndConnect => {
                let changed = !matches!(self.auth, AuthPrompt::None);
                self.auth = AuthPrompt::None;
                Effect::changed(changed).command(UiCommand::Connect)
            }
            SessionEvent::LoggedOut => Effect::changed(true).with_side(SideEffect::ResetAccount),
        }
    }
}

impl AppUiState {
    pub fn session_step(&mut self, event: SessionEvent) -> bool {
        let effect = self.session.step(event);
        self.apply_effect(effect)
    }
}
