use std::sync::mpsc::{self, TryRecvError};

use super::*;
use crate::ui::state::{CameraDialogPhase, CameraEvent};

enum PhotoCameraSlot {
    Empty,
    Opening { generation: u64 },
    Open(crate::media::PhotoCamera),
    Capturing { generation: u64 },
}

pub(super) struct SharedPhotoCamera {
    generation: u64,
    slot: PhotoCameraSlot,
    last_stop: Option<JoinHandle<()>>,
}

impl Default for SharedPhotoCamera {
    fn default() -> Self {
        Self {
            generation: 0,
            slot: PhotoCameraSlot::Empty,
            last_stop: None,
        }
    }
}

pub(super) enum PhotoCameraWorker {
    Idle,
    Opening {
        generation: u64,
        rx: Receiver<Result<(), String>>,
    },
    Capturing {
        generation: u64,
        rx: Receiver<Result<PathBuf, String>>,
    },
}

enum FramePoll {
    Empty,
    Missing,
    Error(String),
    Frame {
        seq: u64,
        frame: Arc<whatsapp_rune_backend::media::VideoRgbaFrame>,
    },
}

enum OpenOutcome {
    Installed,
    Failed(String),
    Cancelled(crate::media::PhotoCamera),
    CancelledFailed,
}

fn spawn_camera_stop(
    prev_stop: Option<JoinHandle<()>>,
    camera: crate::media::PhotoCamera,
) -> Option<JoinHandle<()>> {
    std::thread::Builder::new()
        .name("photo-camera-stop".into())
        .spawn(move || {
            if let Some(prev) = prev_stop {
                let _ = prev.join();
            }
            camera.stop();
        })
        .ok()
}

fn join_prev_stop(shared: &Arc<Mutex<SharedPhotoCamera>>) {
    let prev = shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .last_stop
        .take();
    if let Some(handle) = prev {
        let _ = handle.join();
    }
}

