use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::display::avatar_color;
use crate::paths::ensure_private_dir;

pub const MAX_RECENT_RECIPIENTS_PER_ACCOUNT: usize = 500;
pub const MAX_RECIPIENT_SUGGESTIONS: usize = 8;
const MAX_RECENT_FILE_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecipientSource {
    Contact,
    Recent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecipientEntry {
    #[serde(default)]
    pub name: String,
    pub address: String,
    pub source: RecipientSource,
    #[serde(default)]
    pub last_used_unix: i64,
    #[serde(default)]
    pub uses: u32,
}

impl RecipientEntry {
    pub fn shown(&self) -> &str {
        let trimmed = self.name.trim();
        if trimmed.is_empty() {
            self.address.trim()
        } else {
            trimmed
        }
    }

    /// Outlook-style avatar initials: first & last word of display name, or first char of address.
    pub fn initials(&self) -> String {
        let cleaned = self.name.replace(',', " ");
        let words: Vec<&str> = cleaned
            .split_whitespace()
            .map(|w| w.trim_matches(|c| matches!(c, '\'' | '"' | '(' | ')' | '<' | '>')))
            .filter(|w| w.chars().next().is_some_and(char::is_alphanumeric))
            .collect();
        if words.len() >= 2 {
            let a = words[0].chars().next().unwrap().to_uppercase();
            let b = words[words.len() - 1].chars().next().unwrap().to_uppercase();
            format!("{a}{b}")
        } else if let Some(w) = words.first() {
            w.chars().next().unwrap().to_uppercase().to_string()
        } else {
            self.address
                .trim()
                .chars()
                .next()
                .map(|c| c.to_uppercase().to_string())
                .unwrap_or_else(|| "?".to_string())
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentRecipientRow {
    #[serde(default)]
    pub name: String,
    pub address: String,
    #[serde(default)]
    pub last_used_unix: i64,
    #[serde(default)]
    pub uses: u32,
}

/// Persistent store for `openoutlook-rust-recent-recipients.json`.
/// Keyed by lowercase account key (e.g. account email or `"__global__"`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RecentRecipientsStore {
    #[serde(default)]
    pub by_account: HashMap<String, Vec<RecentRecipientRow>>,
}

impl RecentRecipientsStore {
    pub fn load_or_default(path: &Path) -> Self {
        let Ok(meta) = fs::metadata(path) else {
            return Self::default();
        };
        if meta.len() > MAX_RECENT_FILE_BYTES {
            return Self::default();
        }
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        if let Ok(store) = serde_json::from_str::<Self>(&raw) {
            return store;
        }
        // Also accept a flat map `{ "account@example.com": [ ... ] }` if present.
        if let Ok(map) = serde_json::from_str::<HashMap<String, Vec<RecentRecipientRow>>>(&raw) {
            return Self { by_account: map };
        }
        Self::default()
    }

    pub fn save_atomic(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            ensure_private_dir(parent)?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let mut os = path.as_os_str().to_os_string();
        os.push(format!(".tmp.{}", std::process::id()));
        let tmp = PathBuf::from(os);
        let write_res = (|| -> std::io::Result<()> {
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
        if let Err(e) = write_res {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        Ok(())
    }

    fn normalize_key(account_key: &str) -> String {
        let k = account_key.trim().to_ascii_lowercase();
        if k.is_empty() {
            "__default__".to_string()
        } else {
            k
        }
    }

    /// Returns recent entries for `account_key`, or all accounts merged when `account_key` is `None`.
    pub fn entries_for(&self, account_key: Option<&str>) -> Vec<RecipientEntry> {
        match account_key.map(str::trim).filter(|s| !s.is_empty()) {
            Some(acct) => {
                let key = Self::normalize_key(acct);
                let mut rows: Vec<RecipientEntry> = self
                    .by_account
                    .get(&key)
                    .into_iter()
                    .flatten()
                    .filter(|r| is_valid_email(&r.address))
                    .map(|r| RecipientEntry {
                        name: r.name.clone(),
                        address: r.address.clone(),
                        source: RecipientSource::Recent,
                        last_used_unix: r.last_used_unix,
                        uses: r.uses,
                    })
                    .collect();
                rows.sort_by(|a, b| {
                    b.last_used_unix
                        .cmp(&a.last_used_unix)
                        .then_with(|| b.uses.cmp(&a.uses))
                });
                rows
            }
            None => {
                let mut all = Vec::new();
                for rows in self.by_account.values() {
                    for r in rows {
                        if is_valid_email(&r.address) {
                            all.push(RecipientEntry {
                                name: r.name.clone(),
                                address: r.address.clone(),
                                source: RecipientSource::Recent,
                                last_used_unix: r.last_used_unix,
                                uses: r.uses,
                            });
                        }
                    }
                }
                merge_recipients(&[], &all)
            }
        }
    }

    /// Records one or more `(name, address, unix_timestamp)` uses under `account_key`.
    /// Returns `true` if any change was made.
    pub fn record_many<I>(&mut self, account_key: &str, items: I, count_use: bool) -> bool
    where
        I: IntoIterator<Item = (String, String, i64)>,
    {
        let key = Self::normalize_key(account_key);
        let rows = self.by_account.entry(key).or_default();
        let mut changed = false;

        for (raw_name, raw_addr, when) in items {
            let (parsed_name, parsed_addr) = parse_display_address(&raw_addr);
            let addr = parsed_addr.trim().to_string();
            if !is_valid_email(&addr) {
                continue;
            }
            let name = if !raw_name.trim().is_empty()
                && !raw_name.trim().eq_ignore_ascii_case(&addr)
            {
                raw_name.trim().to_string()
            } else {
                parsed_name
            };

            if let Some(existing) = rows
                .iter_mut()
                .find(|r| r.address.eq_ignore_ascii_case(&addr))
            {
                if when > existing.last_used_unix {
                    existing.last_used_unix = when;
                    changed = true;
                }
                if count_use {
                    existing.uses = existing.uses.saturating_add(1);
                    changed = true;
                }
                if existing.name.trim().is_empty() && !name.is_empty() {
                    existing.name = name;
                    changed = true;
                }
            } else {
                rows.push(RecentRecipientRow {
                    name,
                    address: addr,
                    last_used_unix: when,
                    uses: u32::from(count_use),
                });
                changed = true;
            }
        }

        if changed {
            rows.sort_by(|a, b| {
                b.last_used_unix
                    .cmp(&a.last_used_unix)
                    .then_with(|| b.uses.cmp(&a.uses))
            });
            rows.truncate(MAX_RECENT_RECIPIENTS_PER_ACCOUNT);
        }
        changed
    }

    /// Removes a specific email address from the recent autocomplete cache for `account_key` (or all accounts).
    pub fn remove_address(&mut self, account_key: Option<&str>, address: &str) -> bool {
        let target = address.trim();
        if target.is_empty() {
            return false;
        }
        let mut removed = false;
        match account_key.map(str::trim).filter(|s| !s.is_empty()) {
            Some(acct) => {
                let key = Self::normalize_key(acct);
                if let Some(rows) = self.by_account.get_mut(&key) {
                    let before = rows.len();
                    rows.retain(|r| !r.address.eq_ignore_ascii_case(target));
                    removed = rows.len() != before;
                }
            }
            None => {
                for rows in self.by_account.values_mut() {
                    let before = rows.len();
                    rows.retain(|r| !r.address.eq_ignore_ascii_case(target));
                    if rows.len() != before {
                        removed = true;
                    }
                }
            }
        }
        removed
    }
}

/// Validates a plain RFC-like email address (no whitespace/control chars, single `@`, valid domain).
pub fn is_valid_email(raw: &str) -> bool {
    let s = raw.trim();
    if s.is_empty()
        || s.len() > 320
        || s.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return false;
    }
    let Some((local, domain)) = s.split_once('@') else {
        return false;
    };
    if local.is_empty() || domain.is_empty() || domain.contains('@') {
        return false;
    }
    if domain.starts_with('.') || domain.ends_with('.') || !domain.contains('.') {
        return false;
    }
    true
}

/// Parses `"Display Name <user@example.com>"` or `"user@example.com"` into `(name, email)`.
pub fn parse_display_address(raw: &str) -> (String, String) {
    let trimmed = raw.trim();
    if let (Some(lt), Some(gt)) = (trimmed.rfind('<'), trimmed.rfind('>')) {
        if lt < gt {
            let name = trimmed[..lt]
                .trim()
                .trim_matches(|c| c == '"' || c == '\'')
                .trim()
                .to_string();
            let addr = trimmed[lt + 1..gt].trim().to_string();
            return (name, addr);
        }
    }
    (String::new(), trimmed.to_string())
}

/// Splits a `;`- or `,`-separated recipient string while respecting quoted display names like `"Petri, Bryan" <b@x.com>`.
pub fn split_recipient_tokens(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut angle_depth = 0usize;

    for ch in raw.chars() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
                cur.push(ch);
            }
            '<' if !in_quotes => {
                angle_depth += 1;
                cur.push(ch);
            }
            '>' if !in_quotes => {
                angle_depth = angle_depth.saturating_sub(1);
                cur.push(ch);
            }
            ';' | ',' if !in_quotes && angle_depth == 0 => {
                let t = cur.trim();
                if !t.is_empty() {
                    out.push(t.to_string());
                }
                cur.clear();
            }
            _ => cur.push(ch),
        }
    }
    let tail = cur.trim();
    if !tail.is_empty() {
        out.push(tail.to_string());
    }
    out
}

/// Merges contacts and recent recipients into one deduplicated list (case-insensitive by address).
/// Contact display names take precedence over remembered names, while recent timestamps & counts are kept.
pub fn merge_recipients(
    contacts: &[RecipientEntry],
    recent: &[RecipientEntry],
) -> Vec<RecipientEntry> {
    let mut by_addr: HashMap<String, RecipientEntry> = HashMap::new();
    for c in contacts {
        let addr = c.address.trim();
        if !is_valid_email(addr) {
            continue;
        }
        let key = addr.to_ascii_lowercase();
        by_addr.entry(key).or_insert_with(|| RecipientEntry {
            name: c.name.trim().to_string(),
            address: addr.to_string(),
            source: RecipientSource::Contact,
            last_used_unix: c.last_used_unix,
            uses: c.uses,
        });
    }
    for r in recent {
        let addr = r.address.trim();
        if !is_valid_email(addr) {
            continue;
        }
        let key = addr.to_ascii_lowercase();
        if let Some(known) = by_addr.get_mut(&key) {
            if r.last_used_unix > known.last_used_unix {
                known.last_used_unix = r.last_used_unix;
            }
            known.uses = known.uses.saturating_add(r.uses);
            if known.name.trim().is_empty() && !r.name.trim().is_empty() {
                known.name = r.name.trim().to_string();
            }
        } else {
            by_addr.insert(
                key,
                RecipientEntry {
                    name: r.name.trim().to_string(),
                    address: addr.to_string(),
                    source: RecipientSource::Recent,
                    last_used_unix: r.last_used_unix,
                    uses: r.uses,
                },
            );
        }
    }
    by_addr.into_values().collect()
}

fn split_words(s: &str) -> impl Iterator<Item = &str> {
    s.split(|c: char| {
        matches!(
            c,
            ' ' | ',' | '.' | '@' | '_' | '-' | '\'' | '"' | '(' | ')' | '<' | '>'
        )
    })
    .filter(|w| !w.is_empty())
}

/// Word-start matching: `"bry"` matches `"Petri, Bryan"` and `"bryan.petri@pse.com"`;
/// multi-word `"bryan petri"` matches when every query word prefixes a word of the name.
pub fn recipient_matches(entry: &RecipientEntry, query: &str, name_only: bool) -> bool {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    let name_lower = entry.name.to_lowercase();
    if name_lower.starts_with(&q) || split_words(&name_lower).any(|w| w.starts_with(&q)) {
        return true;
    }
    let q_parts: Vec<&str> = q.split_whitespace().collect();
    if q_parts.len() > 1
        && q_parts
            .iter()
            .all(|p| split_words(&name_lower).any(|w| w.starts_with(p)))
    {
        return true;
    }
    if name_only {
        return false;
    }
    let addr_lower = entry.address.to_lowercase();
    addr_lower.starts_with(&q) || split_words(&addr_lower).any(|w| w.starts_with(&q))
}

/// Returns up to `max` autocomplete suggestions ordered by recency, frequency, and display name.
pub fn suggest_recipients(
    all: &[RecipientEntry],
    typed: &str,
    exclude_addresses: &[String],
    max: usize,
) -> Vec<RecipientEntry> {
    let skip: HashSet<String> = exclude_addresses
        .iter()
        .map(|a| {
            let (_, email) = parse_display_address(a);
            email.trim().to_ascii_lowercase()
        })
        .collect();
    let q = typed.trim();

    let mut matches: Vec<RecipientEntry> = all
        .iter()
        .filter(|e| !skip.contains(&e.address.to_ascii_lowercase()))
        .filter(|e| {
            if q.is_empty() {
                e.last_used_unix > 0
            } else {
                recipient_matches(e, q, false)
            }
        })
        .cloned()
        .collect();

    matches.sort_by(|a, b| {
        let a_recent = a.last_used_unix > 0;
        let b_recent = b.last_used_unix > 0;
        b_recent
            .cmp(&a_recent)
            .then_with(|| b.last_used_unix.cmp(&a.last_used_unix))
            .then_with(|| b.uses.cmp(&a.uses))
            .then_with(|| a.shown().to_lowercase().cmp(&b.shown().to_lowercase()))
    });
    matches.truncate(max);
    matches
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnresolvedRecipient {
    pub token: String,
    pub reason: String,
    pub candidates: Vec<RecipientEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckNamesResult {
    pub resolved_text: String,
    pub resolved_count: usize,
    pub unresolved: Vec<UnresolvedRecipient>,
}

/// Outlook's **Check Names (`Ctrl+K`)** resolver:
/// - Keeps valid email addresses (`a@b.com`) and extracts `<a@b.com>` from `"Name <a@b.com>"`.
/// - Resolves any display name token against `directory` (exact name match first, then unique prefix/word match).
/// - Reports unresolved (0 matches) or ambiguous (>1 matches) tokens along with candidate entries.
pub fn resolve_recipient_names(raw: &str, directory: &[RecipientEntry]) -> CheckNamesResult {
    let tokens = split_recipient_tokens(raw);
    let mut parts = Vec::with_capacity(tokens.len());
    let mut resolved_count = 0usize;
    let mut unresolved = Vec::new();

    for part in tokens {
        if is_valid_email(&part) {
            parts.push(part);
            continue;
        }
        let (_, extracted) = parse_display_address(&part);
        if is_valid_email(&extracted) {
            parts.push(extracted);
            resolved_count += 1;
            continue;
        }

        let q = part.trim_matches(|c| matches!(c, '"' | '\'' | ' '));
        let mut seen_exact = HashSet::new();
        let exact: Vec<RecipientEntry> = directory
            .iter()
            .filter(|e| {
                e.name
                    .trim_matches(|c| matches!(c, '"' | '\'' | ' '))
                    .eq_ignore_ascii_case(q)
            })
            .filter(|e| seen_exact.insert(e.address.to_ascii_lowercase()))
            .cloned()
            .collect();

        let candidates = if !exact.is_empty() {
            exact
        } else {
            let mut seen_fuzzy = HashSet::new();
            directory
                .iter()
                .filter(|e| recipient_matches(e, q, false))
                .filter(|e| seen_fuzzy.insert(e.address.to_ascii_lowercase()))
                .cloned()
                .collect()
        };

        if candidates.len() == 1 {
            parts.push(candidates[0].address.clone());
            resolved_count += 1;
        } else {
            let reason = if candidates.is_empty() {
                format!("\"{part}\" — no matching contact or recent recipient")
            } else {
                format!("\"{part}\" — {} matching addresses", candidates.len())
            };
            parts.push(part.clone());
            unresolved.push(UnresolvedRecipient {
                token: part,
                reason,
                candidates,
            });
        }
    }

    let resolved_text = if parts.is_empty() {
        String::new()
    } else {
        format!("{}; ", parts.join("; "))
    };
    CheckNamesResult {
        resolved_text,
        resolved_count,
        unresolved,
    }
}

/// UI-ready recipient row with precomputed display label, initials, and avatar color.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecipientDisplayEntry {
    pub name: String,
    pub address: String,
    pub source: RecipientSource,
    pub last_used_unix: i64,
    pub uses: u32,
    pub shown: String,
    pub initials: String,
    pub avatar_color: String,
}

impl From<&RecipientEntry> for RecipientDisplayEntry {
    fn from(e: &RecipientEntry) -> Self {
        Self {
            name: e.name.clone(),
            address: e.address.clone(),
            source: e.source,
            last_used_unix: e.last_used_unix,
            uses: e.uses,
            shown: e.shown().to_string(),
            initials: e.initials(),
            avatar_color: avatar_color(&e.address).to_string(),
        }
    }
}

/// Splits `raw` into `(prefix_up_to_last_delimiter, current_trailing_token)` respecting quotes & `<...>`.
fn split_last_delimiter(raw: &str) -> (&str, &str) {
    let mut in_quotes = false;
    let mut angle_depth = 0usize;
    let mut last_cut: Option<usize> = None;
    for (idx, ch) in raw.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            '<' if !in_quotes => angle_depth += 1,
            '>' if !in_quotes => angle_depth = angle_depth.saturating_sub(1),
            ';' | ',' if !in_quotes && angle_depth == 0 => last_cut = Some(idx),
            _ => {}
        }
    }
    match last_cut {
        Some(pos) => (&raw[..=pos], &raw[pos + 1..]),
        None => ("", raw),
    }
}

/// Returns the active trailing token being typed in a recipient field.
pub fn current_recipient_token(raw: &str) -> String {
    split_last_delimiter(raw).1.trim_start().to_string()
}

/// Replaces the trailing token in `raw` with `address; `.
pub fn accept_recipient_token(raw: &str, address: &str) -> String {
    let (head_raw, _) = split_last_delimiter(raw);
    let head = head_raw.trim_end();
    if head.is_empty() {
        format!("{}; ", address.trim())
    } else {
        format!("{head} {}; ", address.trim())
    }
}

/// Appends unique addresses to a recipient field, preserving existing entries.
pub fn append_recipient_addresses(raw: &str, addresses: &[String]) -> String {
    let mut existing: HashSet<String> = split_recipient_tokens(raw)
        .into_iter()
        .map(|a| parse_display_address(&a).1.to_ascii_lowercase())
        .collect();
    let mut out = raw.trim_end().to_string();
    if !out.is_empty() && !out.ends_with(';') && !out.ends_with(',') {
        out.push(';');
    }
    for addr in addresses {
        let clean = addr.trim();
        let key = parse_display_address(clean).1.to_ascii_lowercase();
        if clean.is_empty() || !existing.insert(key) {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(clean);
        out.push(';');
    }
    if out.is_empty() {
        out
    } else {
        format!("{out} ")
    }
}

/// Replaces the first occurrence of `old_token` (case-insensitive) with `new_address`.
pub fn replace_recipient_token(raw: &str, old_token: &str, new_address: &str) -> String {
    let parts = split_recipient_tokens(raw);
    let mut replaced = false;
    let next: Vec<String> = parts
        .into_iter()
        .map(|p| {
            if !replaced && p.eq_ignore_ascii_case(old_token) {
                replaced = true;
                new_address.trim().to_string()
            } else {
                p
            }
        })
        .collect();
    if next.is_empty() {
        String::new()
    } else {
        format!("{}; ", next.join("; "))
    }
}

/// Computes autocomplete suggestions directly from the raw input field value.
pub fn suggest_for_field_input(
    all: &[RecipientEntry],
    raw_input: &str,
    max: usize,
) -> (String, Vec<RecipientDisplayEntry>) {
    let tokens = split_recipient_tokens(raw_input);
    let tok = current_recipient_token(raw_input);
    let exclude: &[String] = if tok.is_empty() || tokens.is_empty() {
        &tokens
    } else {
        &tokens[..tokens.len() - 1]
    };
    let matches = suggest_recipients(all, &tok, exclude, max)
        .iter()
        .map(RecipientDisplayEntry::from)
        .collect();
    (tok, matches)
}

/// Filters recipient directory entries for the Select Names modal.
pub fn filter_recipients_for_book(
    entries: &[RecipientEntry],
    query: &str,
    name_only: bool,
) -> Vec<RecipientDisplayEntry> {
    let q = query.trim();
    let q_lower = q.to_lowercase();
    entries
        .iter()
        .filter(|e| {
            if q.is_empty() {
                return true;
            }
            recipient_matches(e, q, name_only)
                || (!name_only && e.address.to_lowercase().contains(&q_lower))
        })
        .map(RecipientDisplayEntry::from)
        .collect()
}
