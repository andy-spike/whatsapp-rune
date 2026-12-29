use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DatabaseBackupKind {
    Migration,
    Automatic,
    Manual,
    PreAccountSwitch,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatabaseBackupInfo {
    pub file_name: String,
    pub path: PathBuf,
    pub created_at: i64,
    pub size_bytes: u64,
    pub kind: DatabaseBackupKind,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatabaseHealth {
    pub integrity_ok: bool,
    pub detail: Option<String>,
    pub last_checked_at: Option<i64>,
    pub backups: Vec<DatabaseBackupInfo>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountSwitchPrompt {
    pub previous_label: String,
    pub new_label: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReachoutTimelockNotice {
    pub active: bool,
    pub detail: Option<String>,
}
