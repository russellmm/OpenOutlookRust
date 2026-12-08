use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use oo_domain::{FlagStatus, FolderRole};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::error::Result;

pub const SYNC_SCHEMA_VERSION: u32 = 1;

/// Meta key of the Gmail history ID the mirror is synced to (empty: a full listing pass is needed).
pub const GMAIL_HISTORY_META: &str = "gmail_history_id";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MappedFolder {
    pub remote_id: String,
    pub pst_nid: u32,
    pub display_name: String,
    pub parent_remote_id: Option<String>,
    pub role: FolderRole,
    pub delta_token: Option<String>,
    pub last_sync_unix: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MappedMessage {
    pub remote_id: String,
    pub pst_nid: u32,
    pub folder_remote_id: String,
    pub internet_message_id: Option<String>,
    pub received_unix: i64,
    pub size_bytes: i64,
    pub is_read: bool,
    pub flag_status: FlagStatus,
    pub etag: Option<String>,
    pub updated_unix: i64,
}

/// Optimistic local mutation queued for background push to Microsoft Graph or Gmail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PendingOpPayload {
    SetState {
        read: Option<bool>,
        flag: Option<FlagStatus>,
    },
    MoveMessage {
        dest_folder_remote_id: String,
    },
    DeleteMessage {
        permanent: bool,
    },
    CreateFolder {
        parent_remote_id: Option<String>,
        display_name: String,
    },
    RenameFolder {
        folder_remote_id: String,
        new_name: String,
    },
    DeleteFolder {
        folder_remote_id: String,
    },
}

