use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use oo_domain::ensure_private_dir;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum JunkError {
    #[error("I/O error accessing '{path}': {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("PST/OST read error: {0}")]
    Pst(#[from] openpst_rs::Error),
}

pub type Result<T> = std::result::Result<T, JunkError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JunkProtectionLevel {
    NoAutoFilter,
    #[default]
    Low,
    High,
    SafeListsOnly,
}

fn default_true_bool() -> bool {
    true
}

/// Safe and Blocked Senders / Recipients / Domains / TLDs persisted in `openoutlook-rust-junk-lists.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JunkLists {
    #[serde(default)]
    pub safe_senders: BTreeSet<String>,
    #[serde(default)]
    pub safe_domains: BTreeSet<String>,
    #[serde(default)]
    pub safe_recipients: BTreeSet<String>,
    #[serde(default)]
    pub blocked_senders: BTreeSet<String>,
    #[serde(default)]
    pub blocked_domains: BTreeSet<String>,
    #[serde(default)]
    pub blocked_tlds: BTreeSet<String>,
    #[serde(default)]
    pub protection_level: JunkProtectionLevel,
    #[serde(default = "default_true_bool")]
    pub trust_contacts: bool,
    #[serde(default)]
    pub auto_add_emailed_to_safe: bool,
    #[serde(default)]
    pub permanently_delete_junk: bool,
}

impl Default for JunkLists {
    fn default() -> Self {
        Self {
            safe_senders: BTreeSet::new(),
            safe_domains: BTreeSet::new(),
            safe_recipients: BTreeSet::new(),
            blocked_senders: BTreeSet::new(),
            blocked_domains: BTreeSet::new(),
            blocked_tlds: BTreeSet::new(),
            protection_level: JunkProtectionLevel::Low,
            trust_contacts: true,
            auto_add_emailed_to_safe: false,
            permanently_delete_junk: false,
        }
    }
}

impl JunkLists {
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

    pub fn add_safe_sender(&mut self, email: &str) {
        let norm = email.trim().to_ascii_lowercase();
        if !norm.is_empty() {
            self.blocked_senders.remove(&norm);
            self.safe_senders.insert(norm);
        }
    }

    pub fn add_safe_domain(&mut self, domain: &str) {
        let norm = normalize_domain(domain);
        if !norm.is_empty() {
            self.blocked_domains.remove(&norm);
            self.safe_domains.insert(norm);
        }
    }

    pub fn add_safe_recipient(&mut self, entry: &str) {
        let norm = entry.trim().trim_start_matches('@').to_ascii_lowercase();
        if !norm.is_empty() {
            self.safe_recipients.insert(norm);
        }
    }

    pub fn add_blocked_sender(&mut self, email: &str) {
        let norm = email.trim().to_ascii_lowercase();
        if !norm.is_empty() {
            self.safe_senders.remove(&norm);
            self.blocked_senders.insert(norm);
        }
    }

    pub fn add_blocked_domain(&mut self, domain: &str) {
        let norm = normalize_domain(domain);
        if !norm.is_empty() {
            self.safe_domains.remove(&norm);
            self.blocked_domains.insert(norm);
        }
    }

    pub fn add_blocked_tld(&mut self, tld: &str) {
        let norm = normalize_tld(tld);
        if !norm.is_empty() {
            self.blocked_tlds.insert(norm);
        }
    }

    /// Adds a raw UI entry to the given Junk Options tab (`safe_senders`, `safe_recipients`,
    /// `blocked_senders`, `blocked_tlds`) with full normalization and safe/blocked mutual exclusion.
    pub fn add_entry_for_tab(&mut self, tab: &str, raw_val: &str) {
        let val = raw_val.trim().to_ascii_lowercase();
        if val.is_empty() {
            return;
        }
        match tab {
            "safe_senders" => {
                if val.starts_with('@') || !val.contains('@') {
                    self.add_safe_domain(&val);
                } else {
                    self.add_safe_sender(&val);
                }
            }
            "safe_recipients" => self.add_safe_recipient(&val),
            "blocked_senders" => {
                if val.starts_with('@') || !val.contains('@') {
                    self.add_blocked_domain(&val);
                } else {
                    self.add_blocked_sender(&val);
                }
            }
            "blocked_tlds" if !val.contains('@') && !val.contains(' ') => {
                self.add_blocked_tld(&val);
            }
            _ => {}
        }
    }

