pub mod annexb;
pub mod decoder;
pub mod devices;
pub mod encoder;
pub mod flow;
pub mod screen;

use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

use whatsapp_rust::async_channel::{Receiver, Sender};
use whatsapp_rust::voip::{VideoFrame, VideoSink, VideoSource};

pub use annexb::{
    AuSplitter, au_carries_parameter_or_idr, au_contains_aud, au_has_idr, split_access_units,
};
pub use decoder::{
    DecoderSession, KeyframeRequesterSlot, PEER_VIDEO_HEIGHT, PEER_VIDEO_WIDTH,
    PREVIEW_VIDEO_HEIGHT, PREVIEW_VIDEO_WIDTH, decoder_args, flip_rgba_horizontal, rotate_rgba,
};
pub use devices::{
    camera_path_exists, default_camera, list_cameras, list_cameras_in, probe_capture,
    scan_camera_nodes,
};
pub use encoder::{
    ENCODE_FPS, ENCODE_HEIGHT, ENCODE_WIDTH, EncoderSession, EncoderSource, encoder_args,
    screen_encoder_args,
};
pub use flow::{AuFlow, AuFlowAction, AuQueue, step_au_flow};
pub use screen::{
    PortalResponseCode, PortalValue, SCREEN_FFMPEG_MISSING_MESSAGE, SCREEN_FFMPEG_X264_MESSAGE,
    SCREEN_HEIGHT, SCREEN_MISSING_MESSAGE, SCREEN_WIDTH, ScreenInput, ScreenShareCancellation,
    ScreenShareError, ScreenShareProvider, ScreenSource, ScreenSourceLease, ensure_screen_tools,
    missing_gst_elements, portal_first_stream_node, portal_request_path, portal_response_code,
    portal_response_error, portal_session_handle, screen_pipeline_args,
    unavailable_screen_share,
};

pub(crate) struct DecodeInput {
    pub data: Vec<u8>,
    pub orientation: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct VoipVideoError(String);

impl VoipVideoError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    pub fn message(&self) -> &str {
        &self.0
    }
}

fn reap_child(mut child: Child) {
    let _ = std::thread::Builder::new()
        .name("voip-video-reap".into())
        .spawn(move || {
            let _ = child.wait();
        });
}

struct ChildInner {
    child: Mutex<Option<Child>>,
}

impl Drop for ChildInner {
    fn drop(&mut self) {
        let child = self
            .child
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(mut child) = child {
            let _ = child.kill();
            reap_child(child);
        }
    }
}

#[derive(Clone)]
pub(crate) struct ChildGuard {
    inner: Arc<ChildInner>,
}

impl ChildGuard {
    pub(crate) fn empty() -> Self {
        Self {
            inner: Arc::new(ChildInner {
                child: Mutex::new(None),
            }),
        }
    }

    pub(crate) fn install(&self, child: Child) {
        self.terminate();
        *self
            .inner
            .child
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(child);
    }

    pub(crate) fn terminate(&self) {
        let child = self
            .inner
            .child
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(mut child) = child {
            let _ = child.kill();
            reap_child(child);
        }
    }

    pub(crate) fn kill_blocking(&self) {
        let child = self
            .inner
            .child
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(mut child) = child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    #[cfg(test)]
    pub(crate) fn pid(&self) -> Option<u32> {
        self.inner
            .child
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(|child| child.id())
    }

    pub(crate) fn try_exited(&self) -> bool {
        let mut guard = self
            .inner
            .child
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(child) = guard.as_mut() else {
            return true;
        };
        match child.try_wait() {
            Ok(Some(_)) => {
                *guard = None;
                true
            }
            Ok(None) => false,
            Err(_) => {
                let mut child = guard.take();
                if let Some(child) = child.as_mut() {
                    let _ = child.kill();
                    let _ = child.wait();
                }
                true
            }
        }
    }
}

pub(crate) fn spawn_stderr_drain(
    stderr: Option<std::process::ChildStderr>,
) -> std::io::Result<JoinHandle<String>> {
    std::thread::Builder::new()
        .name("voip-video-stderr".into())
        .spawn(move || {
            let mut output = Vec::new();
            if let Some(mut stderr) = stderr {
                let mut buffer = [0u8; 1024];
                loop {
                    match stderr.read(&mut buffer) {
                        Ok(0) => break,
                        Ok(read) => {
                            if output.len() < 4096 {
                                let take = read.min(4096 - output.len());
                                output.extend_from_slice(&buffer[..take]);
                            }
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
            }
            String::from_utf8_lossy(&output).trim().to_owned()
        })
}

#[derive(Debug)]
pub struct VideoRgbaFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub seq: u64,
}

struct SlotInner {
    frame: Option<Arc<VideoRgbaFrame>>,
    seq: u64,
    waker: Option<Arc<dyn Fn() + Send + Sync>>,
}

#[derive(Clone)]
pub struct LatestFrameSlot {
    inner: Arc<Mutex<SlotInner>>,
}

impl Default for LatestFrameSlot {
    fn default() -> Self {
        Self::new()
    }
}

impl LatestFrameSlot {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(SlotInner {
                frame: None,
                seq: 0,
                waker: None,
            })),
        }
    }

