//! Persistent rotating application & sync logger (`openoutlook-rust.log`).
//!
//! Writes single-line, secret-redacted records to `<state_dir>/openoutlook-rust.log`
//! (rotating to `openoutlook-rust.log.1` at 2 MiB) and emits live `"app-log"` events
//! to open Tauri windows so Diagnostics & Tools always reflects startup, background,
//! and manual sync operations.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use oo_domain::{ensure_private_dir, format_local_log_timestamp};
use oo_ipc::{AccountAuthState, AppLogEntry, AppLogSnapshot};

/// Rotate `openoutlook-rust.log` to `openoutlook-rust.log.1` once it reaches 2 MiB.
pub const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;
/// Default maximum number of recent entries returned to the Diagnostics UI.
pub const DEFAULT_LOG_READ_LIMIT: usize = 300;
/// Hard ceiling on entries returned in one IPC call.
pub const MAX_LOG_READ_LIMIT: usize = 2_000;

pub struct AppLogger {
    path: PathBuf,
    max_bytes: u64,
    lock: Mutex<()>,
}

impl AppLogger {
    pub fn new(path: PathBuf) -> Self {
        Self::with_max_bytes(path, MAX_LOG_BYTES)
    }

    pub fn with_max_bytes(path: PathBuf, max_bytes: u64) -> Self {
        Self {
            path,
            max_bytes: max_bytes.max(1024),
            lock: Mutex::new(()),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn backup_path(&self) -> PathBuf {
        let mut os = self.path.as_os_str().to_os_string();
        os.push(".1");
        PathBuf::from(os)
    }

    /// Appends a redacted, single-line record to `openoutlook-rust.log` (rotating at `max_bytes`)
    /// and returns the structured [`AppLogEntry`] for live UI emission.
    pub fn append(&self, level: &str, source: &str, message: &str) -> AppLogEntry {
        let norm_level = match level.trim().to_ascii_lowercase().as_str() {
            "ok" => "ok",
            "warn" | "warning" => "warn",
            "err" | "error" => "err",
            _ => "info",
        };
        let norm_source = {
            let t = source.trim();
            if t.is_empty() { "app" } else { t }
        };
        let single_line = sanitize_single_line(message);
        let redacted = redact_secrets(&single_line);
        let entry = AppLogEntry {
            ts: format_local_log_timestamp(),
            level: norm_level.to_string(),
            source: norm_source.to_string(),
            message: redacted,
        };
        let line = format!(
            "[{}] [{}] [{}] {}\n",
            entry.ts,
            entry.level.to_ascii_uppercase(),
            entry.source,
            entry.message
        );

        let _guard = self
            .lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(parent) = self.path.parent() {
            let _ = ensure_private_dir(parent);
        }
        if let Ok(meta) = fs::metadata(&self.path) {
            if meta.len() > 0 && meta.len().saturating_add(line.len() as u64) > self.max_bytes {
                let backup = self.backup_path();
                let _ = fs::remove_file(&backup);
                let _ = fs::rename(&self.path, &backup);
            }
        }

        let mut opts = OpenOptions::new();
        opts.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        if let Ok(mut f) = opts.open(&self.path) {
            let _ = f.write_all(line.as_bytes());
        }
        entry
    }

    /// Reads up to `limit` most recent log entries across `.log.1` and `.log`.
    pub fn read_recent(&self, limit: usize) -> AppLogSnapshot {
        let cap = limit.clamp(1, MAX_LOG_READ_LIMIT);
        let _guard = self
            .lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut all_lines: Vec<String> = Vec::new();
        let backup = self.backup_path();
        if let Ok(text) = fs::read_to_string(&backup) {
            for line in text.lines() {
                if !line.trim().is_empty() {
                    all_lines.push(line.to_string());
                }
            }
        }
        if let Ok(text) = fs::read_to_string(&self.path) {
            for line in text.lines() {
                if !line.trim().is_empty() {
                    all_lines.push(line.to_string());
                }
            }
        }
        let start = all_lines.len().saturating_sub(cap);
        let entries = all_lines[start..]
            .iter()
            .map(|l| parse_log_line(l))
            .collect();
        AppLogSnapshot {
            path: self.path.display().to_string(),
            entries,
        }
    }

    /// Clears both `openoutlook-rust.log` and any rotated `openoutlook-rust.log.1`.
    pub fn clear(&self) -> Result<(), String> {
        let _guard = self
            .lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let backup = self.backup_path();
        if backup.exists() {
            let _ = fs::remove_file(&backup);
        }
        if self.path.exists() {
            fs::write(&self.path, b"").map_err(|e| format!("Failed clearing log file: {e}"))?;
        }
        Ok(())
    }
}

fn sanitize_single_line(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_ws = false;
    for ch in s.trim().chars() {
        if matches!(ch, '\r' | '\n' | '\t') {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(ch);
            prev_ws = false;
        }
    }
    out
}

/// Parses `[YYYY-MM-DD HH:MM:SS] [LEVEL] [source] message`, falling back gracefully for raw lines.
pub fn parse_log_line(line: &str) -> AppLogEntry {
    let trimmed = line.trim();
    if let Some(rest) = trimmed.strip_prefix('[') {
        if let Some((ts, after_ts)) = rest.split_once("] [") {
            if let Some((lvl, after_lvl)) = after_ts.split_once("] [") {
                if let Some((src, msg)) = after_lvl.split_once("] ") {
                    let level = match lvl.trim().to_ascii_lowercase().as_str() {
                        "ok" => "ok",
                        "warn" | "warning" => "warn",
                        "err" | "error" => "err",
                        _ => "info",
                    };
                    return AppLogEntry {
                        ts: ts.to_string(),
                        level: level.to_string(),
                        source: src.to_string(),
                        message: msg.to_string(),
                    };
                }
            }
        }
    }
    AppLogEntry {
        ts: String::new(),
        level: "info".to_string(),
        source: "app".to_string(),
        message: trimmed.to_string(),
    }
}

/// Redacts OAuth bearer tokens, JSON secret fields, and form/query secrets before logging.
pub fn redact_secrets(input: &str) -> String {
    let s = redact_bearer_tokens(input);
    let s = redact_json_secret_fields(&s);
    redact_kv_secret_params(&s)
}

fn redact_bearer_tokens(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let needle = "bearer ";
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while let Some(rel) = lower[i..].find(needle) {
        let pos = i + rel;
        let tok_start = pos + needle.len();
        out.push_str(&input[i..tok_start]);
        let mut tok_end = tok_start;
        for (off, ch) in input[tok_start..].char_indices() {
            if ch.is_whitespace() || matches!(ch, '"' | '\'' | ',' | '}' | ']' | ')' | ';') {
                break;
            }
            tok_end = tok_start + off + ch.len_utf8();
        }
        if tok_end > tok_start {
            out.push_str("[REDACTED]");
            i = tok_end;
        } else {
            i = tok_start;
        }
    }
    out.push_str(&input[i..]);
    out
}

fn redact_json_secret_fields(input: &str) -> String {
    const KEYS: [&str; 5] = [
        "\"access_token\"",
        "\"refresh_token\"",
        "\"client_secret\"",
        "\"id_token\"",
        "\"authorization\"",
    ];
    let mut current = input.to_string();
    for key in KEYS {
        let lower = current.to_ascii_lowercase();
        let mut out = String::with_capacity(current.len());
        let mut i = 0usize;
        while let Some(rel) = lower[i..].find(key) {
            let pos = i + rel;
            let after_key = pos + key.len();
            // Skip optional whitespace and `:` then optional whitespace and opening `"`
            let bytes = current.as_bytes();
            let mut p = after_key;
            while p < bytes.len() && bytes[p].is_ascii_whitespace() {
                p += 1;
            }
            if p < bytes.len() && bytes[p] == b':' {
                p += 1;
                while p < bytes.len() && bytes[p].is_ascii_whitespace() {
                    p += 1;
                }
                if p < bytes.len() && bytes[p] == b'"' {
                    p += 1;
                    out.push_str(&current[i..p]);
                    // Scan to closing unescaped quote
                    let mut escaped = false;
                    while p < bytes.len() {
                        if escaped {
                            escaped = false;
                            p += 1;
                            continue;
                        }
                        if bytes[p] == b'\\' {
                            escaped = true;
                            p += 1;
                            continue;
                        }
                        if bytes[p] == b'"' {
                            break;
                        }
                        p += 1;
                    }
                    out.push_str("[REDACTED]");
                    i = p;
                    continue;
                }
            }
            out.push_str(&current[i..after_key]);
            i = after_key;
        }
        out.push_str(&current[i..]);
        current = out;
    }
    current
}

fn redact_kv_secret_params(input: &str) -> String {
    const KEYS: [&str; 5] = [
        "access_token=",
        "refresh_token=",
        "client_secret=",
        "id_token=",
        "code_verifier=",
    ];
    let mut current = input.to_string();
    for key in KEYS {
        let lower = current.to_ascii_lowercase();
        let mut out = String::with_capacity(current.len());
        let mut i = 0usize;
        while let Some(rel) = lower[i..].find(key) {
            let pos = i + rel;
            let val_start = pos + key.len();
            out.push_str(&current[i..val_start]);
            let mut val_end = val_start;
            for (off, ch) in current[val_start..].char_indices() {
                if ch.is_whitespace() || matches!(ch, '&' | '"' | '\'' | ',' | '}' | ']' | ')') {
                    break;
                }
                val_end = val_start + off + ch.len_utf8();
            }
            if val_end > val_start {
                out.push_str("[REDACTED]");
                i = val_end;
            } else {
                i = val_start;
            }
        }
        out.push_str(&current[i..]);
        current = out;
    }
    current
}

/// Returns `true` when an error message indicates an expired, revoked, or missing OAuth token
/// (requiring user re-sign-in) rather than a transient network / offline condition.
pub fn is_auth_expired_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    if lower.contains("invalid_grant")
        || lower.contains("token has been expired or revoked")
        || lower.contains("token is expired")
        || lower.contains("not signed in")
        || lower.contains("aadsts")
        || lower.contains("unauthorized")
        || lower.contains("http 401")
        || lower.contains("status: 401")
        || lower.contains("status 401")
        || lower.contains("(401)")
        || lower.contains(" 401 ")
    {
        return true;
    }
    if lower.contains("token refresh failed")
        && (lower.contains("400")
            || lower.contains("401")
            || lower.contains("403")
            || lower.contains("revoked")
            || lower.contains("expired"))
    {
        return true;
    }
    false
}

/// Builds the concise bottom-right status bar message from a sync round's outcomes.
pub fn summarize_sync_status(
    ok_count: usize,
    err_count: usize,
    auth_expired_emails: &[String],
) -> String {
    if !auth_expired_emails.is_empty() {
        if auth_expired_emails.len() == 1 {
            return format!(
                "⚠ Sign-in expired ({}) — click for log",
                auth_expired_emails[0]
            );
        }
        return format!(
            "⚠ Sign-in expired ({} +{}) — click for log",
            auth_expired_emails[0],
            auth_expired_emails.len() - 1
        );
    }
    if err_count > 0 && ok_count == 0 {
        "⚠ Offline — unable to reach mail server".to_string()
    } else if err_count > 0 {
        "⚠ Synced with errors — click for log".to_string()
    } else {
        "✓ Up to date".to_string()
    }
}

/// Deduplicates repeated identical background errors (e.g. 4s outbox or 32s Inbox ticks while
/// offline or token-expired) so the first failure logs immediately and subsequent identical
/// failures log at most once per `cooldown`, while recovery resets the state.
pub struct ErrorCooldown {
    cooldown: Duration,
    last: HashMap<String, (String, Instant)>,
}

impl ErrorCooldown {
    pub fn new(cooldown: Duration) -> Self {
        Self {
            cooldown,
            last: HashMap::new(),
        }
    }

