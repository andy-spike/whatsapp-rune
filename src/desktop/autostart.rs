use std::fs;
use std::path::PathBuf;

use crate::domain::{AppSettings, autostart_desktop_entry, autostart_desktop_path};

fn is_absolute_env_path(value: std::ffi::OsString) -> Option<PathBuf> {
    let path = PathBuf::from(value);
    path.is_absolute().then_some(path)
}

fn dev_config_home() -> Option<PathBuf> {
    let temp = std::env::temp_dir();
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").and_then(is_absolute_env_path)
        && xdg.starts_with(&temp)
    {
        return Some(xdg);
    }
    Some(temp.join("whatsapp-rune-dev-config"))
}

fn config_home() -> Option<PathBuf> {
    if cfg!(debug_assertions) {
        return dev_config_home();
    }
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").and_then(is_absolute_env_path) {
        return Some(xdg);
    }
    std::env::var_os("HOME")
        .and_then(is_absolute_env_path)
        .map(|home| home.join(".config"))
}

pub fn desktop_path() -> Option<PathBuf> {
    config_home().map(|home| autostart_desktop_path(&home))
}

pub fn sync(settings: &AppSettings) -> Result<(), String> {
    let Some(home) = config_home() else {
        return Err("Neither XDG_CONFIG_HOME nor HOME is set".to_owned());
    };
    let path = autostart_desktop_path(&home);
    if !settings.start_at_login {
        return match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.to_string()),
        };
    }
    let exec = std::env::current_exe().map_err(|error| error.to_string())?;
    let exec = exec.to_string_lossy();
    let exec = exec.strip_suffix(" (deleted)").unwrap_or(&exec);
    let content = autostart_desktop_entry(exec, settings.keep_running_in_tray);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    fs::write(&path, content).map_err(|error| error.to_string())?;
    Ok(())
}