impl PendingOpPayload {
    pub fn kind_name(&self) -> &'static str {
        match self {
            Self::SetState { .. } => "set_state",
            Self::MoveMessage { .. } => "move_message",
            Self::DeleteMessage { .. } => "delete_message",
            Self::CreateFolder { .. } => "create_folder",
            Self::RenameFolder { .. } => "rename_folder",
            Self::DeleteFolder { .. } => "delete_folder",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingOp {
    pub id: i64,
    pub op_kind: String,
    pub message_remote_id: Option<String>,
    pub pst_nid: Option<u32>,
    pub payload: PendingOpPayload,
    pub created_unix: i64,
    pub attempts: i32,
    pub last_error: Option<String>,
}

/// SQLite-backed `<address>.sync` state store pairing remote Graph/Gmail IDs to local PST NIDs.
pub struct SyncDb {
    conn: Connection,
}

impl SyncDb {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;

        let db = Self { conn };
        db.init_schema()?;
        Ok(db)
    }

    fn init_schema(&self) -> Result<()> {
        self.conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS meta (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS folders (
                remote_id TEXT PRIMARY KEY,
                pst_nid INTEGER NOT NULL UNIQUE,
                display_name TEXT NOT NULL,
                parent_remote_id TEXT,
                role TEXT NOT NULL,
                delta_token TEXT,
                last_sync_unix INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS messages (
                remote_id TEXT PRIMARY KEY,
                pst_nid INTEGER NOT NULL UNIQUE,
                folder_remote_id TEXT NOT NULL,
                internet_message_id TEXT,
                received_unix INTEGER NOT NULL DEFAULT 0,
                size_bytes INTEGER NOT NULL DEFAULT 0,
                is_read INTEGER NOT NULL DEFAULT 0,
                flag_status INTEGER NOT NULL DEFAULT 0,
                etag TEXT,
                updated_unix INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_messages_folder ON messages(folder_remote_id);
            CREATE INDEX IF NOT EXISTS idx_messages_pst_nid ON messages(pst_nid);
            CREATE INDEX IF NOT EXISTS idx_messages_inet_id ON messages(internet_message_id);
            CREATE INDEX IF NOT EXISTS idx_messages_received ON messages(received_unix);

            CREATE TABLE IF NOT EXISTS tombstones (
                remote_id TEXT PRIMARY KEY,
                deleted_unix INTEGER NOT NULL,
                reason TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS pending_ops (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                op_kind TEXT NOT NULL,
                message_remote_id TEXT,
                pst_nid INTEGER,
                payload_json TEXT NOT NULL,
                created_unix INTEGER NOT NULL,
                attempts INTEGER NOT NULL DEFAULT 0,
                last_error TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_pending_ops_created ON pending_ops(created_unix, id);
            "#,
        )?;
        self.set_meta("schema_version", &SYNC_SCHEMA_VERSION.to_string())?;
        Ok(())
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn get_meta(&self, key: &str) -> Result<Option<String>> {
        let val = self
            .conn
            .query_row(
                "SELECT value FROM meta WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()?;
        Ok(val)
    }

    pub fn upsert_folder(&self, folder: &MappedFolder) -> Result<()> {
        let role_str = serde_json::to_string(&folder.role)?;
        self.conn.execute(
            "INSERT INTO folders (remote_id, pst_nid, display_name, parent_remote_id, role, delta_token, last_sync_unix)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(remote_id) DO UPDATE SET
               pst_nid = excluded.pst_nid,
               display_name = excluded.display_name,
               parent_remote_id = excluded.parent_remote_id,
               role = excluded.role,
               delta_token = COALESCE(excluded.delta_token, folders.delta_token),
               last_sync_unix = excluded.last_sync_unix",
            params![
                folder.remote_id,
                folder.pst_nid as i64,
                folder.display_name,
                folder.parent_remote_id,
                role_str,
                folder.delta_token,
                folder.last_sync_unix,
            ],
        )?;
        Ok(())
    }

    pub fn get_folder(&self, remote_id: &str) -> Result<Option<MappedFolder>> {
        let row = self
            .conn
            .query_row(
                "SELECT remote_id, pst_nid, display_name, parent_remote_id, role, delta_token, last_sync_unix
                 FROM folders WHERE remote_id = ?1",
                params![remote_id],
                |r| {
                    let role_json: String = r.get(4)?;
                    let role = serde_json::from_str(&role_json).unwrap_or(FolderRole::Custom);
                    Ok(MappedFolder {
                        remote_id: r.get(0)?,
                        pst_nid: r.get::<_, i64>(1)? as u32,
                        display_name: r.get(2)?,
                        parent_remote_id: r.get(3)?,
                        role,
                        delta_token: r.get(5)?,
                        last_sync_unix: r.get(6)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn list_folders(&self) -> Result<Vec<MappedFolder>> {
        let mut stmt = self.conn.prepare(
            "SELECT remote_id, pst_nid, display_name, parent_remote_id, role, delta_token, last_sync_unix
             FROM folders ORDER BY display_name COLLATE NOCASE",
        )?;
        let iter = stmt.query_map([], |r| {
            let role_json: String = r.get(4)?;
            let role = serde_json::from_str(&role_json).unwrap_or(FolderRole::Custom);
            Ok(MappedFolder {
                remote_id: r.get(0)?,
                pst_nid: r.get::<_, i64>(1)? as u32,
                display_name: r.get(2)?,
                parent_remote_id: r.get(3)?,
                role,
                delta_token: r.get(5)?,
                last_sync_unix: r.get(6)?,
            })
        })?;
        let mut out = Vec::new();
        for item in iter {
            out.push(item?);
        }
        Ok(out)
    }

    /// Forgets the sync state (every folder's delta link and the Gmail history ID), so the next sync starts over.
    pub fn clear_delta_tokens(&self) -> Result<()> {
        self.conn.execute("UPDATE folders SET delta_token = NULL", [])?;
        self.set_meta(GMAIL_HISTORY_META, "")?;
        Ok(())
    }

    /// Every local copy of a message: rows whose remote ID is `base_id` or `base_id|<folder>` (label copies).
    pub fn list_messages_with_base_id(&self, base_id: &str) -> Result<Vec<MappedMessage>> {
        let mut stmt = self.conn.prepare(
            "SELECT remote_id, pst_nid, folder_remote_id, internet_message_id,
                    received_unix, size_bytes, is_read, flag_status, etag, updated_unix
             FROM messages WHERE remote_id = ?1 OR substr(remote_id, 1, length(?1) + 1) = ?1 || '|'",
        )?;
        let rows = stmt.query_map(params![base_id], row_to_mapped_message)?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Remote IDs of the messages received before `cutoff_unix` (unknown received time, 0, left out).
    pub fn list_message_ids_older_than(&self, cutoff_unix: i64) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT remote_id FROM messages WHERE received_unix > 0 AND received_unix < ?1")?;
        let rows = stmt.query_map(params![cutoff_unix], |r| r.get::<_, String>(0))?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn set_folder_delta_token(&self, remote_id: &str, token: Option<&str>) -> Result<()> {
        let now = now_unix();
        self.conn.execute(
            "UPDATE folders SET delta_token = ?2, last_sync_unix = ?3 WHERE remote_id = ?1",
            params![remote_id, token, now],
        )?;
        Ok(())
    }

    pub fn upsert_messages_batch(&mut self, messages: &[MappedMessage]) -> Result<()> {
        if messages.is_empty() {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO messages (
                    remote_id, pst_nid, folder_remote_id, internet_message_id,
                    received_unix, size_bytes, is_read, flag_status, etag, updated_unix
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                 ON CONFLICT(remote_id) DO UPDATE SET
                    pst_nid = excluded.pst_nid,
                    folder_remote_id = excluded.folder_remote_id,
                    internet_message_id = excluded.internet_message_id,
                    received_unix = excluded.received_unix,
                    size_bytes = excluded.size_bytes,
                    is_read = excluded.is_read,
                    flag_status = excluded.flag_status,
                    etag = excluded.etag,
                    updated_unix = excluded.updated_unix",
            )?;
            for m in messages {
                stmt.execute(params![
                    m.remote_id,
                    m.pst_nid as i64,
                    m.folder_remote_id,
                    m.internet_message_id,
                    m.received_unix,
                    m.size_bytes,
                    if m.is_read { 1i64 } else { 0i64 },
                    m.flag_status.to_mapi(),
                    m.etag,
                    m.updated_unix,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Remote IDs of the messages mapped to a folder, received on or after `since_unix` (messages with an unknown
    /// received time, 0, are left out).
    pub fn list_message_ids_in_folder(&self, folder_remote_id: &str, since_unix: i64) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT remote_id FROM messages WHERE folder_remote_id = ?1 AND received_unix > 0 AND received_unix >= ?2",
        )?;
        let rows = stmt.query_map(params![folder_remote_id, since_unix], |r| r.get::<_, String>(0))?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn get_message_by_remote_id(&self, remote_id: &str) -> Result<Option<MappedMessage>> {
        self.conn
            .query_row(
                "SELECT remote_id, pst_nid, folder_remote_id, internet_message_id,
                        received_unix, size_bytes, is_read, flag_status, etag, updated_unix
                 FROM messages WHERE remote_id = ?1",
                params![remote_id],
                row_to_mapped_message,
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn get_message_by_pst_nid(&self, pst_nid: u32) -> Result<Option<MappedMessage>> {
        self.conn
            .query_row(
                "SELECT remote_id, pst_nid, folder_remote_id, internet_message_id,
                        received_unix, size_bytes, is_read, flag_status, etag, updated_unix
                 FROM messages WHERE pst_nid = ?1",
                params![pst_nid as i64],
                row_to_mapped_message,
            )
            .optional()
            .map_err(Into::into)
    }

    /// Looks up all mirrored messages sharing an RFC 5322 `Message-ID` header.
    pub fn get_messages_by_internet_message_id(
        &self,
        internet_message_id: &str,
    ) -> Result<Vec<MappedMessage>> {
        let trimmed = internet_message_id.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare(
            "SELECT remote_id, pst_nid, folder_remote_id, internet_message_id,
                    received_unix, size_bytes, is_read, flag_status, etag, updated_unix
             FROM messages WHERE internet_message_id = ?1",
        )?;
        let rows = stmt.query_map(params![trimmed], row_to_mapped_message)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Looks up a mirrored message by its RFC 5322 `Message-ID` header (used to recognize
    /// Microsoft Graph messages whose opaque `id` changed when moved between folders).
    pub fn get_message_by_internet_message_id(
        &self,
        internet_message_id: &str,
    ) -> Result<Option<MappedMessage>> {
        Ok(self
            .get_messages_by_internet_message_id(internet_message_id)?
            .into_iter()
            .next())
    }

    /// Looks up a mirrored message by `internet_message_id` that can legitimately be the same
    /// moved item for `target_folder_remote_id`. Never cross-matches between `Sent` and non-`Sent`
    /// folders so self-sent emails keep both their Sent Items copy and their received Inbox copy.
    pub fn find_movable_by_internet_message_id(
        &self,
        internet_message_id: &str,
        target_folder_remote_id: &str,
    ) -> Result<Option<MappedMessage>> {
        let candidates = self.get_messages_by_internet_message_id(internet_message_id)?;
        if candidates.is_empty() {
            return Ok(None);
        }
        // Prefer an exact same-folder match first if one already exists.
        if let Some(same) = candidates
            .iter()
            .find(|m| m.folder_remote_id == target_folder_remote_id)
        {
            return Ok(Some(same.clone()));
        }
        let target_is_sent = self
            .get_folder(target_folder_remote_id)?
            .map(|f| f.role == FolderRole::SentItems)
            .unwrap_or(false);
        for cand in candidates {
            let cand_is_sent = self
                .get_folder(&cand.folder_remote_id)?
                .map(|f| f.role == FolderRole::SentItems)
                .unwrap_or(false);
            if cand_is_sent == target_is_sent {
                return Ok(Some(cand));
            }
        }
        Ok(None)
    }

    /// Rebinds a mirrored message's `remote_id` after Microsoft Graph assigns a new ID on move.
    pub fn update_message_remote_id(
        &self,
        old_remote_id: &str,
        new_remote_id: &str,
    ) -> Result<()> {
        if old_remote_id == new_remote_id || new_remote_id.trim().is_empty() {
            return Ok(());
        }
        let now = now_unix();
        // If new_remote_id already exists somehow, drop the stale old row instead of colliding.
        if self.get_message_by_remote_id(new_remote_id)?.is_some() {
            return Ok(());
        }
        self.conn.execute(
            "UPDATE messages SET remote_id = ?2, updated_unix = ?3 WHERE remote_id = ?1",
            params![old_remote_id, new_remote_id, now],
        )?;
        Ok(())
    }

    pub fn update_message_state_by_nid(
        &self,
        pst_nid: u32,
        read: Option<bool>,
        flag: Option<FlagStatus>,
    ) -> Result<()> {
        let now = now_unix();
        if let Some(is_read) = read {
            self.conn.execute(
                "UPDATE messages SET is_read = ?2, updated_unix = ?3 WHERE pst_nid = ?1",
                params![pst_nid as i64, if is_read { 1i64 } else { 0i64 }, now],
            )?;
        }
        if let Some(f) = flag {
            self.conn.execute(
                "UPDATE messages SET flag_status = ?2, updated_unix = ?3 WHERE pst_nid = ?1",
                params![pst_nid as i64, f.to_mapi(), now],
            )?;
        }
        Ok(())
    }

    pub fn update_message_folder_by_nid(
        &self,
        pst_nid: u32,
        dest_folder_remote_id: &str,
    ) -> Result<()> {
        let now = now_unix();
        self.conn.execute(
            "UPDATE messages SET folder_remote_id = ?2, updated_unix = ?3 WHERE pst_nid = ?1",
            params![pst_nid as i64, dest_folder_remote_id, now],
        )?;
        Ok(())
    }

    pub fn delete_message_by_remote_id(&self, remote_id: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM messages WHERE remote_id = ?1",
            params![remote_id],
        )?;
        Ok(())
    }

    pub fn message_count(&self) -> Result<usize> {
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))?;
        Ok(count.max(0) as usize)
    }

    pub fn add_tombstone(&self, remote_id: &str, reason: &str) -> Result<()> {
        let now = now_unix();
        self.conn.execute(
            "INSERT INTO tombstones (remote_id, deleted_unix, reason) VALUES (?1, ?2, ?3)
             ON CONFLICT(remote_id) DO UPDATE SET deleted_unix = excluded.deleted_unix, reason = excluded.reason",
            params![remote_id, now, reason],
        )?;
        Ok(())
    }

    pub fn is_tombstoned(&self, remote_id: &str) -> Result<bool> {
        let exists: Option<i64> = self
            .conn
            .query_row(
                "SELECT 1 FROM tombstones WHERE remote_id = ?1",
                params![remote_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(exists.is_some())
    }

    pub fn prune_tombstones_older_than(&self, cutoff_unix: i64) -> Result<usize> {
        let n = self.conn.execute(
            "DELETE FROM tombstones WHERE deleted_unix < ?1",
            params![cutoff_unix],
        )?;
        Ok(n)
    }

    pub fn enqueue_op(
        &self,
        message_remote_id: Option<&str>,
        pst_nid: Option<u32>,
        payload: &PendingOpPayload,
    ) -> Result<i64> {
        let json = serde_json::to_string(payload)?;
        let now = now_unix();
        self.conn.execute(
            "INSERT INTO pending_ops (op_kind, message_remote_id, pst_nid, payload_json, created_unix)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                payload.kind_name(),
                message_remote_id,
                pst_nid.map(|n| n as i64),
                json,
                now,
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Whether a queued op still refers to message `base_id` or one of its label copies (`base_id|…`).
    pub fn has_pending_op_for_base_id(&self, base_id: &str) -> Result<bool> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM pending_ops WHERE message_remote_id = ?1
               OR substr(message_remote_id, 1, length(?1) + 1) = ?1 || '|'",
            params![base_id],
            |r| r.get(0),
        )?;
        Ok(n > 0)
    }

    pub fn list_pending_ops(&self, limit: usize) -> Result<Vec<PendingOp>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, op_kind, message_remote_id, pst_nid, payload_json, created_unix, attempts, last_error
             FROM pending_ops ORDER BY created_unix ASC, id ASC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |r| {
            let payload_json: String = r.get(4)?;
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<i64>>(3)?,
                payload_json,
                r.get::<_, i64>(5)?,
                r.get::<_, i32>(6)?,
                r.get::<_, Option<String>>(7)?,
            ))
        })?;
        let mut out = Vec::new();
        for item in rows {
            let (id, op_kind, message_remote_id, pst_nid, payload_json, created_unix, attempts, last_error) =
                item?;
            let payload: PendingOpPayload = serde_json::from_str(&payload_json)?;
            out.push(PendingOp {
                id,
                op_kind,
                message_remote_id,
                pst_nid: pst_nid.map(|n| n as u32),
                payload,
                created_unix,
                attempts,
                last_error,
            });
        }
        Ok(out)
    }

    pub fn mark_op_done(&self, op_id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM pending_ops WHERE id = ?1", params![op_id])?;
        Ok(())
    }

    pub fn mark_op_failed(&self, op_id: i64, error: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE pending_ops SET attempts = attempts + 1, last_error = ?2 WHERE id = ?1",
            params![op_id, error],
        )?;
        Ok(())
    }
}

fn row_to_mapped_message(r: &rusqlite::Row<'_>) -> rusqlite::Result<MappedMessage> {
    Ok(MappedMessage {
        remote_id: r.get(0)?,
        pst_nid: r.get::<_, i64>(1)? as u32,
        folder_remote_id: r.get(2)?,
        internet_message_id: r.get(3)?,
        received_unix: r.get(4)?,
        size_bytes: r.get(5)?,
        is_read: r.get::<_, i64>(6)? != 0,
        flag_status: FlagStatus::from_mapi(r.get::<_, i32>(7)?),
        etag: r.get(8)?,
        updated_unix: r.get(9)?,
    })
}

pub(crate) fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}
