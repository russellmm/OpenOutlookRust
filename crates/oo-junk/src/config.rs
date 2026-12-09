use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use oo_domain::ensure_private_dir;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::lists::{JunkError, KeywordEntry, Result, write_json_atomic};

pub const MAX_SPAM_CHECK_EXCEPTIONS: usize = 2_000;
const MAX_CLEANER_LOG_BYTES: u64 = 512 * 1024;

pub const DEFAULT_CROWD_SIZE: usize = 10;
pub const DEFAULT_BULK_LEVEL: u32 = 5;

#[derive(Debug, Clone, Serialize)]
pub struct RuleMeta {
    pub id: &'static str,
    pub category: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub default_junk_on: bool,
    pub default_inbox_on: bool,
}

/// The 19 rules ported from OpenOutlook.JunkCleaner (`Class1.cs` + `JunkSignals.cs` + `InboxSpamCheckStore.cs`),
/// plus `SpamScore` (Microsoft's own spam verdict).
pub const RULE_CATALOG: &[RuleMeta] = &[
    // --- 6 Core JunkMatcher rules ---
    RuleMeta {
        id: "NotToMe",
        category: "Core",
        name: "Not addressed to you",
        description: "Your account address is not on the To line (Cc/Bcc do not count)",
        default_junk_on: true,
        default_inbox_on: false,
    },
    RuleMeta {
        id: "MissingTo",
        category: "Core",
        name: "No To address",
        description: "Message has an empty or missing To recipient line",
        default_junk_on: true,
        default_inbox_on: true,
    },
    RuleMeta {
        id: "WithBcc",
        category: "Core",
        name: "Bcc recipients",
        description: "Received message contains visible Bcc recipients (mass mailing)",
        default_junk_on: true,
        default_inbox_on: true,
    },
    RuleMeta {
        id: "OnBehalfOf",
        category: "Core",
        name: "On behalf of",
        description: "From header contains 'on behalf of' or representing address differs from sender",
        default_junk_on: true,
        default_inbox_on: false,
    },
    RuleMeta {
        id: "HighImportance",
        category: "Core",
        name: "High importance",
        description: "Message is marked High importance (common in Hotmail junk)",
        default_junk_on: false,
        default_inbox_on: false,
    },
    RuleMeta {
        id: "Flagged",
        category: "Core",
        name: "Flagged",
        description: "Message arrived pre-flagged for follow-up",
        default_junk_on: false,
        default_inbox_on: false,
    },
    // --- 13 Header & Subject rules (JunkSignals) ---
    RuleMeta {
        id: "Unauthenticated",
        category: "Header",
        name: "Sender not verified",
        description: "Authentication-Results compauth not pass/softpass, DMARC fail, or neither SPF nor DKIM passed",
        default_junk_on: true,
        default_inbox_on: true,
    },
    RuleMeta {
        id: "FakeSenderAddress",
        category: "Header",
        name: "Fake sender address",
        description: "Impossible sender domain (empty label, leading/trailing '-', invalid TLD)",
        default_junk_on: true,
        default_inbox_on: true,
    },
    RuleMeta {
        id: "Impersonation",
        category: "Header",
        name: "Pretends to be a company",
        description: "Display name claims a major brand (Netflix, Amazon, PayPal, etc.) from an unrelated domain",
        default_junk_on: true,
        default_inbox_on: true,
    },
    RuleMeta {
        id: "HiddenText",
        category: "Subject",
        name: "Hidden characters in subject",
        description: "Invisible Unicode format / RTL override characters in the subject",
        default_junk_on: true,
        default_inbox_on: true,
    },
    RuleMeta {
        id: "Invitations",
        category: "Subject",
        name: "Calendar invitation",
        description: "Subject starts with 'Invitation:' (or translations) or Content-Type is text/calendar",
        default_junk_on: true,
        default_inbox_on: false,
    },
    RuleMeta {
        id: "Crowd",
        category: "Header",
        name: "Sent to a crowd",
        description: "Message sent to many recipients (To + Cc >= crowd size, default 10)",
        default_junk_on: true,
        default_inbox_on: false,
    },
    RuleMeta {
        id: "ForeignScript",
        category: "Subject",
        name: "Subject in another alphabet",
        description: "At least 3 letters from a non-Latin alphabet (Cyrillic, Greek, Arabic, CJK, etc.)",
        default_junk_on: true,
        default_inbox_on: false,
    },
    RuleMeta {
        id: "UsernameInSubject",
        category: "Subject",
        name: "Uses your username",
        description: "Your mailbox username (before @) appears in the subject or sender display name",
        default_junk_on: true,
        default_inbox_on: true,
    },
    RuleMeta {
        id: "EmojiSubject",
        category: "Subject",
        name: "Emoji subject",
        description: "Subject starts with an emoji or pictograph symbol",
        default_junk_on: true,
        default_inbox_on: false,
    },
    RuleMeta {
        id: "Bulk",
        category: "Header",
        name: "Bulk rating (BCL)",
        description: "Microsoft Bulk Complaint Level (X-Microsoft-Antispam BCL) >= threshold (default 5)",
        default_junk_on: true,
        default_inbox_on: false,
    },
    RuleMeta {
        id: "SpamScore",
        category: "Header",
        name: "Microsoft rated as spam (SCL)",
        description: "Microsoft's Spam Confidence Level (X-MS-Exchange-Organization-SCL or X-Forefront-Antispam-Report SCL) is 5 or higher",
        default_junk_on: true,
        default_inbox_on: true,
    },
    RuleMeta {
        id: "FreeMail",
        category: "Header",
        name: "Free email address",
        description: "Sender uses a free webmail provider (gmail, yahoo, hotmail, outlook, aol, etc.)",
        default_junk_on: false,
        default_inbox_on: false,
    },
    RuleMeta {
        id: "RandomCode",
        category: "Subject",
        name: "Random code in subject",
        description: "16+ char alphanumeric token with >=4 letters, >=4 digits, and uppercase",
        default_junk_on: true,
        default_inbox_on: true,
    },
    RuleMeta {
        id: "RandomMailer",
        category: "Header",
        name: "Random mailer name",
        description: "X-Mailer is '<word> Mailer' matching a random-looking label of the sender's domain",
        default_junk_on: true,
        default_inbox_on: false,
    },
];

