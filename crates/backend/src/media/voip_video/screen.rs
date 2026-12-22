use std::io::Read;
use std::os::fd::OwnedFd;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender as StdSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use whatsapp_rust::async_channel::Sender;

use super::annexb::{AuSplitter, au_has_idr};
use super::{AuQueue, ChildGuard, DecodeInput, VoipVideoError, spawn_stderr_drain};

pub const SCREEN_WIDTH: u32 = 1280;
pub const SCREEN_HEIGHT: u32 = 720;
pub const SCREEN_FPS: u32 = 15;
pub const SCREEN_BITRATE_KBPS: u32 = 1200;
pub const SCREEN_STARTUP_LIMIT: Duration = Duration::from_secs(5);
pub const SCREEN_MISSING_MESSAGE: &str = "Screen sharing needs GStreamer with PipeWire and x264.";

const SCREEN_ELEMENTS: &[&str] = &[
    "pipewiresrc",
    "videoconvert",
    "videoscale",
    "videorate",
    "capsfilter",
    "x264enc",
    "h264parse",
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
    Some(format!("/org/freedesktop/portal/desktop/request/{sender}/{token}"))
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

pub struct ScreenSource {
    pub fd: OwnedFd,
    pub node_id: u32,
}

pub struct ScreenSourceLease {
    source: Option<ScreenSource>,
    cleanup: Option<Box<dyn FnOnce() + Send>>,
}

impl ScreenSourceLease {
    pub fn new(source: ScreenSource, cleanup: impl FnOnce() + Send + 'static) -> Self {
        Self {
            source: Some(source),
            cleanup: Some(Box::new(cleanup)),
        }
    }

    pub fn take_source(&mut self) -> Option<ScreenSource> {
        self.source.take()
    }

    pub fn node_id(&self) -> Option<u32> {
        self.source.as_ref().map(|source| source.node_id)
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
    fn acquire(&self) -> Result<ScreenSourceLease, ScreenShareError>;
}

struct UnavailableScreenShare;

impl ScreenShareProvider for UnavailableScreenShare {
    fn acquire(&self) -> Result<ScreenSourceLease, ScreenShareError> {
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
            "video/x-raw,width=1280,height=720,framerate=15/1,pixel-aspect-ratio=1/1",
            "!",
            "x264enc",
            "tune=zerolatency",
            "speed-preset=ultrafast",
            "bframes=0",
            "key-int-max=15",
            "bitrate=1200",
            "byte-stream=true",
            "aud=true",
            "profile=baseline",
            "!",
            "h264parse",
            "config-interval=-1",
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
    Ok(())
}

fn send_notice(notices: &Option<Sender<VoipVideoError>>, message: &str) {
    if let Some(sender) = notices {
        let _ = sender.force_send(VoipVideoError::new(message));
    }
}

struct Started {
    reader: JoinHandle<()>,
    stderr: JoinHandle<String>,
    monitor: JoinHandle<()>,
    wake: StdSender<()>,
}

pub(crate) struct ScreenCapture {
    guard: ChildGuard,
    stop: Arc<AtomicBool>,
    started: Mutex<Option<Started>>,
    outbound: AuQueue<Vec<u8>>,
    preview: AuQueue<DecodeInput>,
    lease: Mutex<Option<ScreenSourceLease>>,
}

impl ScreenCapture {
    pub fn spawn(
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
        Self::spawn_with(
            &args,
            stdin,
            Some(lease),
            outbound,
            preview,
            notices,
        )
    }

    #[cfg(test)]
    pub(crate) fn spawn_test(
        args: &[String],
        stdin: Stdio,
        notice_rx: Option<Sender<VoipVideoError>>,
        outbound: AuQueue<Vec<u8>>,
        preview: AuQueue<DecodeInput>,
        lease: Option<ScreenSourceLease>,
    ) -> Result<Self, VoipVideoError> {
        Self::spawn_with(args, stdin, lease, outbound, preview, notice_rx)
    }

    fn spawn_with(
        args: &[String],
        stdin: Stdio,
        lease: Option<ScreenSourceLease>,
        outbound: AuQueue<Vec<u8>>,
        preview: AuQueue<DecodeInput>,
        notices: Option<Sender<VoipVideoError>>,
    ) -> Result<Self, VoipVideoError> {
        let spawn_result = Command::new("gst-launch-1.0")
            .args(args)
            .stdin(stdin)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let mut child = match spawn_result {
            Ok(child) => child,
            Err(error) => {
                if error.kind() == std::io::ErrorKind::NotFound {
                    return Err(VoipVideoError::new(SCREEN_MISSING_MESSAGE));
                }
                return Err(VoipVideoError::new("Couldn't start screen sharing."));
            }
        };
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(VoipVideoError::new("Couldn't start screen sharing."));
        };
        let stderr = child.stderr.take();
        let guard = ChildGuard::empty();
        guard.install(child);
        let stop = Arc::new(AtomicBool::new(false));
        let first_au = Arc::new(AtomicBool::new(false));
        let (wake_tx, wake_rx) = mpsc::channel::<()>();
        let reader = spawn_screen_reader(
            stdout,
            outbound.clone(),
            preview.clone(),
            stop.clone(),
            first_au.clone(),
            wake_tx.clone(),
            notices.clone(),
        )
        .map_err(|_| {
            guard.kill_blocking();
            VoipVideoError::new("Couldn't start screen sharing.")
        })?;
        let stderr_thread = spawn_stderr_drain(stderr).map_err(|_| {
            guard.kill_blocking();
            VoipVideoError::new("Couldn't start screen sharing.")
        })?;
        let monitor = spawn_monitor(
            guard.clone(),
            stop.clone(),
            first_au,
            wake_rx,
            notices,
        )
        .map_err(|_| {
            guard.kill_blocking();
            VoipVideoError::new("Couldn't start screen sharing.")
        })?;
        Ok(Self {
            guard,
            stop,
            started: Mutex::new(Some(Started {
                reader,
                stderr: stderr_thread,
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
        self.guard.try_exited()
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
            self.guard.kill_blocking();
            self.outbound.close();
            self.preview.close();
            let _ = started.reader.join();
            let _ = started.stderr.join();
            let _ = started.monitor.join();
        } else {
            self.guard.kill_blocking();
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

fn spawn_screen_reader(
    mut stdout: std::process::ChildStdout,
    outbound: AuQueue<Vec<u8>>,
    preview: AuQueue<DecodeInput>,
    stop: Arc<AtomicBool>,
    first_au: Arc<AtomicBool>,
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
                    send_notice(&notices, "Screen sharing ended.");
                } else {
                    send_notice(&notices, "Couldn't start screen sharing.");
                }
            }
            let _ = wake.send(());
        })
}

fn spawn_monitor(
    guard: ChildGuard,
    stop: Arc<AtomicBool>,
    first_au: Arc<AtomicBool>,
    wake: mpsc::Receiver<()>,
    notices: Option<Sender<VoipVideoError>>,
) -> std::io::Result<JoinHandle<()>> {
    std::thread::Builder::new()
        .name("voip-screen-monitor".into())
        .spawn(move || {
            let deadline = Instant::now() + SCREEN_STARTUP_LIMIT;
            loop {
                if stop.load(Ordering::Acquire) {
                    return;
                }
                if first_au.load(Ordering::Acquire) {
                    break;
                }
                if guard.try_exited() {
                    break;
                }
                let now = Instant::now();
                if now >= deadline {
                    send_notice(&notices, "Couldn't start screen sharing.");
                    guard.terminate();
                    break;
                }
                let wait = deadline.saturating_duration_since(now).min(Duration::from_millis(50));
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
                std::thread::park_timeout(Duration::from_millis(250));
                if guard.try_exited() {
                    break;
                }
            }
        })
}
