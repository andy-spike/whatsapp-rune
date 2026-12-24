use super::*;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UpdateState {
    #[default]
    UpToDate,
    Available(String),
    Dismissed(String),
}

pub enum UpdateEvent {
    Found(String),
    Dismiss,
}

impl UpdateState {
    pub fn newer_version(&self) -> Option<&str> {
        match self {
            Self::UpToDate => None,
            Self::Available(version) | Self::Dismissed(version) => Some(version),
        }
    }

    pub fn step(&mut self, event: UpdateEvent) -> Effect {
        let next = match (&*self, event) {
            (Self::Dismissed(seen), UpdateEvent::Found(version)) if *seen == version => {
                return Effect::none();
            }
            (_, UpdateEvent::Found(version)) => Self::Available(version),
            (Self::Available(version), UpdateEvent::Dismiss) => Self::Dismissed(version.clone()),
            (_, UpdateEvent::Dismiss) => return Effect::none(),
        };
        let changed = *self != next;
        *self = next;
        Effect::changed(changed)
    }
}

impl AppUiState {
    pub fn updates_step(&mut self, event: UpdateEvent) -> bool {
        let effect = self.updates.step(event);
        self.apply_effect(effect)
    }
}
