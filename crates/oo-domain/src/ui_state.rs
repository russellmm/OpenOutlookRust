//! Persistent UI layout & view preferences (moved from browser `localStorage`).
//!
//! Stored atomically in `openoutlook-rust-ui-state.json` so all desktop windows
//! (main, compose, reader, reminders) share one consistent source of truth.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::paths::ensure_private_dir;

const MAX_UI_STATE_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiState {
    pub theme: String,
    pub list_density: String,
    pub sort_field: String,
    pub sort_dir: String,
    pub group_by_date: bool,
    pub reader_zoom: u16,
    pub folders_width: Option<u32>,
    pub list_width: Option<u32>,
    pub collapsed_stores: Vec<String>,
    pub collapsed_folders: Vec<String>,
    pub calendar_mode: String,
    pub people_mode: String,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            theme: "light".into(),
            list_density: "grid".into(),
            sort_field: "date".into(),
            sort_dir: "desc".into(),
            group_by_date: true,
            reader_zoom: 100,
            folders_width: None,
            list_width: None,
            collapsed_stores: Vec::new(),
            collapsed_folders: Vec::new(),
            calendar_mode: "month".into(),
            people_mode: "people".into(),
        }
    }
}

/// Partial update payload applied to [`UiState`] via `update_ui_state`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct UiStatePatch {
    pub theme: Option<String>,
    pub list_density: Option<String>,
    pub sort_field: Option<String>,
    pub sort_dir: Option<String>,
    pub group_by_date: Option<bool>,
    pub reader_zoom: Option<u16>,
    pub folders_width: Option<u32>,
    pub list_width: Option<u32>,
    pub collapsed_stores: Option<Vec<String>>,
    pub collapsed_folders: Option<Vec<String>>,
    pub calendar_mode: Option<String>,
    pub people_mode: Option<String>,
}

impl UiState {
    pub fn sanitized(mut self) -> Self {
        self.theme = match self.theme.as_str() {
            "dark" => "dark".into(),
            _ => "light".into(),
        };
        self.list_density = match self.list_density.as_str() {
            "compact" => "compact".into(),
            _ => "grid".into(),
        };
        self.sort_field = match self.sort_field.as_str() {
            "date" | "sender" | "subject" | "folder" | "size" | "unread" | "flagged" => {
                self.sort_field
            }
            _ => "date".into(),
        };
        self.sort_dir = match self.sort_dir.as_str() {
            "asc" => "asc".into(),
            _ => "desc".into(),
        };
        self.reader_zoom = self.reader_zoom.clamp(50, 200);
        self.folders_width = self.folders_width.map(|w| w.clamp(140, 600));
        self.list_width = self.list_width.map(|w| w.clamp(220, 1400));
        self.calendar_mode = match self.calendar_mode.as_str() {
            "day" | "workweek" | "week" | "month" => self.calendar_mode,
            _ => "month".into(),
        };
        self.people_mode = match self.people_mode.as_str() {
            "list" => "list".into(),
            _ => "people".into(),
        };
        self
    }

    pub fn apply_patch(&mut self, patch: UiStatePatch) {
        if let Some(v) = patch.theme {
            self.theme = v;
        }
        if let Some(v) = patch.list_density {
            self.list_density = v;
        }
        if let Some(v) = patch.sort_field {
            self.sort_field = v;
        }
        if let Some(v) = patch.sort_dir {
            self.sort_dir = v;
        }
        if let Some(v) = patch.group_by_date {
            self.group_by_date = v;
        }
        if let Some(v) = patch.reader_zoom {
            self.reader_zoom = v;
        }
        if let Some(v) = patch.folders_width {
            self.folders_width = Some(v);
        }
        if let Some(v) = patch.list_width {
            self.list_width = Some(v);
        }
        if let Some(v) = patch.collapsed_stores {
            self.collapsed_stores = v;
        }
        if let Some(v) = patch.collapsed_folders {
            self.collapsed_folders = v;
        }
        if let Some(v) = patch.calendar_mode {
            self.calendar_mode = v;
        }
        if let Some(v) = patch.people_mode {
            self.people_mode = v;
        }
        *self = self.clone().sanitized();
    }

    pub fn load_or_default(path: &Path) -> Self {
        let Ok(meta) = fs::metadata(path) else {
            return Self::default();
        };
        if meta.len() > MAX_UI_STATE_BYTES {
            return Self::default();
        }
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str::<Self>(&raw)
            .map(Self::sanitized)
            .unwrap_or_default()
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_and_patch() {
        let mut st = UiState::default();
        st.apply_patch(UiStatePatch {
            theme: Some("dark".into()),
            reader_zoom: Some(999),
            sort_field: Some("bogus".into()),
            calendar_mode: Some("workweek".into()),
            people_mode: Some("list".into()),
            folders_width: Some(50),
            ..Default::default()
        });
        assert_eq!(st.theme, "dark");
        assert_eq!(st.reader_zoom, 200);
        assert_eq!(st.sort_field, "date");
        assert_eq!(st.calendar_mode, "workweek");
        assert_eq!(st.people_mode, "list");
        assert_eq!(st.folders_width, Some(140));
    }

    #[test]
    fn roundtrip_file() {
        let path = std::env::temp_dir().join(format!("oo-ui-state-test-{}.json", std::process::id()));
        let _ = fs::remove_file(&path);
        let st = UiState {
            theme: "dark".into(),
            collapsed_stores: vec!["acct:1".into()],
            ..Default::default()
        };
        st.save_atomic(&path).expect("save");
        let loaded = UiState::load_or_default(&path);
        assert_eq!(loaded, st);
        let _ = fs::remove_file(&path);
    }
}
