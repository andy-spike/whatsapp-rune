use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, ErrorCode, OpenFlags};

use super::migrations;
use crate::domain::{
    ChatId, DatabaseBackupInfo, DatabaseBackupKind, MediaPreview, Mention, MessageId, MessageItem,
    MessageKind, ReceiptState, UserId, last_sender_of, platform_fs,
};
use crate::storage::{Result, StorageError};

const BACKUP_MARKER: &str = ".backup-";
const CORRUPT_MARKER: &str = ".corrupt-";
const PARTIAL_SUFFIX: &str = ".backup-partial";
const RESTORE_PARTIAL_SUFFIX: &str = ".restore-partial";
const RETENTION: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const MANUAL_RETENTION: Duration = Duration::from_secs(30 * 24 * 60 * 60);
const ROUTINE_INTERVAL_SECS: i64 = 24 * 60 * 60;
const KEEP_AUTOMATIC: usize = 3;
const KEEP_MANUAL: usize = 3;
static PARTIAL_SEQ: AtomicU64 = AtomicU64::new(0);

fn unique_partial_path(db: &Path) -> PathBuf {
    let seq = PARTIAL_SEQ.fetch_add(1, Ordering::Relaxed);
    with_suffix(db, &format!("{PARTIAL_SUFFIX}-{}-{seq}", std::process::id()))
}

fn with_suffix(db: &Path, suffix: &str) -> PathBuf {
    let mut name = db.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

pub(super) fn backup_path(db: &Path, version: u32) -> PathBuf {
    with_suffix(db, &format!("{BACKUP_MARKER}v{version}"))
}

fn kind_path(db: &Path, conn: &Connection, kind: DatabaseBackupKind, now: i64) -> Result<PathBuf> {
    let stamp = now.max(0);
    Ok(match kind {
        DatabaseBackupKind::Migration => {
            let version: u32 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
            backup_path(db, version)
        }
        DatabaseBackupKind::Automatic => with_suffix(db, &format!("{BACKUP_MARKER}auto-{stamp}")),
        DatabaseBackupKind::Manual => with_suffix(db, &format!("{BACKUP_MARKER}manual-{stamp}")),
    })
}

fn retention_limit(kind: DatabaseBackupKind) -> usize {
    match kind {
        DatabaseBackupKind::Migration => 1,
        DatabaseBackupKind::Automatic => KEEP_AUTOMATIC,
        DatabaseBackupKind::Manual => KEEP_MANUAL,
    }
}

fn is_all_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn parse_backup_suffix(suffix: &str) -> Option<(DatabaseBackupKind, Option<i64>)> {
    if let Some(rest) = suffix.strip_prefix('v') {
        return is_all_digits(rest).then_some((DatabaseBackupKind::Migration, None));
    }
    let (kind, rest) = if let Some(rest) = suffix.strip_prefix("auto-") {
        (DatabaseBackupKind::Automatic, rest)
    } else {
        (DatabaseBackupKind::Manual, suffix.strip_prefix("manual-")?)
    };
    is_all_digits(rest).then(|| rest.parse::<i64>().ok().map(|ts| (kind, Some(ts)))).flatten()
}

fn modified_unix_secs(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |duration| i64::try_from(duration.as_secs()).unwrap_or(i64::MAX))
}

