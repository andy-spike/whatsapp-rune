use super::super::*;

#[derive(Default)]
pub struct CallLinkDialogState {
    pub input: TextEdit,
    pub created_url: Option<String>,
    pub created_is_video: bool,
}

#[allow(clippy::large_enum_variant)]
#[derive(Default)]
pub enum CallLinkDialogPhase {
    #[default]
    Closed,
    Open(CallLinkDialogState),
}

impl CallLinkDialogPhase {
    pub fn state(&self) -> Option<&CallLinkDialogState> {
        match self {
            Self::Closed => None,
            Self::Open(dialog) => Some(dialog),
        }
    }

    pub fn state_mut(&mut self) -> Option<&mut CallLinkDialogState> {
        match self {
            Self::Closed => None,
            Self::Open(dialog) => Some(dialog),
        }
    }

    pub fn input_mut(&mut self) -> Option<&mut TextEdit> {
        self.state_mut().map(|dialog| &mut dialog.input)
    }

    pub fn is_open(&self) -> bool {
        matches!(self, Self::Open(_))
    }
}