/// Exact 19 boolean rule flags + parameters matching OpenOutlook's `JunkRuleOptions`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct JunkRuleOptions {
    pub delete_high_importance: bool,
    pub delete_missing_to: bool,
    pub delete_on_behalf_of: bool,
    pub delete_flagged: bool,
    pub delete_with_bcc: bool,
    pub delete_not_to_me: bool,
    pub delete_unauthenticated: bool,
    pub delete_fake_sender_address: bool,
    pub delete_impersonation: bool,
    pub delete_hidden_text: bool,
    pub delete_invitations: bool,
    pub delete_crowd: bool,
    pub delete_foreign_script: bool,
    pub delete_username_in_subject: bool,
    pub delete_emoji_subject: bool,
    pub delete_bulk: bool,
    pub delete_spam_score: bool,
    pub delete_free_mail: bool,
    pub delete_random_code: bool,
    pub delete_random_mailer: bool,
    pub crowd_size: usize,
    pub bulk_level: u32,
}

impl Default for JunkRuleOptions {
    fn default() -> Self {
        Self::default_junk_rules()
    }
}

impl JunkRuleOptions {
    /// Default rules for Junk Email Cleaner (aggressive on Junk folder; safe senders always skipped).
    pub fn default_junk_rules() -> Self {
        Self {
            delete_high_importance: false,
            delete_missing_to: true,
            delete_on_behalf_of: true,
            delete_flagged: false,
            delete_with_bcc: true,
            delete_not_to_me: true,
            delete_unauthenticated: true,
            delete_fake_sender_address: true,
            delete_impersonation: true,
            delete_hidden_text: true,
            delete_invitations: true,
            delete_crowd: true,
            delete_foreign_script: true,
            delete_username_in_subject: true,
            delete_emoji_subject: true,
            delete_bulk: true,
            delete_spam_score: true,
            delete_free_mail: false,
            delete_random_code: true,
            delete_random_mailer: true,
            crowd_size: DEFAULT_CROWD_SIZE,
            bulk_level: DEFAULT_BULK_LEVEL,
        }
    }

    /// Exact `InboxSpamCheckStore.DefaultRules` from OpenOutlook (signs of forged/disguised mail).
    pub fn default_inbox_rules() -> Self {
        Self {
            delete_high_importance: false,
            delete_missing_to: true,
            delete_on_behalf_of: false,
            delete_flagged: false,
            delete_with_bcc: true,
            delete_not_to_me: false,
            delete_unauthenticated: true,
            delete_fake_sender_address: true,
            delete_impersonation: true,
            delete_hidden_text: true,
            delete_invitations: false,
            delete_crowd: false,
            delete_foreign_script: false,
            delete_username_in_subject: true,
            delete_emoji_subject: false,
            delete_bulk: false,
            delete_spam_score: true,
            delete_free_mail: false,
            delete_random_code: true,
            delete_random_mailer: false,
            crowd_size: DEFAULT_CROWD_SIZE,
            bulk_level: DEFAULT_BULK_LEVEL,
        }
    }

