use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocationLookupPhase {
    Idle,
    Requesting,
    Failed(String),
}

pub struct LocationDialogState {
    pub input: TextEdit,
    pub name: TextEdit,
    pub address: TextEdit,
    pub error: Option<String>,
    pub lookup: LocationLookupPhase,
}

impl LocationDialogState {
    pub fn new(input: TextEdit) -> Self {
        Self {
            input,
            name: TextEdit::default(),
            address: TextEdit::default(),
            error: None,
            lookup: LocationLookupPhase::Idle,
        }
    }

    pub fn is_looking_up(&self) -> bool {
        self.lookup == LocationLookupPhase::Requesting
    }
}

impl AppUiState {
    pub fn poll_location_lookup(&mut self) -> bool {
        let outcome = match &self.runtime.location_lookup {
            Some(rx) => match rx.try_recv() {
                Ok(Ok(coords)) => Some(Ok(coords)),
                Ok(Err(message)) => Some(Err(message)),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(Err(
                    "Couldn't get your current location. Try again.".to_owned(),
                )),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
            },
            None => None,
        };
        let Some(outcome) = outcome else {
            return false;
        };
        self.runtime.location_lookup = None;
        let Some(dialog) = self.composer.create_location_dialog.as_mut() else {
            return true;
        };
        match outcome {
            Ok(coords) => {
                dialog.input = TextEdit::new(coords.formatted());
                dialog.error = None;
                dialog.lookup = LocationLookupPhase::Idle;
            }
            Err(message) => {
                dialog.error = Some(message.clone());
                dialog.lookup = LocationLookupPhase::Failed(message);
            }
        }
        true
    }

    pub fn location_dialog_parsed(&self) -> Option<Result<Coordinates, LocationParseError>> {
        let dialog = self.composer.create_location_dialog.as_ref()?;
        let input = dialog.input.text.trim();
        (!input.is_empty()).then(|| parse_location_input(input))
    }
}
