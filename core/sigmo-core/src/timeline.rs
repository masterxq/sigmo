// SPDX-License-Identifier: AGPL-3.0-or-later
//! Timeline database (`sigmo.db`): threads, messages, reactions, edits, receipts, drafts, unread counters,
//! contacts and the outgoing queue. Synchronous (rusqlite on the shared SQLCipher build), so the same code
//! serves the core thread (writer) and the query path (separate read-only connection, WAL).

use std::path::Path;

use anyhow::{Context, Result};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, Row};
use serde_json::{json, Value};

const SCHEMA_VERSION: i64 = 4;

/// Prefix of a contact key that is a PNI (`ids::contact_key`).
pub(crate) const PNI_PREFIX: &str = "PNI:";

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS kv (k TEXT PRIMARY KEY, v TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS threads (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    title TEXT NOT NULL DEFAULT '',
    avatar TEXT NOT NULL DEFAULT '',
    last_ts INTEGER NOT NULL DEFAULT 0,
    last_snippet TEXT NOT NULL DEFAULT '',
    last_author TEXT NOT NULL DEFAULT '',
    unread INTEGER NOT NULL DEFAULT 0,
    muted_until INTEGER NOT NULL DEFAULT 0,
    archived INTEGER NOT NULL DEFAULT 0,
    draft TEXT NOT NULL DEFAULT '',
    blocked INTEGER NOT NULL DEFAULT 0,
    left_group INTEGER NOT NULL DEFAULT 0,
    member_count INTEGER NOT NULL DEFAULT 0,
    expire_timer INTEGER NOT NULL DEFAULT 0,
    expire_version INTEGER NOT NULL DEFAULT 1,
    master_key BLOB,
    revision INTEGER NOT NULL DEFAULT 0,
    description TEXT NOT NULL DEFAULT '',
    members TEXT NOT NULL DEFAULT '[]',
    pending TEXT NOT NULL DEFAULT '[]',
    invite_link TEXT NOT NULL DEFAULT '',
    i_am_admin INTEGER NOT NULL DEFAULT 0,
    requesting TEXT NOT NULL DEFAULT '[]',
    join_requested INTEGER NOT NULL DEFAULT 0,
    removed INTEGER NOT NULL DEFAULT 0,
    last_ranges TEXT NOT NULL DEFAULT '[]',
    last_kind TEXT NOT NULL DEFAULT '',
    last_id INTEGER NOT NULL DEFAULT 0,
    group_call TEXT NOT NULL DEFAULT '',
    announcements_only INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS messages (
    id INTEGER PRIMARY KEY,
    thread TEXT NOT NULL,
    author TEXT NOT NULL,
    outgoing INTEGER NOT NULL,
    ts INTEGER NOT NULL,
    ts_server INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL,
    body TEXT NOT NULL DEFAULT '',
    edited INTEGER NOT NULL DEFAULT 0,
    edit_ts INTEGER NOT NULL DEFAULT 0,
    deleted INTEGER NOT NULL DEFAULT 0,
    kind TEXT NOT NULL DEFAULT 'text',
    quote_author TEXT,
    quote_ts INTEGER,
    quote_body TEXT,
    attachments TEXT NOT NULL DEFAULT '[]',
    expires_in INTEGER NOT NULL DEFAULT 0,
    is_read INTEGER NOT NULL DEFAULT 0,
    local_id TEXT NOT NULL DEFAULT '',
    ranges TEXT NOT NULL DEFAULT '[]',
    quote_ranges TEXT NOT NULL DEFAULT '[]',
    extra TEXT NOT NULL DEFAULT '{}',
    UNIQUE (author, ts)
);
CREATE INDEX IF NOT EXISTS messages_thread_ts ON messages (thread, ts, id);
CREATE INDEX IF NOT EXISTS messages_unread ON messages (thread)
    WHERE outgoing = 0 AND is_read = 0 AND deleted = 0 AND kind = 'text';
CREATE INDEX IF NOT EXISTS messages_expiring ON messages (expires_in) WHERE expires_in > 0;
CREATE INDEX IF NOT EXISTS messages_calls ON messages (ts, id) WHERE kind = 'call';
CREATE TABLE IF NOT EXISTS call_tombstones (
    call_id TEXT PRIMARY KEY,
    ts INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS reactions (
    message_id INTEGER NOT NULL REFERENCES messages (id) ON DELETE CASCADE,
    author TEXT NOT NULL,
    emoji TEXT NOT NULL,
    ts INTEGER NOT NULL,
    PRIMARY KEY (message_id, author)
);
CREATE TABLE IF NOT EXISTS edits (
    message_id INTEGER NOT NULL REFERENCES messages (id) ON DELETE CASCADE,
    ts INTEGER NOT NULL,
    body TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS poll_votes (
    message_id INTEGER NOT NULL REFERENCES messages (id) ON DELETE CASCADE,
    voter TEXT NOT NULL,
    options TEXT NOT NULL DEFAULT '[]',
    vote_count INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (message_id, voter)
);
CREATE TABLE IF NOT EXISTS receipts (
    message_id INTEGER NOT NULL REFERENCES messages (id) ON DELETE CASCADE,
    recipient TEXT NOT NULL,
    status TEXT NOT NULL,
    ts INTEGER NOT NULL,
    PRIMARY KEY (message_id, recipient)
);
CREATE TABLE IF NOT EXISTS contacts (
    aci TEXT PRIMARY KEY,
    name TEXT NOT NULL DEFAULT '',
    profile_name TEXT NOT NULL DEFAULT '',
    number TEXT NOT NULL DEFAULT '',
    username TEXT NOT NULL DEFAULT '',
    avatar TEXT NOT NULL DEFAULT '',
    blocked INTEGER NOT NULL DEFAULT 0,
    identity_key BLOB,
    verified INTEGER NOT NULL DEFAULT 0,
    about TEXT NOT NULL DEFAULT '',
    about_emoji TEXT NOT NULL DEFAULT '',
    pni TEXT NOT NULL DEFAULT '',
    pni_signature INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS scheduled (
    id INTEGER PRIMARY KEY,
    thread TEXT NOT NULL,
    at INTEGER NOT NULL,
    message TEXT NOT NULL DEFAULT '{}',
    created INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS scheduled_at ON scheduled (at);
CREATE TABLE IF NOT EXISTS outbox (
    id INTEGER PRIMARY KEY,
    kind TEXT NOT NULL,
    thread TEXT NOT NULL,
    payload TEXT NOT NULL,
    message_id INTEGER,
    attempts INTEGER NOT NULL DEFAULT 0,
    last_error TEXT NOT NULL DEFAULT '',
    created INTEGER NOT NULL
);
"#;

/// `kv` key: muted chats stay archived when a message arrives ("1"), from the storage service's account record.
pub(crate) const KV_KEEP_MUTED_ARCHIVED: &str = "storage.keep_muted_archived";

/// Mirror of the storage service (`crate::storage`): the records Sigmo reads, as decrypted plaintext (unknown fields
/// kept), with the chat they belong to and the chat state they carry; and the chat state changed here that is
/// not written there yet.
const STORAGE_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS storage_records (
    raw_id BLOB PRIMARY KEY,
    kind INTEGER NOT NULL,
    thread TEXT,
    record BLOB NOT NULL,
    muted_until INTEGER NOT NULL DEFAULT 0,
    archived INTEGER NOT NULL DEFAULT 0,
    blocked INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS storage_records_thread ON storage_records (thread);
CREATE TABLE IF NOT EXISTS storage_pending (
    thread TEXT NOT NULL,
    field TEXT NOT NULL,
    seq INTEGER NOT NULL,
    PRIMARY KEY (thread, field)
);
"#;

/// Full-text index for the `search` query: trigram tokens (substring matching, case folded by FTS5's Unicode
/// tables) over the visible text of messages (body, captions and file names of attachments). Contentless, so
/// the text is not stored twice; triggers keep it in step with every write path (edits, deletions, expiry).
const SEARCH_SCHEMA: &str = r#"
CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5 (
    text, content = '', contentless_delete = 1, tokenize = 'trigram'
);
CREATE TRIGGER IF NOT EXISTS messages_fts_insert AFTER INSERT ON messages
WHEN new.kind = 'text' AND new.deleted = 0 BEGIN
    INSERT INTO messages_fts (rowid, text) VALUES (new.id, SEARCH_TEXT_NEW);
END;
CREATE TRIGGER IF NOT EXISTS messages_fts_delete AFTER DELETE ON messages BEGIN
    DELETE FROM messages_fts WHERE rowid = old.id;
END;
CREATE TRIGGER IF NOT EXISTS messages_fts_update AFTER UPDATE OF body, attachments, deleted, kind ON messages BEGIN
    DELETE FROM messages_fts WHERE rowid = old.id;
    INSERT INTO messages_fts (rowid, text) SELECT new.id, SEARCH_TEXT_NEW WHERE new.kind = 'text' AND new.deleted = 0;
END;
"#;

/// SQL for the indexed text of a message row (`{m}` = row alias); keep in step with `search_text`.
fn search_text_sql(m: &str) -> String {
    format!(
        "{m}.body || COALESCE((SELECT group_concat(char(10) || COALESCE(json_extract(value, '$.caption'), '') \
         || char(10) || COALESCE(json_extract(value, '$.name'), ''), '') FROM json_each({m}.attachments)), '')"
    )
}

/// The indexed text of a message, as `search_text_sql` builds it.
fn search_text(body: &str, attachments: &str) -> String {
    let atts: Vec<Value> = serde_json::from_str(attachments).unwrap_or_default();
    let mut s = body.to_owned();
    for a in &atts {
        for k in ["caption", "name"] {
            s.push('\n');
            s.push_str(a[k].as_str().unwrap_or_default());
        }
    }
    s
}

/// Creates or upgrades the schema of an existing database.
fn migrate(conn: &Connection) -> Result<()> {
    let has_column = |table: &str, column: &str| -> Result<bool> {
        let mut stmt = conn.prepare(&format!("SELECT 1 FROM pragma_table_info('{table}') WHERE name = ?1"))?;
        Ok(stmt.exists([column])?)
    };
    if !has_column("threads", "expire_version")? {
        conn.execute_batch("ALTER TABLE threads ADD COLUMN expire_version INTEGER NOT NULL DEFAULT 1")?;
    }
    if !has_column("threads", "join_requested")? {
        conn.execute_batch(
            "ALTER TABLE threads ADD COLUMN requesting TEXT NOT NULL DEFAULT '[]';
             ALTER TABLE threads ADD COLUMN join_requested INTEGER NOT NULL DEFAULT 0;",
        )?;
    }
    if !has_column("messages", "extra")? {
        conn.execute_batch(
            "ALTER TABLE messages ADD COLUMN ranges TEXT NOT NULL DEFAULT '[]';
             ALTER TABLE messages ADD COLUMN quote_ranges TEXT NOT NULL DEFAULT '[]';
             ALTER TABLE messages ADD COLUMN extra TEXT NOT NULL DEFAULT '{}';",
        )?;
    }
    if !has_column("threads", "last_kind")? {
        conn.execute_batch(
            "ALTER TABLE threads ADD COLUMN last_ranges TEXT NOT NULL DEFAULT '[]';
             ALTER TABLE threads ADD COLUMN last_kind TEXT NOT NULL DEFAULT '';",
        )?;
    }
    if !has_column("contacts", "about")? {
        conn.execute_batch(
            "ALTER TABLE contacts ADD COLUMN about TEXT NOT NULL DEFAULT '';
             ALTER TABLE contacts ADD COLUMN about_emoji TEXT NOT NULL DEFAULT '';",
        )?;
    }
    if !has_column("contacts", "pni")? {
        conn.execute_batch(
            "ALTER TABLE contacts ADD COLUMN pni TEXT NOT NULL DEFAULT '';
             ALTER TABLE contacts ADD COLUMN pni_signature INTEGER NOT NULL DEFAULT 0;",
        )?;
    }
    if !has_column("threads", "removed")? {
        conn.execute_batch("ALTER TABLE threads ADD COLUMN removed INTEGER NOT NULL DEFAULT 0")?;
    }
    if !has_column("threads", "last_id")? {
        // The message behind the snippet (as `refresh_thread` picks it), for the status shown in the chat list.
        conn.execute_batch(
            "ALTER TABLE threads ADD COLUMN last_id INTEGER NOT NULL DEFAULT 0;
             UPDATE threads SET last_id = COALESCE((SELECT m.id FROM messages m WHERE m.thread = threads.id
                 AND m.deleted = 0 AND m.kind NOT IN ('system', 'story') ORDER BY m.ts DESC, m.id DESC LIMIT 1), 0);",
        )?;
    }
    if !has_column("threads", "group_call")? {
        // The group call running in a group as last seen (`thread.group_call`), empty for none.
        conn.execute_batch("ALTER TABLE threads ADD COLUMN group_call TEXT NOT NULL DEFAULT ''")?;
    }
    if !has_column("threads", "announcements_only")? {
        // Only admins may send in the group; known with the next group state from the server.
        conn.execute_batch("ALTER TABLE threads ADD COLUMN announcements_only INTEGER NOT NULL DEFAULT 0")?;
    }
    let storage_exists: bool = conn.prepare("SELECT 1 FROM sqlite_master WHERE name = 'storage_records'")?.exists([])?;
    conn.execute_batch(STORAGE_SCHEMA)?;
    if !storage_exists {
        // Chats muted or archived here before the storage service was written: the other devices learn it with
        // the first write, instead of the storage service undoing it.
        conn.execute_batch(
            "INSERT OR IGNORE INTO storage_pending (thread, field, seq)
                 SELECT id, 'muted', 1 FROM threads WHERE muted_until <> 0;
             INSERT OR IGNORE INTO storage_pending (thread, field, seq)
                 SELECT id, 'archived', 1 FROM threads WHERE archived <> 0;",
        )?;
    }
    let fts_exists: bool = conn
        .prepare("SELECT 1 FROM sqlite_master WHERE name = 'messages_fts'")?
        .exists([])?;
    conn.execute_batch(&SEARCH_SCHEMA.replace("SEARCH_TEXT_NEW", &search_text_sql("new")))?;
    if !fts_exists {
        // Index what is already there (databases from before the search index).
        conn.execute_batch(&format!(
            "INSERT INTO messages_fts (rowid, text) SELECT m.id, {} FROM messages m
             WHERE m.kind = 'text' AND m.deleted = 0;",
            search_text_sql("m")
        ))?;
    }
    Ok(())
}

/// Status order for outgoing messages; receipts only move it forward.
fn status_rank(s: &str) -> i32 {
    match s {
        "pending" => 0,
        "sent" => 1,
        "delivered" => 2,
        "read" => 3,
        _ => -1,
    }
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Value for `PRAGMA key`: a key of 64 hex digits is used as raw 256 bit key (no key derivation,
/// fast to open); anything else is a passphrase run through SQLCipher's PBKDF2.
pub fn sqlcipher_key_pragma(key: &str) -> String {
    if key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit()) {
        format!("\"x'{key}'\"")
    } else {
        format!("'{}'", key.replace('\'', "''"))
    }
}

fn apply_key(conn: &Connection, key: &str) -> Result<()> {
    if !key.is_empty() {
        conn.execute_batch(&format!("PRAGMA key = {};", sqlcipher_key_pragma(key)))?;
    }
    // Fails with "file is not a database" when the key is wrong.
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0))
        .context("cannot open timeline database (wrong key?)")?;
    Ok(())
}

/// A message to insert.
#[derive(Debug, Clone, Default)]
pub struct NewMessage {
    pub thread: String,
    pub author: String,
    pub outgoing: bool,
    pub ts: i64,
    pub ts_server: i64,
    pub status: String,
    pub body: String,
    pub kind: String,
    pub quote: Option<(String, i64, String)>,
    pub attachments: Vec<Value>,
    pub expires_in: i64,
    pub read: bool,
    pub local_id: String,
    /// Signal body ranges of `body` (UTF-16 offsets): `{start, length, aci}` (mention, on U+FFFC) or
    /// `{start, length, style}`.
    pub ranges: Vec<Value>,
    /// Body ranges of the quoted text.
    pub quote_ranges: Vec<Value>,
    /// Content beyond text and files (`poll`, `view_once`, `story`, `story_reply`, `contacts`); null for none.
    pub extra: Value,
}

/// A call message (`Timeline::call_message`).
#[derive(Debug, Clone)]
pub struct CallRow {
    pub id: i64,
    pub thread: String,
    pub ts: i64,
    pub author: String,
    /// `extra.call` as stored (with the private `_status`).
    pub call: Value,
}

/// An entry of the outgoing queue.
#[derive(Debug, Clone)]
pub struct OutboxItem {
    pub id: i64,
    pub kind: String,
    pub thread: String,
    pub payload: Value,
    pub message_id: Option<i64>,
    pub attempts: i64,
}

/// Read access, shared by the writer and the read-only query connection.
pub struct Reader {
    conn: Connection,
}

/// Writer used by the core thread.
pub struct Timeline {
    conn: Connection,
    self_aci: String,
    /// Downloaded attachments; their files go away together with their messages.
    attachments_dir: std::path::PathBuf,
}

impl Reader {
    pub fn open(path: &Path, key: &str) -> Result<Self> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        apply_key(&conn, key)?;
        conn.busy_timeout(std::time::Duration::from_millis(500))?;
        // Small page cache: the queries of the interface touch few pages, and the process idles most of the time.
        conn.pragma_update(None, "cache_size", -512)?;
        Ok(Self { conn })
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    /// Answers a query object `{"q": ...}` as defined in the interface description.
    pub fn query(&self, q: &Value) -> Result<Value> {
        query(&self.conn, q)
    }
}

impl Timeline {
    pub fn open(path: &Path, key: &str) -> Result<Self> {
        let conn = Connection::open(path)?;
        apply_key(&conn, key)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", true)?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "cache_size", -1024)?;
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        conn.execute_batch(SCHEMA)?;
        migrate(&conn)?;
        let self_aci = kv_get(&conn, "aci")?.unwrap_or_default();
        let attachments_dir = path.parent().unwrap_or(Path::new(".")).join("attachments");
        let timeline = Self { conn, self_aci, attachments_dir };
        if (1..4).contains(&version) {
            // Calls move a chat up since version 4.
            let threads: Vec<String> = timeline
                .conn
                .prepare("SELECT DISTINCT thread FROM messages WHERE kind = 'call'")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for t in &threads {
                timeline.refresh_thread(t)?;
            }
        }
        timeline.conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        Ok(timeline)
    }

    fn remove_attachment_files(&self, attachments: &str) {
        let atts: Vec<Value> = serde_json::from_str(attachments).unwrap_or_default();
        crate::attachments::remove_files(&self.attachments_dir, &atts);
    }

    fn remove_attachment_files_where(&self, sql_where: &str, arg: &dyn rusqlite::ToSql) -> Result<()> {
        let mut stmt = self
            .conn
            .prepare(&format!("SELECT attachments FROM messages WHERE {sql_where} AND attachments <> '[]'"))?;
        let lists = stmt.query_map([arg], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
        for l in lists {
            self.remove_attachment_files(&l);
        }
        Ok(())
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    pub fn self_aci(&self) -> &str {
        &self.self_aci
    }

    pub fn set_self_aci(&mut self, aci: &str) -> Result<()> {
        self.kv_set("aci", aci)?;
        self.self_aci = aci.to_owned();
        Ok(())
    }

    pub fn query(&self, q: &Value) -> Result<Value> {
        query(&self.conn, q)
    }

    pub fn kv_get(&self, k: &str) -> Result<Option<String>> {
        kv_get(&self.conn, k)
    }

    pub fn kv_set(&self, k: &str, v: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO kv (k, v) VALUES (?1, ?2) ON CONFLICT (k) DO UPDATE SET v = excluded.v",
            params![k, v],
        )?;
        Ok(())
    }

    /// Removes everything that belongs to an account (history, contacts, queue, account keys).
    /// User options (`opt.*`) stay.
    pub fn clear_account_data(&mut self) -> Result<()> {
        self.conn.execute_batch(
            "DELETE FROM outbox; DELETE FROM scheduled; DELETE FROM reactions; DELETE FROM edits; DELETE FROM receipts; DELETE FROM poll_votes;
             DELETE FROM messages; DELETE FROM threads; DELETE FROM contacts; DELETE FROM kv WHERE k NOT LIKE 'opt.%';
             DELETE FROM storage_records; DELETE FROM storage_pending; DELETE FROM call_tombstones;",
        )?;
        self.self_aci.clear();
        Ok(())
    }

    // ---------------------------------------------------------------------------------------------- threads

    /// Creates the thread if missing, with the chat state of its storage service record (muted, archived, blocked
    /// group) if there is one. Returns true when it was created.
    pub fn ensure_thread(&self, id: &str, kind: &str, title: &str) -> Result<bool> {
        let n = self.conn.execute(
            "INSERT OR IGNORE INTO threads (id, kind, title) VALUES (?1, ?2, ?3)",
            params![id, kind, title],
        )?;
        if n > 0 {
            self.conn.execute(
                "UPDATE threads SET (muted_until, archived, blocked) =
                     (SELECT s.muted_until, s.archived, CASE WHEN ?2 = 'group' THEN s.blocked ELSE threads.blocked END
                      FROM storage_records s WHERE s.thread = ?1 LIMIT 1)
                 WHERE id = ?1 AND EXISTS (SELECT 1 FROM storage_records WHERE thread = ?1)",
                params![id, kind],
            )?;
        }
        Ok(n > 0)
    }

    pub fn thread_exists(&self, id: &str) -> Result<bool> {
        Ok(self
            .conn
            .query_row("SELECT 1 FROM threads WHERE id = ?1", [id], |_| Ok(()))
            .optional()?
            .is_some())
    }

    pub fn set_thread_field(&self, id: &str, field: ThreadField, value: rusqlite::types::Value) -> Result<()> {
        let sql = format!("UPDATE threads SET {} = ?2 WHERE id = ?1", field.column());
        self.conn.execute(&sql, params![id, value])?;
        Ok(())
    }

    pub fn thread_master_key(&self, id: &str) -> Result<Option<Vec<u8>>> {
        Ok(self
            .conn
            .query_row("SELECT master_key FROM threads WHERE id = ?1", [id], |r| r.get(0))
            .optional()?
            .flatten())
    }

    /// The invite link of a group we asked to join (`join_requested`), None for any other thread.
    pub fn thread_join_request(&self, id: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT invite_link FROM threads WHERE id = ?1 AND join_requested = 1", [id], |r| r.get(0))
            .optional()?)
    }

    pub fn thread_blocked(&self, id: &str) -> Result<bool> {
        Ok(self
            .conn
            .query_row("SELECT blocked FROM threads WHERE id = ?1", [id], |r| r.get(0))
            .optional()?
            .unwrap_or(false))
    }

    pub fn thread_muted(&self, id: &str, now: i64) -> Result<bool> {
        let m: Option<i64> = self
            .conn
            .query_row("SELECT muted_until FROM threads WHERE id = ?1", [id], |r| r.get(0))
            .optional()?;
        Ok(matches!(m, Some(-1)) || m.is_some_and(|m| m > now))
    }

    pub fn thread_json(&self, id: &str) -> Result<Option<Value>> {
        thread_json(&self.conn, id)
    }

    /// Forgets every group call seen before (at start: whether they still run is known only after a peek).
    pub fn clear_group_calls(&self) -> Result<usize> {
        Ok(self.conn.execute("UPDATE threads SET group_call = '' WHERE group_call <> ''", [])?)
    }

    /// The group call last seen in the group `id` (`thread.group_call`), Null for none.
    pub fn group_call(&self, id: &str) -> Result<Value> {
        let v: Option<String> =
            self.conn.query_row("SELECT group_call FROM threads WHERE id = ?1", [id], |r| r.get(0)).optional()?;
        Ok(v.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or(Value::Null))
    }

    /// The ACIs of the full members of the group `id` (empty when unknown).
    pub fn group_member_acis(&self, id: &str) -> Result<Vec<String>> {
        let members: Option<String> =
            self.conn.query_row("SELECT members FROM threads WHERE id = ?1", [id], |r| r.get(0)).optional()?.flatten();
        let list: Vec<Value> = members.and_then(|m| serde_json::from_str(&m).ok()).unwrap_or_default();
        Ok(list.iter().filter_map(|m| m["aci"].as_str().map(str::to_owned)).collect())
    }

    /// Recomputes last activity, snippet and unread counter of a thread.
    pub fn refresh_thread(&self, id: &str) -> Result<()> {
        // Time and snippet come from the same message: system entries (safety number changed, group updates) and
        // stories do not move a chat up, unless the chat has nothing else (a group just joined, only a story).
        // A call does: the chat list shows it as the last entry (`thread.last_call`), without snippet or author.
        type Newest = (i64, String, String, String, String, String, String, i64);
        let newest = |filter: &str| -> Result<Option<Newest>> {
            Ok(self
                .conn
                .query_row(
                    &format!(
                        "SELECT ts, body, author, attachments, kind, ranges, extra, id FROM messages
                         WHERE thread = ?1 AND deleted = 0 {filter} ORDER BY ts DESC, id DESC LIMIT 1"
                    ),
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)),
                )
                .optional()?)
        };
        let last = match newest("AND kind NOT IN ('system', 'story')")? {
            Some(m) => Some(m),
            None => newest("AND kind = 'story'")?,
        };
        let (ts, snippet, author, ranges, kind, last_id) = match last {
            Some((ts, _, _, _, kind, _, _, last_id)) if kind == "call" => {
                (ts, String::new(), String::new(), "[]".to_owned(), "call", last_id)
            }
            Some((ts, body, author, atts, kind, ranges, extra, last_id)) => {
                let extra: Value = serde_json::from_str(&extra).unwrap_or(Value::Null);
                let snippet = snippet_of(&body, &atts, &extra);
                let ranges = snippet_mentions(&snippet, &ranges);
                (ts, snippet, author, ranges, content_kind(&kind, &atts, &extra), last_id)
            }
            None => (newest("")?.map_or(0, |m| m.0), String::new(), String::new(), "[]".to_owned(), "", 0),
        };
        self.conn.execute(
            "UPDATE threads SET
                last_ts = ?2,
                last_snippet = ?3, last_author = ?4, last_ranges = ?5, last_kind = ?6, last_id = ?7,
                unread = (SELECT COUNT(*) FROM messages
                          WHERE thread = ?1 AND outgoing = 0 AND is_read = 0 AND deleted = 0 AND kind = 'text')
             WHERE id = ?1",
            params![id, ts, snippet, author, ranges, kind, last_id],
        )?;
        Ok(())
    }

    /// Sum of unread messages over all threads that are not muted.
    pub fn unread_total(&self) -> Result<i64> {
        unread_total(&self.conn, now_ms())
    }

    /// Removes a thread and its history.
    pub fn delete_thread(&self, id: &str) -> Result<()> {
        self.clear_history(id)?;
        self.conn.execute("DELETE FROM threads WHERE id = ?1", [id])?;
        Ok(())
    }

    /// A chat the user deleted: its history goes, the chat is hidden until a message shows up in it again (as with
    /// Signal). The row stays, so that the group mirror does not bring it back and chat state (muted, timer) is
    /// kept.
    pub fn remove_thread(&self, id: &str) -> Result<()> {
        self.clear_history(id)?;
        self.conn.execute("UPDATE threads SET removed = 1, draft = '' WHERE id = ?1", [id])?;
        self.refresh_thread(id)
    }

    /// Whether the user deleted the chat and nothing came in since.
    pub fn thread_removed(&self, id: &str) -> Result<bool> {
        Ok(self
            .conn
            .query_row("SELECT removed FROM threads WHERE id = ?1", [id], |r| r.get(0))
            .optional()?
            .unwrap_or(false))
    }

    fn clear_history(&self, id: &str) -> Result<()> {
        self.remove_attachment_files_where("thread = ?1", &id)?;
        self.conn.execute("DELETE FROM messages WHERE thread = ?1", [id])?;
        // Sync messages to our other devices are queued under the note to self and stay.
        self.conn.execute("DELETE FROM outbox WHERE thread = ?1 AND kind NOT IN ('sync', 'sync_request')", [id])?;
        for s in self.scheduled_ids(Some(id))? {
            self.scheduled_remove(s)?;
        }
        Ok(())
    }

    // --------------------------------------------------------------------------------------------- messages

    /// Inserts a message. Returns None when (author, ts) already exists.
    pub fn insert_message(&self, m: &NewMessage) -> Result<Option<i64>> {
        let (qa, qt, qb) = match &m.quote {
            Some((a, t, b)) => (Some(a.as_str()), Some(*t), Some(b.as_str())),
            None => (None, None, None),
        };
        let n = self.conn.execute(
            "INSERT OR IGNORE INTO messages
             (thread, author, outgoing, ts, ts_server, status, body, kind, quote_author, quote_ts, quote_body,
              attachments, expires_in, is_read, local_id, ranges, quote_ranges, extra)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
            params![
                m.thread,
                m.author,
                m.outgoing,
                m.ts,
                m.ts_server,
                m.status,
                m.body,
                if m.kind.is_empty() { "text" } else { m.kind.as_str() },
                qa,
                qt,
                qb,
                Value::Array(m.attachments.clone()).to_string(),
                m.expires_in,
                m.read || m.outgoing,
                m.local_id,
                Value::Array(m.ranges.clone()).to_string(),
                Value::Array(m.quote_ranges.clone()).to_string(),
                if m.extra.is_object() { m.extra.to_string() } else { "{}".to_owned() },
            ],
        )?;
        if n == 0 {
            return Ok(None);
        }
        let id = self.conn.last_insert_rowid();
        // A message shows a deleted chat again. A message from someone else takes the chat out of the archive,
        // unless the account keeps muted chats archived (a setting of the storage service's account record) and the
        // chat is muted.
        self.conn.execute(
            "UPDATE threads SET removed = 0, archived = CASE
                 WHEN ?2 THEN archived
                 WHEN (muted_until = -1 OR muted_until > ?3)
                      AND EXISTS (SELECT 1 FROM kv WHERE k = ?4 AND v = '1') THEN archived
                 ELSE 0 END
             WHERE id = ?1",
            params![m.thread, m.outgoing, now_ms(), KV_KEEP_MUTED_ARCHIVED],
        )?;
        self.refresh_thread(&m.thread)?;
        Ok(Some(id))
    }

    pub fn find_message(&self, author: &str, ts: i64) -> Result<Option<(i64, String)>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, thread FROM messages WHERE author = ?1 AND ts = ?2",
                params![author, ts],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    pub fn message_json(&self, id: i64) -> Result<Option<Value>> {
        message_json(&self.conn, id)
    }

    pub fn message_thread(&self, id: i64) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT thread FROM messages WHERE id = ?1", [id], |r| r.get(0))
            .optional()?)
    }

    /// Author and timestamp of a message (its Signal identity).
    /// Sets or removes a reaction. Returns the target message id when it is known.
    pub fn apply_reaction(
        &self,
        target_author: &str,
        target_ts: i64,
        reactor: &str,
        emoji: &str,
        remove: bool,
        ts: i64,
    ) -> Result<Option<i64>> {
        let Some((id, _)) = self.find_message(target_author, target_ts)? else {
            return Ok(None);
        };
        if remove {
            self.conn.execute(
                "DELETE FROM reactions WHERE message_id = ?1 AND author = ?2 AND (emoji = ?3 OR ?3 = '')",
                params![id, reactor, emoji],
            )?;
        } else {
            // One reaction per author; a newer one replaces the older.
            self.conn.execute(
                "INSERT INTO reactions (message_id, author, emoji, ts) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (message_id, author) DO UPDATE SET emoji = excluded.emoji, ts = excluded.ts
                 WHERE excluded.ts >= reactions.ts",
                params![id, reactor, emoji, ts],
            )?;
        }
        Ok(Some(id))
    }

    /// Applies an edit by the original author (new text and its body ranges). Returns the message id when applied.
    pub fn apply_edit(&self, author: &str, target_ts: i64, body: &str, ranges: &[Value], edit_ts: i64) -> Result<Option<i64>> {
        let Some((id, _)) = self.find_message(author, target_ts)? else {
            return Ok(None);
        };
        let (deleted, prev_edit_ts): (bool, i64) = self.conn.query_row(
            "SELECT deleted, edit_ts FROM messages WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if deleted || edit_ts < prev_edit_ts {
            return Ok(None);
        }
        self.conn.execute(
            "INSERT INTO edits (message_id, ts, body) SELECT id, CASE WHEN edit_ts = 0 THEN ts ELSE edit_ts END, body
             FROM messages WHERE id = ?1",
            [id],
        )?;
        self.conn.execute(
            "UPDATE messages SET body = ?2, edited = 1, edit_ts = ?3, ranges = ?4 WHERE id = ?1",
            params![id, body, edit_ts, Value::Array(ranges.to_vec()).to_string()],
        )?;
        let thread = self.message_thread(id)?.unwrap_or_default();
        self.refresh_thread(&thread)?;
        Ok(Some(id))
    }

    /// Marks a message as deleted for everyone (only by its author).
    pub fn apply_remote_delete(&self, author: &str, target_ts: i64) -> Result<Option<i64>> {
        let Some((id, thread)) = self.find_message(author, target_ts)? else {
            return Ok(None);
        };
        self.remove_attachment_files_where("id = ?1", &id)?;
        self.conn.execute(
            "UPDATE messages SET deleted = 1, body = '', attachments = '[]', quote_author = NULL, quote_ts = NULL,
             quote_body = NULL, is_read = 1, ranges = '[]', quote_ranges = '[]', extra = '{}' WHERE id = ?1",
            [id],
        )?;
        self.conn.execute("DELETE FROM poll_votes WHERE message_id = ?1", [id])?;
        self.conn.execute("DELETE FROM reactions WHERE message_id = ?1", [id])?;
        self.conn.execute("DELETE FROM edits WHERE message_id = ?1", [id])?;
        self.refresh_thread(&thread)?;
        Ok(Some(id))
    }

    /// Removes a message locally. Returns its thread.
    pub fn delete_local(&self, id: i64) -> Result<Option<String>> {
        let thread = self.message_thread(id)?;
        if let Some(t) = &thread {
            self.remove_attachment_files_where("id = ?1", &id)?;
            self.conn.execute("DELETE FROM messages WHERE id = ?1", [id])?;
            self.refresh_thread(t)?;
        }
        Ok(thread)
    }

    pub fn set_status(&self, id: i64, status: &str) -> Result<()> {
        self.conn
            .execute("UPDATE messages SET status = ?2 WHERE id = ?1", params![id, status])?;
        Ok(())
    }

    /// The thread whose chat list entry shows message `id` (its `last_status` follows the message's status).
    pub fn thread_showing(&self, id: i64) -> Result<Option<String>> {
        Ok(self.conn.query_row("SELECT id FROM threads WHERE last_id = ?1", [id], |r| r.get(0)).optional()?)
    }

    pub fn set_attachments(&self, id: i64, attachments: &[Value]) -> Result<()> {
        self.conn.execute(
            "UPDATE messages SET attachments = ?2 WHERE id = ?1",
            params![id, Value::Array(attachments.to_vec()).to_string()],
        )?;
        Ok(())
    }

    /// Whether `aci` is an administrator of the group thread (as last mirrored from the group server).
    pub fn group_admin(&self, thread: &str, aci: &str) -> Result<bool> {
        let members: Option<String> =
            self.conn.query_row("SELECT members FROM threads WHERE id = ?1", [thread], |r| r.get(0)).optional()?;
        let members: Vec<Value> = members.and_then(|m| serde_json::from_str(&m).ok()).unwrap_or_default();
        Ok(members.iter().any(|m| m["aci"] == aci && m["role"] == "admin"))
    }

    /// Text and body ranges of a message as stored (mentions as U+FFFC), e.g. to quote it.
    pub fn message_text(&self, author: &str, ts: i64) -> Result<Option<(String, Vec<Value>)>> {
        let row: Option<(String, String)> = self
            .conn
            .query_row("SELECT body, ranges FROM messages WHERE author = ?1 AND ts = ?2", params![author, ts], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;
        Ok(row.map(|(b, r)| (b, serde_json::from_str(&r).unwrap_or_default())))
    }

    /// Content beyond text and files of a message (`NewMessage::extra`); null when unknown.
    pub fn extra(&self, id: i64) -> Result<Value> {
        let s: Option<String> =
            self.conn.query_row("SELECT extra FROM messages WHERE id = ?1", [id], |r| r.get(0)).optional()?;
        Ok(s.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null))
    }

    pub fn set_extra(&self, id: i64, extra: &Value) -> Result<()> {
        self.conn.execute("UPDATE messages SET extra = ?2 WHERE id = ?1", params![id, extra.to_string()])?;
        Ok(())
    }

    /// Records the vote of `voter` on the poll (target_author, target_ts). A vote counts when its counter is
    /// higher than the one of the voter's previous vote (Signal's `voteCount`); an empty choice withdraws the vote.
    /// Returns the poll's message id when the vote changed something.
    pub fn apply_poll_vote(&self, target_author: &str, target_ts: i64, voter: &str, options: &[u32], count: i64) -> Result<Option<i64>> {
        let Some((id, _)) = self.find_message(target_author, target_ts)? else {
            return Ok(None);
        };
        let poll = &self.extra(id)?["poll"];
        if !poll.is_object() || poll["ended"].as_bool() == Some(true) {
            return Ok(None);
        }
        let n = poll["options"].as_array().map_or(0, Vec::len);
        let mut chosen: Vec<u32> = options.iter().copied().filter(|i| (*i as usize) < n).collect();
        chosen.sort_unstable();
        chosen.dedup();
        if poll["multiple"].as_bool() != Some(true) {
            chosen.truncate(1);
        }
        let changed = self.conn.execute(
            "INSERT INTO poll_votes (message_id, voter, options, vote_count) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (message_id, voter) DO UPDATE SET options = excluded.options, vote_count = excluded.vote_count
             WHERE excluded.vote_count > poll_votes.vote_count",
            params![id, voter, json!(chosen).to_string(), count],
        )?;
        Ok((changed > 0).then_some(id))
    }

    /// Vote counter of `voter`'s latest vote on a poll message (0 without vote).
    pub fn poll_vote_count(&self, message_id: i64, voter: &str) -> Result<i64> {
        Ok(self
            .conn
            .query_row(
                "SELECT vote_count FROM poll_votes WHERE message_id = ?1 AND voter = ?2",
                params![message_id, voter],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0))
    }

    /// Ends the poll (author, ts); only its author can. Returns (message id, question) when it was open.
    pub fn end_poll(&self, author: &str, ts: i64) -> Result<Option<(i64, String)>> {
        let Some((id, _)) = self.find_message(author, ts)? else {
            return Ok(None);
        };
        let mut extra = self.extra(id)?;
        if !extra["poll"].is_object() || extra["poll"]["ended"].as_bool() == Some(true) {
            return Ok(None);
        }
        extra["poll"]["ended"] = json!(true);
        self.set_extra(id, &extra)?;
        Ok(Some((id, extra["poll"]["question"].as_str().unwrap_or_default().to_owned())))
    }

    /// Marks view-once media (author, ts) as viewed: its files go away, only the MIME type stays.
    /// Returns the message id when it was not viewed before.
    pub fn view_once_viewed(&self, author: &str, ts: i64) -> Result<Option<i64>> {
        let Some((id, thread)) = self.find_message(author, ts)? else {
            return Ok(None);
        };
        let mut extra = self.extra(id)?;
        if !extra["view_once"].is_object() || extra["view_once"]["viewed"].as_bool() == Some(true) {
            return Ok(None);
        }
        extra["view_once"]["viewed"] = json!(true);
        self.remove_attachment_files_where("id = ?1", &id)?;
        self.conn.execute(
            "UPDATE messages SET attachments = '[]', extra = ?2, is_read = 1 WHERE id = ?1",
            params![id, extra.to_string()],
        )?;
        self.refresh_thread(&thread)?;
        Ok(Some(id))
    }

    /// Raw attachment list including private fields (pointer).
    pub fn attachments_raw(&self, id: i64) -> Result<Vec<Value>> {
        let s: Option<String> = self
            .conn
            .query_row("SELECT attachments FROM messages WHERE id = ?1", [id], |r| r.get(0))
            .optional()?;
        Ok(s.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default())
    }

    /// Applies a delivery or read receipt from `recipient` for our messages sent at `timestamps`.
    /// Returns the ids whose visible status changed.
    pub fn apply_receipt(&self, recipient: &str, timestamps: &[i64], status: &str, ts: i64) -> Result<Vec<i64>> {
        let mut changed = Vec::new();
        for &t in timestamps {
            let Some((id, _)) = self.find_message(&self.self_aci, t)? else {
                continue;
            };
            self.conn.execute(
                "INSERT INTO receipts (message_id, recipient, status, ts) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (message_id, recipient) DO UPDATE SET status = excluded.status, ts = excluded.ts
                 WHERE excluded.status = 'read' OR receipts.status <> 'read'",
                params![id, recipient, status, ts],
            )?;
            let cur: String = self
                .conn
                .query_row("SELECT status FROM messages WHERE id = ?1", [id], |r| r.get(0))?;
            if status_rank(status) > status_rank(&cur) {
                self.set_status(id, status)?;
                changed.push(id);
            }
        }
        Ok(changed)
    }

    /// Marks incoming messages of a thread up to `up_to_ts` as read.
    /// Returns (author, ts) of the newly read messages, for read receipts.
    pub fn mark_read(&self, thread: &str, up_to_ts: i64) -> Result<Vec<(String, i64)>> {
        let mut stmt = self.conn.prepare(
            "SELECT author, ts FROM messages
             WHERE thread = ?1 AND outgoing = 0 AND is_read = 0 AND ts <= ?2 ORDER BY ts",
        )?;
        let refs = stmt
            .query_map(params![thread, up_to_ts], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<Vec<(String, i64)>, _>>()?;
        self.conn.execute(
            "UPDATE messages SET is_read = 1 WHERE thread = ?1 AND outgoing = 0 AND is_read = 0 AND ts <= ?2",
            params![thread, up_to_ts],
        )?;
        self.refresh_thread(thread)?;
        Ok(refs)
    }

    /// Marks messages read that were read on another device. Returns the affected threads.
    pub fn mark_read_refs(&self, refs: &[(String, i64)]) -> Result<Vec<String>> {
        let mut threads = Vec::new();
        for (author, ts) in refs {
            if let Some((id, thread)) = self.find_message(author, *ts)? {
                // Reading a message implies the older ones in the thread are read as well.
                let n = self.conn.execute(
                    "UPDATE messages SET is_read = 1
                     WHERE thread = ?1 AND outgoing = 0 AND is_read = 0
                       AND ts <= (SELECT ts FROM messages WHERE id = ?2)",
                    params![thread, id],
                )?;
                if n > 0 && !threads.contains(&thread) {
                    threads.push(thread);
                }
            }
        }
        for t in &threads {
            self.refresh_thread(t)?;
        }
        Ok(threads)
    }

    /// Records the expiry timer of a thread (groups: from the group state).
    pub fn set_expire_timer(&self, thread: &str, seconds: i64) -> Result<()> {
        self.conn
            .execute("UPDATE threads SET expire_timer = ?2 WHERE id = ?1", params![thread, seconds])?;
        Ok(())
    }

    /// Expiry timer (seconds) and its version of a thread; (0, 1) for unknown threads.
    pub fn expire_timer(&self, thread: &str) -> Result<(i64, i64)> {
        Ok(self
            .conn
            .query_row("SELECT expire_timer, expire_version FROM threads WHERE id = ?1", [thread], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?
            .unwrap_or((0, 1)))
    }

    /// Our own change of a chat's timer: one version up. Returns the new version.
    pub fn change_expire_timer(&self, thread: &str, seconds: i64) -> Result<i64> {
        let (_, version) = self.expire_timer(thread)?;
        let version = version.max(1) + 1;
        self.conn.execute(
            "UPDATE threads SET expire_timer = ?2, expire_version = ?3 WHERE id = ?1",
            params![thread, seconds, version],
        )?;
        Ok(version)
    }

    /// Applies the timer a message of a one-to-one chat carries (`version` 0: sent by a client without timer
    /// versions). As in Signal's clients, a timer with an older version than the known one is stale and ignored;
    /// a message without version only changes the timer when it is an explicit timer update.
    /// Returns whether the timer was accepted and whether its value changed.
    pub fn apply_expire_timer(&self, thread: &str, seconds: i64, version: i64, explicit: bool) -> Result<(bool, bool)> {
        let (current, known) = self.expire_timer(thread)?;
        let accepted = if version == 0 { explicit } else { version >= known };
        if !accepted {
            return Ok((false, false));
        }
        self.conn.execute(
            "UPDATE threads SET expire_timer = ?2, expire_version = MAX(expire_version, ?3) WHERE id = ?1",
            params![thread, seconds, version],
        )?;
        Ok((true, seconds != current))
    }

    /// When the next read message with a timer runs out (ms), if any.
    pub fn next_expiry(&self) -> Result<Option<i64>> {
        Ok(self.conn.query_row(
            "SELECT MIN((CASE WHEN ts_server > 0 THEN ts_server ELSE ts END) + expires_in * 1000) FROM messages
             WHERE expires_in > 0 AND is_read = 1",
            [],
            |r| r.get(0),
        )?)
    }

    /// Deletes messages whose timer ran out. Returns (thread, id) pairs.
    pub fn expire_messages(&self, now: i64) -> Result<Vec<(String, i64)>> {
        let mut stmt = self.conn.prepare(
            "SELECT thread, id FROM messages
             WHERE expires_in > 0 AND is_read = 1 AND (CASE WHEN ts_server > 0 THEN ts_server ELSE ts END)
                   + expires_in * 1000 <= ?1",
        )?;
        let rows = stmt
            .query_map([now], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<Vec<(String, i64)>, _>>()?;
        for (thread, id) in &rows {
            self.remove_attachment_files_where("id = ?1", id)?;
            self.conn.execute("DELETE FROM messages WHERE id = ?1", [id])?;
            self.refresh_thread(thread)?;
        }
        Ok(rows)
    }

    /// Deletes contact chats with nothing in them and no state of their own (draft, mute, archive, timer, block, hidden
    /// after a deletion), such as an expired story of someone without a chat leaves behind; `only` limits it to
    /// one chat. Returns the deleted ids.
    pub fn drop_unused_contact_threads(&self, only: Option<&str>) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT id FROM threads t
             WHERE kind = 'contact' AND (?1 IS NULL OR id = ?1) AND draft = '' AND muted_until = 0 AND archived = 0
               AND expire_timer = 0 AND blocked = 0 AND removed = 0 AND NOT EXISTS (SELECT 1 FROM messages m WHERE m.thread = t.id)",
        )?;
        let ids = stmt.query_map([only], |r| r.get(0))?.collect::<Result<Vec<String>, _>>()?;
        for id in &ids {
            self.delete_thread(id)?;
        }
        Ok(ids)
    }

    // --------------------------------------------------------------------------------------------- contacts

    /// Updates known fields of a contact; empty strings keep the stored value.
    pub fn upsert_contact(&self, aci: &str, name: &str, profile_name: &str, number: &str, username: &str) -> Result<bool> {
        let n = self.conn.execute(
            "INSERT INTO contacts (aci, name, profile_name, number, username) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (aci) DO UPDATE SET
                name = CASE WHEN excluded.name <> '' THEN excluded.name ELSE name END,
                profile_name = CASE WHEN excluded.profile_name <> '' THEN excluded.profile_name ELSE profile_name END,
                number = CASE WHEN excluded.number <> '' THEN excluded.number ELSE number END,
                username = CASE WHEN excluded.username <> '' THEN excluded.username ELSE username END
             WHERE excluded.name <> name OR excluded.profile_name <> profile_name
                OR excluded.number <> number OR excluded.username <> username",
            params![aci, name, profile_name, number, username],
        )?;
        Ok(n > 0)
    }

    /// The "about" text of a contact's profile. Returns whether it changed.
    pub fn set_contact_about(&self, aci: &str, about: &str, emoji: &str) -> Result<bool> {
        let n = self.conn.execute(
            "INSERT INTO contacts (aci, about, about_emoji) VALUES (?1, ?2, ?3)
             ON CONFLICT (aci) DO UPDATE SET about = excluded.about, about_emoji = excluded.about_emoji
             WHERE about <> excluded.about OR about_emoji <> excluded.about_emoji",
            params![aci, about, emoji],
        )?;
        Ok(n > 0)
    }

    pub fn set_contact_avatar(&self, aci: &str, path: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO contacts (aci, avatar) VALUES (?1, ?2) ON CONFLICT (aci) DO UPDATE SET avatar = excluded.avatar",
            params![aci, path],
        )?;
        Ok(())
    }

    pub fn set_contact_blocked(&self, aci: &str, blocked: bool) -> Result<()> {
        self.conn.execute(
            "INSERT INTO contacts (aci, blocked) VALUES (?1, ?2) ON CONFLICT (aci) DO UPDATE SET blocked = excluded.blocked",
            params![aci, blocked],
        )?;
        Ok(())
    }

    /// Blocked contacts (ACI, number) and blocked groups (thread ids).
    pub fn blocked_lists(&self) -> Result<(Vec<(String, String)>, Vec<String>)> {
        let contacts = self
            .conn
            .prepare("SELECT aci, number FROM contacts WHERE blocked = 1")?
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        let groups = self
            .conn
            .prepare("SELECT id FROM threads WHERE kind = 'group' AND blocked = 1")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok((contacts, groups))
    }

    /// The contact with this phone number.
    pub fn contact_by_number(&self, number: &str) -> Result<Option<String>> {
        Ok(self.conn.query_row("SELECT aci FROM contacts WHERE number = ?1", [number], |r| r.get(0)).optional()?)
    }

    /// ACIs of all known contacts and contact threads (without ourselves and contacts known only by PNI).
    pub fn known_acis(&self) -> Result<Vec<String>> {
        let rows = self
            .conn
            .prepare("SELECT aci FROM contacts UNION SELECT substr(id, 3) FROM threads WHERE kind = 'contact'")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows.into_iter().filter(|a| *a != self.self_aci && !a.starts_with(PNI_PREFIX)).collect())
    }

    /// The phone number of a contact, when it is known.
    pub fn contact_number(&self, aci: &str) -> Option<String> {
        self.conn.query_row("SELECT number FROM contacts WHERE aci = ?1", [aci], |r| r.get(0)).optional().ok().flatten()
    }

    /// The contact (ACI) whose PNI is `pni` ("PNI:<uuid>"), when it is known.
    pub fn contact_by_pni(&self, pni: &str) -> Result<Option<String>> {
        Ok(self.conn.query_row("SELECT aci FROM contacts WHERE pni = ?1", [pni], |r| r.get(0)).optional()?)
    }

    /// Since when `aci` needs our PNI signature in what we send (0: not): set when they wrote to our PNI, so they do
    /// not know that it belongs to our ACI yet.
    pub fn pni_signature_since(&self, aci: &str) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT pni_signature FROM contacts WHERE aci = ?1", [aci], |r| r.get(0))
            .optional()?
            .unwrap_or(0))
    }

    /// `aci` wrote to our PNI: what we send them carries the PNI signature from `now` on.
    pub fn set_pni_signature_needed(&self, aci: &str, now: i64) -> Result<()> {
        self.conn.execute(
            "INSERT INTO contacts (aci, pni_signature) VALUES (?1, ?2)
             ON CONFLICT (aci) DO UPDATE SET pni_signature = excluded.pni_signature WHERE pni_signature = 0",
            params![aci, now],
        )?;
        Ok(())
    }

    /// A delivery receipt of `aci` for messages sent at `timestamps`: one sent with the PNI signature arrived, so they
    /// know our ACI now. Returns whether the signature is no longer needed.
    pub fn pni_signature_delivered(&self, aci: &str, timestamps: &[i64]) -> Result<bool> {
        let since = self.pni_signature_since(aci)?;
        if since == 0 || !timestamps.iter().any(|t| *t >= since) {
            return Ok(false);
        }
        self.conn.execute("UPDATE contacts SET pni_signature = 0 WHERE aci = ?1", [aci])?;
        Ok(true)
    }

    /// The account `aci` proved that `pni` ("PNI:<uuid>") is its PNI: the contact and the chat known only by the PNI
    /// become those of the ACI (messages, draft, state; a chat of the ACI that exists already takes them in).
    /// Returns the threads (from, to) when a chat moved.
    pub fn merge_pni_contact(&self, aci: &str, pni: &str) -> Result<Option<(String, String)>> {
        let tx = self.conn.unchecked_transaction()?;
        // The number of the PNI contact goes to the ACI contact when that has none.
        let number: Option<String> =
            tx.query_row("SELECT number FROM contacts WHERE aci = ?1", [pni], |r| r.get(0)).optional()?;
        tx.execute("UPDATE contacts SET pni = '' WHERE pni = ?1 AND aci <> ?2", params![pni, aci])?;
        tx.execute(
            "INSERT INTO contacts (aci, number, pni) VALUES (?1, ?2, ?3)
             ON CONFLICT (aci) DO UPDATE SET pni = excluded.pni,
                 number = CASE WHEN number = '' THEN excluded.number ELSE number END",
            params![aci, number.unwrap_or_default(), pni],
        )?;
        tx.execute("DELETE FROM contacts WHERE aci = ?1", [pni])?;
        let (from, to) = (crate::ids::contact_thread(pni), crate::ids::contact_thread(aci));
        let moved = if tx.query_row("SELECT 1 FROM threads WHERE id = ?1", [&from], |_| Ok(())).optional()?.is_some() {
            let target_exists = tx.query_row("SELECT 1 FROM threads WHERE id = ?1", [&to], |_| Ok(())).optional()?.is_some();
            if target_exists {
                tx.execute(
                    "UPDATE threads SET draft = (SELECT f.draft FROM threads f WHERE f.id = ?1)
                     WHERE id = ?2 AND draft = ''",
                    params![from, to],
                )?;
                tx.execute("DELETE FROM threads WHERE id = ?1", [&from])?;
            } else {
                tx.execute("UPDATE threads SET id = ?2 WHERE id = ?1", params![from, to])?;
            }
            for table in ["messages", "outbox", "scheduled", "storage_pending"] {
                tx.execute(&format!("UPDATE OR IGNORE {table} SET thread = ?2 WHERE thread = ?1"), params![from, to])?;
            }
            tx.execute("DELETE FROM storage_pending WHERE thread = ?1", [&from])?;
            true
        } else {
            false
        };
        tx.commit()?;
        if !moved {
            return Ok(None);
        }
        self.refresh_thread(&to)?;
        self.refresh_contact_thread_title(aci)?;
        Ok(Some((from, to)))
    }

    /// Group revision of a thread (None for unknown threads).
    /// Whether we are no member of the group `id` (left, removed, or only asked to join).
    pub fn group_left(&self, id: &str) -> Result<bool> {
        Ok(self
            .conn
            .query_row("SELECT left_group FROM threads WHERE id = ?1", [id], |r| r.get::<_, bool>(0))
            .optional()?
            .unwrap_or(false))
    }

    /// Whether only admins may send in the group `id` (and ring its calls), and whether `aci` is one of them.
    pub fn group_admins_only(&self, id: &str, aci: &str) -> Result<(bool, bool)> {
        let row: Option<(bool, String)> = self
            .conn
            .query_row("SELECT announcements_only, members FROM threads WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        let Some((only, members)) = row else { return Ok((false, false)) };
        let list: Vec<Value> = serde_json::from_str(&members).unwrap_or_default();
        Ok((only, list.iter().any(|m| m["aci"].as_str() == Some(aci) && m["role"] == "admin")))
    }

    /// Whether `aci` is a full member of the group `id`. Unknown when the member list was never read (`None`).
    pub fn group_member(&self, id: &str, aci: &str) -> Result<Option<bool>> {
        let members: Option<String> =
            self.conn.query_row("SELECT members FROM threads WHERE id = ?1", [id], |r| r.get(0)).optional()?.flatten();
        let Some(list) = members.and_then(|m| serde_json::from_str::<Vec<serde_json::Value>>(&m).ok()) else {
            return Ok(None);
        };
        if list.is_empty() {
            return Ok(None);
        }
        Ok(Some(list.iter().any(|m| m["aci"].as_str() == Some(aci))))
    }

    pub fn thread_revision(&self, id: &str) -> Result<Option<i64>> {
        Ok(self.conn.query_row("SELECT revision FROM threads WHERE id = ?1", [id], |r| r.get(0)).optional()?)
    }

    /// Attachments left in state `loading` by an ended process go back to `remote`. Returns the number of messages.
    pub fn reset_loading_attachments(&self) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE messages SET attachments = replace(attachments, '\"state\":\"loading\"', '\"state\":\"remote\"')
             WHERE attachments LIKE '%\"state\":\"loading\"%'",
            [],
        )?)
    }

    pub fn contact_blocked(&self, aci: &str) -> Result<bool> {
        Ok(self
            .conn
            .query_row("SELECT blocked FROM contacts WHERE aci = ?1", [aci], |r| r.get(0))
            .optional()?
            .unwrap_or(false))
    }

    /// Stores an identity key. Returns true when a different key was known before (identity change).
    pub fn set_identity(&self, aci: &str, key: &[u8]) -> Result<bool> {
        let old: Option<Option<Vec<u8>>> = self
            .conn
            .query_row("SELECT identity_key FROM contacts WHERE aci = ?1", [aci], |r| r.get(0))
            .optional()?;
        let changed = matches!(&old, Some(Some(k)) if k.as_slice() != key);
        self.conn.execute(
            "INSERT INTO contacts (aci, identity_key) VALUES (?1, ?2)
             ON CONFLICT (aci) DO UPDATE SET identity_key = excluded.identity_key,
                verified = CASE WHEN identity_key IS excluded.identity_key THEN verified ELSE 0 END",
            params![aci, key],
        )?;
        Ok(changed)
    }

    pub fn set_verified(&self, aci: &str, verified: bool) -> Result<()> {
        self.conn
            .execute("UPDATE contacts SET verified = ?2 WHERE aci = ?1", params![aci, verified])?;
        Ok(())
    }

    /// Creates the thread `id` ("c:", "g:", "n:self") if missing; a contact thread gets the contact's display
    /// name. Returns whether it was created.
    pub fn ensure_thread_of(&self, id: &str) -> Result<bool> {
        let created = match crate::ids::parse_thread(id)? {
            crate::ids::ThreadRef::Contact(sid) => {
                let created = self.ensure_thread(id, "contact", "")?;
                self.refresh_contact_thread_title(&crate::ids::contact_key(&sid))?;
                created
            }
            crate::ids::ThreadRef::Group(_) => self.ensure_thread(id, "group", "")?,
            crate::ids::ThreadRef::SelfNote => self.ensure_thread(id, "self", "")?,
        };
        Ok(created)
    }

    /// Display name: contact name, profile name, number, username, or the ACI.
    pub fn display_name(&self, aci: &str) -> Result<String> {
        display_name(&self.conn, aci)
    }

    /// Updates the title of a contact thread from the contact's display name.
    pub fn refresh_contact_thread_title(&self, aci: &str) -> Result<Option<String>> {
        let id = format!("c:{aci}");
        if !self.thread_exists(&id)? {
            return Ok(None);
        }
        let name = self.display_name(aci)?;
        let avatar: String = self
            .conn
            .query_row("SELECT avatar FROM contacts WHERE aci = ?1", [aci], |r| r.get(0))
            .optional()?
            .unwrap_or_default();
        let blocked = self.contact_blocked(aci)?;
        self.conn.execute(
            "UPDATE threads SET title = ?2, avatar = ?3, blocked = ?4 WHERE id = ?1",
            params![id, name, avatar, blocked],
        )?;
        Ok(Some(id))
    }

    // ----------------------------------------------------------------------------------- scheduled messages

    /// Directory of the files of scheduled message `id` (copies taken when it was scheduled).
    pub fn scheduled_dir(&self, id: i64) -> std::path::PathBuf {
        self.attachments_dir.join("scheduled").join(id.to_string())
    }

    /// Adds a scheduled message (`message`: the fields of `send`). Returns its id.
    pub fn scheduled_add(&self, thread: &str, at: i64, message: &Value) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO scheduled (thread, at, message, created) VALUES (?1, ?2, ?3, ?4)",
            params![thread, at, message.to_string(), now_ms()],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// (thread, time, message) of a scheduled message.
    pub fn scheduled_get(&self, id: i64) -> Result<Option<(String, i64, Value)>> {
        Ok(self
            .conn
            .query_row("SELECT thread, at, message FROM scheduled WHERE id = ?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?))
            })
            .optional()?
            .map(|(t, at, m)| (t, at, serde_json::from_str(&m).unwrap_or_default())))
    }

    pub fn scheduled_set(&self, id: i64, at: i64, message: &Value) -> Result<()> {
        self.conn.execute(
            "UPDATE scheduled SET at = ?2, message = ?3 WHERE id = ?1",
            params![id, at, message.to_string()],
        )?;
        Ok(())
    }

    /// Removes a scheduled message and its files. Returns its thread.
    pub fn scheduled_remove(&self, id: i64) -> Result<Option<String>> {
        let thread: Option<String> =
            self.conn.query_row("SELECT thread FROM scheduled WHERE id = ?1", [id], |r| r.get(0)).optional()?;
        self.conn.execute("DELETE FROM scheduled WHERE id = ?1", [id])?;
        let _ = std::fs::remove_dir_all(self.scheduled_dir(id));
        Ok(thread)
    }

    /// Ids of the scheduled messages (of one thread), earliest first.
    pub fn scheduled_ids(&self, thread: Option<&str>) -> Result<Vec<i64>> {
        let mut stmt = self.conn.prepare("SELECT id FROM scheduled WHERE ?1 IS NULL OR thread = ?1 ORDER BY at, id")?;
        let ids = stmt.query_map([thread], |r| r.get(0))?.collect::<Result<Vec<i64>, _>>()?;
        Ok(ids)
    }

    /// Removes a scheduled message that was sent; its files belong to the sent message now.
    pub fn scheduled_detach(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM scheduled WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Takes the scheduled messages due until `until` out of the list (their files stay; the message that is
    /// made from it owns them). Returns (id, thread, time, message), earliest first.
    pub fn scheduled_take_due(&self, until: i64) -> Result<Vec<(i64, String, i64, Value)>> {
        let mut stmt =
            self.conn.prepare("SELECT id, thread, at, message FROM scheduled WHERE at <= ?1 ORDER BY at, id")?;
        let due = stmt
            .query_map([until], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get::<_, String>(3)?)))?
            .collect::<Result<Vec<(i64, String, i64, String)>, _>>()?;
        self.conn.execute("DELETE FROM scheduled WHERE at <= ?1", [until])?;
        Ok(due.into_iter().map(|(id, t, at, m)| (id, t, at, serde_json::from_str(&m).unwrap_or_default())).collect())
    }

    /// Time of the earliest scheduled message.
    pub fn scheduled_next(&self) -> Result<Option<i64>> {
        Ok(self.conn.query_row("SELECT MIN(at) FROM scheduled", [], |r| r.get(0))?)
    }

    // ----------------------------------------------------------------------------------------------- outbox

    // ------------------------------------------------------------------------------------------------ calls

    /// The message of a call (`extra.call.call_id`): its id, thread, timestamp, author and call object.
    pub fn call_message(&self, call_id: &str) -> Result<Option<CallRow>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, thread, ts, author, extra FROM messages
                 WHERE kind = 'call' AND json_extract(extra, '$.call.call_id') = ?1",
                [call_id],
                |r| {
                    let extra: String = r.get(4)?;
                    let extra: Value = serde_json::from_str(&extra).unwrap_or(Value::Null);
                    Ok(CallRow { id: r.get(0)?, thread: r.get(1)?, ts: r.get(2)?, author: r.get(3)?, call: extra["call"].clone() })
                },
            )
            .optional()?)
    }

    /// Replaces the call object of a call message.
    pub fn set_call(&self, id: i64, call: &Value) -> Result<()> {
        self.conn.execute(
            "UPDATE messages SET extra = json_set(extra, '$.call', json(?2)) WHERE id = ?1",
            params![id, call.to_string()],
        )?;
        Ok(())
    }

    /// The newest call message (for clearing the history up to it): call id, timestamp, thread.
    pub fn newest_call(&self) -> Result<Option<(String, i64, String)>> {
        Ok(self
            .conn
            .query_row(
                "SELECT json_extract(extra, '$.call.call_id'), ts, thread FROM messages WHERE kind = 'call'
                 ORDER BY ts DESC, id DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?)
    }

    /// Removes call messages and remembers their calls as deleted, so that later events about them (another
    /// device's result) do not bring them back. `thread`: only calls of that chat; `up_to_ts`: only calls up to
    /// that time; `ids`: only these calls. Returns the removed messages with their threads.
    pub fn delete_calls(&self, ids: Option<&[String]>, thread: Option<&str>, up_to_ts: Option<i64>) -> Result<Vec<(i64, String)>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, thread, json_extract(extra, '$.call.call_id'), ts FROM messages
             WHERE kind = 'call' AND (?1 IS NULL OR thread = ?1) AND (?2 IS NULL OR ts <= ?2)",
        )?;
        let rows = stmt
            .query_map(params![thread, up_to_ts], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?, r.get::<_, i64>(3)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut removed = Vec::new();
        let mut threads = Vec::new();
        for (id, t, call_id, ts) in rows {
            let call_id = call_id.unwrap_or_default();
            if ids.is_some_and(|ids| !ids.contains(&call_id)) {
                continue;
            }
            self.conn.execute("DELETE FROM messages WHERE id = ?1", [id])?;
            self.add_call_tombstone(&call_id, ts)?;
            if !threads.contains(&t) {
                threads.push(t.clone());
            }
            removed.push((id, t));
        }
        for t in &threads {
            self.refresh_thread(t)?;
        }
        // Tombstones of calls that are not in the history at all (deleted before they reached this device).
        for call_id in ids.into_iter().flatten() {
            if !self.call_deleted(call_id)? {
                self.add_call_tombstone(call_id, now_ms())?;
            }
        }
        Ok(removed)
    }

    fn add_call_tombstone(&self, call_id: &str, ts: i64) -> Result<()> {
        if !call_id.is_empty() {
            self.conn.execute("INSERT OR IGNORE INTO call_tombstones (call_id, ts) VALUES (?1, ?2)", params![call_id, ts])?;
        }
        Ok(())
    }

    /// Whether the call was deleted from the history (here or on another device).
    pub fn call_deleted(&self, call_id: &str) -> Result<bool> {
        Ok(self.conn.prepare("SELECT 1 FROM call_tombstones WHERE call_id = ?1")?.exists([call_id])?)
    }

    /// Whether `aci` accepted us as a contact the way Signal counts it for calls: in the address book of the
    /// primary device, sharing profiles (storage service `whitelisted`), or we wrote to them.
    pub fn contact_accepted(&self, aci: &str) -> Result<bool> {
        let thread = format!("c:{aci}");
        let named: bool = self
            .conn
            .prepare("SELECT 1 FROM contacts WHERE aci = ?1 AND name <> ''")?
            .exists([aci])?;
        let wrote: bool = self
            .conn
            .prepare("SELECT 1 FROM messages WHERE thread = ?1 AND outgoing = 1 AND kind IN ('text', 'call') LIMIT 1")?
            .exists([&thread])?;
        if named || wrote {
            return Ok(true);
        }
        let record: Option<Vec<u8>> = self
            .conn
            .query_row("SELECT record FROM storage_records WHERE thread = ?1 AND kind = ?2", params![thread, crate::storage::records::CONTACT], |r| r.get(0))
            .optional()?;
        Ok(record.and_then(|r| crate::storage::records::parse(&r).ok()).and_then(|p| p.contact).is_some_and(|c| c.whitelisted))
    }

    pub fn outbox_push(&self, kind: &str, thread: &str, payload: &Value, message_id: Option<i64>) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO outbox (kind, thread, payload, message_id, created) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![kind, thread, payload.to_string(), message_id, now_ms()],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// All queued items in insertion order.
    pub fn outbox_items(&self) -> Result<Vec<OutboxItem>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, kind, thread, payload, message_id, attempts FROM outbox ORDER BY id")?;
        let items = stmt
            .query_map([], |r| {
                let payload: String = r.get(3)?;
                Ok(OutboxItem {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    thread: r.get(2)?,
                    payload: serde_json::from_str(&payload).unwrap_or(Value::Null),
                    message_id: r.get(4)?,
                    attempts: r.get(5)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(items)
    }

    /// Replaces the payload of a queued item (for example with the pointers of uploaded attachments).
    pub fn outbox_set_payload(&self, id: i64, payload: &Value) -> Result<()> {
        self.conn.execute("UPDATE outbox SET payload = ?2 WHERE id = ?1", params![id, payload.to_string()])?;
        Ok(())
    }

    pub fn outbox_len(&self) -> Result<i64> {
        Ok(self.conn.query_row("SELECT COUNT(*) FROM outbox", [], |r| r.get(0))?)
    }

    pub fn outbox_done(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM outbox WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Records a failed attempt; returns the attempt count.
    pub fn outbox_failed(&self, id: i64, error: &str) -> Result<i64> {
        self.conn.execute(
            "UPDATE outbox SET attempts = attempts + 1, last_error = ?2 WHERE id = ?1",
            params![id, error],
        )?;
        Ok(self
            .conn
            .query_row("SELECT attempts FROM outbox WHERE id = ?1", [id], |r| r.get(0))
            .optional()?
            .unwrap_or(0))
    }
}

/// Thread columns that may be set directly.
#[derive(Debug, Clone, Copy)]
pub enum ThreadField {
    Title,
    Avatar,
    Muted,
    Archived,
    Draft,
    Blocked,
    Left,
    MemberCount,
    MasterKey,
    Revision,
    Description,
    Members,
    Pending,
    InviteLink,
    IAmAdmin,
    Removed,
    /// Requests to join through the invite link, waiting for an admin (JSON like `Pending`).
    Requesting,
    /// We asked to join this group through its invite link and wait for an admin.
    JoinRequested,
    /// The group call running in the group as last seen: `thread.group_call` as JSON, empty for none.
    GroupCall,
    /// Only admins may send messages and ring group calls.
    AnnouncementsOnly,
}

impl ThreadField {
    fn column(self) -> &'static str {
        match self {
            ThreadField::Title => "title",
            ThreadField::Avatar => "avatar",
            ThreadField::Muted => "muted_until",
            ThreadField::Archived => "archived",
            ThreadField::Draft => "draft",
            ThreadField::Blocked => "blocked",
            ThreadField::Left => "left_group",
            ThreadField::MemberCount => "member_count",
            ThreadField::MasterKey => "master_key",
            ThreadField::Revision => "revision",
            ThreadField::Description => "description",
            ThreadField::Members => "members",
            ThreadField::Pending => "pending",
            ThreadField::InviteLink => "invite_link",
            ThreadField::IAmAdmin => "i_am_admin",
            ThreadField::Removed => "removed",
            ThreadField::Requesting => "requesting",
            ThreadField::JoinRequested => "join_requested",
            ThreadField::GroupCall => "group_call",
            ThreadField::AnnouncementsOnly => "announcements_only",
        }
    }
}

// ------------------------------------------------------------------------------------------------- read side

pub(crate) fn kv_get(conn: &Connection, k: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row("SELECT v FROM kv WHERE k = ?1", [k], |r| r.get(0))
        .optional()?)
}

/// Text of a message in the chat list and in notifications: the body (polls: the question), else the name of a
/// shared contact, the MIME type of view-once media, the file name or MIME type of the first attachment.
pub(crate) fn snippet_of(body: &str, attachments: &str, extra: &Value) -> String {
    if !body.is_empty() {
        return body.chars().take(200).collect();
    }
    if let Some(name) = extra["contacts"][0]["name"].as_str() {
        return name.to_owned();
    }
    if let Some(mime) = extra["view_once"]["mime"].as_str() {
        return mime.to_owned();
    }
    let atts: Vec<Value> = serde_json::from_str(attachments).unwrap_or_default();
    atts.first()
        .map(|a| {
            let name = a["name"].as_str().unwrap_or_default();
            if name.is_empty() {
                a["mime"].as_str().unwrap_or_default().to_owned()
            } else {
                name.to_owned()
            }
        })
        .unwrap_or_default()
}

/// The mentions of `ranges` (stored JSON) that lie inside `snippet`, as stored JSON.
fn snippet_mentions(snippet: &str, ranges: &str) -> String {
    let len = snippet.encode_utf16().count() as u64;
    let ranges: Vec<Value> = serde_json::from_str(ranges).unwrap_or_default();
    let inside: Vec<Value> = ranges
        .into_iter()
        .filter(|r| r["aci"].is_string())
        .filter(|r| r["start"].as_u64().unwrap_or(u64::MAX) + r["length"].as_u64().unwrap_or(0) <= len)
        .collect();
    Value::Array(inside).to_string()
}

/// What a message is beyond text and files, for the chat list and notifications (`thread.last_kind`,
/// `notify.kind`): `story`, `poll`, `view_once`, `contact`, `story_reply`, `sticker` or empty.
pub(crate) fn content_kind(kind: &str, attachments: &str, extra: &Value) -> &'static str {
    if kind == "story" {
        return "story";
    }
    for (key, name) in [("poll", "poll"), ("view_once", "view_once"), ("contacts", "contact"), ("story_reply", "story_reply")] {
        if !extra[key].is_null() {
            return name;
        }
    }
    let atts: Vec<Value> = serde_json::from_str(attachments).unwrap_or_default();
    if atts.iter().any(|a| a["sticker"].as_bool() == Some(true)) {
        return "sticker";
    }
    ""
}

