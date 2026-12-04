use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::paths::ensure_private_dir;

pub const MAX_FOLDER_ORDER_FILE_BYTES: u64 = 256 * 1024;
pub const MAX_FOLDER_ORDER_PARENTS: usize = 512;
pub const MAX_FOLDER_ORDER_CHILDREN: usize = 2048;
pub const MAX_FOLDER_ORDER_KEY_LEN: usize = 1024;

/// Persisted child-folder ordering (`openoutlook-rust-folder-order.json`).
///
/// Maps each stable parent key (e.g. `"<store_id>|<parent_nid>"`) to the ordered list of
/// child folder keys (e.g. `"<folder_nid>"` or normalized folder name). Unknown or newly created
/// folders naturally fall back to the end of their sibling group without ever breaking startup.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderOrderStore {
    #[serde(default)]
    pub orders: HashMap<String, Vec<String>>,
}

impl FolderOrderStore {
    pub fn load_or_default(path: &Path) -> Self {
        let Ok(meta) = fs::metadata(path) else {
            return Self::default();
        };
        if meta.len() > MAX_FOLDER_ORDER_FILE_BYTES {
            return Self::default();
        }
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        let Ok(parsed) = serde_json::from_str::<Self>(&raw) else {
            return Self::default();
        };
        parsed.sanitized()
    }

    pub fn sanitized(self) -> Self {
        let mut clean = HashMap::new();
        for (parent_key, children) in self.orders.into_iter().take(MAX_FOLDER_ORDER_PARENTS) {
            if !is_usable_parent_key(&parent_key) {
                continue;
            }
            let valid_children: Vec<String> = children
                .into_iter()
                .filter(|c| is_usable_child_key(c))
                .take(MAX_FOLDER_ORDER_CHILDREN)
                .collect();
            if !valid_children.is_empty() {
                clean.insert(parent_key, valid_children);
            }
        }
        Self { orders: clean }
    }

    pub fn save_atomic(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            ensure_private_dir(parent)?;
        }
        let clean = self.clone().sanitized();
        let json = serde_json::to_string_pretty(&clean)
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

    /// Sets the explicit sibling order under `parent_key`.
    pub fn set_order(&mut self, parent_key: impl Into<String>, child_keys: Vec<String>) {
        let pk = parent_key.into();
        if !is_usable_parent_key(&pk) {
            return;
        }
        let valid: Vec<String> = child_keys
            .into_iter()
            .filter(|k| is_usable_child_key(k))
            .take(MAX_FOLDER_ORDER_CHILDREN)
            .collect();
        if valid.is_empty() {
            self.orders.remove(&pk);
        } else {
            self.orders.insert(pk, valid);
        }
    }

    /// Returns the saved rank of `child_key` under `parent_key`, or `usize::MAX` if unranked.
    pub fn rank_of(&self, parent_key: &str, child_key: &str) -> usize {
        self.orders
            .get(parent_key)
            .and_then(|list| list.iter().position(|k| k == child_key))
            .unwrap_or(usize::MAX)
    }

    /// Stable-sorts `items` by saved sibling order for `parent_key`; unknown items retain their
    /// original relative order at the end.
    pub fn sort_siblings<T, F>(&self, parent_key: &str, items: &mut [T], key_fn: F)
    where
        F: Fn(&T) -> String,
    {
        if !self.orders.contains_key(parent_key) {
            return;
        }
        items.sort_by_key(|item| self.rank_of(parent_key, &key_fn(item)));
    }
}

fn is_usable_parent_key(key: &str) -> bool {
    key.len() <= MAX_FOLDER_ORDER_KEY_LEN && !key.chars().any(char::is_control)
}

fn is_usable_child_key(key: &str) -> bool {
    !key.is_empty() && key.len() <= MAX_FOLDER_ORDER_KEY_LEN && !key.chars().any(char::is_control)
}