fn existing_with_marker(db: &Path, marker: &str) -> io::Result<Vec<PathBuf>> {
    let Some(name) = db.file_name() else {
        return Ok(Vec::new());
    };
    let mut prefix = OsString::from(name);
    prefix.push(marker);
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

fn existing(db: &Path) -> io::Result<Vec<PathBuf>> {
    existing_with_marker(db, BACKUP_MARKER)
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

pub fn remove_partials(db: &Path) -> io::Result<()> {
    for path in existing_with_marker(db, PARTIAL_SUFFIX)? {
        remove(&path)?;
        for suffix in ["-wal", "-shm", "-journal"] {
            remove(&with_suffix(&path, suffix))?;
        }
    }
    Ok(())
}

pub(super) fn remove_all(db: &Path) -> io::Result<()> {
    existing_with_marker(db, BACKUP_MARKER)?
        .iter()
        .try_for_each(|path| remove(path))?;
    existing_with_marker(db, CORRUPT_MARKER)?
        .iter()
        .try_for_each(|path| remove(path))?;
    remove_partials(db)?;
    remove(&with_suffix(db, RESTORE_PARTIAL_SUFFIX))
}

pub(super) fn remove_expired(db: &Path, now: SystemTime) -> io::Result<()> {
    let Some(db_name) = db.file_name().and_then(|name| name.to_str()) else {
        return Ok(());
    };
    let prefix = format!("{db_name}{BACKUP_MARKER}");
    for path in existing(db)? {
        let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Some(suffix) = file_name.strip_prefix(&prefix) else {
            continue;
        };
        let retention = match parse_backup_suffix(suffix) {
            Some((DatabaseBackupKind::Migration, _))
            | Some((DatabaseBackupKind::Automatic, _)) => RETENTION,
            Some((DatabaseBackupKind::Manual, _)) => MANUAL_RETENTION,
            None => continue,
        };
        let modified = fs::metadata(&path)?.modified()?;
        if now
            .duration_since(modified)
            .is_ok_and(|age| age >= retention)
        {
            remove(&path)?;
        }
    }
    for path in existing_with_marker(db, CORRUPT_MARKER)? {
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

pub fn has_interrupted_restore(db: &Path) -> bool {
    !db.exists()
        && (with_suffix(db, RESTORE_PARTIAL_SUFFIX).exists()
            || existing_with_marker(db, CORRUPT_MARKER)
                .is_ok_and(|paths| !paths.is_empty()))
}

pub fn map_corrupt_error(error: rusqlite::Error) -> StorageError {
    match &error {
        rusqlite::Error::SqliteFailure(ffi, _)
            if matches!(
                ffi.code,
                ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase
            ) =>
        {
            StorageError::Corrupt(error.to_string())
        }
        _ => StorageError::Database(error),
    }
}

pub fn quick_check_connection(conn: &Connection) -> Result<()> {
    let result: String = conn
        .query_row("PRAGMA quick_check(1)", [], |row| row.get(0))
        .map_err(map_corrupt_error)?;
    if result.eq_ignore_ascii_case("ok") {
        Ok(())
    } else {
        Err(StorageError::Corrupt(result))
    }
}

const SQLITE_HEADER: &[u8; 16] = b"SQLite format 3\0";

pub fn verify_sqlite_header(path: &Path) -> Result<()> {
    use std::io::Read as _;
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let len = file.metadata()?.len();
    if len == 0 {
        return Ok(());
    }
    if len < SQLITE_HEADER.len() as u64 {
        return Err(StorageError::Corrupt(
            "database file is truncated".into(),
        ));
    }
    let mut header = [0u8; 16];
    file.read_exact(&mut header)?;
    if &header != SQLITE_HEADER {
        return Err(StorageError::Corrupt(
            "file does not have a valid SQLite header".into(),
        ));
    }
    Ok(())
}

pub fn verify_backup_file(path: &Path) -> Result<()> {
    let meta = fs::metadata(path).map_err(|error| {
        StorageError::Corrupt(format!("cannot read backup file: {error}"))
    })?;
    if !meta.is_file() {
        return Err(StorageError::Corrupt("backup path is not a file".into()));
    }
    if meta.len() == 0 {
        return Err(StorageError::Corrupt("backup file is empty".into()));
    }
    verify_sqlite_header(path)?;
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(map_corrupt_error)?;
    conn.busy_timeout(Duration::from_millis(2000))
        .map_err(map_corrupt_error)?;
    quick_check_connection(&conn)?;
    migrations::check_version(&conn).map_err(|error| match error {
        StorageError::Database(db_err) => map_corrupt_error(db_err),
        other => other,
    })?;
    Ok(())
}

pub fn list_backups(db: &Path) -> Vec<DatabaseBackupInfo> {
    let Some(db_name) = db.file_name().and_then(|name| name.to_str()) else {
        return Vec::new();
    };
    let prefix = format!("{db_name}{BACKUP_MARKER}");
    let Ok(paths) = existing(db) else {
        return Vec::new();
    };
    let mut backups = Vec::new();
    for path in paths {
        let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Some(suffix) = file_name.strip_prefix(&prefix) else {
            continue;
        };
        let Some((kind, parsed_ts)) = parse_backup_suffix(suffix) else {
            continue;
        };
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let created_at = parsed_ts.unwrap_or_else(|| modified_unix_secs(&meta));
        backups.push(DatabaseBackupInfo {
            file_name: file_name.to_owned(),
            path,
            created_at,
            size_bytes: meta.len(),
            kind,
        });
    }
    backups.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| b.file_name.cmp(&a.file_name))
    });
    backups
}

pub fn latest_valid_backup(db: &Path) -> Option<DatabaseBackupInfo> {
    list_backups(db)
        .into_iter()
        .find(|info| verify_backup_file(&info.path).is_ok())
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
    File::open(partial)?.sync_all()?;
    Ok(())
}

fn prune_kind(db: &Path, kind: DatabaseBackupKind, keep_target: &Path) -> io::Result<()> {
    let keep_older = retention_limit(kind).saturating_sub(1);
    let mut others: Vec<DatabaseBackupInfo> = list_backups(db)
        .into_iter()
        .filter(|info| info.kind == kind && info.path != keep_target)
        .collect();
    if others.len() <= keep_older {
        return Ok(());
    }
    for info in others.drain(keep_older..) {
        remove(&info.path)?;
    }
    Ok(())
}

fn should_scrub(_kind: DatabaseBackupKind) -> bool { true }
fn should_clear_transient(_kind: DatabaseBackupKind) -> bool { true }

pub(super) fn refresh_scrubbed_chat_previews(tx: &Connection, chat_ids: &[String]) -> Result<()> {
    if chat_ids.is_empty() || !table_exists(tx, "chats")? { return Ok(()); }
    let has_seq = column_exists(tx, "messages", "seq")?;
    let mentions_col = if column_exists(tx, "messages", "mentions_json")? { "mentions_json" } else { "NULL" };
    let has_extra = column_exists(tx, "chats", "last_mentions_json")?
        && column_exists(tx, "chats", "last_sender")?
        && column_exists(tx, "chats", "last_media")?;
    let order = if has_seq { "timestamp DESC, seq DESC, id DESC" } else { "timestamp DESC, id DESC" };
    let latest_sql = format!("SELECT timestamp, outgoing, kind_json, receipt, deleted, sender_id, sender_name, {mentions_col} FROM messages WHERE chat_id = ?1 ORDER BY {order} LIMIT 1");
    let mut stmt = tx.prepare(&latest_sql).map_err(map_corrupt_error)?;
    for chat_id in chat_ids {
        let row = stmt.query_row([chat_id], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, bool>(4)?, r.get::<_, String>(5)?, r.get::<_, String>(6)?, r.get::<_, Option<String>>(7)?))
        });
        let latest = match row {
            Ok((timestamp, outgoing, kind_json, receipt_json, deleted, sender_id, sender_name, mentions_json)) => {
                let kind: Option<MessageKind> = serde_json::from_str(&kind_json).ok();
                let receipt = serde_json::from_str::<ReceiptState>(&receipt_json).unwrap_or(ReceiptState::Sent);
                let mentions: Vec<Mention> = mentions_json.as_deref().and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default();
                kind.map(|kind| MessageItem {
                    chat_id: ChatId::new(chat_id.as_str()), id: MessageId::new(""), timestamp, seq: 0,
                    sender_id: UserId::new(sender_id), sender_name, outgoing, kind, reply_to: None,
                    reactions: Vec::new(), receipt, edited: false, deleted, starred: false,
                    forwarded: false, mentions, view_once: false, view_once_opened: false,
                    kept: false, ephemeral_expiration: 0, link_preview: None, label_ids: Vec::new(),
                    ephemeral_start: 0,
                })
            }
            Err(rusqlite::Error::QueryReturnedNoRows) => None,
            Err(err) => return Err(map_corrupt_error(err)),
        };
        if let Some(msg) = latest {
            let preview = if msg.deleted { "This message was deleted".to_owned() } else { msg.preview() };
            let receipt = msg.outgoing.then_some(msg.receipt).and_then(|r| serde_json::to_string(&r).ok());
            if has_extra {
                let mentions = (!msg.deleted && !msg.mentions.is_empty()).then(|| serde_json::to_string(&msg.mentions).ok()).flatten();
                let (sender, media) = (last_sender_of(&msg), MediaPreview::of(&msg).map(MediaPreview::as_str));
                tx.execute("UPDATE chats SET last_message_preview = ?2, last_message_ts = ?3, last_message_outgoing = ?4, last_receipt = ?5, last_mentions_json = ?6, last_sender = ?7, last_media = ?8 WHERE id = ?1", rusqlite::params![chat_id, preview, msg.timestamp, msg.outgoing, receipt, mentions, sender, media]).map_err(map_corrupt_error)?;
            } else {
                tx.execute("UPDATE chats SET last_message_preview = ?2, last_message_ts = ?3, last_message_outgoing = ?4, last_receipt = ?5 WHERE id = ?1", rusqlite::params![chat_id, preview, msg.timestamp, msg.outgoing, receipt]).map_err(map_corrupt_error)?;
            }
        } else if has_extra {
            tx.execute("UPDATE chats SET last_message_preview = '', last_message_ts = 0, last_message_outgoing = 0, last_receipt = NULL, last_mentions_json = NULL, last_sender = NULL, last_media = NULL WHERE id = ?1", [chat_id]).map_err(map_corrupt_error)?;
        } else {
            tx.execute("UPDATE chats SET last_message_preview = '', last_message_ts = 0, last_message_outgoing = 0, last_receipt = NULL WHERE id = ?1", [chat_id]).map_err(map_corrupt_error)?;
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum BackupQuoteStub { Disappearing, Deleted, ViewOnce }
impl BackupQuoteStub {
    fn text(self) -> &'static str { match self { Self::Disappearing => "Disappearing message", Self::Deleted => "This message was deleted", Self::ViewOnce => crate::domain::VIEW_ONCE_RECEIVED_TEXT } }
    fn priority(self) -> u8 { match self { Self::Disappearing => 1, Self::Deleted => 2, Self::ViewOnce => 3 } }
}

fn redact_replies_to_deleted_targets(tx: &Connection, targets: &[(String, String, BackupQuoteStub)], has_reply_json: bool, has_draft_reply: bool, has_raw_proto: bool) -> Result<()> {
    use super::messages::wipe_cutoffs::{RawQuoteScrub, scrub_quoted_message_from_raw_proto};
    if targets.is_empty() || (!has_reply_json && !has_draft_reply) { return Ok(()); }
    let mut map: std::collections::HashMap<(&str, &str), BackupQuoteStub> = std::collections::HashMap::with_capacity(targets.len());
    for (chat_id, msg_id, stub) in targets {
        map.entry((chat_id.as_str(), msg_id.as_str()))
            .and_modify(|cur| if stub.priority() > cur.priority() { *cur = *stub; })
            .or_insert(*stub);
    }
    if has_reply_json {
        let raw_col = if has_raw_proto { "raw_proto" } else { "NULL" };
        let rows: Vec<(i64, String, String, Option<Vec<u8>>)> = {
            let mut stmt = tx.prepare(&format!("SELECT row_id, chat_id, reply_json, {raw_col} FROM messages WHERE reply_json IS NOT NULL")).map_err(map_corrupt_error)?;
            let mapped = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))).map_err(map_corrupt_error)?;
            mapped.collect::<rusqlite::Result<_>>().map_err(map_corrupt_error)?
        };
        let mut update_reply = tx.prepare("UPDATE messages SET reply_json = ?2 WHERE row_id = ?1").map_err(map_corrupt_error)?;
        let mut update_raw = tx.prepare("UPDATE messages SET raw_proto = ?2 WHERE row_id = ?1").map_err(map_corrupt_error)?;
        for (row_id, chat_id, reply_json, raw_proto) in rows {
            let Ok(mut quote) = serde_json::from_str::<crate::domain::QuotedMessage>(&reply_json) else { continue; };
            let target_chat = quote.remote_jid.as_ref().map_or(chat_id.as_str(), ChatId::as_str);
            let Some(stub) = map.get(&(target_chat, quote.message_id.as_str())).copied().map(BackupQuoteStub::text) else { continue; };
            if quote.preview != stub || quote.thumbnail_path.is_some() {
                quote.preview = stub.to_owned();
                quote.thumbnail_path = None;
                update_reply.execute(rusqlite::params![row_id, serde_json::to_string(&quote)?]).map_err(map_corrupt_error)?;
            }
            if let Some(bytes) = raw_proto {
                match scrub_quoted_message_from_raw_proto(&bytes) {
                    RawQuoteScrub::Unchanged => {}
                    RawQuoteScrub::Scrubbed(scrubbed) => { update_raw.execute(rusqlite::params![row_id, scrubbed]).map_err(map_corrupt_error)?; }
                    RawQuoteScrub::Undecodable => { update_raw.execute(rusqlite::params![row_id, Option::<Vec<u8>>::None]).map_err(map_corrupt_error)?; }
                }
            }
        }
    }
    if has_draft_reply {
        let rows: Vec<(String, String)> = {
            let mut stmt = tx.prepare("SELECT chat_id, reply_json FROM drafts WHERE reply_json IS NOT NULL").map_err(map_corrupt_error)?;
            let mapped = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?))).map_err(map_corrupt_error)?;
            mapped.collect::<rusqlite::Result<_>>().map_err(map_corrupt_error)?
        };
        let mut update = tx.prepare("UPDATE drafts SET reply_json = ?2 WHERE chat_id = ?1").map_err(map_corrupt_error)?;
        for (chat_id, reply_json) in rows {
            let Ok(mut quote) = serde_json::from_str::<crate::domain::QuotedMessage>(&reply_json) else { continue; };
            let target_chat = quote.remote_jid.as_ref().map_or(chat_id.as_str(), ChatId::as_str);
            let Some(stub) = map.get(&(target_chat, quote.message_id.as_str())).copied().map(BackupQuoteStub::text) else { continue; };
            if quote.preview == stub && quote.thumbnail_path.is_none() { continue; }
            quote.preview = stub.to_owned();
            quote.thumbnail_path = None;
            update.execute(rusqlite::params![chat_id, serde_json::to_string(&quote)?]).map_err(map_corrupt_error)?;
        }
    }
    Ok(())
}

