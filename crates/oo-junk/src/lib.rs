pub mod config;
pub mod lists;
pub mod ost_import;
pub mod rules;

pub use config::{
    DEFAULT_BULK_LEVEL, DEFAULT_CROWD_SIZE, InboxSpamCheckState, JunkCleanerConfig,
    JunkRuleOptions, LegacyImportBundle, MAX_SPAM_CHECK_EXCEPTIONS, RULE_CATALOG, RuleMeta,
    append_cleaner_log, import_legacy_cleaner_file, import_legacy_cleaner_keywords,
    read_cleaner_log,
};
pub use lists::{
    JunkError, JunkKeywords, JunkLists, JunkProtectionLevel, KeywordEntry, Result,
};
pub use ost_import::import_junk_lists_from_ost_readonly;
pub use rules::{
    DEFAULT_BRANDS, JunkAction, JunkEngine, JunkVerdict, MatchedRule, MessageInspectInput,
};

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
                "openoutlook_junk_{tag}_{}_{}_{}",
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
    fn safe_sender_overrides_spam_and_blocked_sender_flags_immediately() {
        let mut lists = JunkLists::default();
        lists.add_safe_sender("boss@trusted.org");
        lists.add_blocked_domain("spammer.xyz");

        let engine = JunkEngine::new(lists, JunkKeywords::default());

        // Safe sender bypasses even obvious impersonation + missing To + auth fail
        let v1 = engine.evaluate(&MessageInspectInput {
            sender_name: "Netflix Support",
            sender_email: "BOSS@TRUSTED.ORG",
            to: "",
            subject: "Billing issue",
            transport_headers: Some("Authentication-Results: compauth=fail"),
            own_address: Some("me@hotmail.com"),
            ..Default::default()
        });
        assert_eq!(v1.action, JunkAction::SafeBypass);
        assert_eq!(v1.score, 0);

        // Blocked domain immediately flags even innocuous mail
        let v2 = engine.evaluate(&MessageInspectInput {
            sender_name: "Friendly",
            sender_email: "hi@spammer.xyz",
            to: "me@hotmail.com",
            subject: "Hello",
            own_address: Some("me@hotmail.com"),
            ..Default::default()
        });
        assert_eq!(v2.action, JunkAction::MarkJunk);
    }

    #[test]
    fn exact_19_openoutlook_rules_match_real_hotmail_junk_and_keep_clean_mail() {
        let mut kw = JunkKeywords::default();
        kw.add_keyword("debt_relief", 100);
        kw.add_keyword("jacuzzi", 100);
        let engine = JunkEngine::new(JunkLists::default(), kw);

        // Clean mail addressed to me, verified, no spam signals
        let clean = engine.evaluate(&MessageInspectInput {
            sender_name: "GitHub",
            sender_email: "notifications@github.com",
            to: "alice@example.com",
            subject: "Re: [OpenOutlookRust] PR #12 merged",
            transport_headers: Some("Authentication-Results: compauth=pass spf=pass dkim=pass"),
            own_address: Some("alice@example.com"),
            ..Default::default()
        });
        assert_eq!(clean.action, JunkAction::Keep);

        // 1. NotToMe ("Not addressed to you")
        let not_to_me = engine.evaluate(&MessageInspectInput {
            sender_name: "Seattle Boat Show",
            sender_email: "promo@boats.example",
            to: "other-recipient@example.net",
            subject: "Don't Miss the Boat",
            own_address: Some("alice@example.com"),
            ..Default::default()
        });
        assert_eq!(not_to_me.action, JunkAction::MarkJunk);
        assert!(not_to_me.summary.contains("Not addressed to you"));

        // 2. Brand Impersonation ("Netflix Support" from unrelated domain -> "Pretends to be Netflix")
        let netflix = engine.evaluate(&MessageInspectInput {
            sender_name: "Netflix Support",
            sender_email: "billing@random-domain.info",
            to: "alice@example.com",
            subject: "Something went wrong with your billing",
            own_address: Some("alice@example.com"),
            ..Default::default()
        });
        assert_eq!(netflix.action, JunkAction::MarkJunk);
        assert!(netflix.summary.contains("Pretends to be Netflix"));

        // Real Netflix domain clears Impersonation!
        let real_netflix = engine.evaluate(&MessageInspectInput {
            sender_name: "Netflix",
            sender_email: "info@mailer.netflix.com",
            to: "alice@example.com",
            subject: "New arrivals",
            own_address: Some("alice@example.com"),
            ..Default::default()
        });
        assert_eq!(real_netflix.action, JunkAction::Keep);

        // 3. From-line keyword match ("Debt_Relief Associate")
        let kw_hit = engine.evaluate(&MessageInspectInput {
            sender_name: "Debt_Relief Associate",
            sender_email: "offers@promo.example",
            to: "alice@example.com",
            subject: "Break Free from Debt",
            own_address: Some("alice@example.com"),
            ..Default::default()
        });
        assert_eq!(kw_hit.action, JunkAction::MarkJunk);
        assert!(kw_hit.summary.contains("From contains: debt_relief"));

        // 4. RandomMailer (`X-Mailer: iJwgieZGOD Mailer` matching sender domain label) + Unauthenticated + Bulk + HiddenText + RandomCode + UsernameInSubject
        let multi = engine.evaluate(&MessageInspectInput {
            sender_name: "Promo",
            sender_email: "info@mail.iJwgieZGOD.com",
            to: "alice@example.com",
            bcc: Some("hidden@mass.example"),
            subject: "alice \u{200B}offer AbCd1234EfGh5678",
            transport_headers: Some(
                "Authentication-Results: spf=fail dkim=none dmarc=fail\r\n\
                 X-Microsoft-Antispam: BCL:7;\r\n\
                 X-Mailer: iJwgieZGOD Mailer\r\n",
            ),
            own_address: Some("alice@example.com"),
            ..Default::default()
        });
        assert_eq!(multi.action, JunkAction::MarkJunk);
        let ids: Vec<&str> = multi.matched_rules.iter().map(|r| r.id.as_str()).collect();
        assert!(ids.contains(&"WithBcc"));
        assert!(ids.contains(&"Unauthenticated"));
        assert!(ids.contains(&"HiddenText"));
        assert!(ids.contains(&"UsernameInSubject"));
        assert!(ids.contains(&"Bulk"));
        assert!(ids.contains(&"RandomCode"));
        assert!(ids.contains(&"RandomMailer"));

        // 5. EmojiSubject, ForeignScript, Invitations, FakeSenderAddress
        let extra = engine.evaluate(&MessageInspectInput {
            sender_name: "Alert",
            sender_email: "bad@-broken.123",
            to: "alice@example.com",
            subject: "⚡ Привет мир",
            transport_headers: Some("Content-Type: text/calendar"),
            own_address: Some("alice@example.com"),
            ..Default::default()
        });
        let eids: Vec<&str> = extra.matched_rules.iter().map(|r| r.id.as_str()).collect();
        assert!(eids.contains(&"FakeSenderAddress"));
        assert!(eids.contains(&"EmojiSubject"));
        assert!(eids.contains(&"ForeignScript"));
        assert!(eids.contains(&"Invitations"));
    }

    #[test]
    fn phase_b_safe_recipients_blocked_tlds_txt_io_and_openoutlook_legacy_import() {
        let mut lists = JunkLists::default();
        lists.add_safe_recipient("dev-list@rust-lang.org");
        lists.add_blocked_tld("ru");
        assert!(lists.is_blocked_tld("promo@spam.ru"));
        assert!(!lists.is_blocked_tld("friend@example.com"));

        // Safe recipient bypasses even blocked TLD
        let engine = JunkEngine::new(lists.clone(), JunkKeywords::default());
        let list_mail = engine.evaluate(&MessageInspectInput {
            sender_name: "Poster",
            sender_email: "user@spam.ru",
            to: "Rust List <dev-list@rust-lang.org>",
            subject: "Update",
            ..Default::default()
        });
        assert_eq!(list_mail.action, JunkAction::SafeBypass);

        // Blocked TLD flags immediately when not safe
        let tld_mail = engine.evaluate(&MessageInspectInput {
            sender_name: "Unknown",
            sender_email: "deals@promo.ru",
            to: "me@hotmail.com",
            subject: "Hello",
            own_address: Some("me@hotmail.com"),
            ..Default::default()
        });
        assert_eq!(tld_mail.action, JunkAction::MarkJunk);
        assert_eq!(tld_mail.matched_rules[0].id, "BlockedTld");

        // Outlook .txt import/export round-trip
        let added = lists.import_txt_lines(
            "safe_senders",
            "# comment\nalice@example.org\n@trusted.net\n",
        );
        assert_eq!(added, 2);
        let exported = lists.export_txt_lines("safe_senders");
        assert!(exported.contains("alice@example.org"));
        assert!(exported.contains("@trusted.net"));

        // Import OpenOutlook comma-separated `junk-keywords.json` + `junk-cleaner.json` rules!
        let tmp = TempDirGuard::new("phase_b_oo");
        std::fs::create_dir_all(&tmp.0).unwrap();
        let kw_file = tmp.0.join("junk-keywords.json");
        std::fs::write(&kw_file, r#"{"keywords": "debt_relief, jacuzzi, brinks"}"#).unwrap();
        let kw_bundle = import_legacy_cleaner_file(&kw_file).unwrap();
        assert_eq!(kw_bundle.keywords.len(), 3);

        let cleaner_file = tmp.0.join("junk-cleaner.json");
        std::fs::write(
            &cleaner_file,
            r#"{"accounts":[{"accountId":"a1","rules":{"deleteNotToMe":true,"deleteFlagged":true,"deleteImpersonation":true,"crowdSize":12}}]}"#,
        )
        .unwrap();
        let c_bundle = import_legacy_cleaner_file(&cleaner_file).unwrap();
        let r = c_bundle.rules.unwrap();
        assert!(r.delete_not_to_me);
        assert!(r.delete_flagged);
        assert!(r.delete_impersonation);
        assert_eq!(r.crowd_size, 12);

        let log_path = tmp.0.join("junk-cleaner.log");
        append_cleaner_log(&log_path, "Cleaned 3 junk messages");
        let lines = read_cleaner_log(&log_path, 10);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("Cleaned 3 junk messages"));

        // UTF-16LE token extraction used by read-only OST Junk E-mail Rule parser
        let mut utf16_blob = Vec::new();
        for s in ["bad@evil.test", "trusted.org"] {
            for u in s.encode_utf16() {
                utf16_blob.extend_from_slice(&u.to_le_bytes());
            }
            utf16_blob.extend_from_slice(&0u16.to_le_bytes());
        }
        let tokens = ost_import::extract_address_tokens(&utf16_blob);
        assert!(tokens.contains(&"bad@evil.test".to_string()));
        assert!(tokens.contains(&"trusted.org".to_string()));
    }
}