fn clear_slot_if_generation(shared: &Arc<Mutex<SharedPhotoCamera>>, generation: u64) {
    let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
    let matches = guard.generation == generation
        && matches!(
            guard.slot,
            PhotoCameraSlot::Opening { generation: g }
                | PhotoCameraSlot::Capturing { generation: g }
                if g == generation
        );
    if matches {
        guard.slot = PhotoCameraSlot::Empty;
    }
}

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
            CameraDialogPhase::Starting => self.sync_camera_starting(s),
            CameraDialogPhase::Preview => self.sync_camera_preview(s),
            CameraDialogPhase::Capturing => self.sync_camera_capturing(s),
        }
    }

    fn sync_camera_starting(&mut self, s: &mut AppUiState) -> bool {
        let worker = std::mem::replace(&mut self.camera_worker, PhotoCameraWorker::Idle);
        match worker {
            PhotoCameraWorker::Opening { generation, rx } => {
                if self.current_camera_generation() != generation {
                    self.camera_frame_seq = 0;
                } else {
                    match rx.try_recv() {
                        Ok(Ok(())) => {
                            self.camera_frame_seq = 0;
                        }
                        Ok(Err(message)) => {
                            s.camera_step(CameraEvent::Failed { message });
                            return true;
                        }
                        Err(TryRecvError::Empty) => {
                            self.camera_worker = PhotoCameraWorker::Opening { generation, rx };
                            return false;
                        }
                        Err(TryRecvError::Disconnected) => {
                            clear_slot_if_generation(&self.photo_camera, generation);
                            s.camera_step(CameraEvent::Failed {
                                message: "Couldn't start the camera.".to_owned(),
                            });
                            return true;
                        }
                    }
                }
            }
            PhotoCameraWorker::Capturing { .. } | PhotoCameraWorker::Idle => {}
        }

        let poll = self.inspect_open_camera();
        match poll {
            FramePoll::Missing => {
                if self.start_camera_open(s.settings.video_camera.clone()) {
                    false
                } else {
                    s.camera_step(CameraEvent::Failed {
                        message: "Couldn't start the camera.".to_owned(),
                    });
                    true
                }
            }
            FramePoll::Error(message) => {
                self.stop_photo_camera();
                s.camera_step(CameraEvent::Failed { message });
                true
            }
            FramePoll::Empty => false,
            FramePoll::Frame { seq, frame } => {
                self.camera_frame_seq = seq;
                let image = s
                    .runtime
                    .image_cache
                    .as_ref()
                    .map(|cache| cache.rgba(frame.width, frame.height, frame.rgba.clone()));
                if let Some(image) = &image {
                    s.pin_image(image);
                }
                s.camera.preview_image = image;
                s.camera_step(CameraEvent::FirstFrame);
                true
            }
        }
    }

    fn sync_camera_preview(&mut self, s: &mut AppUiState) -> bool {
        if !matches!(self.camera_worker, PhotoCameraWorker::Idle) {
            self.camera_worker = PhotoCameraWorker::Idle;
        }
        match self.inspect_open_camera() {
            FramePoll::Missing => {
                s.camera_step(CameraEvent::Failed {
                    message: "The camera stopped.".to_owned(),
                });
                true
            }
            FramePoll::Error(message) => {
                self.stop_photo_camera();
                s.camera_step(CameraEvent::Failed { message });
                true
            }
            FramePoll::Empty => false,
            FramePoll::Frame { seq, frame } => {
                if seq == self.camera_frame_seq {
                    return false;
                }
                self.camera_frame_seq = seq;
                let image = s
                    .runtime
                    .image_cache
                    .as_ref()
                    .map(|cache| cache.rgba(frame.width, frame.height, frame.rgba.clone()));
                if let Some(image) = &image {
                    s.pin_image(image);
                }
                s.camera.preview_image = image;
                true
            }
        }
    }

    fn sync_camera_capturing(&mut self, s: &mut AppUiState) -> bool {
        let worker = std::mem::replace(&mut self.camera_worker, PhotoCameraWorker::Idle);
        match worker {
            PhotoCameraWorker::Capturing { generation, rx } => {
                if self.current_camera_generation() != generation {
                    return false;
                }
                match rx.try_recv() {
                    Ok(Ok(path)) => {
                        clear_slot_if_generation(&self.photo_camera, generation);
                        self.camera_frame_seq = 0;
                        s.camera_step(CameraEvent::PhotoTaken { path });
                        true
                    }
                    Ok(Err(message)) => {
                        clear_slot_if_generation(&self.photo_camera, generation);
                        self.camera_frame_seq = 0;
                        s.camera_step(CameraEvent::Failed { message });
                        true
                    }
                    Err(TryRecvError::Empty) => {
                        self.camera_worker = PhotoCameraWorker::Capturing { generation, rx };
                        false
                    }
                    Err(TryRecvError::Disconnected) => {
                        clear_slot_if_generation(&self.photo_camera, generation);
                        self.camera_frame_seq = 0;
                        s.camera_step(CameraEvent::Failed {
                            message: "Couldn't save the photo.".to_owned(),
                        });
                        true
                    }
                }
            }
            PhotoCameraWorker::Opening { .. } | PhotoCameraWorker::Idle => {
                if self.start_camera_capture() {
                    false
                } else {
                    s.camera_step(CameraEvent::Failed {
                        message: "The camera stopped.".to_owned(),
                    });
                    true
                }
            }
        }
    }

    fn current_camera_generation(&self) -> u64 {
        self.photo_camera
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .generation
    }

    fn inspect_open_camera(&self) -> FramePoll {
        let guard = self.photo_camera.lock().unwrap_or_else(|e| e.into_inner());
        let PhotoCameraSlot::Open(camera) = &guard.slot else {
            return FramePoll::Missing;
        };
        if let Some(error) = camera.error() {
            return FramePoll::Error(error.message().to_owned());
        }
        match camera.latest() {
            Some(frame) => FramePoll::Frame {
                seq: camera.seq(),
                frame,
            },
            None => FramePoll::Empty,
        }
    }

    fn start_camera_open(&mut self, choice: Option<String>) -> bool {
        let generation = {
            let mut guard = self.photo_camera.lock().unwrap_or_else(|e| e.into_inner());
            let next = guard.generation.wrapping_add(1);
            guard.generation = next;
            guard.slot = PhotoCameraSlot::Opening { generation: next };
            next
        };
        let (tx, rx) = mpsc::channel();
        let shared = self.photo_camera.clone();
        let wake = self.wake.clone();
        let spawned = std::thread::Builder::new()
            .name("photo-camera-open".into())
            .spawn(move || {
                join_prev_stop(&shared);
                let still_current = {
                    let guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                    guard.generation == generation
                        && matches!(guard.slot, PhotoCameraSlot::Opening { generation: g } if g == generation)
                };
                if !still_current {
                    return;
                }
                let slot = crate::media::LatestFrameSlot::new();
                slot.set_waker(wake.clone());
                let opened = crate::media::photo_source_for_choice(choice)
                    .and_then(|source| crate::media::PhotoCamera::open(source, slot))
                    .map_err(|error| error.message().to_owned());
                let outcome = {
                    let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                    let matches = guard.generation == generation
                        && matches!(guard.slot, PhotoCameraSlot::Opening { generation: g } if g == generation);
                    if matches {
                        match opened {
                            Ok(camera) => {
                                guard.slot = PhotoCameraSlot::Open(camera);
                                OpenOutcome::Installed
                            }
                            Err(message) => {
                                guard.slot = PhotoCameraSlot::Empty;
                                OpenOutcome::Failed(message)
                            }
                        }
                    } else {
                        match opened {
                            Ok(camera) => OpenOutcome::Cancelled(camera),
                            Err(_) => OpenOutcome::CancelledFailed,
                        }
                    }
                };
                match outcome {
                    OpenOutcome::Installed => {
                        let _ = tx.send(Ok(()));
                        wake();
                    }
                    OpenOutcome::Failed(message) => {
                        let _ = tx.send(Err(message));
                        wake();
                    }
                    OpenOutcome::Cancelled(camera) => {
                        camera.stop();
                    }
                    OpenOutcome::CancelledFailed => {}
                }
            });
        match spawned {
            Ok(_) => {
                self.camera_worker = PhotoCameraWorker::Opening { generation, rx };
                true
            }
            Err(_) => {
                clear_slot_if_generation(&self.photo_camera, generation);
                false
            }
        }
    }

    fn start_camera_capture(&mut self) -> bool {
        let taken = {
            let mut guard = self.photo_camera.lock().unwrap_or_else(|e| e.into_inner());
            match std::mem::replace(&mut guard.slot, PhotoCameraSlot::Empty) {
                PhotoCameraSlot::Open(camera) => {
                    let generation = guard.generation;
                    guard.slot = PhotoCameraSlot::Capturing { generation };
                    Some((generation, camera))
                }
                other => {
                    guard.slot = other;
                    None
                }
            }
        };
        let Some((generation, camera)) = taken else {
            return false;
        };
        let (tx, rx) = mpsc::channel();
        let shared = self.photo_camera.clone();
        let wake = self.wake.clone();
        let cache_dir = self.media_cache_dir.clone();
        let spawned = std::thread::Builder::new()
            .name("photo-camera-capture".into())
            .spawn(move || {
                let result = camera
                    .capture_png(&cache_dir)
                    .map_err(|error| error.message().to_owned());
                camera.stop();
                let still_current = {
                    let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                    let matches = guard.generation == generation
                        && matches!(guard.slot, PhotoCameraSlot::Capturing { generation: g } if g == generation);
                    if matches {
                        guard.slot = PhotoCameraSlot::Empty;
                    }
                    matches
                };
                if !still_current {
                    if let Ok(path) = result {
                        let _ = std::fs::remove_file(path);
                    }
                    return;
                }
                let _ = tx.send(result);
                wake();
            });
        match spawned {
            Ok(_) => {
                self.camera_worker = PhotoCameraWorker::Capturing { generation, rx };
                true
            }
            Err(_) => {
                clear_slot_if_generation(&self.photo_camera, generation);
                false
            }
        }
    }

    pub(super) fn stop_photo_camera(&mut self) -> bool {
        let had_worker = !matches!(self.camera_worker, PhotoCameraWorker::Idle);
        self.camera_worker = PhotoCameraWorker::Idle;
        let had_camera = stop_shared_photo_camera(&self.photo_camera);
        if had_camera || had_worker {
            self.camera_frame_seq = 0;
            true
        } else {
            false
        }
    }

    pub(super) fn stop_photo_camera_sync(&mut self) {
        self.camera_worker = PhotoCameraWorker::Idle;
        self.camera_frame_seq = 0;
        stop_shared_photo_camera_sync(&self.photo_camera);
    }
}