fn scrub_backup_sensitive_content(partial: &Path, clear_transient: bool) -> Result<()> {
    {
        let mut conn = Connection::open(partial).map_err(map_corrupt_error)?;
        conn.busy_timeout(Duration::from_millis(2000)).map_err(map_corrupt_error)?;
        conn.execute_batch("PRAGMA secure_delete = ON; PRAGMA foreign_keys = ON;").map_err(map_corrupt_error)?;
        if table_exists(&conn, "messages")? {
            let has_vo = column_exists(&conn, "messages", "view_once")?;
            let cond = match (has_vo, column_exists(&conn, "messages", "ephemeral_expiration")?, column_exists(&conn, "messages", "kept")?) {
                (true, true, true) => Some("view_once = 1 OR (ephemeral_expiration > 0 AND kept = 0)"),
                (true, true, false) => Some("view_once = 1 OR ephemeral_expiration > 0"),
                (true, false, _) => Some("view_once = 1"),
                (false, true, true) => Some("ephemeral_expiration > 0 AND kept = 0"),
                (false, true, false) => Some("ephemeral_expiration > 0"),
                (false, false, _) => None,
            };
            let has_reply = column_exists(&conn, "messages", "reply_json")?;
            let has_raw_proto = column_exists(&conn, "messages", "raw_proto")?;
            let has_draft_reply = table_exists(&conn, "drafts")? && column_exists(&conn, "drafts", "reply_json")?;
            let has_deleted = column_exists(&conn, "messages", "deleted")?;
            if cond.is_some() || has_raw_proto || (has_deleted && (has_reply || has_draft_reply)) {
                let tx = conn.transaction().map_err(map_corrupt_error)?;
                let mut targets: Vec<(String, String, BackupQuoteStub)> = Vec::new();
                if has_deleted && (has_reply || has_draft_reply) {
                    let mut stmt = tx.prepare("SELECT chat_id, id FROM messages WHERE deleted = 1").map_err(map_corrupt_error)?;
                    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, BackupQuoteStub::Deleted))).map_err(map_corrupt_error)?;
                    targets.extend(rows.collect::<rusqlite::Result<Vec<_>>>().map_err(map_corrupt_error)?);
                }
                if let Some(cond) = cond {
                    if has_reply || has_draft_reply {
                        let vo_expr = if has_vo { "view_once" } else { "0" };
                        let mut stmt = tx.prepare(&format!("SELECT chat_id, id, {vo_expr} FROM messages WHERE {cond}")).map_err(map_corrupt_error)?;
                        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, if r.get::<_, bool>(2)? { BackupQuoteStub::ViewOnce } else { BackupQuoteStub::Disappearing }))).map_err(map_corrupt_error)?;
                        targets.extend(rows.collect::<rusqlite::Result<Vec<_>>>().map_err(map_corrupt_error)?);
                    }
                    let affected_chats: Vec<String> = if table_exists(&tx, "chats")? {
                        let mut stmt = tx.prepare(&format!("SELECT DISTINCT chat_id FROM messages WHERE {cond}")).map_err(map_corrupt_error)?;
                        let rows = stmt.query_map([], |row| row.get::<_, String>(0)).map_err(map_corrupt_error)?;
                        rows.collect::<rusqlite::Result<_>>().map_err(map_corrupt_error)?
                    } else { Vec::new() };
                    if table_exists(&tx, "messages_fts")? {
                        let _ = tx.execute("INSERT INTO messages_fts(messages_fts, rank) VALUES('secure-delete', 1)", []);
                        tx.execute(&format!("DELETE FROM messages_fts WHERE rowid IN (SELECT row_id FROM messages WHERE {cond})"), []).map_err(map_corrupt_error)?;
                    }
                    tx.execute(&format!("DELETE FROM messages WHERE {cond}"), []).map_err(map_corrupt_error)?;
                    for aux in ["message_secrets", "message_reactions", "message_receipts", "message_labels"] {
                        if table_exists(&tx, aux)? {
                            tx.execute(&format!("DELETE FROM {aux} WHERE NOT EXISTS (SELECT 1 FROM messages m WHERE m.chat_id = {aux}.chat_id AND m.id = {aux}.message_id)"), []).map_err(map_corrupt_error)?;
                        }
                    }
                    if table_exists(&tx, "community_comments")? {
                        let extra = if column_exists(&tx, "community_comments", "ephemeral_expiration")? { " OR ephemeral_expiration > 0" } else { "" };
                        tx.execute(&format!("DELETE FROM community_comments WHERE NOT EXISTS (SELECT 1 FROM messages m WHERE m.chat_id = community_comments.chat_id AND m.id = community_comments.parent_message_id){extra}"), []).map_err(map_corrupt_error)?;
                    }
                    if table_exists(&tx, "expired_message_tombstones")? {
                        tx.execute("DELETE FROM expired_message_tombstones", []).map_err(map_corrupt_error)?;
                    }
                    refresh_scrubbed_chat_previews(&tx, &affected_chats)?;
                }
                redact_replies_to_deleted_targets(&tx, &targets, has_reply, has_draft_reply, has_raw_proto)?;
                if has_raw_proto {
                    super::messages::wipe_cutoffs::scrub_all_raw_proto_quotes_in_tx(&tx, false)?;
                }
                tx.commit().map_err(map_corrupt_error)?;
            }
        }
        if clear_transient {
            let tx = conn.transaction().map_err(map_corrupt_error)?;
            for table in [
                "status_items",
                "status_mutes",
                "status_viewers",
                "history_sync_staging",
                "incoming_scheduled_envelopes",
                "pending_scheduled_reveals",
                "pending_mutations",
            ] {
                if table_exists(&tx, table)? {
                    tx.execute(&format!("DELETE FROM {table}"), [])
                        .map_err(map_corrupt_error)?;
                }
            }
            tx.commit().map_err(map_corrupt_error)?;
        }
        conn.execute_batch("PRAGMA secure_delete = ON; PRAGMA wal_checkpoint(TRUNCATE); VACUUM;")
            .map_err(map_corrupt_error)?;
    }
    for suffix in ["-wal", "-shm", "-journal"] {
        let _ = remove(&with_suffix(partial, suffix));
    }
    File::open(partial)?.sync_all()?;
    Ok(())
}

