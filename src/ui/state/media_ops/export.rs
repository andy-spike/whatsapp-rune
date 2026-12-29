use super::super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExportDialogPhase {
    Closed,
    LockedWarning { chat: ChatId },
    ScopeChoice { chat: ChatId },
    Exporting {
        export_id: u64,
        chat: ChatId,
        done: u64,
        total: u64,
    },
    Cancelling {
        export_id: u64,
        chat: ChatId,
    },
}

impl ExportDialogPhase {
    pub fn is_open(&self) -> bool {
        !matches!(self, Self::Closed)
    }

    pub fn chat(&self) -> Option<&ChatId> {
        match self {
            Self::Closed => None,
            Self::LockedWarning { chat }
            | Self::ScopeChoice { chat }
            | Self::Exporting { chat, .. }
            | Self::Cancelling { chat, .. } => Some(chat),
        }
    }
}

pub struct ExportState {
    pub phase: ExportDialogPhase,
    pub next_id: u64,
}

impl Default for ExportState {
    fn default() -> Self {
        Self {
            phase: ExportDialogPhase::Closed,
            next_id: 1,
        }
    }
}

impl ExportState {
    pub fn is_open(&self) -> bool {
        self.phase.is_open()
    }

    pub fn active_export_id(&self) -> Option<u64> {
        match &self.phase {
            ExportDialogPhase::Exporting { export_id, .. }
            | ExportDialogPhase::Cancelling { export_id, .. } => Some(*export_id),
            _ => None,
        }
    }
}

pub enum ExportEvent {
    Request {
        chat: ChatId,
        locked: bool,
    },
    ConfirmLocked,
    Cancel,
    Start {
        chat: ChatId,
        include_media: bool,
        path: PathBuf,
    },
    Progress {
        export_id: u64,
        done: u64,
        total: u64,
    },
    Finished {
        export_id: u64,
        outcome: ExportOutcome,
        locked: bool,
    },
}

impl ExportState {
    pub fn step(&mut self, event: ExportEvent) -> Effect {
        match event {
            ExportEvent::Request { chat, locked } => {
                self.phase = if locked {
                    ExportDialogPhase::LockedWarning { chat }
                } else {
                    ExportDialogPhase::ScopeChoice { chat }
                };
                Effect::changed(true)
            }
            ExportEvent::ConfirmLocked => {
                if let ExportDialogPhase::LockedWarning { chat } = &self.phase {
                    self.phase = ExportDialogPhase::ScopeChoice { chat: chat.clone() };
                    return Effect::changed(true);
                }
                Effect::none()
            }
            ExportEvent::Cancel => match &self.phase {
                ExportDialogPhase::Closed | ExportDialogPhase::Cancelling { .. } => {
                    Effect::none()
                }
                ExportDialogPhase::LockedWarning { .. }
                | ExportDialogPhase::ScopeChoice { .. } => {
                    self.phase = ExportDialogPhase::Closed;
                    Effect::changed(true)
                }
                ExportDialogPhase::Exporting {
                    export_id, chat, ..
                } => {
                    let (export_id, chat) = (*export_id, chat.clone());
                    self.phase = ExportDialogPhase::Cancelling { export_id, chat };
                    Effect::changed(true).command(UiCommand::CancelExport { export_id })
                }
            },
            ExportEvent::Start {
                chat,
                include_media,
                path,
            } => {
                let export_id = self.next_id;
                self.next_id = self.next_id.wrapping_add(1).max(1);
                self.phase = ExportDialogPhase::Exporting {
                    export_id,
                    chat: chat.clone(),
                    done: 0,
                    total: 0,
                };
                Effect::changed(true).command(UiCommand::ExportChat {
                    export_id,
                    chat,
                    include_media,
                    path,
                })
            }
            ExportEvent::Progress {
                export_id,
                done,
                total,
            } => {
                if let ExportDialogPhase::Exporting {
                    export_id: active,
                    done: current_done,
                    total: current_total,
                    ..
                } = &mut self.phase
                    && *active == export_id
                {
                    if *current_done == done && *current_total == total {
                        return Effect::none();
                    }
                    *current_done = done;
                    *current_total = total;
                    return Effect::changed(true);
                }
                Effect::none()
            }
            ExportEvent::Finished {
                export_id,
                outcome,
                locked,
            } => {
                let matches = match &self.phase {
                    ExportDialogPhase::Exporting {
                        export_id: active, ..
                    }
                    | ExportDialogPhase::Cancelling {
                        export_id: active, ..
                    } => *active == export_id,
                    _ => false,
                };
                if !matches {
                    return Effect::none();
                }
                self.phase = ExportDialogPhase::Closed;
                let effect = Effect::changed(true);
                match outcome {
                    ExportOutcome::Completed {
                        path,
                        excluded,
                        ..
                    } => {
                        let name = path
                            .file_name()
                            .and_then(|name| name.to_str())
                            .unwrap_or("chat export");
                        let message = if locked {
                            if excluded > 0 {
                                format!("Chat exported ({excluded} messages left out)")
                            } else {
                                "Chat exported".to_owned()
                            }
                        } else if excluded > 0 {
                            format!(
                                "Chat exported to {name} ({excluded} messages left out)"
                            )
                        } else {
                            format!("Chat exported to {name}")
                        };
                        effect.toast(message, false)
                    }
                    ExportOutcome::Cancelled => effect.toast("Export cancelled", false),
                    ExportOutcome::Failed(message) => effect.toast(message, true),
                }
            }
        }
    }
}

impl AppUiState {
    pub fn export_step(&mut self, event: ExportEvent) -> bool {
        let effect = self.export.step(event);
        self.apply_effect(effect)
    }

    pub fn request_export_chat(&mut self, chat: ChatId) -> bool {
        let locked = self
            .chat_by_id(&chat)
            .is_some_and(|summary| summary.locked);
        self.export_step(ExportEvent::Request { chat, locked })
    }

    pub fn confirm_locked_export(&mut self) {
        self.export_step(ExportEvent::ConfirmLocked);
    }

    pub fn start_chat_export(&mut self, chat: ChatId, include_media: bool, path: PathBuf) {
        self.export_step(ExportEvent::Start {
            chat,
            include_media,
            path,
        });
    }

    pub fn cancel_export_dialog(&mut self) {
        self.export_step(ExportEvent::Cancel);
    }
}
