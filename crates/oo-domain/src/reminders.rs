use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::paths::ensure_private_dir;

const MAX_REMINDERS_STATE_BYTES: u64 = 512 * 1024;
const RETENTION_SECS: i64 = 120 * 86_400; // prune dismissed/snoozed keys older than 120 days

/// Persistent local reminder state (`openoutlook-rust-reminders-state.json`).
///
/// Tracks locally dismissed reminder keys and active snooze deadlines so dismissed or snoozed
/// items do not re-fire between Graph polls or across restarts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemindersStateStore {
    /// `reminder_key -> dismissed_at_unix`
    #[serde(default)]
    pub dismissed: HashMap<String, i64>,
    /// `reminder_key -> snoozed_until_unix`
    #[serde(default)]
    pub snoozed_until: HashMap<String, i64>,
}

impl RemindersStateStore {
    pub fn load_or_default(path: &Path) -> Self {
        let Ok(meta) = fs::metadata(path) else {
            return Self::default();
        };
        if meta.len() > MAX_REMINDERS_STATE_BYTES {
            return Self::default();
        }
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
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

    pub fn mark_dismissed(&mut self, key: impl Into<String>, now_unix: i64) {
        let k = key.into();
        self.snoozed_until.remove(&k);
        self.dismissed.insert(k, now_unix);
        self.prune_old(now_unix);
    }

    pub fn mark_snoozed(&mut self, key: impl Into<String>, until_unix: i64, now_unix: i64) {
        let k = key.into();
        self.dismissed.remove(&k);
        self.snoozed_until.insert(k, until_unix);
        self.prune_old(now_unix);
    }

    /// Returns `true` if the reminder is currently suppressed (dismissed or snoozed past `now_unix`).
    pub fn is_suppressed(&self, key: &str, now_unix: i64) -> bool {
        if self.dismissed.contains_key(key) {
            return true;
        }
        if let Some(&until) = self.snoozed_until.get(key) {
            if until > now_unix {
                return true;
            }
        }
        false
    }

    pub fn prune_old(&mut self, now_unix: i64) {
        let cutoff = now_unix.saturating_sub(RETENTION_SECS);
        self.dismissed.retain(|_, ts| *ts >= cutoff);
        self.snoozed_until.retain(|_, until| *until >= cutoff);
    }
}
