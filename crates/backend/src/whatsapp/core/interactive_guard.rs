use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct InteractiveKey {
    pub chat: ChatId,
    pub message_id: MessageId,
    pub card_index: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InteractiveResponseKind {
    Single,
    Repeatable,
}

#[derive(Default)]
pub struct InteractiveGuard {
    in_flight: HashMap<InteractiveKey, InteractiveResponseKind>,
    answered: HashSet<InteractiveKey>,
    responses: HashMap<MessageId, (InteractiveKey, InteractiveResponseKind)>,
}

impl InteractiveGuard {
    pub fn claim(&mut self, key: &InteractiveKey, kind: InteractiveResponseKind) -> Result<(), &'static str> {
        if kind == InteractiveResponseKind::Single && self.answered.contains(key) {
            return Err("This option was already answered");
        }
        if self.in_flight.contains_key(key) {
            return Err("Please wait for the reply to finish sending");
        }
        self.in_flight.insert(key.clone(), kind);
        Ok(())
    }

    pub fn register_response(
        &mut self,
        response_id: MessageId,
        key: InteractiveKey,
        kind: InteractiveResponseKind,
    ) {
        self.responses.insert(response_id, (key, kind));
    }

    pub fn release_claim(&mut self, key: &InteractiveKey) {
        self.in_flight.remove(key);
    }

    pub fn finish_response(&mut self, response_id: &MessageId, success: bool) {
        let Some((key, kind)) = self.responses.remove(response_id) else {
            return;
        };
        self.in_flight.remove(&key);
        if success && kind == InteractiveResponseKind::Single {
            self.answered.insert(key);
        }
    }

    pub fn clear(&mut self) {
        self.in_flight.clear();
        self.answered.clear();
        self.responses.clear();
    }
}

impl Core {
    pub fn claim_interactive_response(
        &self,
        key: &InteractiveKey,
        kind: InteractiveResponseKind,
    ) -> Result<(), &'static str> {
        lock(&self.interactive_guard).claim(key, kind)
    }

    pub fn register_interactive_response(
        &self,
        response_id: MessageId,
        key: InteractiveKey,
        kind: InteractiveResponseKind,
    ) {
        lock(&self.interactive_guard).register_response(response_id, key, kind);
    }

    pub fn release_interactive_claim(&self, key: &InteractiveKey) {
        lock(&self.interactive_guard).release_claim(key);
    }

    pub fn finish_interactive_response(&self, response_id: &MessageId, success: bool) {
        lock(&self.interactive_guard).finish_response(response_id, success);
    }
}
