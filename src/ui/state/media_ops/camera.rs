use super::super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CameraDialogPhase {
    Closed,
    Starting,
    Preview,
    Capturing,
    Captured { path: PathBuf },
    Failed { message: String },
}

impl CameraDialogPhase {
    pub fn is_open(&self) -> bool {
        !matches!(self, Self::Closed)
    }

    pub fn captured_path(&self) -> Option<&PathBuf> {
        match self {
            Self::Captured { path } => Some(path),
            _ => None,
        }
    }
}

pub enum CameraEvent {
    Open { chat: ChatId },
    FirstFrame,
    TakePhoto,
    PhotoTaken { path: PathBuf },
    Failed { message: String },
    Retake,
    Close,
}

pub struct CameraState {
    pub phase: CameraDialogPhase,
    pub chat: Option<ChatId>,
    pub preview_image: Option<Image>,
}

impl Default for CameraState {
    fn default() -> Self {
        Self {
            phase: CameraDialogPhase::Closed,
            chat: None,
            preview_image: None,
        }
    }
}

impl CameraState {
    pub fn is_open(&self) -> bool {
        self.phase.is_open()
    }

    pub fn captured_path(&self) -> Option<&PathBuf> {
        self.phase.captured_path()
    }

    pub fn step(&mut self, event: CameraEvent) -> Effect {
        match event {
            CameraEvent::Open { chat } => {
                self.phase = CameraDialogPhase::Starting;
                self.chat = Some(chat);
                self.preview_image = None;
                Effect::changed(true)
            }
            CameraEvent::FirstFrame => {
                if self.phase != CameraDialogPhase::Starting {
                    return Effect::none();
                }
                self.phase = CameraDialogPhase::Preview;
                Effect::changed(true)
            }
            CameraEvent::TakePhoto => {
                if self.phase != CameraDialogPhase::Preview {
                    return Effect::none();
                }
                self.phase = CameraDialogPhase::Capturing;
                Effect::changed(true)
            }
            CameraEvent::PhotoTaken { path } => {
                if self.phase != CameraDialogPhase::Capturing {
                    return Effect::none();
                }
                self.phase = CameraDialogPhase::Captured { path };
                self.preview_image = None;
                Effect::changed(true)
            }
            CameraEvent::Failed { message } => {
                if !self.phase.is_open() {
                    return Effect::none();
                }
                self.phase = CameraDialogPhase::Failed { message };
                self.preview_image = None;
                Effect::changed(true)
            }
            CameraEvent::Retake => {
                if !matches!(
                    self.phase,
                    CameraDialogPhase::Captured { .. } | CameraDialogPhase::Failed { .. }
                ) {
                    return Effect::none();
                }
                self.phase = CameraDialogPhase::Starting;
                self.preview_image = None;
                Effect::changed(true)
            }
            CameraEvent::Close => {
                let changed = self.phase.is_open();
                self.phase = CameraDialogPhase::Closed;
                self.chat = None;
                self.preview_image = None;
                Effect::changed(changed)
            }
        }
    }
}

impl AppUiState {
    pub fn camera_step(&mut self, event: CameraEvent) -> bool {
        let release = matches!(&event, CameraEvent::Close | CameraEvent::Retake);
        let effect = self.camera.step(event);
        let changed = self.apply_effect(effect);
        if release {
            self.release_photo_camera();
        }
        changed
    }

    pub fn call_blocks_photo_camera(&self) -> bool {
        self.calls
            .active
            .call()
            .is_some_and(crate::domain::ActiveCallState::blocks_camera)
    }

    pub fn release_photo_camera(&self) {
        if let Some(stop) = &self.runtime.stop_photo_camera {
            stop();
        }
    }

    pub fn open_camera_dialog(&mut self) -> bool {
        let Some(chat) = self.chat.active_chat.id_cloned() else {
            return false;
        };
        if self.call_blocks_photo_camera() {
            self.push_toast("End the call before using the camera", false);
            return false;
        }
        self.camera_step(CameraEvent::Open { chat })
    }

    pub fn close_camera_dialog(&mut self) {
        if let Some(path) = self.camera.captured_path().cloned() {
            remove_file_async(path);
        }
        self.camera_step(CameraEvent::Close);
    }

    pub fn retake_camera_photo(&mut self) {
        if let Some(path) = self.camera.captured_path().cloned() {
            remove_file_async(path);
        }
        self.camera_step(CameraEvent::Retake);
    }

    pub fn use_camera_photo(&mut self) -> bool {
        let Some(path) = self.camera.captured_path().cloned() else {
            return false;
        };
        let Some(chat) = self.camera.chat.clone() else {
            self.close_camera_dialog();
            return false;
        };
        if self.chat.active_chat.id() != Some(&chat) {
            self.push_toast("Photo discarded because you switched chats", false);
            self.close_camera_dialog();
            return false;
        }
        self.camera_step(CameraEvent::Close);
        self.stage_attachment_with(path, true, OutgoingMediaKind::Image, false)
    }
}
