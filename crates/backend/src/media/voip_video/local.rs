use std::path::PathBuf;

use super::*;

pub(super) enum LocalCapture {
    Camera {
        encoder: EncoderSession,
        preview: DecoderSession,
        bridge: Option<JoinHandle<()>>,
    },
    Screen {
        capture: screen::ScreenCapture,
        preview: DecoderSession,
        bridge: Option<JoinHandle<()>>,
    },
}

impl LocalCapture {
    fn stop(self) {
        match self {
            Self::Camera {
                encoder,
                preview,
                bridge,
            } => {
                encoder.stop();
                preview.stop();
                if let Some(bridge) = bridge {
                    let _ = bridge.join();
                }
            }
            Self::Screen {
                capture,
                preview,
                bridge,
            } => {
                capture.stop();
                preview.stop();
                if let Some(bridge) = bridge {
                    let _ = bridge.join();
                }
            }
        }
    }
}

pub(super) fn spawn_au_bridge(
    queue: AuQueue<Vec<u8>>,
    dest: Sender<Vec<u8>>,
) -> Option<JoinHandle<()>> {
    std::thread::Builder::new()
        .name("voip-video-au-out".into())
        .spawn(move || {
            while let Some(au) = queue.pop_blocking() {
                match dest.try_send(au) {
                    Ok(()) => {}
                    Err(whatsapp_rust::async_channel::TrySendError::Full(_)) => {}
                    Err(whatsapp_rust::async_channel::TrySendError::Closed(_)) => break,
                }
            }
        })
        .ok()
}

pub struct FfmpegVideoIo {
    pub(super) capture_gate: Mutex<()>,
    pub(super) local: Mutex<Option<LocalCapture>>,
    pub(super) source: Mutex<VoipVideoSource>,
    pub(super) out_tx: Mutex<Option<Sender<Vec<u8>>>>,
    pub(super) peer_decoder: DecoderSession,
    pub(super) demux: Mutex<Option<JoinHandle<()>>>,
    pub(super) group: GroupPeerVideo,
    pub(super) sink: VoipVideoSink,
    pub(super) failures: Option<Sender<VoipVideoError>>,
    pub(super) keyframe_requester: KeyframeRequesterSlot,
    pub(super) stopped: AtomicBool,
    pub(super) local_slot: LatestFrameSlot,
    pub(super) peer_slot: LatestFrameSlot,
}

impl FfmpegVideoIo {
    pub(super) fn outbound_sender(&self) -> Result<Sender<Vec<u8>>, VoipVideoError> {
        self.out_tx
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or_else(|| VoipVideoError::new("Video calling is unavailable."))
    }

    pub(super) fn stop_local_capture_locked(&self) {
        let capture = self
            .local
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(capture) = capture {
            capture.stop();
        }
        self.local_slot.clear();
    }

    fn stop_local_capture_if(&self, predicate: impl FnOnce(&LocalCapture) -> bool) {
        let _gate = self
            .capture_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let should_stop = self
            .local
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .is_some_and(predicate);
        if should_stop {
            self.stop_local_capture_locked();
        }
    }

    pub(super) fn stop_camera_capture(&self) {
        self.stop_local_capture_if(|capture| matches!(capture, LocalCapture::Camera { .. }));
    }

    pub(super) fn stop_screen_capture(&self) {
        self.stop_local_capture_if(|capture| matches!(capture, LocalCapture::Screen { .. }));
    }

    pub(super) fn start_camera(&self, path: String) -> Result<(), VoipVideoError> {
        let _gate = self
            .capture_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if self.stopped.load(Ordering::Acquire) {
            return Err(VoipVideoError::new("Video calling is unavailable."));
        }
        self.stop_local_capture_locked();
        let dest = self.outbound_sender()?;
        let outbound = AuQueue::new(4, None);
        let preview_feed = AuQueue::new(4, None);
        let bridge = spawn_au_bridge(outbound.clone(), dest);
        let encoder = match EncoderSession::spawn(
            EncoderSource::Camera(PathBuf::from(path)),
            outbound.clone(),
            preview_feed.clone(),
            self.failures.clone(),
        ) {
            Ok(encoder) => encoder,
            Err(error) => {
                outbound.close();
                preview_feed.close();
                if let Some(bridge) = bridge {
                    let _ = bridge.join();
                }
                return Err(error);
            }
        };
        let preview = match DecoderSession::spawn_preview(
            PREVIEW_VIDEO_WIDTH,
            PREVIEW_VIDEO_HEIGHT,
            self.local_slot.clone(),
            preview_feed,
        ) {
            Ok(preview) => preview,
            Err(error) => {
                encoder.stop();
                if let Some(bridge) = bridge {
                    let _ = bridge.join();
                }
                self.local_slot.clear();
                return Err(error);
            }
        };
        *self.local.lock().unwrap_or_else(PoisonError::into_inner) =
            Some(LocalCapture::Camera {
                encoder,
                preview,
                bridge,
            });
        Ok(())
    }