fn unread_total(conn: &Connection, now: i64) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT COALESCE(SUM(unread), 0) FROM threads WHERE muted_until <> -1 AND muted_until <= ?1",
        [now],
        |r| r.get(0),
    )?)
}

fn display_name(conn: &Connection, aci: &str) -> Result<String> {
    let row: Option<(String, String, String, String)> = conn
        .query_row(
            "SELECT name, profile_name, number, username FROM contacts WHERE aci = ?1",
            [aci],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    Ok(row.and_then(|(n, p, num, u)| pick_name(n, p, num, u)).unwrap_or_else(|| aci.to_owned()))
}

/// The name to show of a contact: address book name, profile name, number, username, in that order.
fn pick_name(name: String, profile: String, number: String, username: String) -> Option<String> {
    [name, profile, number, username].into_iter().find(|s| !s.is_empty())
}

const THREAD_COLS: &str = "id, kind, title, avatar, last_ts, last_snippet, last_author, unread, muted_until, archived,
    draft, blocked, left_group, member_count, expire_timer, join_requested, last_ranges, last_kind,
    COALESCE((SELECT CASE WHEN m.outgoing AND m.kind <> 'call' THEN m.status ELSE '' END FROM messages m
              WHERE m.id = threads.last_id), ''),
    group_call,
    (SELECT json_extract(m.extra, '$.call') FROM messages m WHERE m.id = threads.last_id AND m.kind = 'call')";

fn thread_from_row(r: &Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": r.get::<_, String>(0)?,
        "kind": r.get::<_, String>(1)?,
        "title": r.get::<_, String>(2)?,
        "avatar": r.get::<_, String>(3)?,
        "last_ts": r.get::<_, i64>(4)?,
        "last_snippet": r.get::<_, String>(5)?,
        "last_author": r.get::<_, String>(6)?,
        "unread": r.get::<_, i64>(7)?,
        "muted_until": r.get::<_, i64>(8)?,
        "archived": r.get::<_, bool>(9)?,
        "draft": r.get::<_, String>(10)?,
        "typing": [],
        "blocked": r.get::<_, bool>(11)?,
        "left": r.get::<_, bool>(12)?,
        "member_count": r.get::<_, i64>(13)?,
        "expire_timer": r.get::<_, i64>(14)?,
        "requested": r.get::<_, bool>(15)?,
        "last_mentions": serde_json::from_str::<Value>(&r.get::<_, String>(16)?).unwrap_or_else(|_| json!([])),
        "last_kind": r.get::<_, String>(17)?,
        "last_status": r.get::<_, String>(18)?,
        "group_call": serde_json::from_str::<Value>(&r.get::<_, String>(19)?).unwrap_or(Value::Null),
        "last_call": r
            .get::<_, Option<String>>(20)?
            .and_then(|c| serde_json::from_str::<Value>(&c).ok())
            .map_or(Value::Null, public_attachment),
    }))
}

