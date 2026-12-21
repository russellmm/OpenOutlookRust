use std::path::{Path, PathBuf};

use oo_domain::{FlagStatus, FolderRole, ensure_private_dir};
use crate::lock::PstLock;
use openpst_rs::{
    CheckReport, ImportAttachment, ImportMessage, ImportRecipient, Pst,
};

use crate::error::{MirrorError, Result};
use crate::sync_db::{MappedFolder, MappedMessage, PendingOp, PendingOpPayload, SyncDb, now_unix};

/// Default rolling offline sync window in months (matching OpenOutlook's 12-month window).
pub const DEFAULT_SYNC_WINDOW_MONTHS: u16 = 12;

/// Per-attachment byte cap for local PST mirror imports: the PST format's own limit for one value (4 GiB). The mirror is a
/// copy of the mailbox, so attachments of every real size are kept.
pub const MAX_MIRROR_ATTACHMENT_BYTES: usize = u32::MAX as usize;

/// Seconds between Windows FILETIME epoch (1601-01-01) and Unix epoch (1970-01-01).
const WINDOWS_TO_UNIX_EPOCH_SECS: i64 = 11_644_473_600;
const FILETIME_TICKS_PER_SEC: i64 = 10_000_000;

/// Average seconds per month (`365.25 / 12 * 86400 = 2_629_800`).
const SECS_PER_MONTH: i64 = 2_629_800;

pub fn unix_to_filetime(unix_secs: i64) -> i64 {
    if unix_secs <= 0 {
        return 0;
    }
    unix_secs
        .saturating_add(WINDOWS_TO_UNIX_EPOCH_SECS)
        .saturating_mul(FILETIME_TICKS_PER_SEC)
}

/// ID of a message's copy in one label folder (Gmail): `base_id|folder_remote_id`.
pub fn label_copy_id(base_id: &str, folder_remote_id: &str) -> String {
    format!("{base_id}|{folder_remote_id}")
}

/// The provider's message ID of a stored remote ID (strips a label-copy suffix).
pub fn base_remote_id(remote_id: &str) -> &str {
    remote_id.split_once('|').map_or(remote_id, |(b, _)| b)
}

/// Result of [`AccountMirror::set_label_copies`].
#[derive(Debug)]
pub enum CopiesOutcome {
    Done(CopyStats),
    /// No local copy to duplicate: call again with the full message.
    NeedsContent,
}

#[derive(Debug, Default)]
pub struct CopyStats {
    /// Copies added: (folder remote id, PST nid).
    pub added_nids: Vec<(String, u32)>,
    pub removed: usize,
    pub state_changed: usize,
}

pub fn sync_window_cutoff_unix(now_unix: i64, sync_months: u16) -> i64 {
    if sync_months == 0 {
        return 0;
    }
    now_unix.saturating_sub((sync_months as i64).saturating_mul(SECS_PER_MONTH))
}

/// Sanitizes an account email address into a safe filename stem (`<address>.pst` / `<address>.sync`).
pub fn sanitize_mirror_stem(email: &str) -> Result<String> {
    let trimmed = email.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return Err(MirrorError::InvalidArgument("email address is empty".into()));
    }
    let stem: String = trimmed
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '@' | '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    // Prevent path traversal stems like ".." or leading dots
    let stem = stem.trim_matches('.').to_string();
    if stem.is_empty() || stem.contains("..") {
        return Err(MirrorError::InvalidArgument(format!(
            "cannot derive safe mirror filename from '{email}'"
        )));
    }
    Ok(stem)
}

#[derive(Debug, Clone)]
pub struct RemoteMirrorRecipient {
    pub name: String,
    pub email: String,
    /// 1 = To, 2 = Cc, 3 = Bcc
    pub kind: i32,
}

#[derive(Debug, Clone)]
pub struct RemoteMirrorAttachment {
    pub filename: String,
    pub mime: Option<String>,
    pub content_id: Option<String>,
    pub data: Vec<u8>,
    pub hidden: bool,
}

