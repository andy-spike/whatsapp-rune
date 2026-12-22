use std::io::Read;
use std::io::Write;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender as StdSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use whatsapp_rust::async_channel::Sender;

use super::annexb::{AuSplitter, au_has_idr};
use super::encoder::{ffmpeg_has_libx264, screen_encoder_args};
use super::{AuQueue, ChildGuard, DecodeInput, VoipVideoError, ffmpeg_available, spawn_stderr_drain};

pub const SCREEN_WIDTH: u32 = 1280;
pub const SCREEN_HEIGHT: u32 = 720;
pub const SCREEN_FPS: u32 = 15;
pub const SCREEN_STARTUP_LIMIT: Duration = Duration::from_secs(5);
pub const SCREEN_MISSING_MESSAGE: &str = "Screen sharing needs GStreamer with PipeWire support.";
pub const SCREEN_FFMPEG_MISSING_MESSAGE: &str = "Video calling needs ffmpeg installed.";
pub const SCREEN_FFMPEG_X264_MESSAGE: &str = "Video calling needs ffmpeg with libx264.";

const SCREEN_ELEMENTS: &[&str] = &[
    "pipewiresrc",
    "videoconvert",
    "videoscale",
    "videorate",
    "capsfilter",
    "fdsink",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PortalValue {
    Str(String),
    ObjectPath(String),
    U32(u32),
    Bool(bool),
    Array(Vec<PortalValue>),
    Struct(Vec<PortalValue>),
    Dict(Vec<(String, PortalValue)>),
}

impl PortalValue {
    fn get(&self, key: &str) -> Option<&PortalValue> {
        match self {
            PortalValue::Dict(entries) => entries
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }

    fn as_u32(&self) -> Option<u32> {
        match self {
            PortalValue::U32(value) => Some(*value),
            _ => None,
        }
    }
}

pub fn portal_request_path(unique_name: &str, token: &str) -> Option<String> {
    let sender = unique_name.trim_start_matches(':');
    if sender.is_empty()
        || token.is_empty()
        || !token.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    {
        return None;
    }
    let sender = sender.replace('.', "_");
    if !sender
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    {
        return None;
    }
    Some(format!(
        "/org/freedesktop/portal/desktop/request/{sender}/{token}"
    ))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortalResponseCode {
    Ready,
    Cancelled,
    Failed,
}

pub fn portal_response_code(code: u32) -> PortalResponseCode {
    match code {
        0 => PortalResponseCode::Ready,
        1 => PortalResponseCode::Cancelled,
        _ => PortalResponseCode::Failed,
    }
}

pub fn portal_session_handle(results: &PortalValue) -> Option<String> {
    let value = results.get("session_handle")?;
    match value {
        PortalValue::Str(handle) | PortalValue::ObjectPath(handle) => Some(handle.clone()),
        _ => None,
    }
}

pub fn portal_first_stream_node(results: &PortalValue) -> Option<u32> {
    let streams = results.get("streams")?;
    let PortalValue::Array(items) = streams else {
        return None;
    };
    let first = items.first()?;
    let PortalValue::Struct(fields) = first else {
        return None;
    };
    fields.first().and_then(PortalValue::as_u32)
}

pub fn portal_response_error(code: PortalResponseCode) -> Option<ScreenShareError> {
    match code {
        PortalResponseCode::Ready => None,
        PortalResponseCode::Cancelled => Some(ScreenShareError::Cancelled),
        PortalResponseCode::Failed => Some(ScreenShareError::Failed),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenShareError {
    Unavailable,
    Cancelled,
    Denied,
    Failed,
}

impl ScreenShareError {
    pub fn message(self) -> &'static str {
        match self {
            Self::Unavailable => "Screen sharing isn't available on this computer.",
            Self::Cancelled => "Screen sharing was cancelled.",
            Self::Denied => "Screen sharing access was denied.",
            Self::Failed => "Couldn't start screen sharing.",
        }
    }
}

pub struct ScreenShareCancellation {
    cancelled: AtomicBool,
    wake_read: UnixStream,
    wake_write: UnixStream,
}

impl ScreenShareCancellation {
    pub fn new() -> std::io::Result<Self> {
        let (wake_read, wake_write) = UnixStream::pair()?;
        wake_read.set_nonblocking(true)?;
        wake_write.set_nonblocking(true)?;
        Ok(Self {
            cancelled: AtomicBool::new(false),
            wake_read,
            wake_write,
        })
    }

    pub fn cancel(&self) {
        if self.cancelled.swap(true, Ordering::SeqCst) {
            return;
        }
        let mut writer = &self.wake_write;
        let _ = writer.write(&[1u8]);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub fn poll_fd(&self) -> BorrowedFd<'_> {
        self.wake_read.as_fd()
    }
}

pub struct ScreenSource {
    pub fd: OwnedFd,
    pub node_id: u32,
}

pub struct ScreenSourceLease {
    source: Option<ScreenSource>,
    cleanup: Option<Box<dyn FnOnce() + Send>>,
    portal_closed: Option<Arc<AtomicBool>>,
}

impl ScreenSourceLease {
    pub fn new(source: ScreenSource, cleanup: impl FnOnce() + Send + 'static) -> Self {
        Self {
            source: Some(source),
            cleanup: Some(Box::new(cleanup)),
            portal_closed: None,
        }
    }

    pub fn with_portal_closed(
        source: ScreenSource,
        cleanup: impl FnOnce() + Send + 'static,
        portal_closed: Arc<AtomicBool>,
    ) -> Self {
        Self {
            source: Some(source),
            cleanup: Some(Box::new(cleanup)),
            portal_closed: Some(portal_closed),
        }
    }

    pub fn take_source(&mut self) -> Option<ScreenSource> {
        self.source.take()
    }

    pub fn portal_closed(&self) -> bool {
        self.portal_closed
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::SeqCst))
    }

    fn portal_closed_flag(&self) -> Option<Arc<AtomicBool>> {
        self.portal_closed.clone()
    }
}

impl Drop for ScreenSourceLease {
    fn drop(&mut self) {
        self.source.take();
        if let Some(cleanup) = self.cleanup.take() {
            cleanup();
        }
    }
}

pub trait ScreenShareProvider: Send + Sync {
    fn acquire(
        &self,
        cancel: &ScreenShareCancellation,
    ) -> Result<ScreenSourceLease, ScreenShareError>;
}

struct UnavailableScreenShare;

impl ScreenShareProvider for UnavailableScreenShare {
    fn acquire(
        &self,
        _cancel: &ScreenShareCancellation,
    ) -> Result<ScreenSourceLease, ScreenShareError> {
        Err(ScreenShareError::Unavailable)
    }
}

pub fn unavailable_screen_share() -> Arc<dyn ScreenShareProvider> {
    Arc::new(UnavailableScreenShare)
}

pub enum ScreenInput {
    PipeWire { node_id: u32 },
    TestVideo,
}

pub fn screen_pipeline_args(input: &ScreenInput) -> Vec<String> {
    let mut args: Vec<String> = vec!["-q".into()];
    match input {
        ScreenInput::PipeWire { node_id } => {
            args.extend([
                "pipewiresrc".into(),
                "fd=0".into(),
                format!("path={node_id}"),
                "do-timestamp=true".into(),
                "keepalive-time=100".into(),
            ]);
        }
        ScreenInput::TestVideo => {
            args.extend([
                "videotestsrc".into(),
                "is-live=true".into(),
                "pattern=smpte".into(),
            ]);
        }
    }
    args.extend(
        [
            "!",
            "videoconvert",
            "!",
            "videoscale",
            "add-borders=true",
            "!",
            "videorate",
            "!",
            "video/x-raw,format=I420,width=1280,height=720,framerate=15/1,pixel-aspect-ratio=1/1",
            "!",
            "fdsink",
            "fd=1",
        ]
        .into_iter()
        .map(String::from),
    );
    args
}

pub fn missing_gst_elements(check: &dyn Fn(&str) -> bool) -> Vec<&'static str> {
    SCREEN_ELEMENTS
        .iter()
        .copied()
        .filter(|element| !check(element))
        .collect()
}

fn host_has_element(element: &str) -> bool {
    Command::new("gst-inspect-1.0")
        .arg(element)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn gst_launch_available() -> bool {
    Command::new("gst-launch-1.0")
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

pub fn ensure_screen_tools() -> Result<(), VoipVideoError> {
    if !gst_launch_available() || !missing_gst_elements(&host_has_element).is_empty() {
        return Err(VoipVideoError::new(SCREEN_MISSING_MESSAGE));
    }
    if !ffmpeg_available() {
        return Err(VoipVideoError::new(SCREEN_FFMPEG_MISSING_MESSAGE));
    }
    if !ffmpeg_has_libx264() {
        return Err(VoipVideoError::new(SCREEN_FFMPEG_X264_MESSAGE));
    }
    Ok(())
}

fn send_notice_once(
    notices: &Option<Sender<VoipVideoError>>,
    notified: &AtomicBool,
    message: &str,
) {
    if notified.swap(true, Ordering::AcqRel) {
        return;
    }
    if let Some(sender) = notices {
        let _ = sender.force_send(VoipVideoError::new(message));
    }
}

struct Started {
    reader: JoinHandle<()>,
    gst_stderr: JoinHandle<String>,
    ffmpeg_stderr: JoinHandle<String>,
    monitor: JoinHandle<()>,
    wake: StdSender<()>,
}

pub(crate) struct ScreenCapture {
    gst: ChildGuard,
    ffmpeg: ChildGuard,
    stop: Arc<AtomicBool>,
    started: Mutex<Option<Started>>,
    outbound: AuQueue<Vec<u8>>,
    preview: AuQueue<DecodeInput>,
    lease: Mutex<Option<ScreenSourceLease>>,
}

impl ScreenCapture {
    pub(crate) fn spawn(
        mut lease: ScreenSourceLease,
        outbound: AuQueue<Vec<u8>>,
        preview: AuQueue<DecodeInput>,
        notices: Option<Sender<VoipVideoError>>,
    ) -> Result<Self, VoipVideoError> {
        ensure_screen_tools()?;
        let source = lease
            .take_source()
            .ok_or_else(|| VoipVideoError::new("Couldn't start screen sharing."))?;
        let args = screen_pipeline_args(&ScreenInput::PipeWire {
            node_id: source.node_id,
        });
        let stdin = Stdio::from(source.fd);
        Self::spawn_with(&args, stdin, Some(lease), outbound, preview, notices)
    }

    #[cfg(test)]
    pub(crate) fn spawn_test(
        args: &[String],
        stdin: Stdio,
        notices: Option<Sender<VoipVideoError>>,
        outbound: AuQueue<Vec<u8>>,
        preview: AuQueue<DecodeInput>,
        lease: Option<ScreenSourceLease>,
    ) -> Result<Self, VoipVideoError> {
        Self::spawn_with(args, stdin, lease, outbound, preview, notices)
    }

    fn spawn_with(
        args: &[String],
        stdin: Stdio,
        lease: Option<ScreenSourceLease>,
        outbound: AuQueue<Vec<u8>>,
        preview: AuQueue<DecodeInput>,
        notices: Option<Sender<VoipVideoError>>,
    ) -> Result<Self, VoipVideoError> {
        let portal_closed = lease.as_ref().and_then(ScreenSourceLease::portal_closed_flag);
        let gst = ChildGuard::empty();
        let ffmpeg = ChildGuard::empty();
        let mut gst_child = match Command::new("gst-launch-1.0")
            .args(args)
            .stdin(stdin)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(error) => {
                if error.kind() == std::io::ErrorKind::NotFound {
                    return Err(VoipVideoError::new(SCREEN_MISSING_MESSAGE));
                }
                return Err(VoipVideoError::new("Couldn't start screen sharing."));
            }
        };
        let Some(gst_stdout) = gst_child.stdout.take() else {
            let _ = gst_child.kill();
            let _ = gst_child.wait();
            return Err(VoipVideoError::new("Couldn't start screen sharing."));
        };
        let gst_stderr_pipe = gst_child.stderr.take();
        gst.install(gst_child);
        let mut ffmpeg_child = match Command::new("ffmpeg")
            .args(screen_encoder_args())
            .stdin(Stdio::from(gst_stdout))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(error) => {
                gst.kill_blocking();
                if error.kind() == std::io::ErrorKind::NotFound {
                    return Err(VoipVideoError::new(SCREEN_FFMPEG_MISSING_MESSAGE));
                }
                return Err(VoipVideoError::new("Couldn't start screen sharing."));
            }
        };
        let Some(ffmpeg_stdout) = ffmpeg_child.stdout.take() else {
            let _ = ffmpeg_child.kill();
            let _ = ffmpeg_child.wait();
            gst.kill_blocking();
            return Err(VoipVideoError::new("Couldn't start screen sharing."));
        };
        let ffmpeg_stderr_pipe = ffmpeg_child.stderr.take();
        ffmpeg.install(ffmpeg_child);
        let stop = Arc::new(AtomicBool::new(false));
        let first_au = Arc::new(AtomicBool::new(false));
        let notified = Arc::new(AtomicBool::new(false));
        let (wake_tx, wake_rx) = mpsc::channel::<()>();
        let reader = spawn_screen_reader(
            ffmpeg_stdout,
            outbound.clone(),
            preview.clone(),
            stop.clone(),
            first_au.clone(),
            notified.clone(),
            wake_tx.clone(),
            notices.clone(),
        )
        .map_err(|_| {
            ffmpeg.kill_blocking();
            gst.kill_blocking();
            VoipVideoError::new("Couldn't start screen sharing.")
        })?;
        let gst_stderr = spawn_stderr_drain(gst_stderr_pipe).map_err(|_| {
            ffmpeg.kill_blocking();
            gst.kill_blocking();
            VoipVideoError::new("Couldn't start screen sharing.")
        })?;
        let ffmpeg_stderr = spawn_stderr_drain(ffmpeg_stderr_pipe).map_err(|_| {
            ffmpeg.kill_blocking();
            gst.kill_blocking();
            VoipVideoError::new("Couldn't start screen sharing.")
        })?;
        let monitor = spawn_monitor(
            gst.clone(),
            ffmpeg.clone(),
            stop.clone(),
            first_au,
            wake_rx,
            notices,
            notified,
            portal_closed.clone(),
        )
        .map_err(|_| {
            ffmpeg.kill_blocking();
            gst.kill_blocking();
            VoipVideoError::new("Couldn't start screen sharing.")
        })?;
        Ok(Self {
            gst,
            ffmpeg,
            stop,
            started: Mutex::new(Some(Started {
                reader,
                gst_stderr,
                ffmpeg_stderr,
                monitor,
                wake: wake_tx,
            })),
            outbound,
            preview,
            lease: Mutex::new(lease),
        })
    }

    #[cfg(test)]
    pub(crate) fn child_exited(&self) -> bool {
        self.gst.try_exited() && self.ffmpeg.try_exited()
    }

    #[cfg(test)]
    pub(crate) fn child_pids(&self) -> Vec<u32> {
        let mut pids = Vec::new();
        if let Some(pid) = self.gst.pid() {
            pids.push(pid);
        }
        if let Some(pid) = self.ffmpeg.pid() {
            pids.push(pid);
        }
        pids
    }

    pub fn stop(&self) {
        if self.stop.swap(true, Ordering::AcqRel) {
            return;
        }
        if let Some(started) = self
            .started
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            let _ = started.wake.send(());
            started.monitor.thread().unpark();
            self.ffmpeg.kill_blocking();
            self.gst.kill_blocking();
            self.outbound.close();
            self.preview.close();
            let _ = started.reader.join();
            let _ = started.gst_stderr.join();
            let _ = started.ffmpeg_stderr.join();
            let _ = started.monitor.join();
        } else {
            self.ffmpeg.kill_blocking();
            self.gst.kill_blocking();
            self.outbound.close();
            self.preview.close();
        }
        self.lease
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }
}