/// The stored `last_author` is an ACI. The interface carries the display name in `last_author` (empty for our
/// own messages) and the ACI in `last_author_aci`, resolved at read time so that renames show up at once.
fn resolve_last_author(conn: &Connection, self_aci: &str, mut t: Value) -> Result<Value> {
    let aci = t["last_author"].as_str().unwrap_or_default().to_owned();
    let name = if aci.is_empty() || aci == self_aci { String::new() } else { display_name(conn, &aci)? };
    t["last_author"] = json!(name);
    t["last_author_aci"] = json!(aci);
    Ok(t)
}

pub fn thread_json(conn: &Connection, id: &str) -> Result<Option<Value>> {
    let sql = format!("SELECT {THREAD_COLS} FROM threads WHERE id = ?1 AND removed = 0");
    let Some(t) = conn.query_row(&sql, [id], thread_from_row).optional()? else {
        return Ok(None);
    };
    let self_aci = kv_get(conn, "aci")?.unwrap_or_default();
    Ok(Some(resolve_last_author(conn, &self_aci, t)?))
}

fn threads_json(conn: &Connection, archived: bool) -> Result<Value> {
    let self_aci = kv_get(conn, "aci")?.unwrap_or_default();
    let sql = format!("SELECT {THREAD_COLS} FROM threads WHERE archived = ?1 AND removed = 0 ORDER BY last_ts DESC, id");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt
        .query_map([archived], thread_from_row)?
        .collect::<Result<Vec<_>, _>>()?;
    let rows = rows
        .into_iter()
        .map(|t| resolve_last_author(conn, &self_aci, t))
        .collect::<Result<Vec<_>>>()?;
    Ok(Value::Array(rows))
}