    pub fn effective_crowd_size(&self) -> usize {
        if self.crowd_size > 0 {
            self.crowd_size
        } else {
            DEFAULT_CROWD_SIZE
        }
    }

    pub fn effective_bulk_level(&self) -> u32 {
        if (1..=9).contains(&self.bulk_level) {
            self.bulk_level
        } else {
            DEFAULT_BULK_LEVEL
        }
    }

    pub fn is_rule_enabled(&self, id: &str) -> bool {
        match id {
            "HighImportance" => self.delete_high_importance,
            "MissingTo" => self.delete_missing_to,
            "OnBehalfOf" => self.delete_on_behalf_of,
            "Flagged" => self.delete_flagged,
            "WithBcc" => self.delete_with_bcc,
            "NotToMe" => self.delete_not_to_me,
            "Unauthenticated" => self.delete_unauthenticated,
            "FakeSenderAddress" => self.delete_fake_sender_address,
            "Impersonation" => self.delete_impersonation,
            "HiddenText" => self.delete_hidden_text,
            "Invitations" => self.delete_invitations,
            "Crowd" => self.delete_crowd,
            "ForeignScript" => self.delete_foreign_script,
            "UsernameInSubject" => self.delete_username_in_subject,
            "EmojiSubject" => self.delete_emoji_subject,
            "Bulk" => self.delete_bulk,
            "SpamScore" => self.delete_spam_score,
            "FreeMail" => self.delete_free_mail,
            "RandomCode" => self.delete_random_code,
            "RandomMailer" => self.delete_random_mailer,
            _ => false,
        }
    }

    pub fn set_rule_enabled(&mut self, id: &str, enabled: bool) {
        match id {
            "HighImportance" => self.delete_high_importance = enabled,
            "MissingTo" => self.delete_missing_to = enabled,
            "OnBehalfOf" => self.delete_on_behalf_of = enabled,
            "Flagged" => self.delete_flagged = enabled,
            "WithBcc" => self.delete_with_bcc = enabled,
            "NotToMe" => self.delete_not_to_me = enabled,
            "Unauthenticated" => self.delete_unauthenticated = enabled,
            "FakeSenderAddress" => self.delete_fake_sender_address = enabled,
            "Impersonation" => self.delete_impersonation = enabled,
            "HiddenText" => self.delete_hidden_text = enabled,
            "Invitations" => self.delete_invitations = enabled,
            "Crowd" => self.delete_crowd = enabled,
            "ForeignScript" => self.delete_foreign_script = enabled,
            "UsernameInSubject" => self.delete_username_in_subject = enabled,
            "EmojiSubject" => self.delete_emoji_subject = enabled,
            "Bulk" => self.delete_bulk = enabled,
            "SpamScore" => self.delete_spam_score = enabled,
            "FreeMail" => self.delete_free_mail = enabled,
            "RandomCode" => self.delete_random_code = enabled,
            "RandomMailer" => self.delete_random_mailer = enabled,
            _ => {}
        }
    }
}

/// Persistent configuration for Hotmail/Outlook Junk Cleaner & Inbox Spam Check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct JunkCleanerConfig {
    pub enabled: bool,
    pub inbox_spam_check_enabled: bool,
    pub inbox_use_keywords: bool,
    pub auto_clean_junk_enabled: bool,
    pub auto_clean_interval_mins: u32,
    pub auto_clean_max_moves: usize,
    pub auto_enforce_lists_enabled: bool,
    /// Rule toggles applied to the Junk Email folder (`Clean Junk Now` + Junk marks + auto-clean).
    pub junk_rules: JunkRuleOptions,
    /// Separate rule toggles applied to the Inbox (`Inbox Spam Check`).
    pub inbox_rules: JunkRuleOptions,
    /// Optional custom brand names for `Impersonation`; empty = built-in 32 `DEFAULT_BRANDS`.
    pub custom_brands: Vec<String>,
    pub disabled_account_ids: BTreeSet<String>,
}