    /// Returns `true` if this error should be logged now.
    pub fn should_log(&mut self, key: &str, err: &str, now: Instant) -> bool {
        if let Some((prev_err, prev_at)) = self.last.get(key) {
            if prev_err == err && now.duration_since(*prev_at) < self.cooldown {
                return false;
            }
        }
        self.last
            .insert(key.to_string(), (err.to_string(), now));
        true
    }

    /// Marks `key` healthy; returns `true` if it had previously failed (so callers can log recovery).
    pub fn record_ok(&mut self, key: &str) -> bool {
        self.last.remove(key).is_some()
    }
}

/// Tracks live per-account OAuth expiration state so Account Information, Account Settings,
/// and Office Account can display `⚠ Sign-in expired` and a one-click `Sign In Again` CTA.
#[derive(Default)]
pub struct AccountAuthTracker {
    expired: HashMap<String, String>,
}

impl AccountAuthTracker {
    /// Marks `account_id` as having an expired/revoked sign-in. Returns `true` if newly
    /// marked or if the redacted reason changed.
    pub fn mark_expired(&mut self, account_id: &str, reason: &str) -> bool {
        let clean = redact_secrets(&sanitize_single_line(reason));
        match self.expired.get(account_id) {
            Some(prev) if prev == &clean => false,
            _ => {
                self.expired.insert(account_id.to_string(), clean);
                true
            }
        }
    }

