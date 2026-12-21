pub mod error;
pub mod lock;
pub mod mirror;
pub mod sync_db;

pub use error::{MirrorError, Result};
pub use lock::PstLock;
pub use mirror::{
    AccountMirror, DEFAULT_SYNC_WINDOW_MONTHS, MAX_MIRROR_ATTACHMENT_BYTES, PullStats,
    RemoteMirrorAttachment, RemoteMirrorMessage, RemoteMirrorRecipient, sanitize_mirror_stem,
    sync_window_cutoff_unix, unix_to_filetime, base_remote_id, label_copy_id, CopiesOutcome, CopyStats,
};
pub use sync_db::{GMAIL_HISTORY_META, 
    MappedFolder, MappedMessage, PendingOp, PendingOpPayload, SYNC_SCHEMA_VERSION, SyncDb,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    use oo_domain::{FlagStatus, FolderRole};

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(tag: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(1);
            let n = SEQ.fetch_add(1, Ordering::Relaxed);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = std::env::temp_dir().join(format!(
                "openoutlook_mirror_{tag}_{}_{}_{}",
                std::process::id(),
                n,
                nanos
            ));
            let _ = std::fs::remove_dir_all(&dir);
            Self(dir)
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn now_secs() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
    }

    #[test]
    fn sanitize_stem_and_time_helpers() {
        assert_eq!(
            sanitize_mirror_stem("  User+Tag@Hotmail.COM ").unwrap(),
            "user_tag@hotmail.com"
        );
        assert!(sanitize_mirror_stem("   ").is_err());
        assert!(sanitize_mirror_stem("..").is_err());

        // 2026-01-01T00:00:00Z = 1767225600 -> roundtrip through openpst_rs::filetime_to_unix
        let unix = 1_767_225_600i64;
        let ft = unix_to_filetime(unix);
        assert_eq!(openpst_rs::filetime_to_unix(ft), unix);

        let cutoff = sync_window_cutoff_unix(unix, 12);
        assert!(cutoff < unix);
        assert!(unix - cutoff > 360 * 86_400);
    }

    #[test]
    fn full_mirror_pull_optimistic_mutations_tombstones_and_caps() {
        let tmp = TempDirGuard::new("lifecycle");
        let now = now_secs();

        let mut mirror = AccountMirror::open_or_create(
            &tmp.0,
            "acct-ms-1",
            "alice@example.com",
            "Personal Hotmail",
            DEFAULT_SYNC_WINDOW_MONTHS,
        )
        .expect("open_or_create mirror");

        // Second concurrent open on same account must fail due to .lck guard!
        let lock_err = AccountMirror::open_or_create(
            &tmp.0,
            "acct-ms-1",
            "alice@example.com",
            "Personal Hotmail",
            DEFAULT_SYNC_WINDOW_MONTHS,
        )
        .err()
        .expect("second open must fail while locked");
        assert!(matches!(lock_err, MirrorError::Locked { .. }));

        let inbox_nid = mirror
            .ensure_folder_mapping("graph-inbox", "Inbox", None, FolderRole::Inbox)
            .expect("map inbox");
        let archive_nid = mirror
            .ensure_folder_mapping("graph-archive", "Archive", None, FolderRole::Archive)
            .expect("map archive");
        assert_ne!(inbox_nid, archive_nid);

        // Pull 3 messages: 1 recent normal with 1 small + 1 oversized (>25 MB) attachment,
        // 1 recent unread, and 1 older than 12 months (should be skipped when window enforced).
        let msg_recent = RemoteMirrorMessage {
            remote_id: "rm-1".into(),
            internet_message_id: Some("<rm-1@example.com>".into()),
            etag: Some("etag-1".into()),
            subject: "Recent Newsletter".into(),
            sender_name: "News".into(),
            sender_email: "news@example.com".into(),
            body_text: Some("Hello from mirror".into()),
            body_html: Some("<html><body><p>Hello from mirror</p></body></html>".into()),
            transport_headers: None,
            sent_unix: now - 3600,
            received_unix: now - 3600,
            importance: 1,
            is_read: false,
            flag_status: FlagStatus::None,
            size_bytes: 2048,
            recipients: vec![RemoteMirrorRecipient {
                name: "Alice".into(),
                email: "alice@example.com".into(),
                kind: 1,
            }],
            attachments: vec![
                RemoteMirrorAttachment {
                    filename: "small.txt".into(),
                    mime: Some("text/plain".into()),
                    content_id: None,
                    data: b"hello".to_vec(),
                    hidden: false,
                },
                RemoteMirrorAttachment {
                    filename: "huge.bin".into(),
                    mime: Some("application/octet-stream".into()),
                    content_id: None,
                    data: vec![0u8; 30 * 1024 * 1024], // over the old 25 MB cap: a mirror keeps it
                    hidden: false,
                },
            ],
        };
        let msg_second = RemoteMirrorMessage {
            remote_id: "rm-2".into(),
            internet_message_id: Some("<rm-2@example.com>".into()),
            etag: Some("etag-2".into()),
            subject: "To Be Deleted".into(),
            sender_name: "Spam".into(),
            sender_email: "spam@example.com".into(),
            body_text: Some("Delete me".into()),
            body_html: None,
            transport_headers: None,
            sent_unix: now - 1800,
            received_unix: now - 1800,
            importance: 1,
            is_read: false,
            flag_status: FlagStatus::Flagged,
            size_bytes: 512,
            recipients: Vec::new(),
            attachments: Vec::new(),
        };
        let msg_old = RemoteMirrorMessage {
            remote_id: "rm-old".into(),
            internet_message_id: None,
            etag: None,
            subject: "Ancient Mail".into(),
            sender_name: "Old".into(),
            sender_email: "old@example.com".into(),
            body_text: Some("2 years ago".into()),
            body_html: None,
            transport_headers: None,
            sent_unix: now - 700 * 86_400,
            received_unix: now - 700 * 86_400,
            importance: 1,
            is_read: true,
            flag_status: FlagStatus::None,
            size_bytes: 256,
            recipients: Vec::new(),
            attachments: Vec::new(),
        };

        let pull1 = mirror
            .apply_remote_messages("graph-inbox", &[msg_recent.clone(), msg_second.clone(), msg_old], true)
            .expect("pull1");
        assert_eq!(pull1.imported, 2);
        assert_eq!(pull1.imported_unread_nids.len(), 2);
        assert_eq!(pull1.skipped_outside_window, 1);
        assert_eq!(pull1.attachments_skipped_oversize, 0);
        assert_eq!(mirror.sync_db().message_count().unwrap(), 2);

        // Both attachments are kept, including the one over the old 25 MB cap
        let mapped1 = mirror
            .sync_db()
            .get_message_by_remote_id("rm-1")
            .unwrap()
            .expect("rm-1 mapped");
        {
            let m = mirror.pst().open_message(mapped1.pst_nid).unwrap();
            let atts = m.attachments().unwrap();
            assert_eq!(atts.len(), 2);
            assert_eq!(atts[0].filename, "small.txt");
            assert_eq!(atts[1].filename, "huge.bin");
            assert_eq!(m.attachment_data(1).unwrap().len(), 30 * 1024 * 1024);
        }

        // Optimistic local mark-read + move rm-1 -> Archive, and delete rm-2
        let mapped2 = mirror
            .sync_db()
            .get_message_by_remote_id("rm-2")
            .unwrap()
            .expect("rm-2 mapped");
        mirror
            .local_set_state(&[mapped1.pst_nid], Some(true), Some(FlagStatus::Flagged))
            .expect("local_set_state");
        mirror
            .local_move_messages(&[mapped1.pst_nid], "graph-archive")
            .expect("local_move_messages");
        mirror
            .local_delete_messages(&[mapped2.pst_nid], true)
            .expect("local_delete_messages");

        // Outbox must contain 3 ops in order: SetState, MoveMessage, DeleteMessage
        let ops = mirror.pending_ops(10).expect("pending_ops");
        assert_eq!(ops.len(), 3);
        assert_eq!(ops[0].op_kind, "set_state");
        assert_eq!(ops[1].op_kind, "move_message");
        assert_eq!(ops[2].op_kind, "delete_message");

        // Simulate retry failure then success on op 0
        mirror.mark_op_failed(ops[0].id, "HTTP 429").unwrap();
        let after_fail = mirror.pending_ops(1).unwrap();
        assert_eq!(after_fail[0].attempts, 1);
        assert_eq!(after_fail[0].last_error.as_deref(), Some("HTTP 429"));
        for op in &ops {
            mirror.mark_op_done(op.id).unwrap();
        }
        assert!(mirror.pending_ops(10).unwrap().is_empty());

        // Re-pulling rm-2 must NOT resurrect it because it's tombstoned!
        let pull2 = mirror
            .apply_remote_messages("graph-inbox", &[msg_second], true)
            .expect("pull2");
        assert_eq!(pull2.imported, 0);
        assert_eq!(pull2.skipped_tombstoned, 1);

        // Server-side update on rm-1 (mark unread again) updates existing PST row cleanly
        let mut msg1_server_unread = msg_recent;
        msg1_server_unread.is_read = false;
        let pull3 = mirror
            .apply_remote_messages("graph-archive", &[msg1_server_unread], true)
            .expect("pull3");
        assert_eq!(pull3.imported, 0);
        assert_eq!(pull3.updated_existing, 1);

        // SCANPST-equivalent integrity check on the mirrored PST must have 0 problems!
        let (rep, txt) = mirror.check_pst().expect("check_pst");
        assert_eq!(rep.problems, 0, "mirror PST check problems:\n{txt}");

        // Drop releases .lck, allowing a clean reopen
        drop(mirror);
        let reopened = AccountMirror::open_or_create(
            &tmp.0,
            "acct-ms-1",
            "alice@example.com",
            "Personal Hotmail",
            DEFAULT_SYNC_WINDOW_MONTHS,
        )
        .expect("reopen mirror");
        assert_eq!(reopened.sync_db().message_count().unwrap(), 1);
    }

    #[test]
    fn changing_the_window_restarts_delta_and_trims_older_mail() {
        let tmp = TempDirGuard::new("window");
        let now = now_secs();
        let msg = |id: &str, received: i64| RemoteMirrorMessage {
            remote_id: id.into(),
            internet_message_id: Some(format!("<{id}@example.com>")),
            etag: None,
            subject: id.into(),
            sender_name: "Bob".into(),
            sender_email: "bob@example.com".into(),
            body_text: Some("hello".into()),
            body_html: None,
            transport_headers: None,
            sent_unix: received,
            received_unix: received,
            importance: 1,
            is_read: true,
            flag_status: FlagStatus::None,
            size_bytes: 512,
            recipients: Vec::new(),
            attachments: Vec::new(),
        };
        {
            // whole mailbox: a 3-year-old message is kept
            let mut mirror =
                AccountMirror::open_or_create(&tmp.0, "acct-w", "user@hotmail.com", "Hotmail", 0).unwrap();
            mirror.ensure_folder_mapping("inbox-id", "Inbox", None, FolderRole::Inbox).unwrap();
            let msgs = vec![msg("recent", now - 3600), msg("three-years", now - 3 * 365 * 86_400)];
            let stats = mirror.apply_remote_messages("inbox-id", &msgs, true).unwrap();
            assert_eq!(stats.imported, 2);
            mirror.sync_db().set_folder_delta_token("inbox-id", Some("delta:https://x")).unwrap();

            // down to 12 months: the old message leaves this computer, delta starts over
            let removed = mirror.set_sync_months(12, now).unwrap();
            assert_eq!(removed, 1);
            assert!(mirror.sync_db().get_message_by_remote_id("three-years").unwrap().is_none());
            assert!(mirror.sync_db().get_message_by_remote_id("recent").unwrap().is_some());
            assert_eq!(mirror.sync_db().get_folder("inbox-id").unwrap().unwrap().delta_token, None);
            assert_eq!(mirror.sync_months(), 12);
            assert_eq!(mirror.set_sync_months(12, now).unwrap(), 0, "same window: nothing to do");
            mirror.sync_db().set_folder_delta_token("inbox-id", Some("delta:https://y")).unwrap();
            let (check, _) = mirror.check_pst().unwrap();
            assert_eq!(check.problems, 0);
        }
        // reopened with another window (changed while closed): delta starts over, nothing removed
        let mirror = AccountMirror::open_or_create(&tmp.0, "acct-w", "user@hotmail.com", "Hotmail", 0).unwrap();
        assert_eq!(mirror.sync_db().get_folder("inbox-id").unwrap().unwrap().delta_token, None);
        assert!(mirror.sync_db().get_message_by_remote_id("recent").unwrap().is_some());
    }

    #[test]
    fn gmail_label_copies_follow_the_labels() {
        let tmp = TempDirGuard::new("labels");
        let now = now_secs();
        let mut mirror =
            AccountMirror::open_or_create(&tmp.0, "acct-g", "user@gmail.com", "Gmail", 12).unwrap();
        mirror.ensure_folder_mapping("INBOX", "Inbox", None, FolderRole::Inbox).unwrap();
        mirror.ensure_folder_mapping("STARRED", "Starred", None, FolderRole::Custom).unwrap();
        mirror.ensure_folder_mapping("Label_1", "Work", None, FolderRole::Custom).unwrap();
        let content = RemoteMirrorMessage {
            remote_id: "g1".into(),
            internet_message_id: Some("<g1@example.com>".into()),
            etag: None,
            subject: "labelled".into(),
            sender_name: "Bob".into(),
            sender_email: "bob@example.com".into(),
            body_text: Some("hello".into()),
            body_html: None,
            transport_headers: None,
            sent_unix: now - 60,
            received_unix: now - 60,
            importance: 1,
            is_read: false,
            flag_status: FlagStatus::None,
            size_bytes: 512,
            recipients: Vec::new(),
            attachments: Vec::new(),
        };
        let f = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let done = |o: CopiesOutcome| match o {
            CopiesOutcome::Done(s) => s,
            CopiesOutcome::NeedsContent => panic!("needs content"),
        };
        // nothing local yet: asks for the content first
        assert!(matches!(
            mirror.set_label_copies("g1", &f(&["INBOX", "Label_1"]), false, FlagStatus::None, None).unwrap(),
            CopiesOutcome::NeedsContent
        ));
        let s = done(
            mirror.set_label_copies("g1", &f(&["INBOX", "Label_1"]), false, FlagStatus::None, Some(&content)).unwrap(),
        );
        assert_eq!(s.added_nids.len(), 2);
        let rows = mirror.sync_db().list_messages_with_base_id("g1").unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().any(|r| r.remote_id == "g1|INBOX"));
        assert!(rows.iter().any(|r| r.remote_id == "g1|Label_1"));

        // starred and read, archived out of the inbox: copies follow, no content needed
        let s = done(
            mirror.set_label_copies("g1", &f(&["STARRED", "Label_1"]), true, FlagStatus::Flagged, None).unwrap(),
        );
        assert_eq!((s.added_nids.len(), s.removed), (1, 1));
        let rows = mirror.sync_db().list_messages_with_base_id("g1").unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| r.is_read && r.flag_status == FlagStatus::Flagged));
        assert!(rows.iter().all(|r| r.folder_remote_id != "INBOX"));

        // a row from before (bare ID) is taken over as its folder's copy
        mirror.apply_remote_messages("INBOX", std::slice::from_ref(&RemoteMirrorMessage { remote_id: "g2".into(), internet_message_id: Some("<g2@example.com>".into()), ..content.clone() }), false).unwrap();
        let s = done(mirror.set_label_copies("g2", &f(&["INBOX"]), false, FlagStatus::None, None).unwrap());
        assert_eq!((s.added_nids.len(), s.removed), (0, 0));
        assert!(mirror.sync_db().get_message_by_remote_id("g2|INBOX").unwrap().is_some());

        // no labels left: every copy goes
        done(mirror.set_label_copies("g1", &[], true, FlagStatus::None, None).unwrap());
        assert!(mirror.sync_db().list_messages_with_base_id("g1").unwrap().is_empty());
        let (check, _) = mirror.check_pst().unwrap();
        assert_eq!(check.problems, 0);
        assert_eq!(base_remote_id("g1|INBOX"), "g1");
        assert_eq!(label_copy_id("g1", "INBOX"), "g1|INBOX");
    }

    #[test]
    fn reconcile_removes_only_messages_gone_from_the_server_folder() {
        let tmp = TempDirGuard::new("reconcile");
        let mut mirror = AccountMirror::open_or_create(
            &tmp.0,
            "acct-ms-3",
            "user@hotmail.com",
            "Hotmail",
            DEFAULT_SYNC_WINDOW_MONTHS,
        )
        .expect("open_or_create");
        mirror
            .ensure_folder_mapping("inbox-id", "Inbox", None, FolderRole::Inbox)
            .unwrap();
        let now = now_secs();
        let msg = |id: &str, received: i64| RemoteMirrorMessage {
            remote_id: id.into(),
            internet_message_id: Some(format!("<{id}@example.com>")),
            etag: None,
            subject: id.into(),
            sender_name: "Bob".into(),
            sender_email: "bob@example.com".into(),
            body_text: Some("hello".into()),
            body_html: None,
            transport_headers: None,
            sent_unix: received,
            received_unix: received,
            importance: 1,
            is_read: true,
            flag_status: FlagStatus::None,
            size_bytes: 512,
            recipients: Vec::new(),
            attachments: Vec::new(),
        };
        let cutoff = sync_window_cutoff_unix(now, DEFAULT_SYNC_WINDOW_MONTHS);
        let msgs = vec![
            msg("still-there", now - 60),
            msg("moved-elsewhere", now - 120),
            msg("pending-change", now - 180),
            msg("old", cutoff - 86_400 * 3),
        ];
        mirror.apply_remote_messages("inbox-id", &msgs, false).unwrap();
        let pending = mirror.sync_db().get_message_by_remote_id("pending-change").unwrap().unwrap();
        mirror.local_set_state(&[pending.pst_nid], Some(false), None).unwrap();

        let server: std::collections::HashSet<String> = ["still-there".to_string()].into_iter().collect();
        let removed = mirror.reconcile_folder("inbox-id", &server, cutoff).unwrap();
        assert_eq!(removed, 1);
        let db = mirror.sync_db();
        assert!(db.get_message_by_remote_id("moved-elsewhere").unwrap().is_none());
        assert!(db.get_message_by_remote_id("still-there").unwrap().is_some());
        assert!(db.get_message_by_remote_id("pending-change").unwrap().is_some(), "unpushed local change is kept");
        assert!(db.get_message_by_remote_id("old").unwrap().is_some(), "outside the window is not compared");
        let (check, _) = mirror.check_pst().unwrap();
        assert_eq!(check.problems, 0);
    }

    #[test]
    fn graph_move_reassigned_remote_id_does_not_duplicate_message() {
        let tmp = TempDirGuard::new("graph_move_dedup");
        let mut mirror = AccountMirror::open_or_create(
            &tmp.0,
            "acct-ms-2",
            "user@hotmail.com",
            "Hotmail",
            DEFAULT_SYNC_WINDOW_MONTHS,
        )
        .expect("open_or_create");
        let _inbox_nid = mirror
            .ensure_folder_mapping("inbox-id", "Inbox", None, FolderRole::Inbox)
            .unwrap();
        let active_nid = mirror
            .ensure_folder_mapping("active-id", "Active_emails", None, FolderRole::Custom)
            .unwrap();

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let orig = RemoteMirrorMessage {
            remote_id: "graph-old-id".into(),
            internet_message_id: Some("<unique-123@gmail.com>".into()),
            etag: None,
            subject: "Re: test msg".into(),
            sender_name: "Bob".into(),
            sender_email: "bob@example.com".into(),
            body_text: Some("hello".into()),
            body_html: None,
            transport_headers: None,
            sent_unix: now - 60,
            received_unix: now - 60,
            importance: 1,
            is_read: true,
            flag_status: FlagStatus::None,
            size_bytes: 512,
            recipients: Vec::new(),
            attachments: Vec::new(),
        };
        mirror
            .apply_remote_messages("inbox-id", std::slice::from_ref(&orig), true)
            .unwrap();
        let mapped = mirror
            .sync_db()
            .get_message_by_remote_id("graph-old-id")
            .unwrap()
            .unwrap();

        // User moves locally to Active_emails
        mirror
            .local_move_messages(&[mapped.pst_nid], "active-id")
            .unwrap();

        // Exchange Online returns the moved message under a brand-new Graph ID during next sync
        let mut moved_from_server = orig;
        moved_from_server.remote_id = "graph-brand-new-id".into();
        let stats = mirror
            .apply_remote_messages("active-id", &[moved_from_server], true)
            .unwrap();

        assert_eq!(stats.imported, 0, "must NOT import a duplicate copy");
        assert_eq!(mirror.pst().messages(active_nid).unwrap().len(), 1);
        assert!(
            mirror
                .sync_db()
                .get_message_by_remote_id("graph-brand-new-id")
                .unwrap()
                .is_some(),
            "remote_id must be rebound to the new Graph ID"
        );
    }

    #[test]
    fn self_sent_email_keeps_both_sent_and_inbox_copies() {
        let tmp = TempDirGuard::new("self_sent");
        let mut mirror = AccountMirror::open_or_create(
            &tmp.0,
            "acct-self",
            "me@hotmail.com",
            "Hotmail",
            DEFAULT_SYNC_WINDOW_MONTHS,
        )
        .unwrap();
        let inbox_nid = mirror
            .ensure_folder_mapping("inbox-id", "Inbox", None, FolderRole::Inbox)
            .unwrap();
        let sent_nid = mirror
            .ensure_folder_mapping("sent-id", "Sent Items", None, FolderRole::SentItems)
            .unwrap();
        let now = now_secs();

        let sent_copy = RemoteMirrorMessage {
            remote_id: "graph-sent-copy".into(),
            internet_message_id: Some("<self-123@hotmail.com>".into()),
            etag: None,
            subject: "Fwd: test".into(),
            sender_name: "Me".into(),
            sender_email: "me@hotmail.com".into(),
            body_text: Some("forwarded body".into()),
            body_html: None,
            transport_headers: None,
            sent_unix: now - 10,
            received_unix: now - 10,
            importance: 1,
            is_read: true,
            flag_status: FlagStatus::None,
            size_bytes: 512,
            recipients: Vec::new(),
            attachments: Vec::new(),
        };
        let mut inbox_copy = sent_copy.clone();
        inbox_copy.remote_id = "graph-inbox-copy".into();
        inbox_copy.is_read = false;

        let s1 = mirror
            .apply_remote_messages("sent-id", &[sent_copy], true)
            .unwrap();
        assert_eq!(s1.imported, 1);

        let s2 = mirror
            .apply_remote_messages("inbox-id", &[inbox_copy], true)
            .unwrap();
        assert_eq!(s2.imported, 1, "Inbox copy must be imported separately from Sent Items copy");
        assert_eq!(s2.moved_existing, 0);
        assert_eq!(mirror.pst().messages(sent_nid).unwrap().len(), 1);
        assert_eq!(mirror.pst().messages(inbox_nid).unwrap().len(), 1);
    }

    #[test]
    fn gmail_special_folders_take_their_display_names() {
        // Older builds mapped Gmail's raw system labels onto the PST's special folders; a later sync must still
        // rename them (the user-facing rename refuses special folders, the mirror's must not).
        let tmp = TempDirGuard::new("gmail-special-names");
        let mut mirror =
            AccountMirror::open_or_create(&tmp.0, "acct-g", "user@gmail.com", "Gmail", 12).unwrap();
        let raw = [
            ("INBOX", "Inbox", FolderRole::Inbox),
            ("TRASH", "Trash", FolderRole::DeletedItems),
            ("DRAFT", "Drafts", FolderRole::Drafts),
        ];
        let mut nids = Vec::new();
        for (id, _, role) in raw {
            nids.push(mirror.ensure_folder_mapping(id, id, None, role).unwrap());
        }
        assert!(
            mirror.pst().folder_is_protected(nids[1]).unwrap(),
            "TRASH must sit on the PST's protected Deleted Items folder"
        );
        for ((id, name, role), nid) in raw.into_iter().zip(&nids) {
            assert_eq!(mirror.ensure_folder_mapping(id, name, None, role).unwrap(), *nid);
            assert_eq!(mirror.sync_db().get_folder(id).unwrap().unwrap().display_name, name);
            assert_eq!(mirror.pst().folder_info(*nid).unwrap().name, name);
        }
    }

    #[test]
    fn gmail_draft_takes_over_an_empty_unmapped_drafts_folder() {
        // A mirror with an empty Gmail `DRAFT` folder beside an empty, unmapped `Drafts`: the rename clashes,
        // so `DRAFT` is mapped onto `Drafts` and the empty duplicate is removed.
        let tmp = TempDirGuard::new("gmail-draft-namesake");
        let mut mirror =
            AccountMirror::open_or_create(&tmp.0, "acct-g", "user@gmail.com", "Gmail", 12).unwrap();
        let ipm = mirror.pst().ipm_root();
        let drafts = match mirror.pst().folder_find(ipm, "Drafts") {
            Ok(nid) => nid,
            Err(_) => mirror.pst_mut().folder_create(ipm, "Drafts", Some("IPF.Note")).unwrap(),
        };
        let old = mirror.ensure_folder_mapping("DRAFT", "DRAFT", None, FolderRole::Drafts).unwrap();
        assert_ne!(old, drafts);

        let nid = mirror.ensure_folder_mapping("DRAFT", "Drafts", None, FolderRole::Drafts).unwrap();
        assert_eq!(nid, drafts);
        let mapped = mirror.sync_db().get_folder("DRAFT").unwrap().unwrap();
        assert_eq!((mapped.pst_nid, mapped.display_name.as_str()), (drafts, "Drafts"));
        let names: Vec<String> = mirror.pst().folder_children(ipm).unwrap().into_iter().map(|c| c.name).collect();
        assert!(!names.iter().any(|n| n == "DRAFT"), "empty DRAFT duplicate must be removed: {names:?}");
        // stable on the next sync
        assert_eq!(mirror.ensure_folder_mapping("DRAFT", "Drafts", None, FolderRole::Drafts).unwrap(), drafts);
    }
}
