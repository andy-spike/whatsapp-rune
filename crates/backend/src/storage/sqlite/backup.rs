use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use rusqlite::Connection;

use crate::storage::{Result, StorageError};

const BACKUP_MARKER: &str = ".backup-";
const PARTIAL_SUFFIX: &str = ".backup-partial";
const RETENTION: Duration = Duration::from_secs(7 * 24 * 60 * 60);

fn with_suffix(db: &Path, suffix: &str) -> PathBuf {
    let mut name = db.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

pub(super) fn backup_path(db: &Path, version: u32) -> PathBuf {
    with_suffix(db, &format!("{BACKUP_MARKER}v{version}"))
}

fn existing(db: &Path) -> io::Result<Vec<PathBuf>> {
    let Some(name) = db.file_name() else {
        return Ok(Vec::new());
    };
    let mut prefix = OsString::from(name);
    prefix.push(BACKUP_MARKER);
    let parent = db
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let entries = match fs::read_dir(parent) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry?;
        if entry
            .file_name()
            .as_encoded_bytes()
            .starts_with(prefix.as_encoded_bytes())
        {
            found.push(entry.path());
        }
    }
    Ok(found)
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

pub(super) fn remove_all(db: &Path) -> io::Result<()> {
    existing(db)?.iter().try_for_each(|path| remove(path))
}

pub(super) fn remove_expired(db: &Path, now: SystemTime) -> io::Result<()> {
    for path in existing(db)? {
        let modified = fs::metadata(&path)?.modified()?;
        if now
            .duration_since(modified)
            .is_ok_and(|age| age >= RETENTION)
        {
            remove(&path)?;
        }
    }
    Ok(())
}

fn write_copy(conn: &Connection, partial: &Path) -> Result<()> {
    remove(partial)?;
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(partial)?;
    let target = partial.to_str().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "the backup path is not valid UTF-8",
        )
    })?;
    conn.execute("VACUUM INTO ?1", [target])?;
    fs::File::open(partial)?.sync_all()?;
    Ok(())
}

pub(super) fn create(conn: &Connection, db: &Path, version: u32) -> Result<PathBuf> {
    let partial = with_suffix(db, PARTIAL_SUFFIX);
    let target = backup_path(db, version);
    let copied = write_copy(conn, &partial).and_then(|()| Ok(fs::rename(&partial, &target)?));
    if let Err(error) = copied {
        let _ = remove(&partial);
        return Err(StorageError::Backup(error.to_string()));
    }
    for path in existing(db)? {
        if path != target {
            remove(&path)?;
        }
    }
    Ok(target)
}

#[cfg(test)]
mod tests;