fn finish_backup_info(target: PathBuf, kind: DatabaseBackupKind, now: i64) -> DatabaseBackupInfo {
    let size_bytes = fs::metadata(&target).map(|meta| meta.len()).unwrap_or(0);
    let file_name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let created_at = match kind { DatabaseBackupKind::Migration => now, _ => now.max(0) };
    DatabaseBackupInfo { file_name, path: target, created_at, size_bytes, kind }
}

fn write_verified(
    conn: &Connection,
    partial: &Path,
    target: &Path,
    scrub: bool,
    clear_transient: bool,
) -> Result<()> {
    let copied = write_copy(conn, partial).and_then(|()| {
        if scrub {
            scrub_backup_sensitive_content(partial, clear_transient)?;
        }
        verify_backup_file(partial)?;
        fs::rename(partial, target)?;
        Ok(())
    });
    if let Err(error) = copied {
        let _ = remove(partial);
        return Err(StorageError::Backup(error.to_string()));
    }
    Ok(())
}

pub fn create_kind(conn: &Connection, db: &Path, kind: DatabaseBackupKind, now: i64) -> Result<DatabaseBackupInfo> {
    let partial = unique_partial_path(db);
    let target = kind_path(db, conn, kind, now)?;
    write_verified(conn, &partial, &target, should_scrub(kind), should_clear_transient(kind))?;
    if let Err(error) = prune_kind(db, kind, &target) { tracing::warn!(%error, "could not prune old database backups"); }
    Ok(finish_backup_info(target, kind, now))
}