/// Provider-neutral message payload pulled from Microsoft Graph or Gmail into the local PST mirror.
#[derive(Debug, Clone)]
pub struct RemoteMirrorMessage {
    pub remote_id: String,
    pub internet_message_id: Option<String>,
    pub etag: Option<String>,
    pub subject: String,
    pub sender_name: String,
    pub sender_email: String,
    pub body_text: Option<String>,
    pub body_html: Option<String>,
    pub transport_headers: Option<String>,
    pub sent_unix: i64,
    pub received_unix: i64,
    pub importance: i32,
    pub is_read: bool,
    pub flag_status: FlagStatus,
    pub size_bytes: i64,
    pub recipients: Vec<RemoteMirrorRecipient>,
    pub attachments: Vec<RemoteMirrorAttachment>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullStats {
    pub imported: usize,
    /// PST NIDs of newly imported messages that arrived unread (`!is_read`).
    pub imported_unread_nids: Vec<u32>,
    pub updated_existing: usize,
    pub moved_existing: usize,
    pub skipped_tombstoned: usize,
    pub skipped_outside_window: usize,
    pub attachments_skipped_oversize: usize,
}

/// Manages a single account's local-first offline mirror (`<address>.pst` + `<address>.sync`)
/// protected by an exclusive `.lck` file lock.
pub struct AccountMirror {
    // Field drop order matters: `pst` closes first, then `db`, then `_lock` removes `<file>.lck`.
    pst: Pst,
    db: SyncDb,
    pst_path: PathBuf,
    sync_path: PathBuf,
    account_id: String,
    email: String,
    sync_months: u16,
    _lock: PstLock,
}

impl AccountMirror {
    /// Opens an existing `<address>.pst` + `<address>.sync` mirror or creates a fresh
    /// SCANPST-clean Unicode PST with standard mail folders.
    pub fn open_or_create(
        mirrors_dir: &Path,
        account_id: impl Into<String>,
        email: impl Into<String>,
        display_name: &str,
        sync_months: u16,
    ) -> Result<Self> {
        ensure_private_dir(mirrors_dir)?;
        let account_id = account_id.into();
        let email = email.into();
        let stem = sanitize_mirror_stem(&email)?;
        let pst_path = mirrors_dir.join(format!("{stem}.pst"));
        let sync_path = mirrors_dir.join(format!("{stem}.sync"));

        let lock = PstLock::acquire(&pst_path)?;

        let pst = if pst_path.exists() {
            Pst::open(&pst_path, true)?
        } else {
            let mut created =
                Pst::create_ex(&pst_path, display_name, Some("Top of Outlook data file"))?;
            let ipm = created.ipm_root();
            // Only seed Inbox on fresh mirrors; provider sync creates each provider's native folders
            // (so Gmail gets Sent/Drafts/Spam/Trash/user labels without duplicate Outlook folders).
            if created.folder_find(ipm, "Inbox").is_err() {
                let _ = created.folder_create(ipm, "Inbox", Some("IPF.Note"));
            }
            created
        };

        let db = SyncDb::open(&sync_path)?;
        db.set_meta("account_id", &account_id)?;
        db.set_meta("email", &email)?;
        // a window changed while the mirror was closed: the folders' delta rounds were made for the old window
        if db.get_meta("sync_months")?.is_some_and(|m| m != sync_months.to_string()) {
            db.clear_delta_tokens()?;
        }
        db.set_meta("sync_months", &sync_months.to_string())?;

        Ok(Self {
            pst,
            db,
            pst_path,
            sync_path,
            account_id,
            email,
            sync_months,
            _lock: lock,
        })
    }

    pub fn account_id(&self) -> &str {
        &self.account_id
    }

    pub fn email(&self) -> &str {
        &self.email
    }

    pub fn sync_months(&self) -> u16 {
        self.sync_months
    }