    /// Removes selected display entries from a Junk Options tab (domains formatted as `@domain`).
    pub fn remove_entries_for_tab(&mut self, tab: &str, entries: &[String]) {
        for raw in entries {
            let val = raw.trim().to_ascii_lowercase();
            match tab {
                "safe_senders" => {
                    if let Some(dom) = val.strip_prefix('@') {
                        self.safe_domains.remove(dom);
                    } else {
                        self.safe_senders.remove(&val);
                    }
                }
                "safe_recipients" => {
                    self.safe_recipients.remove(&val);
                }
                "blocked_senders" => {
                    if let Some(dom) = val.strip_prefix('@') {
                        self.blocked_domains.remove(dom);
                    } else {
                        self.blocked_senders.remove(&val);
                    }
                }
                "blocked_tlds" => {
                    self.blocked_tlds.remove(&val);
                }
                _ => {}
            }
        }
    }

    /// Returns sorted display entries for a Junk Options tab (`@domain` prefix for domains).
    pub fn entries_for_tab(&self, tab: &str) -> Vec<String> {
        let mut out: Vec<String> = match tab {
            "safe_senders" => self
                .safe_senders
                .iter()
                .cloned()
                .chain(self.safe_domains.iter().map(|d| format!("@{d}")))
                .collect(),
            "safe_recipients" => self.safe_recipients.iter().cloned().collect(),
            "blocked_senders" => self
                .blocked_senders
                .iter()
                .cloned()
                .chain(self.blocked_domains.iter().map(|d| format!("@{d}")))
                .collect(),
            "blocked_tlds" => self.blocked_tlds.iter().cloned().collect(),
            _ => Vec::new(),
        };
        out.sort();
        out
    }

    pub fn is_safe(&self, email: &str) -> bool {
        let norm = email.trim().to_ascii_lowercase();
        if norm.is_empty() {
            return false;
        }
        if self.safe_senders.contains(&norm) {
            return true;
        }
        extract_domain(&norm).is_some_and(|d| self.safe_domains.contains(d))
    }

    pub fn is_safe_recipient(&self, to_header: &str) -> bool {
        if self.safe_recipients.is_empty() || to_header.trim().is_empty() {
            return false;
        }
        let lower = to_header.to_ascii_lowercase();
        for token in lower.split([',', ';', ' ', '<', '>']) {
            let t = token.trim();
            if t.contains('@') {
                if self.safe_recipients.contains(t) {
                    return true;
                }
                if let Some(dom) = extract_domain(t) {
                    if self.safe_recipients.contains(dom) {
                        return true;
                    }
                }
            }
        }
        false
    }

    pub fn is_blocked(&self, email: &str) -> bool {
        let norm = email.trim().to_ascii_lowercase();
        if norm.is_empty() {
            return false;
        }
        if self.blocked_senders.contains(&norm) {
            return true;
        }
        extract_domain(&norm).is_some_and(|d| self.blocked_domains.contains(d))
    }

    pub fn is_blocked_tld(&self, email: &str) -> bool {
        if self.blocked_tlds.is_empty() {
            return false;
        }
        let norm = email.trim().to_ascii_lowercase();
        let Some(dom) = extract_domain(&norm) else {
            return false;
        };
        self.blocked_tlds
            .iter()
            .any(|tld| dom.ends_with(tld.as_str()))
    }