const MSG_COLS: &str = "id, thread, author, outgoing, ts, ts_server, status, body, edited, deleted, kind,
    quote_author, quote_ts, quote_body, attachments, expires_in, ranges, quote_ranges, extra";

/// The mentions (`{start, length, aci}`) or the styles (`{start, length, style}`) of stored body ranges.
fn ranges_of(ranges: &str, key: &str) -> Value {
    let list: Vec<Value> = serde_json::from_str(ranges).unwrap_or_default();
    Value::Array(list.into_iter().filter(|r| r[key].is_string()).collect())
}

/// A poll for the interface: question, options with their votes (newest vote of each voter) and whether it ended.
fn poll_json(conn: &Connection, message_id: i64, poll: &Value, self_aci: &str) -> Result<Value> {
    let texts: Vec<String> =
        poll["options"].as_array().into_iter().flatten().map(|o| o.as_str().unwrap_or_default().to_owned()).collect();
    let mut options: Vec<Value> =
        texts.iter().map(|t| json!({"text": t, "votes": 0, "voters": [], "mine": false})).collect();
    let mut stmt = conn.prepare("SELECT voter, options FROM poll_votes WHERE message_id = ?1 ORDER BY rowid")?;
    let votes = stmt
        .query_map([message_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    let mut voters = 0;
    for (voter, chosen) in votes {
        let chosen: Vec<u64> = serde_json::from_str(&chosen).unwrap_or_default();
        if chosen.is_empty() {
            continue;
        }
        voters += 1;
        for i in chosen {
            if let Some(o) = options.get_mut(i as usize) {
                o["votes"] = json!(o["votes"].as_i64().unwrap_or(0) + 1);
                o["voters"].as_array_mut().expect("array").push(json!(voter));
                if voter == self_aci {
                    o["mine"] = json!(true);
                }
            }
        }
    }
    Ok(json!({
        "question": poll["question"],
        "multiple": poll["multiple"].as_bool().unwrap_or(false),
        "ended": poll["ended"].as_bool().unwrap_or(false),
        "options": options,
        "voters": voters,
    }))
}

fn message_from_row(conn: &Connection, self_aci: &str, r: &Row) -> Result<Value> {
    let id: i64 = r.get(0)?;
    let author: String = r.get(2)?;
    let outgoing: bool = r.get(3)?;
    let quote = match (r.get::<_, Option<String>>(11)?, r.get::<_, Option<i64>>(12)?) {
        (Some(qa), Some(qt)) => json!({
            "author": qa,
            "author_name": display_name(conn, &qa)?,
            "ts": qt,
            "body": r.get::<_, Option<String>>(13)?.unwrap_or_default(),
            "mentions": ranges_of(&r.get::<_, String>(17)?, "aci"),
        }),
        _ => Value::Null,
    };
    let atts: String = r.get(14)?;
    let atts: Vec<Value> = serde_json::from_str(&atts).unwrap_or_default();
    let atts: Vec<Value> = atts.into_iter().map(public_attachment).collect();
    let ranges: String = r.get(16)?;
    let extra: Value = serde_json::from_str(&r.get::<_, String>(18)?).unwrap_or(Value::Null);
    let poll = if extra["poll"].is_object() { poll_json(conn, id, &extra["poll"], self_aci)? } else { Value::Null };
    let story_reply = match extra["story_reply"]["author"].as_str() {
        Some(a) => {
            let mut v = extra["story_reply"].clone();
            v["author_name"] = json!(display_name(conn, a)?);
            v
        }
        None => Value::Null,
    };

    let mut reactions: Vec<Value> = Vec::new();
    let mut stmt = conn.prepare("SELECT emoji, author FROM reactions WHERE message_id = ?1 ORDER BY ts")?;
    let mut rows = stmt.query([id])?;
    while let Some(row) = rows.next()? {
        let emoji: String = row.get(0)?;
        let who: String = row.get(1)?;
        if let Some(e) = reactions.iter_mut().find(|e| e["emoji"] == emoji.as_str()) {
            e["count"] = json!(e["count"].as_i64().unwrap_or(0) + 1);
            if who == self_aci {
                e["mine"] = json!(true);
            }
            e["authors"].as_array_mut().expect("array").push(json!(who));
        } else {
            reactions.push(json!({"emoji": emoji, "count": 1, "mine": who == self_aci, "authors": [who]}));
        }
    }

    Ok(json!({
        "id": id,
        "thread": r.get::<_, String>(1)?,
        "author_name": if outgoing { String::new() } else { display_name(conn, &author)? },
        "author": author,
        "outgoing": outgoing,
        "ts": r.get::<_, i64>(4)?,
        "ts_server": r.get::<_, i64>(5)?,
        "status": r.get::<_, String>(6)?,
        "body": r.get::<_, String>(7)?,
        "edited": r.get::<_, bool>(8)?,
        "deleted": r.get::<_, bool>(9)?,
        "kind": r.get::<_, String>(10)?,
        "quote": quote,
        "reactions": reactions,
        "attachments": atts,
        "expires_in": r.get::<_, i64>(15)?,
        "mentions": ranges_of(&ranges, "aci"),
        "styles": ranges_of(&ranges, "style"),
        "view_once": extra["view_once"],
        "poll": poll,
        "story": extra["story"],
        "story_reply": story_reply,
        "contacts": if extra["contacts"].is_array() { extra["contacts"].clone() } else { json!([]) },
        "call": if extra["call"].is_object() { public_attachment(extra["call"].clone()) } else { Value::Null },
    }))
}

/// Strips private fields (`_` prefix: the encrypted pointer of an attachment, the call history status of a call).
fn public_attachment(mut a: Value) -> Value {
    if let Some(o) = a.as_object_mut() {
        o.retain(|k, _| !k.starts_with('_'));
    }
    a
}

pub fn message_json(conn: &Connection, id: i64) -> Result<Option<Value>> {
    let self_aci = kv_get(conn, "aci")?.unwrap_or_default();
    let sql = format!("SELECT {MSG_COLS} FROM messages WHERE id = ?1");
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query([id])?;
    match rows.next()? {
        Some(r) => Ok(Some(message_from_row(conn, &self_aci, r)?)),
        None => Ok(None),
    }
}

/// The call history: messages of kind `call` of all chats, newest first.
fn calls_json(conn: &Connection, before_ts: Option<i64>, limit: i64) -> Result<Value> {
    let self_aci = kv_get(conn, "aci")?.unwrap_or_default();
    let limit = if limit <= 0 { 50 } else { limit.min(500) };
    let sql = format!(
        "SELECT {MSG_COLS} FROM messages WHERE kind = 'call' AND ts < ?1 ORDER BY ts DESC, id DESC LIMIT ?2"
    );
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query(params![before_ts.unwrap_or(i64::MAX), limit])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        out.push(message_from_row(conn, &self_aci, r)?);
    }
    Ok(Value::Array(out))
}

fn messages_json(conn: &Connection, thread: &str, before_id: Option<i64>, limit: i64) -> Result<Value> {
    let self_aci = kv_get(conn, "aci")?.unwrap_or_default();
    let limit = if limit <= 0 { 50 } else { limit.min(500) };
    let mut out = Vec::new();
    match before_id {
        Some(b) => {
            let sql = format!(
                "SELECT {MSG_COLS} FROM messages m WHERE thread = ?1 AND
                 (ts, id) < (SELECT ts, id FROM messages WHERE id = ?2) ORDER BY ts DESC, id DESC LIMIT ?3"
            );
            let mut stmt = conn.prepare(&sql)?;
            let mut rows = stmt.query(params![thread, b, limit])?;
            while let Some(r) = rows.next()? {
                out.push(message_from_row(conn, &self_aci, r)?);
            }
        }
        None => {
            let sql = format!("SELECT {MSG_COLS} FROM messages WHERE thread = ?1 ORDER BY ts DESC, id DESC LIMIT ?2");
            let mut stmt = conn.prepare(&sql)?;
            let mut rows = stmt.query(params![thread, limit])?;
            while let Some(r) = rows.next()? {
                out.push(message_from_row(conn, &self_aci, r)?);
            }
        }
    }
    out.reverse();
    Ok(Value::Array(out))
}

/// Text search over messages, newest first. Deleted messages and system messages are not found; an edited
/// message is found by its current text. Queries of three and more characters use the trigram index; shorter
/// ones scan the messages newest first and stop at `limit`.
fn search_json(conn: &Connection, thread: &str, text: &str, limit: i64) -> Result<Value> {
    let needle = text.trim();
    if needle.is_empty() {
        return Ok(json!([]));
    }
    let self_aci = kv_get(conn, "aci")?.unwrap_or_default();
    let limit = if limit <= 0 { 50 } else { limit.min(500) };
    // A mention is stored as U+FFFC; the interface shows "@Name". People whose name matches count as a hit in the
    // messages that mention them.
    let acis = mentioned_acis(conn, needle)?;
    let mentioned = Value::from(acis.clone()).to_string();
    // Parameter 1 is always the thread (unused without one), so both statements bind the same list.
    let scope = if thread.is_empty() { "?1 = ''" } else { "thread = ?1" };
    let mut out = Vec::new();
    if needle.chars().count() >= 3 {
        // One FTS5 phrase: with trigram tokens it matches the text as a substring.
        let phrase = format!("\"{}\"", needle.replace('"', "\"\""));
        // Without matching names the statement stays on the index alone.
        let or_mentions = if acis.is_empty() { String::new() } else { format!(" OR {MENTIONS_ANY}") };
        let sql = format!(
            "SELECT {MSG_COLS} FROM messages
             WHERE (id IN (SELECT rowid FROM messages_fts WHERE messages_fts MATCH ?2){or_mentions})
               AND kind = 'text' AND deleted = 0 AND {scope}
             ORDER BY ts DESC, id DESC LIMIT ?3"
        );
        let mut stmt = conn.prepare(&sql)?;
        let mut rows =
            if acis.is_empty() { stmt.query(params![thread, phrase, limit])? } else { stmt.query(params![thread, phrase, limit, mentioned])? };
        while let Some(r) = rows.next()? {
            out.push(message_from_row(conn, &self_aci, r)?);
        }
    } else {
        let needle = needle.to_lowercase();
        let sql = format!(
            "SELECT id, body, attachments, {} FROM messages
             WHERE {scope} AND kind = 'text' AND deleted = 0 ORDER BY ts DESC, id DESC",
            MENTIONS_ANY.replace("?4", "?2")
        );
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query(params![thread, mentioned])?;
        let mut ids = Vec::new();
        while let Some(r) = rows.next()? {
            let (body, atts, mentions): (String, String, bool) = (r.get(1)?, r.get(2)?, r.get(3)?);
            if mentions || search_text(&body, &atts).to_lowercase().contains(&needle) {
                ids.push(r.get::<_, i64>(0)?);
                if ids.len() as i64 >= limit {
                    break;
                }
            }
        }
        drop(rows);
        for id in ids {
            if let Some(m) = message_json(conn, id)? {
                out.push(m);
            }
        }
    }
    Ok(Value::Array(out))
}

/// SQL condition: the message mentions one of the ACIs in the JSON array `?4`.
const MENTIONS_ANY: &str = "(ranges <> '[]' AND EXISTS (SELECT 1 FROM json_each(messages.ranges) r
    WHERE json_extract(r.value, '$.aci') IN (SELECT value FROM json_each(?4))))";

