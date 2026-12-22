use super::*;
use crate::ui::state::{CameraDialogPhase, CameraEvent};

impl DesktopRuntime {
    pub(super) fn sync_camera(&mut self, s: &mut AppUiState) -> bool {
        if s.call_blocks_photo_camera() && s.camera.is_open() {
            self.stop_photo_camera();
            s.close_camera_dialog();
            return true;
        }
        let phase = s.camera.phase.clone();
        match phase {
            CameraDialogPhase::Closed
            | CameraDialogPhase::Failed { .. }
            | CameraDialogPhase::Captured { .. } => self.stop_photo_camera(),
            CameraDialogPhase::Starting => {
                if self.photo_camera_is_none() {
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
                            *self.photo_camera.lock().unwrap_or_else(|e| e.into_inner()) = Some(camera);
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
                let (error, frame, seq) = {
                    let guard = self.photo_camera.lock().unwrap_or_else(|e| e.into_inner());
                    let Some(camera) = guard.as_ref() else {
                        return false;
                    };
                    (camera.error(), camera.latest(), camera.seq())
                };
                if let Some(error) = error {
                    self.stop_photo_camera();
                    s.camera_step(CameraEvent::Failed {
                        message: error.message().to_owned(),
                    });
                    return true;
                }
                let Some(frame) = frame else {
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
                s.camera_step(CameraEvent::FirstFrame);
                true
            }
            CameraDialogPhase::Preview => {
                let (exists, error, seq, frame) = {
                    let guard = self.photo_camera.lock().unwrap_or_else(|e| e.into_inner());
                    match guard.as_ref() {
                        Some(camera) => (true, camera.error(), camera.seq(), camera.latest()),
                        None => (false, None, 0, None),
                    }
                };
                if !exists {
                    s.camera_step(CameraEvent::Failed {
                        message: "The camera stopped.".to_owned(),
                    });
                    return true;
                }
                if let Some(error) = error {
                    self.stop_photo_camera();
                    s.camera_step(CameraEvent::Failed {
                        message: error.message().to_owned(),
                    });
                    return true;
                }
                if seq == self.camera_frame_seq {
                    return false;
                }
                let Some(frame) = frame else {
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
                let result = {
                    let guard = self.photo_camera.lock().unwrap_or_else(|e| e.into_inner());
                    let Some(camera) = guard.as_ref() else {
                        s.camera_step(CameraEvent::Failed {
                            message: "The camera stopped.".to_owned(),
                        });
                        return true;
                    };
                    camera.capture_png(&self.media_cache_dir)
                };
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

    fn photo_camera_is_none(&self) -> bool {
        self.photo_camera
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_none()
    }

    pub(super) fn stop_photo_camera(&mut self) -> bool {
        if stop_shared_photo_camera(&self.photo_camera) {
            self.camera_frame_seq = 0;
            true
        } else {
            false
        }
    }
}

pub(super) fn stop_shared_photo_camera(
    shared: &Arc<Mutex<Option<crate::media::PhotoCamera>>>,
) -> bool {
    let camera = shared
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .take();
    if let Some(camera) = camera {
        camera.stop();
        true
    } else {
        false
    }
}