pub(super) fn create_kind_checked(
    conn: &Connection,
    db: &Path,
    kind: DatabaseBackupKind,
    now: i64,
    backup_lock: &Mutex<()>,
    wipe_gen: &AtomicU64,
    expected_gen: u64,
) -> Result<Option<DatabaseBackupInfo>> {
    let partial = unique_partial_path(db);
    let target = kind_path(db, conn, kind, now)?;
    let copied = write_copy(conn, &partial).and_then(|()| {
        if should_scrub(kind) {
            scrub_backup_sensitive_content(&partial, should_clear_transient(kind))?;
        }
        Ok(())
    });
    let _guard = backup_lock.lock().unwrap_or_else(PoisonError::into_inner);
    if wipe_gen.load(Ordering::Acquire) != expected_gen {
        let _ = remove(&partial);
        return Ok(None);
    }
    if let Err(error) = copied.and_then(|()| {
        verify_backup_file(&partial)?;
        fs::rename(&partial, &target)?;
        Ok(())
    }) {
        let _ = remove(&partial);
        return Err(StorageError::Backup(error.to_string()));
    }
    if let Err(error) = prune_kind(db, kind, &target) {
        tracing::warn!(%error, "could not prune old database backups");
    }
    Ok(Some(finish_backup_info(target, kind, now)))
}