impl Default for JunkCleanerConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            inbox_spam_check_enabled: true,
            inbox_use_keywords: true,
            auto_clean_junk_enabled: false,
            auto_clean_interval_mins: 15,
            auto_clean_max_moves: 500,
            auto_enforce_lists_enabled: true,
            junk_rules: JunkRuleOptions::default_junk_rules(),
            inbox_rules: JunkRuleOptions::default_inbox_rules(),
            custom_brands: Vec::new(),
            disabled_account_ids: BTreeSet::new(),
        }
    }
}

impl JunkCleanerConfig {
    pub fn load_or_default(path: &Path) -> Result<Self> {
        match fs::read_to_string(path) {
            Ok(s) => {
                let mut cfg: Self = serde_json::from_str(&s)?;
                cfg.clamp();
                Ok(cfg)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(source) => Err(JunkError::Io {
                path: path.display().to_string(),
                source,
            }),
        }
    }

    pub fn clamp(&mut self) {
        self.auto_clean_interval_mins = self.auto_clean_interval_mins.clamp(1, 60);
        self.auto_clean_max_moves = self.auto_clean_max_moves.clamp(1, 500);
        if self.junk_rules.crowd_size == 0 {
            self.junk_rules.crowd_size = DEFAULT_CROWD_SIZE;
        }
        if !(1..=9).contains(&self.junk_rules.bulk_level) {
            self.junk_rules.bulk_level = DEFAULT_BULK_LEVEL;
        }
        if self.inbox_rules.crowd_size == 0 {
            self.inbox_rules.crowd_size = DEFAULT_CROWD_SIZE;
        }
        if !(1..=9).contains(&self.inbox_rules.bulk_level) {
            self.inbox_rules.bulk_level = DEFAULT_BULK_LEVEL;
        }
    }

    pub fn save_atomic(&self, path: &Path) -> Result<()> {
        let mut copy = self.clone();
        copy.clamp();
        write_json_atomic(path, &copy)
    }

    pub fn is_account_enabled(&self, account_id: &str) -> bool {
        self.enabled && !self.disabled_account_ids.contains(account_id)
    }
}

/// Persisted unticked exceptions for Inbox Spam Check (`NotSpam`) and Junk Email (`KeepInJunk`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxSpamCheckState {
    #[serde(default)]
    pub not_spam_keys: Vec<String>,
    #[serde(default)]
    pub keep_in_junk_keys: Vec<String>,
}