    /// Clears any expired state for `account_id`. Returns `true` if it was previously expired.
    pub fn clear(&mut self, account_id: &str) -> bool {
        self.expired.remove(account_id).is_some()
    }

    /// Returns a deterministic snapshot of all currently expired accounts.
    pub fn snapshot(&self) -> Vec<AccountAuthState> {
        let mut out: Vec<AccountAuthState> = self
            .expired
            .iter()
            .map(|(account_id, error)| AccountAuthState {
                account_id: account_id.clone(),
                auth_expired: true,
                error: error.clone(),
            })
            .collect();
        out.sort_by(|a, b| a.account_id.cmp(&b.account_id));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn temp_log_path(tag: &str) -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "oo_app_log_{tag}_{}_{}",
            std::process::id(),
            n
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp log dir");
        dir.join("openoutlook-rust.log")
    }

    #[test]
    fn redacts_bearer_json_and_query_secrets() {
        let raw = concat!(
            "Authorization: Bearer ya29.super-secret-token-123 ",
            "{\"access_token\":\"at_secret\",\"refresh_token\": \"rt_secret\",",
            "\"client_secret\":\"cs_999\",\"error\":\"invalid_grant\"} ",
            "url?refresh_token=abc123&code_verifier=xyz789&ok=1"
        );
        let cleaned = redact_secrets(raw);
        assert!(!cleaned.contains("ya29.super-secret-token-123"));
        assert!(!cleaned.contains("at_secret"));
        assert!(!cleaned.contains("rt_secret"));
        assert!(!cleaned.contains("cs_999"));
        assert!(!cleaned.contains("abc123"));
        assert!(!cleaned.contains("xyz789"));
        assert!(cleaned.contains("Bearer [REDACTED]"));
        assert!(cleaned.contains("\"access_token\":\"[REDACTED]\""));
        assert!(cleaned.contains("\"refresh_token\": \"[REDACTED]\""));
        assert!(cleaned.contains("\"client_secret\":\"[REDACTED]\""));
        assert!(cleaned.contains("invalid_grant"));
        assert!(cleaned.contains("refresh_token=[REDACTED]&code_verifier=[REDACTED]&ok=1"));
    }