    pub fn set_waker(&self, waker: Arc<dyn Fn() + Send + Sync>) {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .waker = Some(waker);
    }

    pub fn publish(&self, width: u32, height: u32, rgba: Vec<u8>) {
        if width == 0 || height == 0 {
            return;
        }
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4));
        if expected != Some(rgba.len()) {
            return;
        }
        let waker = {
            let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            inner.seq = inner.seq.wrapping_add(1).max(1);
            inner.frame = Some(Arc::new(VideoRgbaFrame {
                width,
                height,
                rgba,
                seq: inner.seq,
            }));
            inner.waker.clone()
        };
        if let Some(waker) = waker {
            waker();
        }
    }

    pub fn clear(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner.seq = inner.seq.wrapping_add(1).max(1);
        inner.frame = None;
    }

    pub fn latest(&self) -> Option<Arc<VideoRgbaFrame>> {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .frame
            .clone()
    }

    pub fn seq(&self) -> u64 {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .seq
    }
}

#[derive(Clone)]
pub struct VoipVideoSource {
    frames: Receiver<Vec<u8>>,
}

impl VoipVideoSource {
    pub fn new(frames: Receiver<Vec<u8>>) -> Self {
        Self { frames }
    }

    fn close(&self) {
        self.frames.close();
    }
}

impl VideoSource for VoipVideoSource {
    fn frames(&self) -> Receiver<Vec<u8>> {
        self.frames.clone()
    }
}

#[derive(Clone)]
pub struct VoipVideoSink {
    playout: Sender<VideoFrame>,
}

impl VoipVideoSink {
    pub fn new(playout: Sender<VideoFrame>) -> Self {
        Self { playout }
    }

    pub fn close(&self) {
        self.playout.close();
    }
}

impl VideoSink for VoipVideoSink {
    fn playout(&self) -> Sender<VideoFrame> {
        self.playout.clone()
    }
}

#[derive(Clone, Debug, Default)]
pub struct VoipVideoRequest {
    pub camera: Option<String>,
    pub failures: Option<Sender<VoipVideoError>>,
}

pub trait VoipVideoIo: Send + Sync {
    fn source(&self) -> VoipVideoSource;
    fn sink(&self) -> VoipVideoSink;
    fn restart_camera(&self, camera: Option<String>) -> Result<(), VoipVideoError>;
    fn stop_camera(&self);
    fn start_screen(&self, lease: screen::ScreenSourceLease) -> Result<(), VoipVideoError> {
        drop(lease);
        Err(VoipVideoError::new("Screen sharing is unavailable."))
    }
    fn stop_screen(&self) {}
    fn stop(&self);
    fn set_keyframe_requester(&self, requester: Arc<dyn Fn() + Send + Sync>);
}

pub trait VoipVideoOpener: Send + Sync {
    fn open(&self, request: VoipVideoRequest) -> Result<Box<dyn VoipVideoIo>, VoipVideoError>;
    fn local_slot(&self) -> LatestFrameSlot;
    fn peer_slot(&self) -> LatestFrameSlot;
}

