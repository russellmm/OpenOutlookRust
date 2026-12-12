//! Atomic `0600` persistent custom user dictionary (`openoutlook-rust-custom-dict.txt`).

use std::collections::{BTreeSet, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

use oo_domain::ensure_private_dir;

const MAX_DICT_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, Default)]
pub struct CustomDictionary {
    words: BTreeSet<String>,
    lower: HashSet<String>,
}

impl CustomDictionary {
    pub fn load_or_default(path: &Path) -> Self {
        let Ok(meta) = fs::metadata(path) else {
            return Self::default();
        };
        if meta.len() > MAX_DICT_BYTES {
            return Self::default();
        }
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        let mut dict = Self::default();
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            dict.insert(trimmed);
        }
        dict
    }

    /// Inserts a word (trimmed, non-empty). Returns `true` if newly added.
    pub fn insert(&mut self, word: &str) -> bool {
        let trimmed = word.trim();
        if trimmed.is_empty() || trimmed.len() > 128 {
            return false;
        }
        let key = trimmed.to_lowercase();
        if self.lower.contains(&key) {
            return false;
        }
        self.lower.insert(key);
        self.words.insert(trimmed.to_string());
        true
    }

    pub fn contains(&self, word: &str) -> bool {
        let trimmed = word.trim();
        if trimmed.is_empty() {
            return false;
        }
        self.lower.contains(&trimmed.to_lowercase())
    }

    pub fn words(&self) -> Vec<String> {
        self.words.iter().cloned().collect()
    }

    pub fn len(&self) -> usize {
        self.words.len()
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    pub fn save_atomic(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            ensure_private_dir(parent)?;
        }
        let mut buf = String::new();
        buf.push_str("# OpenOutlookRust custom spelling dictionary (one word per line)\n");
        for w in &self.words {
            buf.push_str(w);
            buf.push('\n');
        }
        let tmp = path.with_extension("txt.tmp");
        {
            let mut opts = OpenOptions::new();
            opts.write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut file = opts.open(&tmp)?;
            file.write_all(buf.as_bytes())?;
            file.sync_all()?;
        }
        fs::rename(&tmp, path)?;
        Ok(())
    }
}