fn has_recent_backup(db: &Path, now: i64) -> bool {
    list_backups(db).into_iter().any(|info| {
        matches!(
            info.kind,
            DatabaseBackupKind::Automatic | DatabaseBackupKind::Manual
        ) && info.created_at <= now
            && (now - info.created_at) < ROUTINE_INTERVAL_SECS
    })
}

pub fn create_routine_if_due(
    conn: &Connection,
    db: &Path,
    now: i64,
) -> Result<Option<DatabaseBackupInfo>> {
    if has_recent_backup(db, now) {
        return Ok(None);
    }
    create_kind(conn, db, DatabaseBackupKind::Automatic, now).map(Some)
}

pub(super) fn create_routine_if_due_checked(conn: &Connection, db: &Path, now: i64, backup_lock: &Mutex<()>, wipe_gen: &AtomicU64, expected_gen: u64) -> Result<Option<DatabaseBackupInfo>> {
    if has_recent_backup(db, now) { return Ok(None); }
    create_kind_checked(conn, db, DatabaseBackupKind::Automatic, now, backup_lock, wipe_gen, expected_gen)
}

pub(super) fn create(conn: &Connection, db: &Path, version: u32) -> Result<PathBuf> {
    let partial = unique_partial_path(db);
    let target = backup_path(db, version);
    write_verified(conn, &partial, &target, should_scrub(DatabaseBackupKind::Migration), should_clear_transient(DatabaseBackupKind::Migration))?;
    if let Err(error) = prune_kind(db, DatabaseBackupKind::Migration, &target) {
        tracing::warn!(%error, "could not prune old migration backups");
    }
    Ok(target)
}

