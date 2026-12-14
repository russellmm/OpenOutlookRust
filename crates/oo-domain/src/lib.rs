pub mod calendar_view;
pub mod contacts_view;
pub mod display;
pub mod folder_order;
pub mod message_view;
pub mod models;
pub mod paths;
pub mod recipients;
pub mod reminders;
pub mod settings;
pub mod ui_state;

pub use calendar_view::{
    CalendarEventEditorFields, CalendarFormInput, CalendarViewMode, CalendarViewModel,
    NormalizedCalendarEvent, build_calendar_view, build_calendar_view_local, format_date_key,
    format_event_for_editor_local, graph_calendar_color, iso_to_local_date_key, month_start_key,
    normalize_calendar_form, normalize_calendar_form_local, parse_date_key, shift_month_key,
    step_calendar_keys, step_calendar_range, today_date_key_local,
};
pub use contacts_view::{
    ContactSortColumn, ContactSortDir, ContactViewRow, ContactsView, ContactsViewOptions,
    arrange_contacts,
};
pub use display::{
    avatar_color, avatar_initials, format_bytes, format_bytes_exact, format_from_display,
    format_local_log_timestamp, format_reader_date, format_reader_date_local,
    format_reminder_due_in, format_reminder_due_in_now, format_reminder_range,
    format_reminder_range_local, format_short_time, parse_iso_datetime,
};
pub use folder_order::FolderOrderStore;
pub use models::{
    AccountConfig, AccountProvider, AttachmentMeta, CalendarEvent, CalendarSummary,
    ContactFolderSummary, ContactItem, EmailAddress, FlagStatus, FolderRole, FolderSummary,
    MessageDetail, MessageImportance, MessageSummary, ReminderItem,
};
pub use paths::{AppPaths, ensure_private_dir};
pub use recipients::{
    CheckNamesResult, MAX_RECENT_RECIPIENTS_PER_ACCOUNT, MAX_RECIPIENT_SUGGESTIONS,
    RecentRecipientRow, RecentRecipientsStore, RecipientDisplayEntry, RecipientEntry,
    RecipientSource, UnresolvedRecipient, accept_recipient_token, append_recipient_addresses,
    current_recipient_token, filter_recipients_for_book, is_valid_email, merge_recipients,
    parse_display_address, recipient_matches, replace_recipient_token, resolve_recipient_names,
    split_recipient_tokens, suggest_for_field_input, suggest_recipients,
};
pub use reminders::RemindersStateStore;
pub use settings::{
    AppSettings, CURRENT_SETTINGS_SCHEMA, OutlookOptions, ReadingPanePosition, SettingsError,
    TrustCenterSettings,
};
pub use ui_state::{UiState, UiStatePatch};

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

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
                "openoutlook_domain_{tag}_{}_{}_{}",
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

    #[test]
    fn email_address_and_folder_role_helpers() {
        let addr = EmailAddress::new("Alex", "  User@Example.COM ");
        assert_eq!(addr.normalized_address(), "user@example.com");
        assert_eq!(addr.domain().as_deref(), Some("example.com"));
        assert_eq!(addr.display(), "Alex <User@Example.COM>");

        assert_eq!(FolderRole::infer_from_name("Inbox"), FolderRole::Inbox);
        assert_eq!(FolderRole::infer_from_name("Junk E-mail"), FolderRole::JunkEmail);
        assert_eq!(FolderRole::infer_from_name("Deleted Items"), FolderRole::DeletedItems);
        assert_eq!(FolderRole::infer_from_name("My Receipts"), FolderRole::Custom);
        assert!(FolderRole::Inbox.is_protected());
        assert!(!FolderRole::Custom.is_protected());
    }

    #[test]
    fn trust_center_defaults_and_matching() {
        let mut tc = TrustCenterSettings::default();
        assert!(tc.block_external_images);
        assert!(tc.filter_tracking_pixels);
        assert!(tc.filter_css_beacons);
        assert!(!tc.is_sender_trusted("news@example.com"));

        tc.add_trusted_sender("News@Example.com");
        assert!(tc.is_sender_trusted("news@example.com"));
        assert!(!tc.is_sender_trusted("other@example.com"));

        tc.add_trusted_domain("@trusted.org");
        assert!(tc.is_sender_trusted("anyone@TRUSTED.org"));
        assert!(!tc.is_sender_trusted("anyone@evil-trusted.org"));

        tc.remove_trusted_sender("news@example.com");
        assert!(!tc.is_sender_trusted("news@example.com"));
        tc.remove_trusted_domain("trusted.org");
        assert!(!tc.is_sender_trusted("anyone@TRUSTED.org"));
    }

    #[test]
    fn outlook_options_sanitize_and_roundtrip() {
        let mut opts = OutlookOptions {
            theme: "dark".into(),
            text_size: "large".into(),
            compose_format: "Plain Text".into(),
            auto_save_minutes: 999,
            read_pane_wait_seconds: 500,
            new_mail_check_minutes: 0,
            reminder_look_back_days: 500,
            wrap_at_character: 5,
            default_search_scope: "invalid".into(),
            ..OutlookOptions::default()
        };
        opts = opts.sanitized();
        assert_eq!(opts.theme, "dark");
        assert_eq!(opts.text_size, "large");
        assert_eq!(opts.compose_format, "Plain Text");
        assert_eq!(opts.auto_save_minutes, 99);
        assert_eq!(opts.read_pane_wait_seconds, 300);
        assert_eq!(opts.new_mail_check_minutes, 1);
        assert_eq!(opts.reminder_look_back_days, 90);
        assert_eq!(opts.wrap_at_character, 25);
        assert_eq!(opts.default_search_scope, "all");

        let tmp = TempDirGuard::new("options");
        let paths = AppPaths::from_root(&tmp.0);
        paths.ensure_all().expect("ensure_all");
        let file = paths.settings_file();
        let mut settings = AppSettings {
            options: opts,
            ..AppSettings::default()
        };
        settings.trust_center.block_external_images = false;
        settings.trust_center.picture_memory_megapixels = 128;
        settings.save_atomic(&file).expect("save");
        let reloaded = AppSettings::load_or_default(&file).expect("reload");
        assert_eq!(reloaded, settings);
    }

    #[test]
    fn recipients_merge_suggest_check_names_and_persist() {
        let contacts = vec![
            RecipientEntry {
                name: "Petri, Bryan".into(),
                address: "bryan.petri@pse.com".into(),
                source: RecipientSource::Contact,
                last_used_unix: 0,
                uses: 0,
            },
            RecipientEntry {
                name: "Alice Johnson".into(),
                address: "alice@example.com".into(),
                source: RecipientSource::Contact,
                last_used_unix: 0,
                uses: 0,
            },
            RecipientEntry {
                name: "Alice Smith".into(),
                address: "alice.smith@example.org".into(),
                source: RecipientSource::Contact,
                last_used_unix: 0,
                uses: 0,
            },
        ];

        let tmp = TempDirGuard::new("recipients");
        let file = tmp.0.join("openoutlook-rust-recent-recipients.json");
        let mut store = RecentRecipientsStore::load_or_default(&file);
        assert!(store.record_many(
            "me@hotmail.com",
            vec![
                ("".into(), "bryan.petri@pse.com".into(), 2_000),
                ("Bob Builder".into(), "bob@work.test".into(), 3_000),
            ],
            true,
        ));
        store.save_atomic(&file).expect("save recipients");
        let reloaded = RecentRecipientsStore::load_or_default(&file);
        let recent = reloaded.entries_for(Some("me@hotmail.com"));
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].address, "bob@work.test");

        let merged = merge_recipients(&contacts, &recent);
        assert_eq!(merged.len(), 4);
        // Contact name preserved over empty recent name while recency is retained
        let bryan = merged
            .iter()
            .find(|e| e.address == "bryan.petri@pse.com")
            .unwrap();
        assert_eq!(bryan.name, "Petri, Bryan");
        assert_eq!(bryan.initials(), "PB");
        assert_eq!(bryan.last_used_unix, 2_000);

        // Empty query returns only recently used, ordered newest-first
        let empty_sugg = suggest_recipients(&merged, "", &[], 8);
        assert_eq!(empty_sugg.len(), 2);
        assert_eq!(empty_sugg[0].address, "bob@work.test");

        // Multi-word query "bryan petri" matches "Petri, Bryan"
        let multi = suggest_recipients(&merged, "bryan petri", &[], 8);
        assert_eq!(multi.len(), 1);
        assert_eq!(multi[0].address, "bryan.petri@pse.com");

        // Check Names resolves unique match, keeps addresses, flags ambiguous & unknown
        let res = resolve_recipient_names(
            "\"Petri, Bryan\"; Alice; unknown person; bob@work.test",
            &merged,
        );
        assert_eq!(res.resolved_count, 1);
        assert!(res.resolved_text.contains("bryan.petri@pse.com"));
        assert!(res.resolved_text.contains("bob@work.test"));
        assert_eq!(res.unresolved.len(), 2);
        assert_eq!(res.unresolved[0].token, "Alice");
        assert_eq!(res.unresolved[0].candidates.len(), 2);
        assert_eq!(res.unresolved[1].token, "unknown person");
        assert!(res.unresolved[1].candidates.is_empty());
    }

    #[test]
    fn folder_order_store_sorts_stably_and_roundtrips() {
        let tmp = TempDirGuard::new("folder_order");
        let file = tmp.0.join("openoutlook-rust-folder-order.json");
        let mut store = FolderOrderStore::load_or_default(&file);
        store.set_order("acct:ms|0", vec!["30".into(), "10".into(), "20".into()]);
        store.save_atomic(&file).expect("save folder order");

        let reloaded = FolderOrderStore::load_or_default(&file);
        let mut siblings = vec!["10", "20", "30", "40", "50"];
        reloaded.sort_siblings("acct:ms|0", &mut siblings, |s| (*s).to_string());
        assert_eq!(siblings, vec!["30", "10", "20", "40", "50"]);
    }

    #[test]
    fn reminders_state_store_dismiss_snooze_and_roundtrip() {
        let tmp = TempDirGuard::new("reminders");
        let file = tmp.0.join("openoutlook-rust-reminders-state.json");
        let mut store = RemindersStateStore::load_or_default(&file);
        let now = 1_760_000_000i64;
        store.mark_dismissed("acct|ev1|100", now);
        store.mark_snoozed("acct|ev2|200", now + 600, now);
        store.save_atomic(&file).expect("save reminders state");

        let reloaded = RemindersStateStore::load_or_default(&file);
        assert!(reloaded.is_suppressed("acct|ev1|100", now + 50));
        assert!(reloaded.is_suppressed("acct|ev2|200", now + 300));
        assert!(!reloaded.is_suppressed("acct|ev2|200", now + 601));
    }

    #[test]
    fn settings_atomic_save_and_reload_roundtrip() {
        let tmp = TempDirGuard::new("settings");
        let paths = AppPaths::from_root(&tmp.0);
        paths.ensure_all().expect("ensure_all");

        let file = paths.settings_file();
        // Missing file loads defaults cleanly
        let initial = AppSettings::load_or_default(&file).expect("load default");
        assert_eq!(initial, AppSettings::default());

        let mut updated = initial;
        updated.reading_pane = ReadingPanePosition::Bottom;
        updated.trust_center.add_trusted_domain("rust-lang.org");
        updated.accounts.push(AccountConfig {
            id: "acct-ms-1".into(),
            display_name: "Personal Hotmail".into(),
            email: "user@hotmail.com".into(),
            provider: AccountProvider::Microsoft,
            pst_path: Some(paths.mirrors_dir().join("user@hotmail.com.pst")),
            read_only: false,
            enabled: true,
            sync_months: 12,
            auto_check_minutes: 5,
        });

        updated.save_atomic(&file).expect("save_atomic");
        let reloaded = AppSettings::load_or_default(&file).expect("reload");
        assert_eq!(reloaded, updated);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
            let dir_mode = std::fs::metadata(&paths.config_dir)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(dir_mode, 0o700);
        }
    }
}