    pub(super) fn start_screen_capture(
        &self,
        lease: screen::ScreenSourceLease,
    ) -> Result<(), VoipVideoError> {
        let _gate = self
            .capture_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if self.stopped.load(Ordering::Acquire) {
            drop(lease);
            return Err(VoipVideoError::new("Video calling is unavailable."));
        }
        self.stop_local_capture_locked();
        let dest = match self.outbound_sender() {
            Ok(dest) => dest,
            Err(error) => {
                drop(lease);
                return Err(error);
            }
        };
        let outbound = AuQueue::new(4, None);
        let preview_feed = AuQueue::new(4, None);
        let bridge = spawn_au_bridge(outbound.clone(), dest);
        let capture = match screen::ScreenCapture::spawn(
            lease,
            outbound.clone(),
            preview_feed.clone(),
            self.failures.clone(),
        ) {
            Ok(capture) => capture,
            Err(error) => {
                outbound.close();
                preview_feed.close();
                if let Some(bridge) = bridge {
                    let _ = bridge.join();
                }
                return Err(error);
            }
        };
        let preview = match DecoderSession::spawn_preview(
            PREVIEW_VIDEO_WIDTH,
            PREVIEW_VIDEO_HEIGHT,
            self.local_slot.clone(),
            preview_feed,
        ) {
            Ok(preview) => preview,
            Err(error) => {
                capture.stop();
                if let Some(bridge) = bridge {
                    let _ = bridge.join();
                }
                self.local_slot.clear();
                return Err(error);
            }
        };
        *self.local.lock().unwrap_or_else(PoisonError::into_inner) =
            Some(LocalCapture::Screen {
                capture,
                preview,
                bridge,
            });
        Ok(())
    }
}


#[cfg(test)]
impl FfmpegVideoIo {
    pub(crate) fn test_io() -> Self {
        let local_slot = LatestFrameSlot::new();
        let peer_slot = LatestFrameSlot::new();
        let keyframe_requester: KeyframeRequesterSlot = Arc::new(Mutex::new(None));
        let (peer_decoder, peer_sender) = DecoderSession::spawn_peer(
            PEER_VIDEO_WIDTH,
            PEER_VIDEO_HEIGHT,
            peer_slot.clone(),
            keyframe_requester.clone(),
        )
        .expect("test peer decoder");
        let (out_tx, out_rx) = whatsapp_rust::async_channel::bounded::<Vec<u8>>(4);
        Self {
            capture_gate: Mutex::new(()),
            local: Mutex::new(None),
            source: Mutex::new(VoipVideoSource::new(out_rx)),
            out_tx: Mutex::new(Some(out_tx)),
            peer_decoder,
            demux: Mutex::new(None),
            group: GroupPeerVideo::new(),
            sink: VoipVideoSink::new(peer_sender),
            failures: None,
            keyframe_requester,
            stopped: AtomicBool::new(false),
            local_slot,
            peer_slot,
        }
    }

    pub(crate) fn install_test_screen(&self, lease: screen::ScreenSourceLease) {
        let outbound = AuQueue::new(4, None);
        let preview_feed = AuQueue::new(4, None);
        let args = vec![
            "-q".to_string(),
            "fakesrc".to_string(),
            "is-live=true".to_string(),
            "!".to_string(),
            "fakesink".to_string(),
        ];
        let capture = screen::ScreenCapture::spawn_test(
            &args,
            Stdio::null(),
            None,
            outbound,
            preview_feed.clone(),
            Some(lease),
        )
        .expect("test screen capture");
        let preview = DecoderSession::spawn_preview(
            PREVIEW_VIDEO_WIDTH,
            PREVIEW_VIDEO_HEIGHT,
            self.local_slot.clone(),
            preview_feed,
        )
        .expect("test screen preview");
        *self.local.lock().unwrap_or_else(PoisonError::into_inner) =
            Some(LocalCapture::Screen {
                capture,
                preview,
                bridge: None,
            });
    }

    pub(crate) fn install_test_camera(&self) {
        let outbound = AuQueue::new(4, None);
        let preview_feed = AuQueue::new(4, None);
        let encoder = EncoderSession::spawn(
            EncoderSource::Lavfi {
                filter: "testsrc=size=64x64:rate=15".to_string(),
                frames: None,
            },
            outbound,
            preview_feed.clone(),
            None,
        )
        .expect("test camera encoder");
        let preview = DecoderSession::spawn_preview(
            PREVIEW_VIDEO_WIDTH,
            PREVIEW_VIDEO_HEIGHT,
            self.local_slot.clone(),
            preview_feed,
        )
        .expect("test camera preview");
        *self.local.lock().unwrap_or_else(PoisonError::into_inner) =
            Some(LocalCapture::Camera {
                encoder,
                preview,
                bridge: None,
            });
    }

    pub(crate) fn is_local_screen(&self) -> bool {
        matches!(
            self.local
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref(),
            Some(LocalCapture::Screen { .. })
        )
    }

    pub(crate) fn is_local_camera(&self) -> bool {
        matches!(
            self.local
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref(),
            Some(LocalCapture::Camera { .. })
        )
    }

    pub(crate) fn is_local_empty(&self) -> bool {
        self.local
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_none()
    }

    pub(crate) fn publish_test_local_frame(&self) {
        self.local_slot.publish(2, 2, vec![255; 16]);
    }

    pub(crate) fn has_local_frame(&self) -> bool {
        self.local_slot.latest().is_some()
    }
}