impl InboxSpamCheckState {
    pub fn load_or_default(path: &Path) -> Result<Self> {
        match fs::read_to_string(path) {
            Ok(s) => Ok(serde_json::from_str(&s)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(source) => Err(JunkError::Io {
                path: path.display().to_string(),
                source,
            }),
        }
    }

    pub fn save_atomic(&self, path: &Path) -> Result<()> {
        write_json_atomic(path, self)
    }

    pub fn is_not_spam(&self, key: &str) -> bool {
        self.not_spam_keys.iter().any(|k| k == key)
    }

    pub fn is_keep_in_junk(&self, key: &str) -> bool {
        self.keep_in_junk_keys.iter().any(|k| k == key)
    }

    pub fn set_not_spam(&mut self, key: &str, marked: bool) {
        self.not_spam_keys.retain(|k| k != key);
        if marked && !key.is_empty() {
            self.not_spam_keys.push(key.to_string());
            if self.not_spam_keys.len() > MAX_SPAM_CHECK_EXCEPTIONS {
                let excess = self.not_spam_keys.len() - MAX_SPAM_CHECK_EXCEPTIONS;
                self.not_spam_keys.drain(0..excess);
            }
        }
    }

    pub fn set_keep_in_junk(&mut self, key: &str, marked: bool) {
        self.keep_in_junk_keys.retain(|k| k != key);
        if marked && !key.is_empty() {
            self.keep_in_junk_keys.push(key.to_string());
            if self.keep_in_junk_keys.len() > MAX_SPAM_CHECK_EXCEPTIONS {
                let excess = self.keep_in_junk_keys.len() - MAX_SPAM_CHECK_EXCEPTIONS;
                self.keep_in_junk_keys.drain(0..excess);
            }
        }
    }
}

/// Result of importing a legacy `OutlookJunkCleaner` `config.json`, OpenOutlook `junk-keywords.json`,
/// or OpenOutlook `junk-cleaner.json` file (strictly read-only).
#[derive(Debug, Clone, Default)]
pub struct LegacyImportBundle {
    pub keywords: Vec<KeywordEntry>,
    pub rules: Option<JunkRuleOptions>,
    pub brands: Vec<String>,
}

/// Parses OpenOutlook's `junk-keywords.json` (`{ "keywords": "a, b, c" }` or array),
/// `junk-cleaner.json`, or legacy `OutlookJunkCleaner` `config.json`.
pub fn import_legacy_cleaner_file(path: &Path) -> Result<LegacyImportBundle> {
    let raw = fs::read_to_string(path).map_err(|source| JunkError::Io {
        path: path.display().to_string(),
        source,
    })?;
    let val: Value = serde_json::from_str(&raw)?;
    let mut bundle = LegacyImportBundle::default();
    let mut seen = BTreeSet::new();

    let mut push_kw = |phrase: &str, weight: u32| {
        for part in phrase.split([',', ';', '\n', '\r']) {
            let clean = part.trim().to_ascii_lowercase();
            if !clean.is_empty() && seen.insert(clean.clone()) {
                bundle.keywords.push(KeywordEntry {
                    phrase: clean,
                    weight: weight.clamp(5, 100),
                });
            }
        }
    };

    let parse_rules_obj = |obj: &serde_json::Map<String, Value>| -> Option<JunkRuleOptions> {
        let mut found_any = false;
        let mut r = JunkRuleOptions::default_junk_rules();
        let mut get_bool = |keys: &[&str], target: &mut bool| {
            for k in keys {
                if let Some(b) = obj.get(*k).and_then(Value::as_bool) {
                    *target = b;
                    found_any = true;
                    return;
                }
            }
        };
        get_bool(&["deleteHighImportance", "DeleteHighImportance"], &mut r.delete_high_importance);
        get_bool(&["deleteMissingTo", "DeleteMissingTo"], &mut r.delete_missing_to);
        get_bool(&["deleteOnBehalfOf", "DeleteOnBehalfOf"], &mut r.delete_on_behalf_of);
        get_bool(&["deleteFlagged", "DeleteFlagged"], &mut r.delete_flagged);
        get_bool(&["deleteWithBcc", "DeleteWithBcc"], &mut r.delete_with_bcc);
        get_bool(&["deleteNotToMe", "DeleteNotToMe"], &mut r.delete_not_to_me);
        get_bool(&["deleteUnauthenticated", "DeleteUnauthenticated"], &mut r.delete_unauthenticated);
        get_bool(&["deleteFakeSenderAddress", "DeleteFakeSenderAddress"], &mut r.delete_fake_sender_address);
        get_bool(&["deleteImpersonation", "DeleteImpersonation"], &mut r.delete_impersonation);
        get_bool(&["deleteHiddenText", "DeleteHiddenText"], &mut r.delete_hidden_text);
        get_bool(&["deleteInvitations", "DeleteInvitations"], &mut r.delete_invitations);
        get_bool(&["deleteCrowd", "DeleteCrowd"], &mut r.delete_crowd);
        get_bool(&["deleteForeignScript", "DeleteForeignScript"], &mut r.delete_foreign_script);
        get_bool(&["deleteUsernameInSubject", "DeleteUsernameInSubject"], &mut r.delete_username_in_subject);
        get_bool(&["deleteEmojiSubject", "DeleteEmojiSubject"], &mut r.delete_emoji_subject);
        get_bool(&["deleteBulk", "DeleteBulk"], &mut r.delete_bulk);
        get_bool(&["deleteSpamScore", "DeleteSpamScore"], &mut r.delete_spam_score);
        get_bool(&["deleteFreeMail", "DeleteFreeMail"], &mut r.delete_free_mail);
        get_bool(&["deleteRandomCode", "DeleteRandomCode"], &mut r.delete_random_code);
        get_bool(&["deleteRandomMailer", "DeleteRandomMailer"], &mut r.delete_random_mailer);
        if let Some(n) = obj.get("crowdSize").or_else(|| obj.get("CrowdSize")).and_then(Value::as_u64) {
            if n > 0 {
                r.crowd_size = n as usize;
                found_any = true;
            }
        }
        if let Some(n) = obj.get("bulkLevel").or_else(|| obj.get("BulkLevel")).and_then(Value::as_u64) {
            if (1..=9).contains(&n) {
                r.bulk_level = n as u32;
                found_any = true;
            }
        }
        if found_any { Some(r) } else { None }
    };

    let collect_keywords_from_val = |v: &Value, push: &mut dyn FnMut(&str, u32)| {
        if let Some(s) = v.as_str() {
            push(s, 100);
        } else if let Some(arr) = v.as_array() {
            for item in arr {
                if let Some(s) = item.as_str() {
                    push(s, 100);
                } else if let Some(obj) = item.as_object() {
                    let phrase = obj
                        .get("phrase")
                        .or_else(|| obj.get("Phrase"))
                        .or_else(|| obj.get("keyword"))
                        .or_else(|| obj.get("Keyword"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let weight = obj
                        .get("weight")
                        .or_else(|| obj.get("Weight"))
                        .and_then(Value::as_u64)
                        .map(|n| n as u32)
                        .unwrap_or(100);
                    push(phrase, weight);
                }
            }
        }
    };

    if let Some(obj) = val.as_object() {
        for field in [
            "keywords",
            "Keywords",
            "junkKeywords",
            "JunkKeywords",
            "subjectKeywords",
            "SubjectKeywords",
            "bodyKeywords",
            "BodyKeywords",
            "spamKeywords",
            "SpamKeywords",
        ] {
            if let Some(v) = obj.get(field) {
                collect_keywords_from_val(v, &mut push_kw);
            }
        }
        if let Some(rules) = parse_rules_obj(obj) {
            bundle.rules = Some(rules);
        }
        if let Some(brands) = obj.get("brands").or_else(|| obj.get("Brands")).and_then(Value::as_array) {
            for b in brands.iter().filter_map(Value::as_str) {
                let clean = b.trim();
                if !clean.is_empty() {
                    bundle.brands.push(clean.to_string());
                }
            }
        }
        // OpenOutlook `junk-cleaner.json` has `{ "accounts": [ { "rules": {...}, "keywords": [...] } ] }`
        if let Some(accts) = obj.get("accounts").or_else(|| obj.get("Accounts")).and_then(Value::as_array) {
            for acct in accts.iter().filter_map(Value::as_object) {
                if let Some(v) = acct.get("keywords").or_else(|| acct.get("Keywords")) {
                    collect_keywords_from_val(v, &mut push_kw);
                }
                if bundle.rules.is_none() {
                    if let Some(ro) = acct.get("rules").or_else(|| acct.get("Rules")).and_then(Value::as_object) {
                        bundle.rules = parse_rules_obj(ro);
                    }
                }
                if bundle.brands.is_empty() {
                    if let Some(brands) = acct.get("brands").or_else(|| acct.get("Brands")).and_then(Value::as_array) {
                        for b in brands.iter().filter_map(Value::as_str) {
                            let clean = b.trim();
                            if !clean.is_empty() {
                                bundle.brands.push(clean.to_string());
                            }
                        }
                    }
                }
            }
        }
    } else if let Some(arr) = val.as_array() {
        for item in arr {
            if let Some(s) = item.as_str() {
                push_kw(s, 100);
            }
        }
    }

    Ok(bundle)
}

/// Backward-compatible wrapper returning just the imported keywords.
pub fn import_legacy_cleaner_keywords(path: &Path) -> Result<Vec<KeywordEntry>> {
    Ok(import_legacy_cleaner_file(path)?.keywords)
}

/// Appends a timestamped line to `junk-cleaner.log` with automatic single-backup rotation at 512 KB.
pub fn append_cleaner_log(log_path: &Path, message: &str) {
    if let Some(parent) = log_path.parent() {
        if ensure_private_dir(parent).is_err() {
            return;
        }
    }
    if let Ok(meta) = fs::metadata(log_path) {
        if meta.len() >= MAX_CLEANER_LOG_BYTES {
            let mut rotated = log_path.as_os_str().to_os_string();
            rotated.push(".1");
            let _ = fs::rename(log_path, PathBuf::from(rotated));
        }
    }
    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    if let Ok(mut f) = opts.open(log_path) {
        let now = chrono_free_utc_timestamp();
        let clean = message.replace(['\r', '\n'], " ");
        let _ = writeln!(f, "[{now}] {clean}");
    }
}

/// Reads up to `max_lines` newest-first lines from `junk-cleaner.log`.
pub fn read_cleaner_log(log_path: &Path, max_lines: usize) -> Vec<String> {
    let Ok(content) = fs::read_to_string(log_path) else {
        return Vec::new();
    };
    let mut lines: Vec<String> = content
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(String::from)
        .collect();
    lines.reverse();
    lines.truncate(max_lines);
    lines
}

fn chrono_free_utc_timestamp() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hh = rem / 3_600;
    let mm = (rem % 3_600) / 60;
    let ss = rem % 60;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let yr = y + if m <= 2 { 1 } else { 0 };
    format!("{yr:04}-{m:02}-{d:02} {hh:02}:{mm:02}:{ss:02}Z")
}
