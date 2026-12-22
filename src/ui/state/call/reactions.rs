use super::super::core::CALL_REACTION_WAKE_KEY;
use super::super::*;

pub const CALL_REACTION_SECS: f64 = 4.0;

pub const CALL_REACTION_LIMIT: usize = 5;

#[derive(Clone, Debug, PartialEq)]
pub struct CallReactionFloat {
    pub id: u64,
    pub participant: UserId,
    pub name: String,
    pub emoji: String,
    pub created_at: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CallReactionPickerPhase {
    #[default]
    Closed,
    Open,
}

impl CallReactionPickerPhase {
    pub fn is_open(self) -> bool {
        matches!(self, Self::Open)
    }
}

impl CallsState {
    pub(crate) fn poll_call_reactions(&mut self, now: f64, tx: &mut Tx) -> bool {
        if self.reactions.is_empty() {
            tx.cancel_wake(CALL_REACTION_WAKE_KEY);
            return false;
        }
        let mut changed = self.step(CallEvent::ExpireReactions { now }).changed;
        if self.reactions.is_empty() {
            tx.cancel_wake(CALL_REACTION_WAKE_KEY);
            return changed;
        }
        for reaction in &mut self.reactions {
            if reaction.created_at.is_none() {
                reaction.created_at = Some(now);
            }
        }
        if let Some(earliest) = self
            .reactions
            .iter()
            .filter_map(|reaction| reaction.created_at.map(|at| at + CALL_REACTION_SECS))
            .reduce(f64::min)
        {
            tx.wake_at_key(CALL_REACTION_WAKE_KEY, earliest);
        }
        changed = true;
        changed
    }
}

impl AppUiState {
    pub fn toggle_call_reaction_picker(&mut self) {
        self.calls_step(CallEvent::ToggleReactionPicker);
    }

    pub fn send_call_reaction(&mut self, emoji: String) {
        self.calls_step(CallEvent::SendReaction { emoji });
    }

    pub fn toggle_call_hand(&mut self) {
        self.calls_step(CallEvent::ToggleHandRaised);
    }
}