    /// Changes the sync window (months; 0 = the whole mailbox). Every folder starts a new delta round on the next sync,
    /// so a longer window downloads the older mail. A shorter window removes the local messages older than it (local
    /// copy only; those with a local change still to be pushed are kept). Returns how many messages were removed.
    pub fn set_sync_months(&mut self, sync_months: u16, now_unix: i64) -> Result<usize> {
        if sync_months == self.sync_months {
            return Ok(0);
        }
        self.db.clear_delta_tokens()?;
        self.db.set_meta("sync_months", &sync_months.to_string())?;
        self.sync_months = sync_months;
        let cutoff = sync_window_cutoff_unix(now_unix, sync_months);
        if cutoff == 0 {
            return Ok(0);
        }
        let old = self.db.list_message_ids_older_than(cutoff)?;
        self.apply_server_removals(&old)
    }

    pub fn pst_path(&self) -> &Path {
        &self.pst_path
    }

    pub fn sync_path(&self) -> &Path {
        &self.sync_path
    }

    pub fn pst(&self) -> &Pst {
        &self.pst
    }

    pub fn pst_mut(&mut self) -> &mut Pst {
        &mut self.pst
    }

    pub fn sync_db(&self) -> &SyncDb {
        &self.db
    }

    pub fn sync_db_mut(&mut self) -> &mut SyncDb {
        &mut self.db
    }

    /// Ensures a remote folder exists in the local PST and is mapped in `<address>.sync`.
    pub fn ensure_folder_mapping(
        &mut self,
        remote_id: &str,
        display_name: &str,
        parent_remote_id: Option<&str>,
        role: FolderRole,
    ) -> Result<u32> {
        if let Some(mut existing) = self.db.get_folder(remote_id)? {
            if existing.display_name != display_name {
                // Rename PST folder cleanly if the display name improved (e.g. Gmail `SENT` -> `Sent`).
                // The mirror owns its PST layout, so special folders (Gmail `INBOX` / `TRASH` bound to
                // Inbox / Deleted Items) are renamed too.
                if self.pst.folder_rename_special(existing.pst_nid, display_name).is_ok() {
                    existing.display_name = display_name.to_string();
                    existing.role = role;
                    self.db.upsert_folder(&existing)?;
                } else if let Some(target) = self.empty_unmapped_namesake(existing.pst_nid, display_name)? {
                    // The name is held by an empty folder no remote folder maps to (e.g. the PST's own
                    // `Drafts` beside an empty Gmail `DRAFT`): map to it and drop the empty duplicate.
                    let old = existing.pst_nid;
                    existing.pst_nid = target;
                    existing.display_name = display_name.to_string();
                    existing.role = role;
                    self.db.upsert_folder(&existing)?;
                    let _ = self.pst.folder_purge(old);
                }
            }
            return Ok(existing.pst_nid);
        }

        let parent_nid = if let Some(pid) = parent_remote_id {
            match self.db.get_folder(pid)? {
                Some(parent) => parent.pst_nid,
                None => self.pst.ipm_root(),
            }
        } else {
            self.pst.ipm_root()
        };

        let pst_nid = if role == FolderRole::DeletedItems && self.pst.deleted_items() != 0 {
            let del_nid = self.pst.deleted_items();
            let _ = self.pst.folder_rename_special(del_nid, display_name);
            del_nid
        } else {
            match self.pst.folder_find(parent_nid, display_name) {
                Ok(nid) => nid,
                Err(_) => self
                    .pst
                    .folder_create(parent_nid, display_name, Some("IPF.Note"))?,
            }
        };

        self.db.upsert_folder(&MappedFolder {
            remote_id: remote_id.to_string(),
            pst_nid,
            display_name: display_name.to_string(),
            parent_remote_id: parent_remote_id.map(str::to_string),
            role,
            delta_token: None,
            last_sync_unix: now_unix(),
        })?;
        Ok(pst_nid)
    }