pub(crate) fn ffmpeg_available() -> bool {
    Command::new("ffmpeg")
        .arg("-version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok()
}

fn resolve_camera(camera: Option<String>) -> Result<String, VoipVideoError> {
    if !ffmpeg_available() {
        return Err(VoipVideoError::new(
            "Video calling needs ffmpeg installed.",
        ));
    }
    match camera {
        Some(path) if camera_path_exists(&path) => Ok(path),
        Some(_) => Err(VoipVideoError::new("No camera was found.")),
        None => default_camera()
            .map(|camera| camera.path)
            .ok_or_else(|| VoipVideoError::new("No camera was found.")),
    }
}

enum LocalCapture {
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

fn spawn_au_bridge(
    queue: AuQueue<Vec<u8>>,
    dest: Sender<Vec<u8>>,
) -> Option<JoinHandle<()>> {
    std::thread::Builder::new()
        .name("voip-video-au-out".into())
        .spawn(move || {
            while let Some(au) = queue.pop_blocking() {
                if dest.send_blocking(au).is_err() {
                    break;
                }
            }
        })
        .ok()
}

pub struct FfmpegVideoIo {
    capture_gate: Mutex<()>,
    local: Mutex<Option<LocalCapture>>,
    source: Mutex<VoipVideoSource>,
    out_tx: Mutex<Option<Sender<Vec<u8>>>>,
    peer_decoder: DecoderSession,
    sink: VoipVideoSink,
    failures: Option<Sender<VoipVideoError>>,
    keyframe_requester: KeyframeRequesterSlot,
    stopped: AtomicBool,
    local_slot: LatestFrameSlot,
    peer_slot: LatestFrameSlot,
}

impl FfmpegVideoIo {
    fn outbound_sender(&self) -> Result<Sender<Vec<u8>>, VoipVideoError> {
        self.out_tx
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or_else(|| VoipVideoError::new("Video calling is unavailable."))
    }

    fn stop_local_capture_locked(&self) {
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

    fn stop_local_capture(&self) {
        let _gate = self
            .capture_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        self.stop_local_capture_locked();
    }

    fn start_camera(&self, path: String) -> Result<(), VoipVideoError> {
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

    fn start_screen_capture(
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

impl VoipVideoIo for FfmpegVideoIo {
    fn source(&self) -> VoipVideoSource {
        self.source
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn sink(&self) -> VoipVideoSink {
        self.sink.clone()
    }

    fn restart_camera(&self, camera: Option<String>) -> Result<(), VoipVideoError> {
        self.stop_camera();
        let path = resolve_camera(camera)?;
        self.start_camera(path)
    }

    fn stop_camera(&self) {
        self.stop_local_capture();
    }

    fn start_screen(
        &self,
        lease: screen::ScreenSourceLease,
    ) -> Result<(), VoipVideoError> {
        self.start_screen_capture(lease)
    }

    fn stop_screen(&self) {
        let _gate = self
            .capture_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let is_screen = matches!(
            self.local
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref(),
            Some(LocalCapture::Screen { .. })
        );
        if is_screen {
            self.stop_local_capture_locked();
        }
    }

    fn stop(&self) {
        let _gate = self
            .capture_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if self.stopped.swap(true, Ordering::AcqRel) {
            return;
        }
        self.stop_local_capture_locked();
        self.out_tx
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        self.source
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .close();
        self.sink.close();
        self.peer_decoder.stop();
        self.peer_slot.clear();
        self.keyframe_requester
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }

    fn set_keyframe_requester(&self, requester: Arc<dyn Fn() + Send + Sync>) {
        *self
            .keyframe_requester
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(requester);
    }
}

impl Drop for FfmpegVideoIo {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(Clone)]
pub struct FfmpegVoipVideo {
    local_slot: LatestFrameSlot,
    peer_slot: LatestFrameSlot,
}

impl Default for FfmpegVoipVideo {
    fn default() -> Self {
        Self::new()
    }
}

impl FfmpegVoipVideo {
    pub fn new() -> Self {
        Self {
            local_slot: LatestFrameSlot::new(),
            peer_slot: LatestFrameSlot::new(),
        }
    }

    pub fn set_waker(&self, waker: Arc<dyn Fn() + Send + Sync>) {
        self.local_slot.set_waker(waker.clone());
        self.peer_slot.set_waker(waker);
    }

    pub fn local_slot(&self) -> LatestFrameSlot {
        self.local_slot.clone()
    }

    pub fn peer_slot(&self) -> LatestFrameSlot {
        self.peer_slot.clone()
    }
}

impl VoipVideoOpener for FfmpegVoipVideo {
    fn open(&self, request: VoipVideoRequest) -> Result<Box<dyn VoipVideoIo>, VoipVideoError> {
        let camera = resolve_camera(request.camera)?;
        self.local_slot.clear();
        self.peer_slot.clear();
        let keyframe_requester: KeyframeRequesterSlot = Arc::new(Mutex::new(None));
        let (peer_decoder, peer_sender) = DecoderSession::spawn_peer(
            PEER_VIDEO_WIDTH,
            PEER_VIDEO_HEIGHT,
            self.peer_slot.clone(),
            keyframe_requester.clone(),
        )?;
        let (out_tx, out_rx) = whatsapp_rust::async_channel::bounded::<Vec<u8>>(4);
        let io = FfmpegVideoIo {
            capture_gate: Mutex::new(()),
            local: Mutex::new(None),
            source: Mutex::new(VoipVideoSource::new(out_rx)),
            out_tx: Mutex::new(Some(out_tx)),
            peer_decoder,
            sink: VoipVideoSink::new(peer_sender),
            failures: request.failures,
            keyframe_requester,
            stopped: AtomicBool::new(false),
            local_slot: self.local_slot.clone(),
            peer_slot: self.peer_slot.clone(),
        };
        if let Err(error) = io.start_camera(camera) {
            io.stop();
            return Err(error);
        }
        Ok(Box::new(io))
    }

    fn local_slot(&self) -> LatestFrameSlot {
        self.local_slot.clone()
    }

    fn peer_slot(&self) -> LatestFrameSlot {
        self.peer_slot.clone()
    }
}

struct UnavailableVoipVideo {
    local_slot: LatestFrameSlot,
    peer_slot: LatestFrameSlot,
}

impl VoipVideoOpener for UnavailableVoipVideo {
    fn open(&self, _request: VoipVideoRequest) -> Result<Box<dyn VoipVideoIo>, VoipVideoError> {
        Err(VoipVideoError::new("Video calling is unavailable."))
    }

    fn local_slot(&self) -> LatestFrameSlot {
        self.local_slot.clone()
    }

    fn peer_slot(&self) -> LatestFrameSlot {
        self.peer_slot.clone()
    }
}

pub fn unavailable_voip_video() -> Arc<dyn VoipVideoOpener> {
    Arc::new(UnavailableVoipVideo {
        local_slot: LatestFrameSlot::new(),
        peer_slot: LatestFrameSlot::new(),
    })
}

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) mod tests_screen;