fn next_corrupt_path(db: &Path, stamp: i64) -> PathBuf {
    let base = with_suffix(db, &format!(".corrupt-{stamp}"));
    if !base.exists() {
        return base;
    }
    let mut seq = 1u32;
    loop {
        let candidate = with_suffix(db, &format!(".corrupt-{stamp}-{seq}"));
        if !candidate.exists() {
            return candidate;
        }
        seq = seq.saturating_add(1);
    }
}

fn copy_to_staging(backup_path: &Path, staging: &Path) -> Result<()> {
    remove(staging)?;
    let mut src = File::open(backup_path)?;
    let mut dst = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(staging)?;
    io::copy(&mut src, &mut dst)?;
    dst.sync_all()?;
    Ok(())
}

fn table_exists(conn: &Connection, name: &str) -> Result<bool> {
    conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)", [name], |row| row.get(0)).map_err(map_corrupt_error)
}

fn column_exists(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    conn.query_row(&format!("SELECT EXISTS(SELECT 1 FROM pragma_table_info('{table}') WHERE name = ?1)"), [column], |row| row.get(0)).map_err(map_corrupt_error)
}

fn cleanup_staging(staging: &Path) {
    let _ = remove(staging);
    for suffix in ["-wal", "-shm", "-journal"] {
        let _ = remove(&with_suffix(staging, suffix));
    }
}