    /// Imports Outlook-format `.txt` lines (one address, `@domain`, or `.tld` per line).
    pub fn import_txt_lines(&mut self, list_kind: &str, text: &str) -> usize {
        let mut added = 0usize;
        for raw_line in text.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            match list_kind {
                "safe_senders" => {
                    if let Some(dom) = line.strip_prefix('@') {
                        let norm = normalize_domain(dom);
                        if !norm.is_empty() && !self.safe_domains.contains(&norm) {
                            self.add_safe_domain(&norm);
                            added += 1;
                        }
                    } else if line.contains('@') {
                        let norm = line.to_ascii_lowercase();
                        if !self.safe_senders.contains(&norm) {
                            self.add_safe_sender(&norm);
                            added += 1;
                        }
                    } else {
                        let norm = normalize_domain(line);
                        if !norm.is_empty() && !self.safe_domains.contains(&norm) {
                            self.add_safe_domain(&norm);
                            added += 1;
                        }
                    }
                }
                "safe_recipients" => {
                    let norm = line.trim_start_matches('@').to_ascii_lowercase();
                    if !norm.is_empty() && self.safe_recipients.insert(norm) {
                        added += 1;
                    }
                }
                "blocked_senders" => {
                    if let Some(dom) = line.strip_prefix('@') {
                        let norm = normalize_domain(dom);
                        if !norm.is_empty() && !self.blocked_domains.contains(&norm) {
                            self.add_blocked_domain(&norm);
                            added += 1;
                        }
                    } else if line.contains('@') {
                        let norm = line.to_ascii_lowercase();
                        if !self.blocked_senders.contains(&norm) {
                            self.add_blocked_sender(&norm);
                            added += 1;
                        }
                    } else {
                        let norm = normalize_domain(line);
                        if !norm.is_empty() && !self.blocked_domains.contains(&norm) {
                            self.add_blocked_domain(&norm);
                            added += 1;
                        }
                    }
                }
                "blocked_tlds" => {
                    let norm = normalize_tld(line);
                    if !norm.is_empty() && self.blocked_tlds.insert(norm) {
                        added += 1;
                    }
                }
                _ => {}
            }
        }
        added
    }

    /// Exports a list in classic Outlook `.txt` format (one entry per line, `@domain` for domains).
    pub fn export_txt_lines(&self, list_kind: &str) -> String {
        let mut lines: Vec<String> = Vec::new();
        match list_kind {
            "safe_senders" => {
                lines.extend(self.safe_senders.iter().cloned());
                lines.extend(self.safe_domains.iter().map(|d| format!("@{d}")));
            }
            "safe_recipients" => {
                lines.extend(self.safe_recipients.iter().cloned());
            }
            "blocked_senders" => {
                lines.extend(self.blocked_senders.iter().cloned());
                lines.extend(self.blocked_domains.iter().map(|d| format!("@{d}")));
            }
            "blocked_tlds" => {
                lines.extend(self.blocked_tlds.iter().cloned());
            }
            _ => {}
        }
        if lines.is_empty() {
            String::new()
        } else {
            format!("{}\n", lines.join("\n"))
        }
    }

    pub fn merge_from(&mut self, other: &JunkLists) -> usize {
        let before = self.safe_senders.len()
            + self.safe_domains.len()
            + self.blocked_senders.len()
            + self.blocked_domains.len();
        for s in &other.safe_senders {
            self.safe_senders.insert(s.clone());
        }
        for d in &other.safe_domains {
            self.safe_domains.insert(d.clone());
        }
        for s in &other.blocked_senders {
            if !self.safe_senders.contains(s) {
                self.blocked_senders.insert(s.clone());
            }
        }
        for d in &other.blocked_domains {
            if !self.safe_domains.contains(d) {
                self.blocked_domains.insert(d.clone());
            }
        }
        let after = self.safe_senders.len()
            + self.safe_domains.len()
            + self.blocked_senders.len()
            + self.blocked_domains.len();
        after.saturating_sub(before)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeywordEntry {
    pub phrase: String,
    #[serde(default = "default_kw_weight")]
    pub weight: u32,
}

fn default_kw_weight() -> u32 {
    35
}

/// Shared custom junk keyword list persisted in `~/.config/OpenOutlook/junk-keywords.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JunkKeywords {
    #[serde(default = "default_threshold")]
    pub junk_threshold: u32,
    #[serde(default)]
    pub keywords: Vec<KeywordEntry>,
}

