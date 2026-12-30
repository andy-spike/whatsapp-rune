pub(super) const SCHEMA_VERSION: u32 = 52;

pub(super) const SCHEMA_V1: &str = "
CREATE TABLE chats (
    id                    TEXT PRIMARY KEY NOT NULL,
    kind                  TEXT NOT NULL,
    title                 TEXT NOT NULL,
    avatar_path           TEXT,
    initials              TEXT NOT NULL,
    last_message_preview  TEXT NOT NULL,
    last_message_ts       INTEGER NOT NULL,
    last_message_outgoing INTEGER NOT NULL,
    last_receipt          TEXT,
    unread_count          INTEGER NOT NULL,
    pinned                INTEGER NOT NULL,
    muted_until           INTEGER,
    archived              INTEGER NOT NULL,
    last_sender           TEXT,
    last_media            TEXT,
    ephemeral_expiration  INTEGER NOT NULL DEFAULT 0,
    pinned_message_id     TEXT,
    pinned_until          INTEGER,
    is_favorite           INTEGER NOT NULL DEFAULT 0,
    is_locked             INTEGER NOT NULL DEFAULT 0,
    last_mentions_json    TEXT,
    notify_for_json       TEXT NOT NULL DEFAULT '\"All\"',
    pinned_messages_json  TEXT,
    marked_unread         INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX chats_order ON chats (archived, pinned DESC, last_message_ts DESC, id);
CREATE INDEX chats_extras
    ON chats (id)
    WHERE notify_for_json != '\"All\"' OR pinned_messages_json IS NOT NULL;

CREATE TABLE labels (
    id          TEXT PRIMARY KEY NOT NULL,
    name        TEXT NOT NULL,
    color       INTEGER NOT NULL DEFAULT 0,
    order_index INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE chat_labels (
    chat_id  TEXT NOT NULL,
    label_id TEXT NOT NULL,
    PRIMARY KEY (chat_id, label_id)
);
CREATE INDEX chat_labels_by_label ON chat_labels (label_id);

CREATE TABLE messages (
    row_id               INTEGER PRIMARY KEY,
    chat_id              TEXT NOT NULL,
    id                   TEXT NOT NULL,
    timestamp            INTEGER NOT NULL,
    sender_id            TEXT NOT NULL,
    sender_name          TEXT NOT NULL,
    outgoing             INTEGER NOT NULL,
    kind_json            TEXT NOT NULL,
    reply_json           TEXT,
    receipt              TEXT NOT NULL,
    edited               INTEGER NOT NULL,
    deleted              INTEGER NOT NULL,
    starred              INTEGER NOT NULL,
    forwarded            INTEGER NOT NULL DEFAULT 0,
    media_local_path     TEXT,
    media_thumbnail_path TEXT,
    media_status_json    TEXT,
    media_sha256         BLOB,
    raw_proto            BLOB,
    wire_sender          TEXT,
    mentions_json        TEXT,
    view_once            INTEGER NOT NULL DEFAULT 0,
    view_once_opened     INTEGER NOT NULL DEFAULT 0,
    kept                 INTEGER NOT NULL DEFAULT 0,
    ephemeral_expiration INTEGER NOT NULL DEFAULT 0,
    link_preview_json    TEXT,
    ephemeral_start      INTEGER NOT NULL DEFAULT 0,
    seq                  INTEGER NOT NULL DEFAULT 0,
    edited_at            INTEGER NOT NULL DEFAULT 0,
    UNIQUE (chat_id, id)
);
CREATE INDEX messages_sender ON messages (sender_id);
CREATE INDEX messages_page ON messages (chat_id, timestamp, seq, id);
CREATE INDEX messages_active_ts ON messages (timestamp DESC, seq DESC, id DESC) WHERE deleted = 0;
CREATE INDEX messages_expiry_due
    ON messages (((CASE WHEN ephemeral_start > 0 THEN ephemeral_start ELSE timestamp END) + ephemeral_expiration))
    WHERE ephemeral_expiration > 0 AND kept = 0;
CREATE INDEX messages_media_local_path
    ON messages (media_local_path)
    WHERE media_local_path IS NOT NULL;
CREATE INDEX messages_media_thumbnail_path
    ON messages (media_thumbnail_path)
    WHERE media_thumbnail_path IS NOT NULL;
CREATE INDEX messages_link_preview_thumbnail
    ON messages (json_extract(link_preview_json, '$.thumbnail_path'))
    WHERE link_preview_json IS NOT NULL;
CREATE INDEX messages_irreplaceable_media
    ON messages (media_local_path)
    WHERE media_local_path IS NOT NULL AND raw_proto IS NULL;
CREATE INDEX messages_replies
    ON messages (chat_id)
    WHERE reply_json IS NOT NULL;
CREATE INDEX messages_starred
    ON messages (starred, timestamp DESC, seq DESC, id DESC)
    WHERE starred = 1;
CREATE INDEX messages_media_sha256
    ON messages (media_sha256, timestamp DESC)
    WHERE media_sha256 IS NOT NULL;
CREATE INDEX messages_downloading
    ON messages (chat_id, id)
    WHERE media_status_json LIKE '{\"Downloading\":%';
CREATE INDEX messages_pending_outgoing
    ON messages (chat_id, id)
    WHERE outgoing = 1 AND receipt = '\"Pending\"';
CREATE INDEX messages_unindexed_media_raw
    ON messages (row_id)
    WHERE raw_proto IS NOT NULL
      AND media_status_json IS NOT NULL
      AND media_sha256 IS NULL;
CREATE INDEX messages_global_media_ts
    ON messages (timestamp DESC, seq DESC, id DESC, chat_id DESC)
    WHERE deleted = 0 AND view_once = 0
      AND (kind_json LIKE '{\"Image\"%' OR kind_json LIKE '{\"Video\"%'
           OR kind_json LIKE '{\"Document\"%' OR link_preview_json IS NOT NULL
           OR kind_json LIKE '%http%');
CREATE INDEX messages_global_media_size
    ON messages ((COALESCE(CAST(json_extract(kind_json, '$.Image.media.size_bytes') AS INTEGER), CAST(json_extract(kind_json, '$.Video.media.size_bytes') AS INTEGER), CAST(json_extract(kind_json, '$.Document.media.size_bytes') AS INTEGER), 0)) DESC, timestamp DESC, seq DESC, id DESC, chat_id DESC)
    WHERE deleted = 0 AND view_once = 0
      AND (kind_json LIKE '{\"Image\"%' OR kind_json LIKE '{\"Video\"%'
           OR kind_json LIKE '{\"Document\"%' OR link_preview_json IS NOT NULL
           OR kind_json LIKE '%http%');

CREATE TABLE message_seq (
    id    INTEGER PRIMARY KEY CHECK (id = 1),
    value INTEGER NOT NULL
);

CREATE TABLE message_secrets (
    chat_id    TEXT NOT NULL,
    message_id TEXT NOT NULL,
    secret     BLOB NOT NULL,
    PRIMARY KEY (chat_id, message_id)
);

CREATE TABLE message_reactions (
    chat_id     TEXT NOT NULL,
    message_id  TEXT NOT NULL,
    sender_id   TEXT NOT NULL,
    emoji       TEXT NOT NULL,
    sender_name TEXT,
    timestamp   INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (chat_id, message_id, sender_id),
    FOREIGN KEY (chat_id, message_id) REFERENCES messages (chat_id, id) ON DELETE CASCADE
);
CREATE INDEX message_reactions_sender ON message_reactions (sender_id);

CREATE TABLE message_receipts (
    chat_id      TEXT NOT NULL,
    message_id   TEXT NOT NULL,
    user_id      TEXT NOT NULL,
    delivered_at INTEGER,
    read_at      INTEGER,
    played_at    INTEGER,
    PRIMARY KEY (chat_id, message_id, user_id),
    FOREIGN KEY (chat_id, message_id) REFERENCES messages (chat_id, id) ON DELETE CASCADE
);
CREATE INDEX message_receipts_user ON message_receipts (user_id);

CREATE VIRTUAL TABLE messages_fts USING fts5 (
    chat_id UNINDEXED,
    message_id UNINDEXED,
    body,
    tokenize = 'unicode61 remove_diacritics 2'
);
CREATE TRIGGER messages_fts_delete AFTER DELETE ON messages BEGIN
    DELETE FROM messages_fts WHERE rowid = old.row_id;
END;
INSERT INTO messages_fts(messages_fts, rank) VALUES('secure-delete', 1);

CREATE TABLE drafts (
    chat_id       TEXT PRIMARY KEY NOT NULL,
    text          TEXT NOT NULL DEFAULT '',
    reply_json    TEXT,
    mentions_json TEXT,
    updated_at    INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE scheduled_messages (
    id                   TEXT PRIMARY KEY NOT NULL,
    chat_id              TEXT NOT NULL,
    preview              TEXT NOT NULL,
    send_at              INTEGER NOT NULL,
    reveal_key_id        TEXT NOT NULL,
    reveal_key           BLOB NOT NULL,
    created_at           INTEGER NOT NULL,
    state                TEXT NOT NULL DEFAULT 'scheduled',
    ephemeral_expiration INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX scheduled_messages_chat ON scheduled_messages (chat_id, send_at);
CREATE INDEX scheduled_messages_reveal ON scheduled_messages (reveal_key_id);

CREATE TABLE chat_themes (
    chat_id      TEXT PRIMARY KEY NOT NULL,
    theme_json   TEXT NOT NULL,
    updated_ms   INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE message_labels (
    chat_id    TEXT NOT NULL,
    message_id TEXT NOT NULL,
    label_id   TEXT NOT NULL,
    PRIMARY KEY (chat_id, message_id, label_id),
    FOREIGN KEY (chat_id, message_id) REFERENCES messages (chat_id, id) ON DELETE CASCADE
);
CREATE INDEX message_labels_by_label ON message_labels (label_id);

CREATE TABLE contacts (id TEXT PRIMARY KEY NOT NULL, json TEXT NOT NULL);
CREATE TABLE groups (id TEXT PRIMARY KEY NOT NULL, json TEXT NOT NULL);
CREATE TABLE settings (id INTEGER PRIMARY KEY CHECK (id = 1), json TEXT NOT NULL);
CREATE TABLE account_meta (
    id                     INTEGER PRIMARY KEY CHECK (id = 1),
    pn                     TEXT,
    lid                    TEXT,
    app_state_needs_resync INTEGER NOT NULL DEFAULT 0,
    wipe_pending           INTEGER NOT NULL DEFAULT 0,
    wipe_session           INTEGER NOT NULL DEFAULT 0,
    wipe_db                INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE chat_history_cutoffs (
    chat_id        TEXT PRIMARY KEY NOT NULL,
    cleared_before INTEGER NOT NULL DEFAULT 0,
    deleted_at     INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE lid_pn_map (
    lid TEXT PRIMARY KEY NOT NULL,
    pn  TEXT NOT NULL
);

CREATE TABLE pending_mutations (
    seq        INTEGER PRIMARY KEY AUTOINCREMENT,
    chat_id    TEXT NOT NULL,
    target_id  TEXT NOT NULL,
    author_id  TEXT NOT NULL,
    from_me    INTEGER NOT NULL,
    timestamp  INTEGER NOT NULL,
    kind_json  TEXT NOT NULL,
    created_at INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX pending_mutations_target ON pending_mutations (chat_id, target_id, seq);

CREATE TABLE history_sync_staging (
    chat              TEXT NOT NULL,
    sender            TEXT NOT NULL,
    id                TEXT NOT NULL,
    sync_type         INTEGER,
    chunk_order       INTEGER,
    progress          INTEGER,
    session_id        TEXT,
    notification      BLOB,
    notification_hash TEXT,
    compressed        BLOB,
    compressed_hash   TEXT,
    ingested          INTEGER NOT NULL DEFAULT 0,
    created_at        INTEGER NOT NULL,
    PRIMARY KEY (chat, sender, id)
);
CREATE INDEX history_sync_staging_pending
    ON history_sync_staging (ingested, created_at);
CREATE INDEX history_sync_staging_hash
    ON history_sync_staging (compressed_hash);

CREATE TABLE status_items (
    id            TEXT PRIMARY KEY NOT NULL,
    author_id     TEXT NOT NULL,
    author_name   TEXT NOT NULL,
    wire_author   TEXT,
    outgoing      INTEGER NOT NULL DEFAULT 0,
    timestamp     INTEGER NOT NULL,
    content_json  TEXT NOT NULL,
    viewed        INTEGER NOT NULL DEFAULT 0,
    raw_proto     BLOB,
    audience_json TEXT
);
CREATE INDEX status_items_author_ts ON status_items (author_id, timestamp);
CREATE TABLE status_mutes (
    user_id TEXT PRIMARY KEY NOT NULL,
    muted   INTEGER NOT NULL DEFAULT 1
);
CREATE TABLE status_viewers (
    status_id  TEXT NOT NULL,
    viewer_id  TEXT NOT NULL,
    viewed_at  INTEGER,
    reaction   TEXT,
    reacted_at INTEGER,
    PRIMARY KEY (status_id, viewer_id)
);
CREATE INDEX status_viewers_by_status ON status_viewers (status_id);

CREATE TABLE call_logs (
    call_id           TEXT PRIMARY KEY NOT NULL,
    peer_id           TEXT NOT NULL,
    peer_name         TEXT NOT NULL,
    chat_id           TEXT,
    direction         TEXT NOT NULL,
    is_video          INTEGER NOT NULL DEFAULT 0,
    is_group          INTEGER NOT NULL DEFAULT 0,
    outcome           TEXT NOT NULL,
    started_at        INTEGER NOT NULL,
    duration_secs     INTEGER,
    participants_json TEXT NOT NULL DEFAULT '[]'
);
CREATE INDEX call_logs_started_at ON call_logs(started_at DESC);

CREATE TABLE pending_file_deletes (
    path      TEXT PRIMARY KEY NOT NULL,
    queued_at INTEGER NOT NULL
);

CREATE TABLE quick_replies (
    id            TEXT PRIMARY KEY NOT NULL,
    shortcut      TEXT NOT NULL,
    message       TEXT NOT NULL,
    keywords_json TEXT NOT NULL DEFAULT '[]',
    count         INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE favorite_chats (
    chat_id TEXT PRIMARY KEY NOT NULL
);

CREATE TABLE deferred_chat_flags (
    chat_id    TEXT PRIMARY KEY NOT NULL,
    flags_json TEXT NOT NULL
);

CREATE TABLE contact_disappearing_defaults (
    user_id           TEXT PRIMARY KEY NOT NULL,
    duration          INTEGER NOT NULL DEFAULT 0,
    setting_timestamp INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE incoming_scheduled_envelopes (
    reveal_key_id        TEXT NOT NULL,
    chat_id              TEXT NOT NULL,
    message_id           TEXT NOT NULL,
    sender_id            TEXT NOT NULL,
    sender_name          TEXT NOT NULL,
    wire_sender          TEXT,
    outgoing             INTEGER NOT NULL DEFAULT 0,
    timestamp            INTEGER NOT NULL,
    scheduled_at         INTEGER NOT NULL DEFAULT 0,
    raw_proto            BLOB NOT NULL,
    created_at           INTEGER NOT NULL,
    ephemeral_expiration INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (chat_id, reveal_key_id)
);
CREATE INDEX incoming_scheduled_envelopes_chat
    ON incoming_scheduled_envelopes (chat_id);
CREATE INDEX incoming_scheduled_envelopes_reveal
    ON incoming_scheduled_envelopes (reveal_key_id);

CREATE TABLE pending_scheduled_reveals (
    reveal_key_id TEXT NOT NULL,
    chat_id       TEXT NOT NULL DEFAULT '',
    reveal_key    BLOB NOT NULL,
    scheduled_at  INTEGER,
    created_at    INTEGER NOT NULL,
    PRIMARY KEY (chat_id, reveal_key_id)
);
CREATE INDEX pending_scheduled_reveals_reveal
    ON pending_scheduled_reveals (reveal_key_id);

CREATE TABLE pending_read_receipts (
    id                 INTEGER PRIMARY KEY AUTOINCREMENT,
    chat_id            TEXT NOT NULL,
    sender_jid         TEXT,
    message_ids        TEXT NOT NULL,
    created_at         INTEGER NOT NULL,
    message_range_json TEXT
);
CREATE INDEX pending_read_receipts_chat
    ON pending_read_receipts (chat_id);

CREATE TABLE pending_unread_marks (
    chat_id    TEXT PRIMARY KEY NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE TABLE community_comments (
    chat_id              TEXT NOT NULL,
    parent_message_id    TEXT NOT NULL,
    id                   TEXT NOT NULL,
    sender_id            TEXT NOT NULL,
    sender_name          TEXT NOT NULL,
    outgoing             INTEGER NOT NULL DEFAULT 0,
    timestamp            INTEGER NOT NULL,
    text                 TEXT NOT NULL,
    ephemeral_expiration INTEGER NOT NULL DEFAULT 0,
    ephemeral_start      INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (chat_id, parent_message_id, id)
);
CREATE INDEX community_comments_thread
    ON community_comments (chat_id, parent_message_id, timestamp, id);
CREATE INDEX community_comments_expiry
    ON community_comments (ephemeral_expiration, ephemeral_start, timestamp)
    WHERE ephemeral_expiration > 0;

CREATE TABLE offline_queue (
    id                 INTEGER PRIMARY KEY AUTOINCREMENT,
    chat_id            TEXT NOT NULL,
    kind_json          TEXT NOT NULL,
    attempts           INTEGER NOT NULL DEFAULT 0,
    created_at         INTEGER NOT NULL,
    last_error         TEXT,
    message_range_json TEXT
);
CREATE INDEX offline_queue_chat ON offline_queue (chat_id, id);

CREATE TABLE deleted_message_tombstones (
    chat_id    TEXT NOT NULL,
    message_id TEXT NOT NULL,
    deleted_at INTEGER NOT NULL,
    PRIMARY KEY (chat_id, message_id)
);

CREATE TABLE expired_message_tombstones (
    chat_id    TEXT NOT NULL,
    message_id TEXT NOT NULL,
    expired_at INTEGER NOT NULL,
    PRIMARY KEY (chat_id, message_id)
);
CREATE INDEX expired_message_tombstones_at
    ON expired_message_tombstones (expired_at);
";

pub(super) const CHAT_COLUMNS: &str = "id, kind, title, avatar_path, initials, last_message_preview, \
     last_message_ts, last_message_outgoing, last_receipt, unread_count, pinned, muted_until, \
     archived, last_sender, last_media, ephemeral_expiration, pinned_message_id, pinned_until, \
     is_favorite, is_locked, last_mentions_json, notify_for_json, pinned_messages_json";

pub(super) const CHAT_BASE_COLUMNS: &str = "id, kind, title, avatar_path, initials, last_message_preview, \
     last_message_ts, last_message_outgoing, last_receipt, unread_count, pinned, muted_until, \
     archived, last_sender, last_media, ephemeral_expiration, pinned_message_id, pinned_until, \
     is_favorite, is_locked, last_mentions_json";

pub(super) const MESSAGE_COLUMNS: &str = "chat_id, id, timestamp, sender_id, sender_name, outgoing, \
     kind_json, reply_json, receipt, edited, deleted, starred, media_local_path, \
     media_thumbnail_path, media_status_json, forwarded, mentions_json, view_once, \
     view_once_opened, kept, ephemeral_expiration, link_preview_json, seq";

pub(super) const MARK_START: char = '\u{1}';
pub(super) const MARK_END: char = '\u{2}';
