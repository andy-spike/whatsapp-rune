use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

use super::APP_ID;

pub use crate::domain::platform_fs::restrict_database_files;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppPaths {
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub app_db: PathBuf,
    pub session_db: PathBuf,
    pub media_cache_dir: PathBuf,
    pub log_dir: PathBuf,
}

impl AppPaths {
    pub fn resolve() -> io::Result<Self> {
        Self::resolve_from(|key| std::env::var_os(key))
    }

    fn resolve_from(var: impl Fn(&str) -> Option<OsString>) -> io::Result<Self> {
        let absolute = |key: &str| var(key).map(PathBuf::from).filter(|p| p.is_absolute());
        let base = |xdg: &str, fallback: &str| {
            absolute(xdg)
                .or_else(|| absolute("HOME").map(|home| home.join(fallback)))
                .map(|dir| dir.join(APP_ID))
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::NotFound,
                        format!("neither {xdg} nor HOME is an absolute path"),
                    )
                })
        };
        let data_dir = base("XDG_DATA_HOME", ".local/share")?;
        let cache_dir = base("XDG_CACHE_HOME", ".cache")?;
        Ok(Self {
            app_db: data_dir.join("whatsapp-app.db"),
            session_db: data_dir.join("whatsapp-session.db"),
            media_cache_dir: cache_dir.join("media"),
            log_dir: base("XDG_STATE_HOME", ".local/state")?.join("logs"),
            data_dir,
            cache_dir,
        })
    }

    pub fn log_file(&self) -> PathBuf {
        self.log_dir.join("whatsapp-rune.log")
    }

    pub fn ensure_dirs(&self) -> io::Result<()> {
        for dir in [
            &self.data_dir,
            &self.cache_dir,
            &self.media_cache_dir,
            &self.log_dir,
        ] {
            create_private_dir(dir)?;
        }
        for db in [&self.app_db, &self.session_db] {
            restrict_database_files(db);
        }
        Ok(())
    }
}

pub(super) fn create_private_dir(dir: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
}