pub(super) fn stop_shared_photo_camera(shared: &Arc<Mutex<SharedPhotoCamera>>) -> bool {
    let mut guard = shared.lock().unwrap_or_else(|error| error.into_inner());
    let prev = std::mem::replace(&mut guard.slot, PhotoCameraSlot::Empty);
    match prev {
        PhotoCameraSlot::Empty => false,
        PhotoCameraSlot::Opening { .. } | PhotoCameraSlot::Capturing { .. } => {
            guard.generation = guard.generation.wrapping_add(1);
            true
        }
        PhotoCameraSlot::Open(camera) => {
            guard.generation = guard.generation.wrapping_add(1);
            let prev_stop = guard.last_stop.take();
            guard.last_stop = spawn_camera_stop(prev_stop, camera);
            true
        }
    }
}

pub(super) fn stop_shared_photo_camera_sync(shared: &Arc<Mutex<SharedPhotoCamera>>) {
    let (prev_stop, camera) = {
        let mut guard = shared.lock().unwrap_or_else(|error| error.into_inner());
        guard.generation = guard.generation.wrapping_add(1);
        let prev_stop = guard.last_stop.take();
        let camera = match std::mem::replace(&mut guard.slot, PhotoCameraSlot::Empty) {
            PhotoCameraSlot::Open(camera) => Some(camera),
            PhotoCameraSlot::Empty
            | PhotoCameraSlot::Opening { .. }
            | PhotoCameraSlot::Capturing { .. } => None,
        };
        (prev_stop, camera)
    };
    if let Some(handle) = prev_stop {
        let _ = handle.join();
    }
    if let Some(camera) = camera {
        camera.stop();
    }
}
