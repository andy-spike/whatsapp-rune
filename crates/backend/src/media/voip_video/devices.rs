use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use crate::domain::CallCamera;

fn sysfs_name(file_name: &str) -> String {
    let path = format!("/sys/class/video4linux/{file_name}/name");
    fs::read_to_string(path)
        .ok()
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Camera".to_owned())
}

pub fn is_camera_device_node(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        fs::metadata(path)
            .map(|meta| meta.file_type().is_char_device())
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        path.exists()
    }
}

fn parse_video_node_index(name: &str) -> Option<u32> {
    let suffix = name.strip_prefix("video")?;
    if suffix.is_empty() || !suffix.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    suffix.parse::<u32>().ok()
}

pub(crate) fn scan_camera_nodes_with(
    dir: &Path,
    is_device: impl Fn(&Path) -> bool,
) -> Vec<(PathBuf, u32)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut nodes: Vec<(PathBuf, u32)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !is_device(&path) {
            continue;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Some(index) = parse_video_node_index(name) else {
            continue;
        };
        nodes.push((path, index));
    }
    nodes.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    nodes
}

pub fn scan_camera_nodes(dir: &Path) -> Vec<(PathBuf, u32)> {
    scan_camera_nodes_with(dir, is_camera_device_node)
}

pub fn probe_capture(path: &Path) -> bool {
    let output = Command::new("ffmpeg")
        .args(["-hide_banner", "-f", "v4l2", "-list_formats", "all", "-i"])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output();
    let Ok(output) = output else {
        return false;
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    stdout
        .lines()
        .chain(stderr.lines())
        .any(|line| line.contains("Raw :") || line.contains("Compressed:"))
}

pub(crate) fn list_cameras_in_with(
    dir: &Path,
    is_device: impl Fn(&Path) -> bool,
    probe: impl Fn(&Path) -> bool,
) -> Vec<CallCamera> {
    scan_camera_nodes_with(dir, is_device)
        .into_iter()
        .filter(|(path, _)| probe(path))
        .map(|(path, _)| {
            let file_name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("video0");
            CallCamera {
                path: path.to_string_lossy().into_owned(),
                name: sysfs_name(file_name),
            }
        })
        .collect()
}

pub fn list_cameras_in(dir: &Path, probe: impl Fn(&Path) -> bool) -> Vec<CallCamera> {
    list_cameras_in_with(dir, is_camera_device_node, probe)
}

pub fn list_cameras() -> Vec<CallCamera> {
    list_cameras_in(Path::new("/dev"), probe_capture)
}

pub fn default_camera() -> Option<CallCamera> {
    list_cameras().into_iter().next()
}

pub fn camera_path_exists(path: &str) -> bool {
    let path = Path::new(path);
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return false;
    }
    if path.parent() != Some(Path::new("/dev")) {
        return false;
    }
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    if parse_video_node_index(name).is_none() {
        return false;
    }
    is_camera_device_node(path)
}