impl Drop for ScreenCapture {
    fn drop(&mut self) {
        self.stop();
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_screen_reader(
    mut stdout: std::process::ChildStdout,
    outbound: AuQueue<Vec<u8>>,
    preview: AuQueue<DecodeInput>,
    stop: Arc<AtomicBool>,
    first_au: Arc<AtomicBool>,
    notified: Arc<AtomicBool>,
    wake: StdSender<()>,
    notices: Option<Sender<VoipVideoError>>,
) -> std::io::Result<JoinHandle<()>> {
    std::thread::Builder::new()
        .name("voip-screen-encode".into())
        .spawn(move || {
            let mut splitter = AuSplitter::new();
            let mut buffer = [0u8; 8192];
            loop {
                if stop.load(Ordering::Acquire) {
                    break;
                }
                let read = match stdout.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(read) => read,
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                };
                let mut produced = false;
                for au in splitter.push(&buffer[..read]) {
                    let keyframe = au_has_idr(&au);
                    if !first_au.swap(true, Ordering::AcqRel) {
                        let _ = wake.send(());
                    }
                    outbound.push(au.clone(), keyframe);
                    preview.push(
                        DecodeInput {
                            data: au,
                            orientation: 0,
                        },
                        keyframe,
                    );
                    produced = true;
                }
                if produced {
                    let _ = wake.send(());
                }
            }
            if !stop.load(Ordering::Acquire) {
                for au in splitter.flush() {
                    let keyframe = au_has_idr(&au);
                    outbound.push(au.clone(), keyframe);
                    preview.push(
                        DecodeInput {
                            data: au,
                            orientation: 0,
                        },
                        keyframe,
                    );
                }
                if first_au.load(Ordering::Acquire) {
                    send_notice_once(&notices, &notified, "Screen sharing ended.");
                } else {
                    send_notice_once(&notices, &notified, "Couldn't start screen sharing.");
                }
            }
            let _ = wake.send(());
        })
}

#[allow(clippy::too_many_arguments)]
fn spawn_monitor(
    gst: ChildGuard,
    ffmpeg: ChildGuard,
    stop: Arc<AtomicBool>,
    first_au: Arc<AtomicBool>,
    wake: mpsc::Receiver<()>,
    notices: Option<Sender<VoipVideoError>>,
    notified: Arc<AtomicBool>,
    portal_closed: Option<Arc<AtomicBool>>,
) -> std::io::Result<JoinHandle<()>> {
    std::thread::Builder::new()
        .name("voip-screen-monitor".into())
        .spawn(move || {
            let deadline = Instant::now() + SCREEN_STARTUP_LIMIT;
            loop {
                if stop.load(Ordering::Acquire) {
                    return;
                }
                if portal_closed
                    .as_ref()
                    .is_some_and(|flag| flag.load(Ordering::SeqCst))
                {
                    ffmpeg.kill_blocking();
                    gst.kill_blocking();
                    send_notice_once(&notices, &notified, "Screen sharing ended.");
                    break;
                }
                if first_au.load(Ordering::Acquire) {
                    break;
                }
                if gst.try_exited() || ffmpeg.try_exited() {
                    break;
                }
                let now = Instant::now();
                if now >= deadline {
                    ffmpeg.kill_blocking();
                    gst.kill_blocking();
                    send_notice_once(&notices, &notified, "Couldn't start screen sharing.");
                    break;
                }
                let wait = deadline
                    .saturating_duration_since(now)
                    .min(Duration::from_millis(50));
                match wake.recv_timeout(wait) {
                    Ok(()) => {
                        if first_au.load(Ordering::Acquire) {
                            break;
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
            while !stop.load(Ordering::Acquire) {
                if portal_closed
                    .as_ref()
                    .is_some_and(|flag| flag.load(Ordering::SeqCst))
                {
                    ffmpeg.kill_blocking();
                    gst.kill_blocking();
                    send_notice_once(&notices, &notified, "Screen sharing ended.");
                    break;
                }
                if gst.try_exited() || ffmpeg.try_exited() {
                    break;
                }
                std::thread::park_timeout(Duration::from_millis(50));
            }
        })
}