/// People (the user included) whose name or profile name contains `needle` (a leading "@" ignored), as mentions
/// show them.
fn mentioned_acis(conn: &Connection, needle: &str) -> Result<Vec<String>> {
    let needle = needle.trim_start_matches('@').to_lowercase();
    if needle.is_empty() {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare("SELECT aci, name, profile_name FROM contacts")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?;
    let mut acis = Vec::new();
    for row in rows {
        let (aci, name, profile) = row?;
        if name.to_lowercase().contains(&needle) || profile.to_lowercase().contains(&needle) {
            acis.push(aci);
        }
    }
    Ok(acis)
}

/// Contacts for a contact sync to our other devices: (aci, number, address book name, timer, timer version) of
/// everyone with a number, an address book name or a chat with us.
pub fn contacts_for_sync(conn: &Connection) -> Result<Vec<(String, String, String, i64, i64)>> {
    let self_aci = kv_get(conn, "aci")?.unwrap_or_default();
    let mut stmt = conn.prepare(
        "SELECT c.aci, c.number, c.name, COALESCE(t.expire_timer, 0), COALESCE(t.expire_version, 1)
         FROM contacts c LEFT JOIN threads t ON t.id = 'c:' || c.aci
         WHERE c.aci <> ?1 AND (c.number <> '' OR c.name <> '' OR t.id IS NOT NULL)",
    )?;
    let rows = stmt.query_map([self_aci], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn contacts_json(conn: &Connection, filter: &str) -> Result<Value> {
    let self_aci = kv_get(conn, "aci")?.unwrap_or_default();
    let mut stmt = conn.prepare(
        "SELECT aci, name, profile_name, number, username, avatar, blocked, about, about_emoji FROM contacts
         WHERE aci <> ?1",
    )?;
    let f = filter.to_lowercase();
    let mut rows: Vec<Value> = stmt
        .query_map([self_aci], |r| {
            let number: String = r.get(3)?;
            let username: String = r.get(4)?;
            let Some(display) = pick_name(r.get(1)?, r.get(2)?, number.clone(), username.clone()) else {
                return Ok(Value::Null);
            };
            Ok(json!({
                "aci": r.get::<_, String>(0)?,
                "name": display,
                "number": number,
                "username": username,
                "avatar": r.get::<_, String>(5)?,
                "blocked": r.get::<_, bool>(6)?,
                "about": r.get::<_, String>(7)?,
                "about_emoji": r.get::<_, String>(8)?,
            }))
        })?
        .filter_map(|r| r.ok())
        .filter(|c| !c.is_null())
        .filter(|c| {
            f.is_empty()
                || ["name", "number", "username"]
                    .iter()
                    .any(|k| c[*k].as_str().unwrap_or_default().to_lowercase().contains(&f))
        })
        .collect();
    rows.sort_by_key(|c| c["name"].as_str().unwrap_or_default().to_lowercase());
    Ok(Value::Array(rows))
}

fn account_json(conn: &Connection) -> Result<Value> {
    let get = |k: &str| -> Result<String> { Ok(kv_get(conn, k)?.unwrap_or_default()) };
    let state = get("state")?;
    Ok(json!({
        "ev": "account_state",
        "state": if state.is_empty() { "unregistered".to_owned() } else { state },
        "number": get("number")?,
        "aci": get("aci")?,
        "device_id": get("device_id")?.parse::<i64>().unwrap_or(0),
        "primary": get("primary")? == "1",
    }))
}

fn profile_json(conn: &Connection) -> Result<Value> {
    let get = |k: &str| -> Result<String> { Ok(kv_get(conn, k)?.unwrap_or_default()) };
    Ok(json!({
        "given_name": get("profile.given_name")?,
        "family_name": get("profile.family_name")?,
        "about": get("profile.about")?,
        "avatar": get("profile.avatar")?,
        "number": get("number")?,
        "username": get("profile.username")?,
    }))
}

fn group_json(conn: &Connection, id: &str) -> Result<Value> {
    let row = conn
        .query_row(
            "SELECT title, description, avatar, members, pending, invite_link, i_am_admin, requesting FROM threads
             WHERE id = ?1 AND kind = 'group'",
            [id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, bool>(6)?,
                    r.get::<_, String>(7)?,
                ))
            },
        )
        .optional()?;
    let Some((title, description, avatar, members, pending, invite_link, admin, requesting)) = row else {
        return Ok(Value::Null);
    };
    let mut members: Vec<Value> = serde_json::from_str(&members).unwrap_or_default();
    for m in &mut members {
        let aci = m["aci"].as_str().unwrap_or_default().to_owned();
        m["name"] = json!(display_name(conn, &aci)?);
    }
    let mut pending: Vec<Value> = serde_json::from_str(&pending).unwrap_or_default();
    let mut requesting: Vec<Value> = serde_json::from_str(&requesting).unwrap_or_default();
    for m in pending.iter_mut().chain(requesting.iter_mut()) {
        let aci = m["aci"].as_str().unwrap_or_default().to_owned();
        m["name"] = json!(display_name(conn, &aci)?);
    }
    Ok(json!({
        "thread": id,
        "title": title,
        "description": description,
        "avatar": avatar,
        "members": members,
        "pending": pending,
        "requesting": requesting,
        "invite_link": invite_link,
        "i_am_admin": admin,
    }))
}

fn identity_json(conn: &Connection, aci: &str) -> Result<Value> {
    let row: Option<(Option<Vec<u8>>, bool)> = conn
        .query_row("SELECT identity_key, verified FROM contacts WHERE aci = ?1", [aci], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()?;
    let (theirs, verified) = row.unwrap_or((None, false));
    let own_key = kv_get(conn, "identity_key")?.and_then(|h| hex::decode(h).ok());
    let own_aci = kv_get(conn, "aci")?.unwrap_or_default();
    let safety_number = match (own_key, theirs) {
        (Some(own), Some(theirs)) => crate::identity::safety_number(&own_aci, &own, aci, &theirs).unwrap_or_default(),
        _ => String::new(),
    };
    Ok(json!({"safety_number": safety_number, "verified": verified}))
}

/// Dispatches a read-only query.
/// Scheduled messages (of one thread), earliest first, for the interface.
fn scheduled_json(conn: &Connection, thread: Option<&str>) -> Result<Value> {
    let mut stmt = conn.prepare("SELECT id, thread, at, message FROM scheduled WHERE ?1 IS NULL OR thread = ?1 ORDER BY at, id")?;
    let rows = stmt
        .query_map([thread], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, String>(3)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    let list = rows
        .into_iter()
        .map(|(id, thread, at, m)| {
            let m: Value = serde_json::from_str(&m).unwrap_or_default();
            let attachments: Vec<Value> = crate::send::outgoing_files(&m["attachments"])
                .into_iter()
                .map(|f| {
                    let path = Path::new(&f.path);
                    json!({
                        "path": f.path,
                        "name": path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                        "mime": mime_guess::from_path(path).first_or_octet_stream().to_string(),
                        "voice_note": f.voice_note,
                    })
                })
                .collect();
            json!({
                "id": id, "thread": thread, "at": at,
                "body": m["body"].as_str().unwrap_or_default(),
                "mentions": m["mentions"].as_array().cloned().unwrap_or_default(),
                "quote": m["quote"],
                "attachments": attachments,
            })
        })
        .collect();
    Ok(Value::Array(list))
}

pub fn query(conn: &Connection, q: &Value) -> Result<Value> {
    let s = |k: &str| q[k].as_str().unwrap_or_default();
    match s("q") {
        "account" => account_json(conn),
        "threads" => threads_json(conn, q["archived"].as_bool().unwrap_or(false)),
        "thread" => Ok(thread_json(conn, s("thread"))?.unwrap_or(Value::Null)),
        "messages" => messages_json(
            conn,
            s("thread"),
            q["before_id"].as_i64().filter(|b| *b > 0),
            q["limit"].as_i64().unwrap_or(50),
        ),
        "message" => Ok(message_json(conn, q["id"].as_i64().unwrap_or(0))?.unwrap_or(Value::Null)),
        "search" => search_json(conn, s("thread"), s("text"), q["limit"].as_i64().unwrap_or(50)),
        "contacts" => contacts_json(conn, s("filter")),
        "sync_state" => Ok(crate::sync::state_json(conn)),
        "profile" => profile_json(conn),
        "group" => group_json(conn, s("group")),
        "identity" => identity_json(conn, s("aci")),
        "unread_total" => Ok(json!(unread_total(conn, now_ms())?)),
        "options" => Ok(crate::options::options_json(conn)),
        "scheduled" => scheduled_json(conn, q["thread"].as_str()),
        "calls" => calls_json(conn, q["before_ts"].as_i64().filter(|t| *t > 0), q["limit"].as_i64().unwrap_or(50)),
        other => anyhow::bail!("unknown query: {other}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: &str = "11111111-1111-1111-1111-111111111111";
    const BOB: &str = "22222222-2222-2222-2222-222222222222";

    fn db() -> (tempfile::TempDir, Timeline) {
        let dir = tempfile::tempdir().unwrap();
        let mut t = Timeline::open(&dir.path().join("sigmo.db"), "test-key").unwrap();
        t.set_self_aci(ME).unwrap();
        t.ensure_thread(&format!("c:{BOB}"), "contact", "Bob").unwrap();
        (dir, t)
    }

    fn incoming(t: &Timeline, ts: i64, body: &str) -> i64 {
        t.insert_message(&NewMessage {
            thread: format!("c:{BOB}"),
            author: BOB.into(),
            ts,
            status: "received".into(),
            body: body.into(),
            ..Default::default()
        })
        .unwrap()
        .unwrap()
    }

    fn outgoing(t: &Timeline, ts: i64, body: &str) -> i64 {
        t.insert_message(&NewMessage {
            thread: format!("c:{BOB}"),
            author: ME.into(),
            outgoing: true,
            ts,
            status: "pending".into(),
            body: body.into(),
            ..Default::default()
        })
        .unwrap()
        .unwrap()
    }

    #[test]
    fn raw_hex_key() {
        let dir = tempfile::tempdir().unwrap();
        let key = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
        let path = dir.path().join("raw.db");
        Timeline::open(&path, key).unwrap();
        assert!(Reader::open(&path, key).is_ok());
        assert!(Reader::open(&path, "00112233445566778899aabbccddeeff00112233445566778899aabbccddeefe").is_err());
        assert_eq!(sqlcipher_key_pragma("it's"), "'it''s'");
    }

    #[test]
    fn encrypted_database_needs_key() {
        let (dir, t) = db();
        incoming(&t, 1000, "hi");
        drop(t);
        let path = dir.path().join("sigmo.db");
        assert!(Timeline::open(&path, "wrong").is_err());
        assert!(Reader::open(&path, "").is_err());
        let r = Reader::open(&path, "test-key").unwrap();
        let msgs = r.query(&json!({"q": "messages", "thread": format!("c:{BOB}")})).unwrap();
        assert_eq!(msgs[0]["body"], "hi");
    }

    #[test]
    fn duplicates_are_ignored_and_unread_counts() {
        let (_d, t) = db();
        incoming(&t, 1000, "a");
        assert!(t
            .insert_message(&NewMessage {
                thread: format!("c:{BOB}"),
                author: BOB.into(),
                ts: 1000,
                status: "received".into(),
                ..Default::default()
            })
            .unwrap()
            .is_none());
        incoming(&t, 2000, "b");
        outgoing(&t, 3000, "c");
        let th = t.thread_json(&format!("c:{BOB}")).unwrap().unwrap();
        assert_eq!(th["unread"], 2);
        assert_eq!(th["last_ts"], 3000);
        assert_eq!(th["last_snippet"], "c");
        assert_eq!(t.unread_total().unwrap(), 2);

        let read = t.mark_read(&format!("c:{BOB}"), 1500).unwrap();
        assert_eq!(read, vec![(BOB.to_owned(), 1000)]);
        assert_eq!(t.unread_total().unwrap(), 1);

        // Read on another device: the referenced message and older ones.
        let threads = t.mark_read_refs(&[(BOB.to_owned(), 2000)]).unwrap();
        assert_eq!(threads, vec![format!("c:{BOB}")]);
        assert_eq!(t.unread_total().unwrap(), 0);
    }

    #[test]
    fn muted_threads_do_not_count() {
        let (_d, t) = db();
        incoming(&t, 1000, "a");
        t.set_thread_field(&format!("c:{BOB}"), ThreadField::Muted, (-1i64).into()).unwrap();
        assert_eq!(t.unread_total().unwrap(), 0);
        assert!(t.thread_muted(&format!("c:{BOB}"), now_ms()).unwrap());
        t.set_thread_field(&format!("c:{BOB}"), ThreadField::Muted, 0i64.into()).unwrap();
        assert_eq!(t.unread_total().unwrap(), 1);
    }

    #[test]
    fn reactions_set_replace_remove() {
        let (_d, t) = db();
        let id = incoming(&t, 1000, "a");
        assert_eq!(t.apply_reaction(BOB, 1000, ME, "👍", false, 1).unwrap(), Some(id));
        t.apply_reaction(BOB, 1000, BOB, "👍", false, 2).unwrap();
        let m = t.message_json(id).unwrap().unwrap();
        assert_eq!(m["reactions"][0]["count"], 2);
        assert_eq!(m["reactions"][0]["mine"], true);

        // Replacing my reaction.
        t.apply_reaction(BOB, 1000, ME, "❤️", false, 3).unwrap();
        let m = t.message_json(id).unwrap().unwrap();
        assert_eq!(m["reactions"].as_array().unwrap().len(), 2);
        // An older reaction does not override a newer one.
        t.apply_reaction(BOB, 1000, ME, "😂", false, 2).unwrap();
        let m = t.message_json(id).unwrap().unwrap();
        assert!(m["reactions"].as_array().unwrap().iter().any(|r| r["emoji"] == "❤️"));

        t.apply_reaction(BOB, 1000, ME, "❤️", true, 4).unwrap();
        let m = t.message_json(id).unwrap().unwrap();
        assert_eq!(m["reactions"].as_array().unwrap().len(), 1);
        assert_eq!(m["reactions"][0]["mine"], false);

        // Unknown target.
        assert_eq!(t.apply_reaction(BOB, 9999, ME, "👍", false, 5).unwrap(), None);
    }

    #[test]
    fn edits_only_by_author_and_in_order() {
        let (_d, t) = db();
        let id = incoming(&t, 1000, "helo");
        assert_eq!(t.apply_edit(ME, 1000, "hijack", &[], 2000).unwrap(), None);
        assert_eq!(t.apply_edit(BOB, 1000, "hello", &[], 2000).unwrap(), Some(id));
        // A late, older edit is ignored.
        assert_eq!(t.apply_edit(BOB, 1000, "helo again", &[], 1500).unwrap(), None);
        let m = t.message_json(id).unwrap().unwrap();
        assert_eq!(m["body"], "hello");
        assert_eq!(m["edited"], true);
        let history: i64 = t
            .conn()
            .query_row("SELECT COUNT(*) FROM edits WHERE message_id = ?1", [id], |r| r.get(0))
            .unwrap();
        assert_eq!(history, 1);
    }

    #[test]
    fn remote_delete_and_local_delete() {
        let (_d, t) = db();
        let a = incoming(&t, 1000, "secret");
        let b = incoming(&t, 2000, "keep");
        t.apply_reaction(BOB, 1000, ME, "👍", false, 1).unwrap();
        assert_eq!(t.apply_remote_delete(BOB, 1000).unwrap(), Some(a));
        let m = t.message_json(a).unwrap().unwrap();
        assert_eq!(m["deleted"], true);
        assert_eq!(m["body"], "");
        assert_eq!(m["reactions"].as_array().unwrap().len(), 0);
        // Deleted messages cannot be edited.
        assert_eq!(t.apply_edit(BOB, 1000, "x", &[], 3000).unwrap(), None);
        assert_eq!(t.unread_total().unwrap(), 1);

        assert_eq!(t.delete_local(b).unwrap(), Some(format!("c:{BOB}")));
        assert!(t.message_json(b).unwrap().is_none());
        let th = t.thread_json(&format!("c:{BOB}")).unwrap().unwrap();
        assert_eq!(th["unread"], 0);
        assert_eq!(th["last_snippet"], "");
    }

    #[test]
    fn receipts_move_status_forward() {
        let (_d, t) = db();
        let id = outgoing(&t, 1000, "out");
        t.set_status(id, "sent").unwrap();
        assert_eq!(t.apply_receipt(BOB, &[1000], "read", 5).unwrap(), vec![id]);
        // A late delivery receipt does not downgrade.
        assert!(t.apply_receipt(BOB, &[1000], "delivered", 6).unwrap().is_empty());
        assert_eq!(t.message_json(id).unwrap().unwrap()["status"], "read");
    }

    #[test]
    fn paging_returns_oldest_first() {
        let (_d, t) = db();
        let ids: Vec<i64> = (1..=5).map(|i| incoming(&t, i * 1000, &format!("m{i}"))).collect();
        let r = t
            .query(&json!({"q": "messages", "thread": format!("c:{BOB}"), "limit": 2}))
            .unwrap();
        assert_eq!(r[0]["body"], "m4");
        assert_eq!(r[1]["body"], "m5");
        let r = t
            .query(&json!({"q": "messages", "thread": format!("c:{BOB}"), "limit": 2, "before_id": ids[3]}))
            .unwrap();
        assert_eq!(r[0]["body"], "m2");
        assert_eq!(r[1]["body"], "m3");
    }

    #[test]
    fn outbox_queue() {
        let (_d, t) = db();
        let id = outgoing(&t, 1000, "out");
        let q = t.outbox_push("message", &format!("c:{BOB}"), &json!({"ts": 1000}), Some(id)).unwrap();
        t.outbox_push("receipt", &format!("c:{BOB}"), &json!({}), None).unwrap();
        let items = t.outbox_items().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].kind, "message");
        assert_eq!(items[0].payload["ts"], 1000);
        assert_eq!(t.outbox_failed(q, "network").unwrap(), 1);
        assert_eq!(t.outbox_failed(q, "network").unwrap(), 2);
        t.outbox_done(q).unwrap();
        assert_eq!(t.outbox_len().unwrap(), 1);
    }

    #[test]
    fn contacts_names_and_identity() {
        let (_d, t) = db();
        assert_eq!(t.display_name(BOB).unwrap(), BOB);
        t.upsert_contact(BOB, "", "Bobby", "+491234", "").unwrap();
        assert_eq!(t.display_name(BOB).unwrap(), "Bobby");
        t.upsert_contact(BOB, "Bob B.", "", "", "").unwrap();
        assert_eq!(t.display_name(BOB).unwrap(), "Bob B.");
        assert_eq!(t.refresh_contact_thread_title(BOB).unwrap(), Some(format!("c:{BOB}")));
        assert_eq!(t.thread_json(&format!("c:{BOB}")).unwrap().unwrap()["title"], "Bob B.");
        let c = t.query(&json!({"q": "contacts", "filter": "bob"})).unwrap();
        assert_eq!(c.as_array().unwrap().len(), 1);
        // A contact known only by its username is listed under it, in the same order as the other names.
        t.upsert_contact(ME, "", "", "", "self").unwrap();
        t.upsert_contact("33333333-3333-3333-3333-333333333333", "", "", "", "anna.1").unwrap();
        t.upsert_contact("44444444-4444-4444-4444-444444444444", "", "", "", "").unwrap();
        let c = t.query(&json!({"q": "contacts"})).unwrap();
        let names: Vec<&str> = c.as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["anna.1", "Bob B."]);

        assert!(!t.set_identity(BOB, &[1, 2, 3]).unwrap());
        t.set_verified(BOB, true).unwrap();
        assert!(!t.set_identity(BOB, &[1, 2, 3]).unwrap());
        assert!(t.set_identity(BOB, &[4, 5, 6]).unwrap());
        let v: bool = t
            .conn()
            .query_row("SELECT verified FROM contacts WHERE aci = ?1", [BOB], |r| r.get(0))
            .unwrap();
        assert!(!v, "a new identity key resets verification");
    }

    #[test]
    fn thread_object_contract() {
        let (_d, t) = db();
        let th = format!("c:{BOB}");
        t.upsert_contact(BOB, "Bob B.", "", "", "").unwrap();
        incoming(&t, 1000, "hi");
        let v = t.thread_json(&th).unwrap().unwrap();
        for k in [
            "id", "kind", "title", "avatar", "last_ts", "last_snippet", "last_author", "last_author_aci", "unread",
            "muted_until", "archived", "draft", "typing", "blocked", "left", "member_count", "expire_timer", "last_call",
        ] {
            assert!(v.get(k).is_some(), "thread.{k} missing");
        }
        assert_eq!(v["last_author"], "Bob B.");
        assert_eq!(v["last_author_aci"], BOB);
        outgoing(&t, 2000, "yo");
        let v = t.query(&json!({"q": "threads"})).unwrap();
        assert_eq!(v[0]["last_author"], "", "own messages carry no author name");
        assert_eq!(v[0]["last_author_aci"], ME);

        // A system message neither moves the chat nor becomes the snippet: both come from the last message.
        t.insert_message(&NewMessage {
            thread: th.clone(),
            author: BOB.into(),
            ts: 3000,
            status: "received".into(),
            body: "expire_timer:3600".into(),
            kind: "system".into(),
            read: true,
            ..Default::default()
        })
        .unwrap()
        .unwrap();
        let v = t.thread_json(&th).unwrap().unwrap();
        assert_eq!(v["last_ts"], 2000);
        assert_eq!(v["last_snippet"], "yo");
        assert_eq!(v["unread"], 1);
        assert!(v["last_call"].is_null());

        // A call moves the chat up and is its last entry: no snippet, author or ticks, the call object instead.
        let call = t
            .insert_message(&NewMessage {
                thread: th.clone(),
                author: ME.into(),
                outgoing: true,
                ts: 3500,
                status: "sent".into(),
                kind: "call".into(),
                read: true,
                extra: json!({"call": {"call_id": "7", "direction": "outgoing", "video": true, "outcome": "started", "_offer": 1}}),
                ..Default::default()
            })
            .unwrap()
            .unwrap();
        let v = t.thread_json(&th).unwrap().unwrap();
        assert_eq!(v["last_ts"], 3500);
        assert_eq!(v["last_kind"], "call");
        assert_eq!(v["last_snippet"], "");
        assert_eq!(v["last_author_aci"], "");
        assert_eq!(v["last_status"], "", "a call shows no delivery ticks");
        assert_eq!(v["last_call"], json!({"call_id": "7", "direction": "outgoing", "video": true, "outcome": "started"}));
        assert_eq!(v["unread"], 1);
        t.set_call(call, &json!({"call_id": "7", "direction": "outgoing", "video": true, "outcome": "missed"})).unwrap();
        assert_eq!(t.thread_showing(call).unwrap().as_deref(), Some(th.as_str()));
        assert_eq!(t.thread_json(&th).unwrap().unwrap()["last_call"]["outcome"], "missed");

        // The next message takes over again.
        t.insert_message(&NewMessage {
            thread: th.clone(),
            author: BOB.into(),
            ts: 3600,
            status: "received".into(),
            body: "ok".into(),
            ..Default::default()
        })
        .unwrap()
        .unwrap();
        let v = t.thread_json(&th).unwrap().unwrap();
        assert_eq!(v["last_ts"], 3600);
        assert_eq!(v["last_snippet"], "ok");
        assert!(v["last_call"].is_null());

        // A chat with nothing but system messages (a group just joined) takes their time.
        let g = "g:00";
        t.ensure_thread(g, "group", "Group").unwrap();
        t.insert_message(&NewMessage {
            thread: g.into(),
            author: BOB.into(),
            ts: 4000,
            status: "received".into(),
            body: "group_update".into(),
            kind: "system".into(),
            read: true,
            ..Default::default()
        })
        .unwrap()
        .unwrap();
        let v = t.thread_json(g).unwrap().unwrap();
        assert_eq!(v["last_ts"], 4000);
        assert_eq!(v["last_snippet"], "");
    }

    #[test]
    fn deleting_messages_removes_downloaded_files_only() {
        let (dir, t) = db();
        let att_dir = dir.path().join("attachments");
        std::fs::create_dir_all(&att_dir).unwrap();
        let own = dir.path().join("photo.jpg");
        let downloaded = att_dir.join("1_0.jpg");
        let thumb = att_dir.join("1_0.thumb.jpg");
        for f in [&own, &downloaded, &thumb] {
            std::fs::write(f, b"x").unwrap();
        }
        let msg = |ts: i64, outgoing: bool, file: &Path, thumb: &str| NewMessage {
            thread: format!("c:{BOB}"),
            author: if outgoing { ME } else { BOB }.into(),
            outgoing,
            ts,
            status: "received".into(),
            attachments: vec![json!({"index": 0, "file": file.display().to_string(), "thumb": thumb})],
            ..Default::default()
        };
        let a = t.insert_message(&msg(1000, false, &downloaded, &thumb.display().to_string())).unwrap().unwrap();
        let b = t.insert_message(&msg(2000, true, &own, "")).unwrap().unwrap();
        t.delete_local(b).unwrap();
        assert!(own.exists(), "the user's own file stays");
        t.apply_remote_delete(BOB, 1000).unwrap();
        assert!(!downloaded.exists() && !thumb.exists());
        let _ = a;
        // Thread deletion as well.
        std::fs::write(&downloaded, b"x").unwrap();
        t.insert_message(&msg(3000, false, &downloaded, "")).unwrap().unwrap();
        t.delete_thread(&format!("c:{BOB}")).unwrap();
        assert!(!downloaded.exists());
    }

    #[test]
    fn hot_queries_use_indexes() {
        let (_d, t) = db();
        let plan = |sql: &str| -> String {
            let mut stmt = t.conn().prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
            let rows = stmt.query_map([], |r| r.get::<_, String>(3)).unwrap();
            rows.map(|r| r.unwrap()).collect::<Vec<_>>().join("; ")
        };
        let paging = plan(&format!(
            "SELECT {MSG_COLS} FROM messages m WHERE thread = 'x' AND
             (ts, id) < (SELECT ts, id FROM messages WHERE id = 5) ORDER BY ts DESC, id DESC LIMIT 40"
        ));
        assert!(paging.contains("messages_thread_ts"), "{paging}");
        let unread = plan(
            "SELECT COUNT(*) FROM messages
             WHERE thread = 'x' AND outgoing = 0 AND is_read = 0 AND deleted = 0 AND kind = 'text'",
        );
        assert!(unread.contains("messages_unread"), "{unread}");
        let expiring = plan("SELECT thread, id FROM messages WHERE expires_in > 0 AND is_read = 1");
        assert!(expiring.contains("messages_expiring"), "{expiring}");
    }

    #[test]
    fn long_thread_pages_quickly() {
        let (_d, t) = db();
        t.conn().execute_batch("BEGIN").unwrap();
        for i in 1..=20_000i64 {
            incoming(&t, i * 1000, &format!("m{i}"));
        }
        t.conn().execute_batch("COMMIT").unwrap();
        let th = format!("c:{BOB}");
        let start = std::time::Instant::now();
        let mut before: Option<i64> = None;
        let mut pages = 0;
        loop {
            let mut q = json!({"q": "messages", "thread": th, "limit": 40});
            if let Some(b) = before {
                q["before_id"] = json!(b);
            }
            let page = t.query(&q).unwrap();
            let page = page.as_array().unwrap();
            if page.is_empty() {
                break;
            }
            before = page[0]["id"].as_i64();
            pages += 1;
        }
        assert_eq!(pages, 500);
        // Generous bound for unoptimized builds; a full scan per page would take far longer.
        assert!(start.elapsed() < std::time::Duration::from_secs(20), "{:?}", start.elapsed());
        let start = std::time::Instant::now();
        t.mark_read(&th, i64::MAX).unwrap();
        incoming(&t, 99_999_000, "new");
        assert_eq!(t.thread_json(&th).unwrap().unwrap()["unread"], 1);
        assert!(start.elapsed() < std::time::Duration::from_secs(5), "{:?}", start.elapsed());
    }

    #[test]
    fn next_expiry_only_for_read_messages() {
        let (_d, t) = db();
        assert_eq!(t.next_expiry().unwrap(), None);
        let mut m = NewMessage {
            thread: format!("c:{BOB}"),
            author: BOB.into(),
            ts: 1000,
            status: "received".into(),
            body: "x".into(),
            expires_in: 60,
            ..Default::default()
        };
        t.insert_message(&m).unwrap();
        assert_eq!(t.next_expiry().unwrap(), None, "unread messages do not run down");
        m.ts = 2000;
        m.read = true;
        t.insert_message(&m).unwrap();
        assert_eq!(t.next_expiry().unwrap(), Some(62_000));
    }

    #[test]
    fn damaged_database_is_an_error_not_a_panic() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sigmo.db");
        std::fs::write(&path, vec![0x5au8; 64 * 1024]).unwrap();
        assert!(Timeline::open(&path, "k").is_err());
        assert!(Timeline::open(&path, "").is_err());
        assert!(Reader::open(&path, "k").is_err());
        // Truncated after a valid start.
        let (dir2, t) = db();
        incoming(&t, 1000, "a");
        drop(t);
        let p2 = dir2.path().join("sigmo.db");
        let bytes = std::fs::read(&p2).unwrap();
        std::fs::write(&p2, &bytes[..bytes.len().min(100)]).unwrap();
        assert!(Timeline::open(&p2, "test-key").is_err());
    }

    #[test]
    fn unknown_ids_answer_null() {
        let (_d, t) = db();
        assert!(t.query(&json!({"q": "thread", "thread": ""})).unwrap().is_null());
        assert!(t.query(&json!({"q": "thread"})).unwrap().is_null());
        assert!(t.query(&json!({"q": "thread", "thread": "c:nobody"})).unwrap().is_null());
        assert!(t.query(&json!({"q": "message", "id": 4711})).unwrap().is_null());
        assert!(t.query(&json!({"q": "group", "group": "g:00"})).unwrap().is_null());
        assert_eq!(t.query(&json!({"q": "messages", "thread": "c:nobody"})).unwrap(), json!([]));
        assert_eq!(t.query(&json!({"q": "unread_total"})).unwrap(), json!(0));
        assert!(t.query(&json!({"q": "nonsense"})).is_err());
    }

    #[test]
    fn clearing_account_data_keeps_options() {
        let (_d, mut t) = db();
        incoming(&t, 1000, "a");
        t.kv_set("opt.read_receipts", "0").unwrap();
        t.clear_account_data().unwrap();
        assert_eq!(t.self_aci(), "");
        assert_eq!(t.query(&json!({"q": "threads"})).unwrap(), json!([]));
        assert_eq!(t.kv_get("opt.read_receipts").unwrap().as_deref(), Some("0"));
        assert_eq!(t.kv_get("aci").unwrap(), None);
    }

    fn search(t: &Timeline, q: Value) -> Vec<String> {
        let mut q = q;
        q["q"] = json!("search");
        t.query(&q).unwrap().as_array().unwrap().iter().map(|m| m["body"].as_str().unwrap().to_owned()).collect()
    }

    #[test]
    fn search_finds_current_visible_text() {
        let (_d, t) = db();
        let th = format!("c:{BOB}");
        t.ensure_thread("c:other", "contact", "Other").unwrap();
        incoming(&t, 1000, "Großer Ärger im Büro");
        incoming(&t, 2000, "kein ärger heute");
        outgoing(&t, 3000, "ÄRGERLICH!");
        let gone = incoming(&t, 4000, "ärger, gelöscht");
        t.apply_remote_delete(BOB, 4000).unwrap();
        let _ = gone;
        t.insert_message(&NewMessage {
            thread: th.clone(),
            author: BOB.into(),
            ts: 5000,
            status: "received".into(),
            body: "expire_timer:3600".into(),
            kind: "system".into(),
            ..Default::default()
        })
        .unwrap();
        t.insert_message(&NewMessage {
            thread: "c:other".into(),
            author: BOB.into(),
            ts: 6000,
            status: "received".into(),
            body: "Ärger anderswo".into(),
            ..Default::default()
        })
        .unwrap();

        // Unicode case folding, newest first, deleted and system messages left out, all chats without `thread`.
        assert_eq!(
            search(&t, json!({"text": "ärger"})),
            vec!["Ärger anderswo", "ÄRGERLICH!", "kein ärger heute", "Großer Ärger im Büro"]
        );
        assert_eq!(search(&t, json!({"text": "ÄRG", "thread": th})).len(), 3);
        assert_eq!(search(&t, json!({"text": "BÜRO"})), vec!["Großer Ärger im Büro"]);
        assert_eq!(search(&t, json!({"text": "  im büro  "})), vec!["Großer Ärger im Büro"]);
        assert_eq!(search(&t, json!({"text": "ärger", "limit": 2})).len(), 2);
        assert!(search(&t, json!({"text": "expire_timer"})).is_empty());
        assert!(search(&t, json!({"text": "gelöscht"})).is_empty());
        assert!(search(&t, json!({"text": ""})).is_empty());
        assert!(search(&t, json!({"text": "say \"hi\""})).is_empty(), "quotes are no syntax error");
        // Short queries scan instead of using the index, with the same rules.
        assert_eq!(search(&t, json!({"text": "Ü", "thread": th})), vec!["Großer Ärger im Büro"]);
        assert_eq!(search(&t, json!({"text": "!"})), vec!["ÄRGERLICH!"]);

        // Edits: the current text counts.
        t.apply_edit(BOB, 2000, "doch Freude", &[], 2500).unwrap();
        assert!(search(&t, json!({"text": "kein"})).is_empty());
        assert_eq!(search(&t, json!({"text": "freude"})), vec!["doch Freude"]);
        // Captions and file names of attachments.
        let id = incoming(&t, 7000, "");
        t.set_attachments(id, &[json!({"index": 0, "name": "Urlaub.JPG", "caption": "Strand"})]).unwrap();
        assert_eq!(t.query(&json!({"q": "search", "text": "urlaub"})).unwrap()[0]["id"], id);
        assert_eq!(t.query(&json!({"q": "search", "text": "st"})).unwrap()[0]["id"], id);
        // Deleting and expiring take messages out of the index.
        t.delete_local(id).unwrap();
        assert!(search(&t, json!({"text": "urlaub"})).is_empty());
    }

    #[test]
    fn search_index_is_built_for_existing_databases() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sigmo.db");
        {
            // A database from before the index and the timer version.
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(SCHEMA.replace("    expire_version INTEGER NOT NULL DEFAULT 1,\n", "").as_str()).unwrap();
            conn.execute_batch(
                "INSERT INTO threads (id, kind, expire_timer) VALUES ('c:x', 'contact', 60);
                 INSERT INTO messages (thread, author, outgoing, ts, status, body) VALUES ('c:x', 'x', 0, 1, 'received', 'Hallo Welt');
                 PRAGMA user_version = 1;",
            )
            .unwrap();
        }
        let t = Timeline::open(&path, "").unwrap();
        assert_eq!(search(&t, json!({"text": "WELT"})), vec!["Hallo Welt"]);
        assert_eq!(t.expire_timer("c:x").unwrap(), (60, 1));
        drop(t);
        // Opening again does not index twice.
        let t = Timeline::open(&path, "").unwrap();
        assert_eq!(search(&t, json!({"text": "welt"})).len(), 1);
        let r = Reader::open(&path, "").unwrap();
        assert_eq!(r.query(&json!({"q": "search", "text": "hallo"})).unwrap().as_array().unwrap().len(), 1);
    }

    #[test]
    fn search_in_long_timelines() {
        let (_d, t) = db();
        t.conn().execute_batch("BEGIN").unwrap();
        for i in 1..=20_000i64 {
            let body = if i % 1000 == 0 { format!("Treffer Nummer {i}") } else { format!("Nachricht {i} ohne Fund") };
            // Read, so the inserts do not recount a growing unread list.
            t.insert_message(&NewMessage {
                thread: format!("c:{BOB}"),
                author: BOB.into(),
                ts: i * 1000,
                status: "received".into(),
                body,
                read: true,
                ..Default::default()
            })
            .unwrap();
        }
        t.conn().execute_batch("COMMIT").unwrap();
        let start = std::time::Instant::now();
        let hits = search(&t, json!({"text": "treffer", "thread": format!("c:{BOB}")}));
        assert_eq!(hits.len(), 20);
        assert_eq!(hits[0], "Treffer Nummer 20000");
        let none = search(&t, json!({"text": "gibt es nicht"}));
        assert!(none.is_empty());
        // Generous bound for unoptimized builds; the index answers without reading every message.
        assert!(start.elapsed() < std::time::Duration::from_secs(5), "{:?}", start.elapsed());
    }

    #[test]
    fn expire_timer_versions() {
        let (_d, t) = db();
        let th = format!("c:{BOB}");
        assert_eq!(t.thread_json(&th).unwrap().unwrap()["expire_timer"], 0);
        assert_eq!(t.expire_timer(&th).unwrap(), (0, 1));
        // Our own change counts the version up.
        assert_eq!(t.change_expire_timer(&th, 3600).unwrap(), 2);
        assert_eq!(t.thread_json(&th).unwrap().unwrap()["expire_timer"], 3600);
        // Older versions are stale; the same or a newer one wins.
        assert_eq!(t.apply_expire_timer(&th, 60, 1, true).unwrap(), (false, false));
        assert_eq!(t.apply_expire_timer(&th, 3600, 2, false).unwrap(), (true, false));
        assert_eq!(t.apply_expire_timer(&th, 60, 3, false).unwrap(), (true, true));
        assert_eq!(t.expire_timer(&th).unwrap(), (60, 3));
        // Without a version only an explicit update counts, and it keeps the known version.
        assert_eq!(t.apply_expire_timer(&th, 0, 0, false).unwrap(), (false, false));
        assert_eq!(t.apply_expire_timer(&th, 0, 0, true).unwrap(), (true, true));
        assert_eq!(t.expire_timer(&th).unwrap(), (0, 3));
    }

    #[test]
    fn quotes_and_attachments_in_json() {
        let (_d, t) = db();
        incoming(&t, 1000, "original");
        let id = t
            .insert_message(&NewMessage {
                thread: format!("c:{BOB}"),
                author: ME.into(),
                outgoing: true,
                ts: 2000,
                status: "pending".into(),
                body: "reply".into(),
                quote: Some((BOB.into(), 1000, "original".into())),
                attachments: vec![json!({"index": 0, "mime": "image/png", "_pointer": "abc", "state": "remote"})],
                ..Default::default()
            })
            .unwrap()
            .unwrap();
        let m = t.message_json(id).unwrap().unwrap();
        assert_eq!(m["quote"]["ts"], 1000);
        assert_eq!(m["quote"]["author"], BOB);
        assert!(m["attachments"][0].get("_pointer").is_none());
        assert_eq!(t.attachments_raw(id).unwrap()[0]["_pointer"], "abc");
    }
}
