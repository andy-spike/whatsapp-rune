use super::super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallLinkPreviewView {
    pub request: String,
    pub info: CallLinkPreviewInfo,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CallLinkFlow {
    #[default]
    Idle,
    Previewing {
        request: String,
    },
    Previewed(CallLinkPreviewView),
}

impl CallLinkFlow {
    pub fn is_idle(&self) -> bool {
        matches!(self, Self::Idle)
    }

    pub fn is_previewing(&self) -> bool {
        matches!(self, Self::Previewing { .. })
    }

    pub fn preview(&self) -> Option<&CallLinkPreviewView> {
        match self {
            Self::Previewed(view) => Some(view),
            _ => None,
        }
    }
}

#[derive(Default)]
pub struct CallLinkDialogState {
    pub input: TextEdit,
    pub created_url: Option<String>,
    pub created_is_video: bool,
    pub flow: CallLinkFlow,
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
        match self {
            Self::Open(dialog) if dialog.flow.is_idle() => Some(&mut dialog.input),
            _ => None,
        }
    }

    pub fn is_open(&self) -> bool {
        matches!(self, Self::Open(_))
    }
}

pub fn handles_link_dialog_event(event: &CallEvent) -> bool {
    matches!(
        event,
        CallEvent::OpenLinkDialog
            | CallEvent::CloseLinkDialog
            | CallEvent::CreateCallLink { .. }
            | CallEvent::CallLinkCreated { .. }
            | CallEvent::PreviewCallLink { .. }
            | CallEvent::CallLinkPreviewFinished { .. }
            | CallEvent::JoinPreviewedCallLink
            | CallEvent::CallLinkBack
    )
}

impl CallsState {
    pub fn step_link_dialog(&mut self, event: CallEvent) -> Effect {
        match event {
            CallEvent::OpenLinkDialog => {
                self.link_dialog = CallLinkDialogPhase::Open(CallLinkDialogState::default());
                Effect::changed(true)
            }
            CallEvent::CloseLinkDialog => {
                let changed = self.link_dialog.is_open();
                self.link_dialog = CallLinkDialogPhase::Closed;
                Effect::changed(changed)
            }
            CallEvent::CreateCallLink { is_video } => {
                if let Some(dialog) = self.link_dialog.state_mut() {
                    dialog.created_url = None;
                }
                Effect::changed(true).command(UiCommand::CreateCallLink { is_video })
            }
            CallEvent::CallLinkCreated { url, is_video } => {
                if let Some(dialog) = self.link_dialog.state_mut() {
                    let changed = dialog.created_url.as_deref() != Some(url.as_str())
                        || dialog.created_is_video != is_video;
                    dialog.created_url = Some(url);
                    dialog.created_is_video = is_video;
                    Effect::changed(changed)
                } else {
                    Effect::none()
                }
            }
            CallEvent::PreviewCallLink { request } => {
                let Some(dialog) = self.link_dialog.state_mut() else {
                    return Effect::none();
                };
                if !dialog.flow.is_idle() {
                    return Effect::none();
                }
                dialog.flow = CallLinkFlow::Previewing {
                    request: request.clone(),
                };
                Effect::changed(true).command(UiCommand::PreviewCallLink {
                    url_or_token: request,
                })
            }
            CallEvent::CallLinkPreviewFinished { preview } => {
                let Some(dialog) = self.link_dialog.state_mut() else {
                    return Effect::none();
                };
                let request = match &dialog.flow {
                    CallLinkFlow::Previewing { request } => request.clone(),
                    _ => return Effect::none(),
                };
                dialog.flow = match preview {
                    Some(info) => CallLinkFlow::Previewed(CallLinkPreviewView { request, info }),
                    None => CallLinkFlow::Idle,
                };
                Effect::changed(true)
            }
            CallEvent::JoinPreviewedCallLink => {
                let Some(dialog) = self.link_dialog.state() else {
                    return Effect::none();
                };
                let Some(view) = dialog.flow.preview() else {
                    return Effect::none();
                };
                let command = UiCommand::JoinCallLink {
                    url_or_token: view.request.clone(),
                    waiting_room: view.info.approval_required,
                };
                self.link_dialog = CallLinkDialogPhase::Closed;
                Effect::changed(true).command(command)
            }
            CallEvent::CallLinkBack => {
                let Some(dialog) = self.link_dialog.state_mut() else {
                    return Effect::none();
                };
                let changed = !dialog.flow.is_idle();
                dialog.flow = CallLinkFlow::Idle;
                Effect::changed(changed)
            }
            _ => Effect::none(),
        }
    }
}