fn default_threshold() -> u32 {
    60
}

impl Default for JunkKeywords {
    fn default() -> Self {
        Self {
            junk_threshold: default_threshold(),
            keywords: vec![
                KeywordEntry { phrase: "act now limited time".into(), weight: 30 },
                KeywordEntry { phrase: "claim your reward".into(), weight: 35 },
                KeywordEntry { phrase: "wire transfer urgently".into(), weight: 45 },
                KeywordEntry { phrase: "your cloud storage is full".into(), weight: 40 },
                KeywordEntry { phrase: "verify your banking details".into(), weight: 50 },
                KeywordEntry { phrase: "unclaimed prize".into(), weight: 45 },
            ],
        }
    }
}

impl JunkKeywords {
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

    /// Add each phrase not already on the list (case-insensitive) with the default weight.
    /// Existing entries keep their weight. Returns how many were new.
    pub fn add_new_phrases<S: AsRef<str>>(&mut self, phrases: &[S]) -> usize {
        let mut added = 0;
        for p in phrases {
            let clean = p.as_ref().trim().to_ascii_lowercase();
            if clean.is_empty() || self.keywords.iter().any(|k| k.phrase.eq_ignore_ascii_case(&clean)) {
                continue;
            }
            self.keywords.push(KeywordEntry {
                phrase: clean,
                weight: default_kw_weight(),
            });
            added += 1;
        }
        added
    }

    pub fn add_keyword(&mut self, phrase: &str, weight: u32) {
        let clean = phrase.trim().to_ascii_lowercase();
        if clean.is_empty() {
            return;
        }
        if let Some(existing) = self
            .keywords
            .iter_mut()
            .find(|k| k.phrase.eq_ignore_ascii_case(&clean))
        {
            existing.weight = weight;
        } else {
            self.keywords.push(KeywordEntry {
                phrase: clean,
                weight,
            });
        }
    }
}

pub(crate) fn extract_domain(email: &str) -> Option<&str> {
    let (_, dom) = email.trim().rsplit_once('@')?;
    let dom = dom.trim().trim_end_matches('>');
    if dom.is_empty() { None } else { Some(dom) }
}

pub(crate) fn normalize_domain(domain: &str) -> String {
    domain
        .trim()
        .trim_start_matches('@')
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

pub(crate) fn normalize_tld(tld: &str) -> String {
    let trimmed = tld.trim().trim_start_matches('.').to_ascii_lowercase();
    if trimmed.is_empty() || trimmed.contains('@') || trimmed.contains(' ') {
        String::new()
    } else {
        format!(".{trimmed}")
    }
}

pub(crate) fn write_json_atomic<T: Serialize>(path: &Path, val: &T) -> Result<()> {
    if let Some(parent) = path.parent() {
        ensure_private_dir(parent).map_err(|source| JunkError::Io {
            path: parent.display().to_string(),
            source,
        })?;
    }
    let json = serde_json::to_string_pretty(val)?;
    let mut os = path.as_os_str().to_os_string();
    os.push(format!(".tmp.{}", std::process::id()));
    let tmp = PathBuf::from(os);

    let res = (|| -> std::io::Result<()> {
        let mut opts = OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(json.as_bytes())?;
        f.write_all(b"\n")?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)?;
        Ok(())
    })();

    if let Err(source) = res {
        let _ = fs::remove_file(&tmp);
        return Err(JunkError::Io {
            path: path.display().to_string(),
            source,
        });
    }
    Ok(())
}
