//! Public write API (port of op_api_w.c and op_test.c): each method is one atomic, journalled transaction (begin, operate, commit;
//! on an error the transaction is dropped and the file is unchanged).

use crate::error::{bail, Result};
use crate::ndb::Pst;
use crate::ops::Ops;
use crate::types::{DeleteResult, FolderDeleteResult, ImportMessage, PurgeStats};

/// The GUI rule: special folders are refused up front, with their name in the message.
fn guard(o: &Ops, nid: u32) -> Result<()> {
    if o.fo_is_protected(nid)? {
        bail!(Refused, "folder 0x{nid:x} is a special folder and cannot be changed");
    }
    Ok(())
}

fn dest_folder(o: &Ops, dest: u32) -> Result<()> {
    if dest & 0x1F != 2 || o.w.node(dest).is_err() {
        bail!(Arg, "destination 0x{dest:x} is not a folder");
    }
    Ok(())
}

impl Pst {
    fn begin(&self) -> Result<Ops> {
        if !self.writable {
            bail!(State, "the file was opened read-only (use OPST_OPEN_WRITE)");
        }
        self.ops_begin()
    }

    /// Runs `f` in one transaction and commits it.
    fn txn<T>(&mut self, f: impl FnOnce(&mut Ops) -> Result<T>) -> Result<T> {
        let mut o = self.begin()?;
        let v = f(&mut o)?;
        self.ops_commit(o)?;
        Ok(v)
    }

    /// True for the special folders of the store (root, Top of data file, Inbox, Deleted Items, ...).
    pub fn folder_is_protected(&self, nid: u32) -> Result<bool> {
        let o = if self.writable { self.ops_begin()? } else { self.ops_begin_ro()? };
        o.fo_is_protected(nid)
    }

    pub fn folder_create(&mut self, parent: u32, name: &str, container_class: Option<&str>) -> Result<u32> {
        self.txn(|o| o.fo_create(parent, name, container_class.unwrap_or("IPF.Note")))
    }

    pub fn folder_rename(&mut self, nid: u32, name: &str) -> Result<()> {
        self.txn(|o| {
            guard(o, nid)?;
            o.fo_rename(nid, name)
        })
    }

    /// Renames a folder even if it is a special folder (Inbox, Deleted Items, Drafts, ...), for a program
    /// that owns the store's layout such as a mail mirror. The store root and the IPM subtree stay refused.
    pub fn folder_rename_special(&mut self, nid: u32, name: &str) -> Result<()> {
        if nid == self.ipm_root() {
            bail!(Refused, "folder 0x{nid:x} is a store root and cannot be renamed");
        }
        self.txn(|o| o.fo_rename_special(nid, name))
    }

    pub fn folder_move(&mut self, nid: u32, dest_parent: u32) -> Result<()> {
        self.txn(|o| {
            guard(o, nid)?;
            o.fo_move(nid, dest_parent).map(|_| ())
        })
    }

    /// Outlook semantics: the first delete moves the folder to Deleted Items; a folder already inside it is removed for good.
    pub fn folder_delete(&mut self, nid: u32) -> Result<FolderDeleteResult> {
        self.txn(|o| {
            guard(o, nid)?;
            let (permanent, stats) = o.fo_delete(nid)?;
            Ok(FolderDeleteResult { permanent, stats })
        })
    }

    /// Removes the folder for good, wherever it is.
    pub fn folder_purge(&mut self, nid: u32) -> Result<PurgeStats> {
        self.txn(|o| {
            guard(o, nid)?;
            o.fo_purge(nid)
        })
    }

    pub fn move_messages(&mut self, nids: &[u32], dest_folder: u32) -> Result<()> {
        self.txn(|o| {
            dest_folder_check(o, dest_folder)?;
            o.move_msgs(nids, dest_folder).map(|_| ())
        })
    }

    /// Copies within this file; returns the new NIDs.
    pub fn copy_messages(&mut self, nids: &[u32], dest_folder: u32) -> Result<Vec<u32>> {
        self.txn(|o| {
            dest_folder_check(o, dest_folder)?;
            o.copy_msgs(nids, dest_folder, false, true, false)
        })
    }

    /// Outlook semantics: messages go to Deleted Items; those already there are removed for good.
    pub fn delete_messages(&mut self, nids: &[u32]) -> Result<DeleteResult> {
        self.txn(|o| {
            let (moved, purged) = o.delete_msgs(nids)?;
            Ok(DeleteResult { moved, purged })
        })
    }

    pub fn purge_messages(&mut self, nids: &[u32]) -> Result<()> {
        self.txn(|o| o.purge_msgs(nids))
    }

    /// read: None unchanged, else read / unread. flag: None unchanged, else PidTagFlagStatus (0 none, 1 complete, 2 flagged).
    pub fn set_message_state(&mut self, nids: &[u32], read: Option<bool>, flag: Option<i32>) -> Result<()> {
        let r = read.map_or(-1, |b| b as i32);
        let f = flag.unwrap_or(-1);
        self.txn(|o| o.set_msg_state(nids, r, f))
    }

    /// Files the messages into `folder` in ONE transaction; returns their NIDs.
    pub fn import_messages(&mut self, folder: u32, msgs: &[ImportMessage<'_>]) -> Result<Vec<u32>> {
        self.txn(|o| o.import_msgs(folder, msgs))
    }

    pub fn import_message(&mut self, folder: u32, msg: &ImportMessage<'_>) -> Result<u32> {
        let v = self.import_messages(folder, std::slice::from_ref(msg))?;
        Ok(v[0])
    }

    // ---- test hooks (op_test.c) -----------------------------------------------------------------------------------------------------

    fn walk_tables(&self, folder: u32, out: &mut Vec<u32>, depth: u32) {
        let base = folder & !0x1F;
        for t in [0x0D, 0x0E, 0x0F] {
            if self.nbt_find(base | t).is_some() {
                out.push(base | t);
            }
        }
        if depth > 64 {
            return;
        }
        let Ok(kids) = self.folder_children(folder) else { return };
        for k in kids {
            self.walk_tables(k.nid, out, depth + 1);
        }
    }

    /// Loads and stores every folder table in one transaction (like pstedit.py rebuild all); returns the number of tables.
    #[doc(hidden)]
    pub fn test_rebuild(&mut self) -> Result<usize> {
        let mut l = Vec::new();
        self.walk_tables(0x122, &mut l, 0);
        let mut w = self.txn_begin()?;
        for &n in &l {
            let mut tc = w.load_tc(n)?;
            w.store_tc(n, &mut tc)?;
        }
        self.txn_commit(w)?;
        Ok(l.len())
    }

    /// Structural validation of the current file (needs a writable handle): one line per problem.
    #[doc(hidden)]
    pub fn test_validate(&self) -> Result<Vec<String>> {
        let mut w = self.txn_begin()?;
        w.validate()
    }
}

fn dest_folder_check(o: &Ops, dest: u32) -> Result<()> {
    dest_folder(o, dest)
}
