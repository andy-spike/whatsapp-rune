use super::*;
use crate::ui::state::{CameraDialogPhase, CameraEvent};

impl DesktopRuntime {
    pub(super) fn sync_camera(&mut self, s: &mut AppUiState) -> bool {
        let phase = s.camera.phase.clone();
        match phase {
            CameraDialogPhase::Closed
            | CameraDialogPhase::Failed { .. }
            | CameraDialogPhase::Captured { .. } => self.stop_photo_camera(),
            CameraDialogPhase::Starting => {
                if s.calls.active.is_active() {
                    self.stop_photo_camera();
                    s.camera_step(CameraEvent::Failed {
                        message: "End the call before using the camera.".to_owned(),
                    });
                    return true;
                }
                if self.photo_camera.is_none() {
                    let source = match crate::media::photo_source_for_choice(
                        s.settings.video_camera.clone(),
                    ) {
                        Ok(source) => source,
                        Err(error) => {
                            s.camera_step(CameraEvent::Failed {
                                message: error.message().to_owned(),
                            });
                            return true;
                        }
                    };
                    let slot = crate::media::LatestFrameSlot::new();
                    slot.set_waker(self.wake.clone());
                    match crate::media::PhotoCamera::open(source, slot) {
                        Ok(camera) => {
                            self.photo_camera = Some(camera);
                            self.camera_frame_seq = 0;
                        }
                        Err(error) => {
                            s.camera_step(CameraEvent::Failed {
                                message: error.message().to_owned(),
                            });
                            return true;
                        }
                    }
                }
                let Some(camera) = &self.photo_camera else {
                    return false;
                };
                if let Some(error) = camera.error() {
                    let message = error.message().to_owned();
                    self.stop_photo_camera();
                    s.camera_step(CameraEvent::Failed { message });
                    return true;
                }
                let Some(frame) = camera.latest() else {
                    return false;
                };
                self.camera_frame_seq = camera.seq();
                let image = s.runtime.image_cache.as_ref().map(|cache| {
                    cache.rgba(frame.width, frame.height, frame.rgba.clone())
                });
                if let Some(image) = &image {
                    s.pin_image(image);
                }
                s.camera.preview_image = image;
                s.camera_step(CameraEvent::FirstFrame);
                true
            }
            CameraDialogPhase::Preview => {
                if s.calls.active.is_active() {
                    self.stop_photo_camera();
                    s.camera_step(CameraEvent::Failed {
                        message: "Camera closed because a call started.".to_owned(),
                    });
                    return true;
                }
                let Some(camera) = &self.photo_camera else {
                    s.camera_step(CameraEvent::Failed {
                        message: "The camera stopped.".to_owned(),
                    });
                    return true;
                };
                if let Some(error) = camera.error() {
                    let message = error.message().to_owned();
                    self.stop_photo_camera();
                    s.camera_step(CameraEvent::Failed { message });
                    return true;
                }
                let seq = camera.seq();
                if seq == self.camera_frame_seq {
                    return false;
                }
                let Some(frame) = camera.latest() else {
                    return false;
                };
                self.camera_frame_seq = seq;
                let image = s.runtime.image_cache.as_ref().map(|cache| {
                    cache.rgba(frame.width, frame.height, frame.rgba.clone())
                });
                if let Some(image) = &image {
                    s.pin_image(image);
                }
                s.camera.preview_image = image;
                true
            }
            CameraDialogPhase::Capturing => {
                let Some(camera) = &self.photo_camera else {
                    s.camera_step(CameraEvent::Failed {
                        message: "The camera stopped.".to_owned(),
                    });
                    return true;
                };
                let result = camera.capture_png(&self.media_cache_dir);
                self.stop_photo_camera();
                match result {
                    Ok(path) => {
                        s.camera_step(CameraEvent::PhotoTaken { path });
                    }
                    Err(error) => {
                        s.camera_step(CameraEvent::Failed {
                            message: error.message().to_owned(),
                        });
                    }
                }
                true
            }
        }
    }

    pub(super) fn stop_photo_camera(&mut self) -> bool {
        let Some(camera) = self.photo_camera.take() else {
            return false;
        };
        camera.stop();
        self.camera_frame_seq = 0;
        true
    }
}