fn mark_staging_for_resync(staging: &Path) -> Result<()> {
    {
        let mut conn = Connection::open(staging).map_err(map_corrupt_error)?;
        conn.busy_timeout(Duration::from_millis(2000))
            .map_err(map_corrupt_error)?;
        let tx = conn.transaction().map_err(map_corrupt_error)?;
        if table_exists(&tx, "account_meta")?
            && column_exists(&tx, "account_meta", "app_state_needs_resync")?
        {
            tx.execute(
                "INSERT INTO account_meta (id, app_state_needs_resync) VALUES (1, 1)
                 ON CONFLICT(id) DO UPDATE SET app_state_needs_resync = 1",
                [],
            )
            .map_err(map_corrupt_error)?;
        }
        for table in [
            "offline_queue",
            "pending_read_receipts",
            "pending_unread_marks",
        ] {
            if table_exists(&tx, table)? {
                tx.execute(&format!("DELETE FROM {table}"), [])
                    .map_err(map_corrupt_error)?;
            }
        }
        tx.commit().map_err(map_corrupt_error)?;
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
            .map_err(map_corrupt_error)?;
    }
    for suffix in ["-wal", "-shm", "-journal"] {
        let _ = remove(&with_suffix(staging, suffix));
    }
    File::open(staging)?.sync_all()?;
    Ok(())
}

pub fn restore_backup(db: &Path, backup_path: &Path, now: i64) -> Result<()> {
    verify_backup_file(backup_path)?;
    if let Some(parent) = db.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        platform_fs::create_private_dir(parent)?;
    }
    let staging = with_suffix(db, RESTORE_PARTIAL_SUFFIX);
    if let Err(error) = copy_to_staging(backup_path, &staging)
        .and_then(|()| verify_backup_file(&staging))
        .and_then(|()| mark_staging_for_resync(&staging))
        .and_then(|()| verify_backup_file(&staging))
    {
        cleanup_staging(&staging);
        return Err(error);
    }
    let moved_aside = if db.exists() {
        let corrupt = next_corrupt_path(db, now.max(0));
        if let Err(error) = fs::rename(db, &corrupt) {
            cleanup_staging(&staging);
            return Err(error.into());
        }
        Some(corrupt)
    } else {
        None
    };
    let mut moved_sidecars = Vec::new();
    for suffix in ["-wal", "-shm", "-journal"] {
        let src = with_suffix(db, suffix);
        if let Some(corrupt) = &moved_aside {
            match fs::rename(&src, with_suffix(corrupt, suffix)) {
                Ok(()) => moved_sidecars.push(suffix),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(_) => { let _ = remove(&src); }
            }
        } else { let _ = remove(&src); }
    }
    if let Err(error) = fs::rename(&staging, db) {
        if let Some(corrupt) = moved_aside {
            let _ = fs::rename(&corrupt, db);
            for suffix in moved_sidecars { let _ = fs::rename(with_suffix(&corrupt, suffix), with_suffix(db, suffix)); }
        }
        cleanup_staging(&staging);
        return Err(error.into());
    }
    platform_fs::restrict_database_files(db);
    Ok(())
}

#[cfg(test)]
mod tests;