    #[test]
    fn appends_rotates_reads_recent_and_clears() {
        let path = temp_log_path("rotate");
        let dir = path.parent().unwrap().to_path_buf();
        let logger = AppLogger::with_max_bytes(path.clone(), 1024);

        for i in 0..30 {
            logger.append(
                if i % 3 == 0 { "err" } else { "ok" },
                "sync",
                &format!("Sync pass #{i}: {}", "x".repeat(60)),
            );
        }

        let backup = PathBuf::from(format!("{}.1", path.display()));
        assert!(backup.exists(), "expected rotated .log.1 backup file");
        assert!(path.exists(), "expected active log file");

        let snap = logger.read_recent(10);
        assert_eq!(snap.entries.len(), 10);
        assert_eq!(snap.entries.last().unwrap().source, "sync");
        assert!(snap.entries.last().unwrap().message.contains("Sync pass #29"));

        logger.clear().expect("clear log");
        assert!(!backup.exists());
        assert!(logger.read_recent(10).entries.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn detects_auth_expired_vs_offline_errors() {
        assert!(is_auth_expired_error(
            "Token refresh failed: OAuth token refresh failed (HTTP 400): {\"error\":\"invalid_grant\",\"error_description\":\"Token has been expired or revoked.\"}"
        ));
        assert!(is_auth_expired_error(
            "Token refresh failed: account 'google:a@gmail.com' is not signed in"
        ));
        assert!(is_auth_expired_error("Gmail API error (status 401): Unauthorized"));
        assert!(is_auth_expired_error(
            "AADSTS700082: The refresh token has expired due to inactivity."
        ));

        assert!(!is_auth_expired_error(
            "Token refresh failed: error sending request for url (https://oauth2.googleapis.com/token): dns error"
        ));
        assert!(!is_auth_expired_error(
            "Failed listing Gmail labels: operation timed out"
        ));
    }

    #[test]
    fn summarizes_sync_status_for_auth_offline_and_mixed() {
        assert_eq!(
            summarize_sync_status(1, 1, &["me@gmail.com".to_string()]),
            "⚠ Sign-in expired (me@gmail.com) — click for log"
        );
        assert_eq!(
            summarize_sync_status(
                0,
                2,
                &["a@gmail.com".to_string(), "b@hotmail.com".to_string()]
            ),
            "⚠ Sign-in expired (a@gmail.com +1) — click for log"
        );
        assert_eq!(
            summarize_sync_status(0, 2, &[]),
            "⚠ Offline — unable to reach mail server"
        );
        assert_eq!(
            summarize_sync_status(1, 1, &[]),
            "⚠ Synced with errors — click for log"
        );
        assert_eq!(summarize_sync_status(2, 0, &[]), "✓ Up to date");
    }

    #[test]
    fn error_cooldown_deduplicates_until_change_or_recovery() {
        let mut cd = ErrorCooldown::new(Duration::from_secs(300));
        let t0 = Instant::now();
        assert!(cd.should_log("gm:inbox", "invalid_grant", t0));
        assert!(!cd.should_log("gm:inbox", "invalid_grant", t0 + Duration::from_secs(32)));
        // Different error logs immediately
        assert!(cd.should_log("gm:inbox", "dns error", t0 + Duration::from_secs(64)));
        // After cooldown expires, same error logs again
        assert!(cd.should_log("gm:inbox", "dns error", t0 + Duration::from_secs(400)));
        // Recovery clears state and reports prior failure
        assert!(cd.record_ok("gm:inbox"));
        assert!(!cd.record_ok("gm:inbox"));
        // Next error logs immediately again
        assert!(cd.should_log("gm:inbox", "dns error", t0 + Duration::from_secs(401)));
    }

    #[test]
    fn account_auth_tracker_marks_redacts_and_clears() {
        let mut tr = AccountAuthTracker::default();
        assert!(tr.snapshot().is_empty());
        assert!(tr.mark_expired(
            "google:a@gmail.com",
            "Token refresh failed Bearer secret123 invalid_grant"
        ));
        // Repeated identical error is a no-op
        assert!(!tr.mark_expired(
            "google:a@gmail.com",
            "Token refresh failed Bearer secret123 invalid_grant"
        ));
        let snap = tr.snapshot();
        assert_eq!(snap.len(), 1);
        assert!(snap[0].auth_expired);
        assert!(!snap[0].error.contains("secret123"));
        assert!(snap[0].error.contains("Bearer [REDACTED]"));
        assert!(tr.clear("google:a@gmail.com"));
        assert!(!tr.clear("google:a@gmail.com"));
        assert!(tr.snapshot().is_empty());
    }
}