    /// For a mapped folder that is empty (no PST items, no subfolders, no synced messages): its sibling named
    /// `name` (case-insensitive) when that sibling is empty too and no remote folder maps to it.
    fn empty_unmapped_namesake(&self, nid: u32, name: &str) -> Result<Option<u32>> {
        let Ok(info) = self.pst.folder_info(nid) else { return Ok(None) };
        if info.content_count != 0 || info.has_subfolders {
            return Ok(None);
        }
        let folders = self.db.list_folders()?;
        if let Some(mapped) = folders.iter().find(|f| f.pst_nid == nid) {
            if !self.db.list_message_ids_in_folder(&mapped.remote_id, 0)?.is_empty() {
                return Ok(None);
            }
        }
        let wanted = name.to_lowercase();
        let target = self.pst.folder_children(info.parent)?.into_iter().find(|c| {
            c.nid != nid
                && c.name.to_lowercase() == wanted
                && c.content_count == 0
                && !c.has_subfolders
                && !folders.iter().any(|f| f.pst_nid == c.nid)
        });
        Ok(target.map(|c| c.nid))
    }

    /// Removes empty, non-protected top-level folders that are not mapped to any remote folder
    /// (e.g. cleaning up legacy pre-created Outlook folder names in a Gmail mirror).
    pub fn cleanup_unmapped_empty_folders(&mut self) -> Result<usize> {
        let mapped_nids: std::collections::HashSet<u32> = self
            .db
            .list_folders()?
            .into_iter()
            .map(|f| f.pst_nid)
            .collect();
        let ipm = self.pst.ipm_root();
        let children = self.pst.folder_children(ipm)?;
        let mut removed = 0usize;
        for f in children {
            if mapped_nids.contains(&f.nid) || f.content_count > 0 || f.has_subfolders {
                continue;
            }
            if self.pst.folder_is_protected(f.nid).unwrap_or(true) {
                continue;
            }
            if self.pst.folder_delete(f.nid).is_ok() {
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// Applies a batch of messages pulled from a remote folder into the local PST and SQLite DB.
    ///
    /// - Skips messages present in `tombstones` (preventing resurrection of locally deleted mail).
    /// - Optionally skips messages older than the rolling `sync_months` cutoff.
    /// - Updates read/flag/folder state for already-mirrored messages.
    /// - Imports all brand-new messages in a single atomic `opst_msgs_import` transaction while
    ///   enforcing [`MAX_MIRROR_ATTACHMENT_BYTES`] (4 GiB per attachment, the PST limit).
    pub fn apply_remote_messages(
        &mut self,
        folder_remote_id: &str,
        incoming: &[RemoteMirrorMessage],
        enforce_sync_window: bool,
    ) -> Result<PullStats> {
        self.apply_remote_messages_inner(folder_remote_id, incoming, enforce_sync_window, true)
    }

    /// `match_by_imid`: also treat a message with the same Internet message ID elsewhere as this one (moved). Label
    /// copies (Gmail) are separate messages that share it, so they turn it off.
    fn apply_remote_messages_inner(
        &mut self,
        folder_remote_id: &str,
        incoming: &[RemoteMirrorMessage],
        enforce_sync_window: bool,
        match_by_imid: bool,
    ) -> Result<PullStats> {
        let folder = self.db.get_folder(folder_remote_id)?.ok_or_else(|| {
            MirrorError::FolderNotMapped {
                remote_id: folder_remote_id.to_string(),
            }
        })?;

        let now = now_unix();
        let cutoff = if enforce_sync_window {
            sync_window_cutoff_unix(now, self.sync_months)
        } else {
            0
        };

        let mut stats = PullStats::default();
        let mut to_import: Vec<&RemoteMirrorMessage> = Vec::new();
        let mut filtered_attachments: Vec<Vec<ImportAttachment<'_>>> = Vec::new();
        let mut import_recipients: Vec<Vec<ImportRecipient<'_>>> = Vec::new();

        for msg in incoming {
            if self.db.is_tombstoned(&msg.remote_id)? {
                stats.skipped_tombstoned += 1;
                continue;
            }
            if enforce_sync_window && cutoff > 0 && msg.received_unix > 0 && msg.received_unix < cutoff {
                stats.skipped_outside_window += 1;
                continue;
            }

            let matched = match self.db.get_message_by_remote_id(&msg.remote_id)? {
                Some(m) => Some((m, false)),
                None if !match_by_imid => None,
                None => match msg
                    .internet_message_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    Some(imid) => self
                        .db
                        .find_movable_by_internet_message_id(imid, folder_remote_id)?
                        .map(|m| (m, true)),
                    None => None,
                },
            };

            if let Some((existing, rebound_by_imid)) = matched {
                if rebound_by_imid && existing.remote_id != msg.remote_id {
                    self.db
                        .update_message_remote_id(&existing.remote_id, &msg.remote_id)?;
                }
                // Move in PST if remote folder changed
                if existing.folder_remote_id != folder_remote_id {
                    self.pst.move_messages(&[existing.pst_nid], folder.pst_nid)?;
                    self.db
                        .update_message_folder_by_nid(existing.pst_nid, folder_remote_id)?;
                    stats.moved_existing += 1;
                }
                // Update read/flag state if changed on server
                let read_diff = if existing.is_read != msg.is_read {
                    Some(msg.is_read)
                } else {
                    None
                };
                let flag_diff = if existing.flag_status != msg.flag_status {
                    Some(msg.flag_status)
                } else {
                    None
                };
                if read_diff.is_some() || flag_diff.is_some() {
                    self.pst.set_message_state(
                        &[existing.pst_nid],
                        read_diff,
                        flag_diff.map(FlagStatus::to_mapi),
                    )?;
                    self.db
                        .update_message_state_by_nid(existing.pst_nid, read_diff, flag_diff)?;
                    stats.updated_existing += 1;
                }
                continue;
            }

            let recips: Vec<ImportRecipient<'_>> = msg
                .recipients
                .iter()
                .map(|r| ImportRecipient {
                    name: r.name.as_str(),
                    email: r.email.as_str(),
                    kind: r.kind,
                })
                .collect();

            let mut atts = Vec::with_capacity(msg.attachments.len());
            for a in &msg.attachments {
                if a.data.len() > MAX_MIRROR_ATTACHMENT_BYTES {
                    stats.attachments_skipped_oversize += 1;
                    continue;
                }
                atts.push(ImportAttachment {
                    filename: a.filename.as_str(),
                    mime: a.mime.as_deref(),
                    content_id: a.content_id.as_deref(),
                    data: a.data.as_slice(),
                    hidden: a.hidden,
                    modified: 0,
                });
            }

            to_import.push(msg);
            import_recipients.push(recips);
            filtered_attachments.push(atts);
        }

        if !to_import.is_empty() {
            let import_msgs: Vec<ImportMessage<'_>> = to_import
                .iter()
                .zip(import_recipients)
                .zip(filtered_attachments)
                .map(|((m, recipients), attachments)| ImportMessage {
                    message_class: Some("IPM.Note"),
                    subject: m.subject.as_str(),
                    sender_name: m.sender_name.as_str(),
                    sender_email: m.sender_email.as_str(),
                    body_text: m.body_text.as_deref(),
                    body_html: m.body_html.as_deref(),
                    transport_headers: m.transport_headers.as_deref(),
                    message_id: m.internet_message_id.as_deref(),
                    sent: unix_to_filetime(m.sent_unix),
                    received: unix_to_filetime(m.received_unix),
                    importance: m.importance,
                    read: m.is_read,
                    recipients,
                    attachments,
                })
                .collect();

            let nids = self.pst.import_messages(folder.pst_nid, &import_msgs)?;

            // Apply initial non-zero flags in PST for newly imported flagged messages
            let mut mapped_rows = Vec::with_capacity(nids.len());
            for (m, nid) in to_import.iter().zip(nids) {
                if m.flag_status != FlagStatus::None {
                    self.pst
                        .set_message_state(&[nid], None, Some(m.flag_status.to_mapi()))?;
                }
                if !m.is_read {
                    stats.imported_unread_nids.push(nid);
                }
                mapped_rows.push(MappedMessage {
                    remote_id: m.remote_id.clone(),
                    pst_nid: nid,
                    folder_remote_id: folder_remote_id.to_string(),
                    internet_message_id: m.internet_message_id.clone(),
                    received_unix: m.received_unix,
                    size_bytes: m.size_bytes,
                    is_read: m.is_read,
                    flag_status: m.flag_status,
                    etag: m.etag.clone(),
                    updated_unix: now,
                });
            }
            self.db.upsert_messages_batch(&mapped_rows)?;
            stats.imported = mapped_rows.len();
        }

        Ok(stats)
    }

    /// Removes messages deleted on the remote server from the local PST and SQLite DB.
    pub fn apply_remote_deletions(&mut self, remote_ids: &[String]) -> Result<usize> {
        let mut nids = Vec::new();
        let mut found_ids = Vec::new();
        for rid in remote_ids {
            if let Some(mapped) = self.db.get_message_by_remote_id(rid)? {
                nids.push(mapped.pst_nid);
                found_ids.push(mapped.remote_id);
            }
        }
        if !nids.is_empty() {
            self.pst.purge_messages(&nids)?;
            for rid in &found_ids {
                self.db.delete_message_by_remote_id(rid)?;
            }
        }
        Ok(found_ids.len())
    }

    /// Removes from the local mirror the messages of `folder_remote_id` (received on or after `since_unix`) that the server
    /// no longer has in that folder: moved or deleted with another client. `server_ids` must be the folder's complete ID
    /// list for the same period. Messages with a local change still waiting to be pushed are kept. Only the local copy
    /// is removed (no server operation is queued); a message moved elsewhere comes back when that folder syncs.
    pub fn reconcile_folder(
        &mut self,
        folder_remote_id: &str,
        server_ids: &std::collections::HashSet<String>,
        since_unix: i64,
    ) -> Result<usize> {
        let gone: Vec<String> = self
            .db
            .list_message_ids_in_folder(folder_remote_id, since_unix)?
            .into_iter()
            .filter(|rid| !server_ids.contains(rid))
            .collect();
        self.apply_server_removals(&gone)
    }

    /// Gmail-style labels: makes the local copies of message `base_id` match `folders` (mapped folder remote IDs), one
    /// copy per folder, each stored as `base_id|folder` ([`label_copy_id`]). Missing copies are made from a local copy
    /// when there is one, else from `content` (the full message); without either it returns
    /// [`CopiesOutcome::NeedsContent`] and changes nothing. Copies in other folders are removed (local only), and every
    /// copy gets `is_read` / `flag`. A message with a local change still waiting to be pushed is left alone. Older rows
    /// stored under the bare `base_id` are renamed to the copy form.
    pub fn set_label_copies(
        &mut self,
        base_id: &str,
        folders: &[String],
        is_read: bool,
        flag: FlagStatus,
        content: Option<&RemoteMirrorMessage>,
    ) -> Result<CopiesOutcome> {
        let mut stats = CopyStats::default();
        let mut rows = self.db.list_messages_with_base_id(base_id)?;
        if !rows.is_empty() && self.db.has_pending_op_for_base_id(base_id)? {
            return Ok(CopiesOutcome::Done(stats));
        }
        let mut want: Vec<(String, u32)> = Vec::new(); // (folder remote id, folder pst nid)
        for f in folders {
            if want.iter().any(|w| &w.0 == f) {
                continue;
            }
            if let Some(mf) = self.db.get_folder(f)? {
                want.push((mf.remote_id, mf.pst_nid));
            }
        }

        // one row per folder, each under its copy ID (drop a second copy in the same folder)
        let mut by_folder: Vec<MappedMessage> = Vec::new();
        rows.sort_by(|a, b| a.remote_id.cmp(&b.remote_id));
        for r in rows {
            if by_folder.iter().any(|k| k.folder_remote_id == r.folder_remote_id) {
                self.pst.purge_messages(&[r.pst_nid])?;
                self.db.delete_message_by_remote_id(&r.remote_id)?;
                stats.removed += 1;
                continue;
            }
            let id = label_copy_id(base_id, &r.folder_remote_id);
            let r = if r.remote_id != id {
                self.db.update_message_remote_id(&r.remote_id, &id)?;
                MappedMessage { remote_id: id, ..r }
            } else {
                r
            };
            by_folder.push(r);
        }

        let missing: Vec<(String, u32)> =
            want.iter().filter(|w| !by_folder.iter().any(|k| k.folder_remote_id == w.0)).cloned().collect();
        if !missing.is_empty() && by_folder.is_empty() && content.is_none() {
            return Ok(CopiesOutcome::NeedsContent);
        }
        let now = now_unix();
        for (fid, fnid) in &missing {
            let id = label_copy_id(base_id, fid);
            if let Some(src) = by_folder.first().cloned() {
                let nids = self.pst.copy_messages(&[src.pst_nid], *fnid)?;
                let Some(&nid) = nids.first() else { continue };
                let row = MappedMessage {
                    remote_id: id,
                    pst_nid: nid,
                    folder_remote_id: fid.clone(),
                    updated_unix: now,
                    ..src
                };
                self.db.upsert_messages_batch(std::slice::from_ref(&row))?;
                stats.added_nids.push((fid.clone(), nid));
                by_folder.push(row);
            } else if let Some(msg) = content {
                let mut copy = msg.clone();
                copy.remote_id = id.clone();
                copy.is_read = is_read;
                copy.flag_status = flag;
                self.apply_remote_messages_inner(fid, std::slice::from_ref(&copy), false, false)?;
                if let Some(row) = self.db.get_message_by_remote_id(&id)? {
                    stats.added_nids.push((fid.clone(), row.pst_nid));
                    by_folder.push(row);
                }
            }
        }

        for r in by_folder.iter().filter(|r| !want.iter().any(|w| w.0 == r.folder_remote_id)) {
            self.pst.purge_messages(&[r.pst_nid])?;
            self.db.delete_message_by_remote_id(&r.remote_id)?;
            stats.removed += 1;
        }
        by_folder.retain(|r| want.iter().any(|w| w.0 == r.folder_remote_id));

        for r in &by_folder {
            let read = (r.is_read != is_read).then_some(is_read);
            let fl = (r.flag_status != flag).then_some(flag);
            if read.is_some() || fl.is_some() {
                self.pst.set_message_state(&[r.pst_nid], read, fl.map(FlagStatus::to_mapi))?;
                self.db.update_message_state_by_nid(r.pst_nid, read, fl)?;
                stats.state_changed += 1;
            }
        }
        Ok(CopiesOutcome::Done(stats))
    }

    /// Removes messages the server reports gone from their folder (moved or deleted elsewhere), keeping those with a
    /// local change still waiting to be pushed. Local copy only. Returns how many were removed.
    pub fn apply_server_removals(&mut self, remote_ids: &[String]) -> Result<usize> {
        if remote_ids.is_empty() {
            return Ok(0);
        }
        let pending: std::collections::HashSet<String> = self
            .db
            .list_pending_ops(100_000)?
            .into_iter()
            .filter_map(|op| op.message_remote_id)
            .collect();
        let gone: Vec<String> = remote_ids.iter().filter(|rid| !pending.contains(*rid)).cloned().collect();
        if gone.is_empty() {
            return Ok(0);
        }
        self.apply_remote_deletions(&gone)
    }

    /// Optimistically marks local PST messages read/unread and/or updates flag status,
    /// enqueueing background sync operations for each mapped remote message.
    pub fn local_set_state(
        &mut self,
        pst_nids: &[u32],
        read: Option<bool>,
        flag: Option<FlagStatus>,
    ) -> Result<()> {
        if pst_nids.is_empty() {
            return Ok(());
        }
        self.pst
            .set_message_state(pst_nids, read, flag.map(FlagStatus::to_mapi))?;
        for &nid in pst_nids {
            self.db.update_message_state_by_nid(nid, read, flag)?;
            if let Some(mapped) = self.db.get_message_by_pst_nid(nid)? {
                self.db.enqueue_op(
                    Some(&mapped.remote_id),
                    Some(nid),
                    &PendingOpPayload::SetState { read, flag },
                )?;
            }
        }
        Ok(())
    }

    /// Optimistically moves messages in the local PST and enqueues remote move ops.
    pub fn local_move_messages(
        &mut self,
        pst_nids: &[u32],
        dest_folder_remote_id: &str,
    ) -> Result<()> {
        if pst_nids.is_empty() {
            return Ok(());
        }
        let dest = self.db.get_folder(dest_folder_remote_id)?.ok_or_else(|| {
            MirrorError::FolderNotMapped {
                remote_id: dest_folder_remote_id.to_string(),
            }
        })?;
        self.pst.move_messages(pst_nids, dest.pst_nid)?;
        for &nid in pst_nids {
            self.db
                .update_message_folder_by_nid(nid, dest_folder_remote_id)?;
            if let Some(mapped) = self.db.get_message_by_pst_nid(nid)? {
                self.db.enqueue_op(
                    Some(&mapped.remote_id),
                    Some(nid),
                    &PendingOpPayload::MoveMessage {
                        dest_folder_remote_id: dest_folder_remote_id.to_string(),
                    },
                )?;
            }
        }
        Ok(())
    }

    /// Optimistically deletes (`permanent = false`, moves to Deleted Items) or purges
    /// (`permanent = true`) messages locally, recording tombstones and queueing remote ops.
    pub fn local_delete_messages(&mut self, pst_nids: &[u32], permanent: bool) -> Result<()> {
        if pst_nids.is_empty() {
            return Ok(());
        }
        let mut mapped_entries = Vec::with_capacity(pst_nids.len());
        for &nid in pst_nids {
            mapped_entries.push((nid, self.db.get_message_by_pst_nid(nid)?));
        }

        if permanent {
            self.pst.purge_messages(pst_nids)?;
        } else {
            self.pst.delete_messages(pst_nids)?;
        }

        for (nid, mapped_opt) in mapped_entries {
            if let Some(mapped) = mapped_opt {
                if permanent {
                    self.db.add_tombstone(&mapped.remote_id, "local_purge")?;
                    self.db.delete_message_by_remote_id(&mapped.remote_id)?;
                } else {
                    // Find mapped Deleted Items remote_id if present, else tombstone prevents resurrection
                    self.db.add_tombstone(&mapped.remote_id, "local_delete")?;
                    self.db.delete_message_by_remote_id(&mapped.remote_id)?;
                }
                self.db.enqueue_op(
                    Some(&mapped.remote_id),
                    Some(nid),
                    &PendingOpPayload::DeleteMessage { permanent },
                )?;
            }
        }
        Ok(())
    }

    pub fn pending_ops(&self, limit: usize) -> Result<Vec<PendingOp>> {
        self.db.list_pending_ops(limit)
    }

    pub fn mark_op_done(&self, op_id: i64) -> Result<()> {
        self.db.mark_op_done(op_id)
    }

    pub fn mark_op_failed(&self, op_id: i64, error: &str) -> Result<()> {
        self.db.mark_op_failed(op_id, error)
    }

    pub fn check_pst(&self) -> Result<(CheckReport, String)> {
        Ok(self.pst.check()?)
    }
}
