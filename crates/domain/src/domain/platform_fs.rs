use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

pub fn restrict_database_files(db: &Path) {
    let name = db.as_os_str().to_owned();
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut file = name.clone();
        file.push(suffix);
        let path = std::path::PathBuf::from(file);
        if path.exists()
            && let Err(error) = fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
        {
            tracing::warn!(%error, "could not make a database file private");
        }
    }
}
