//! Persistent UI layout & view preferences (moved from browser `localStorage`).
//!
//! Stored atomically in `openoutlook-rust-ui-state.json` so all desktop windows
//! (main, compose, reader, reminders) share one consistent source of truth.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::paths::ensure_private_dir;

const MAX_UI_STATE_BYTES: u64 = 1024 * 1024;

pub use oo_ipc::{
    LIST_COLUMN_KEYS, LIST_COLUMN_MAX_WIDTH, LIST_COLUMN_MIN_WIDTH, LIST_DEFAULT_VISIBLE,
};

pub const WINDOW_MIN_WIDTH: u32 = 960;
pub const WINDOW_MIN_HEIGHT: u32 = 620;
const WINDOW_MAX_DIM: u32 = 16_384;
/// Windows reports minimized windows around `(-32000, -32000)`.
const WINDOW_COORD_MIN: i32 = -16_000;
const WINDOW_COORD_MAX: i32 = 32_000;

/// Saved OS window geometry in physical pixels (matches Tauri's `PhysicalPosition`/`PhysicalSize`
/// and `Monitor::position`/`Monitor::size` across mixed-DPI multi-monitor setups).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowGeometry {
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}

impl Default for WindowGeometry {
    fn default() -> Self {
        Self {
            x: None,
            y: None,
            width: 1440,
            height: 900,
            maximized: false,
        }
    }
}

impl WindowGeometry {
    pub fn sanitized(mut self) -> Self {
        self.width = self.width.clamp(WINDOW_MIN_WIDTH, WINDOW_MAX_DIM);
        self.height = self.height.clamp(WINDOW_MIN_HEIGHT, WINDOW_MAX_DIM);
        let valid_x = self
            .x
            .filter(|&v| (WINDOW_COORD_MIN..=WINDOW_COORD_MAX).contains(&v));
        let valid_y = self
            .y
            .filter(|&v| (WINDOW_COORD_MIN..=WINDOW_COORD_MAX).contains(&v));
        match (valid_x, valid_y) {
            (Some(x), Some(y)) => {
                self.x = Some(x);
                self.y = Some(y);
            }
            _ => {
                self.x = None;
                self.y = None;
            }
        }
        self
    }
}

/// Physical-pixel bounding rectangle of an attached monitor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Validates and clamps a saved [`WindowGeometry`] against the currently attached monitors.
/// If the saved `(x, y)` no longer places at least a draggable top-bar region on any monitor
/// (e.g. a secondary display was unplugged), clears `(x, y)` so the OS centers the window on
/// the primary monitor while preserving `width`, `height` (clamped), and `maximized`.
pub fn validate_window_geometry(
    saved: &WindowGeometry,
    monitors: &[MonitorRect],
) -> WindowGeometry {
    let mut g = saved.clone().sanitized();
    if monitors.is_empty() {
        return g;
    }
    if let (Some(x), Some(y)) = (g.x, g.y) {
        let wx0 = i64::from(x);
        let wy0 = i64::from(y);
        let wx1 = wx0 + i64::from(g.width);
        let wy1 = wy0 + i64::from(g.height);
        // Find a monitor that contains a usable portion of the window AND keeps the title bar reachable.
        let matching = monitors.iter().find(|m| {
            let mx0 = i64::from(m.x);
            let my0 = i64::from(m.y);
            let mx1 = mx0 + i64::from(m.width);
            let my1 = my0 + i64::from(m.height);
            let overlap_w = wx1.min(mx1) - wx0.max(mx0);
            let overlap_h = wy1.min(my1) - wy0.max(my0);
            let title_visible = wy0 >= my0 - 16 && wy0 <= my1 - 48;
            overlap_w >= 120 && overlap_h >= 60 && title_visible
        });
        if let Some(m) = matching {
            let max_w = m.width.max(WINDOW_MIN_WIDTH.min(m.width));
            let max_h = m.height.max(WINDOW_MIN_HEIGHT.min(m.height));
            g.width = g.width.min(max_w);
            g.height = g.height.min(max_h);
            return g;
        }
        // Saved position is off-screen (e.g. disconnected monitor): fall back to OS placement.
        g.x = None;
        g.y = None;
    }
    let primary = monitors[0];
    if primary.width > 0 {
        g.width = g.width.min(primary.width);
    }
    if primary.height > 0 {
        g.height = g.height.min(primary.height);
    }
    g
}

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
    /// Folder Pane display mode: `"normal"` (default), `"condensed"`, or `"off"`.
    pub folder_pane_mode: String,
    pub collapsed_stores: Vec<String>,
    pub collapsed_folders: Vec<String>,
    pub calendar_mode: String,
    pub people_mode: String,
    /// Message-list column order (keys from [`LIST_COLUMN_KEYS`]); empty = default.
    pub list_columns: Vec<String>,
    /// Message-list column widths in px, for columns the user resized.
    pub list_column_widths: BTreeMap<String, u32>,
    /// Columns chosen in the Field Chooser; empty = [`LIST_DEFAULT_VISIBLE`].
    /// Always includes `subject` and `folder` (shown only in search results).
    pub list_visible_columns: Vec<String>,
    /// Saved main OS window position, size, and maximized flag.
    pub main_window: Option<WindowGeometry>,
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
            folder_pane_mode: "normal".into(),
            collapsed_stores: Vec::new(),
            collapsed_folders: Vec::new(),
            calendar_mode: "month".into(),
            people_mode: "people".into(),
            list_columns: Vec::new(),
            list_column_widths: BTreeMap::new(),
            list_visible_columns: Vec::new(),
            main_window: None,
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
    pub folder_pane_mode: Option<String>,
    pub collapsed_stores: Option<Vec<String>>,
    pub collapsed_folders: Option<Vec<String>>,
    pub calendar_mode: Option<String>,
    pub people_mode: Option<String>,
    pub list_columns: Option<Vec<String>>,
    pub list_column_widths: Option<BTreeMap<String, u32>>,
    pub list_visible_columns: Option<Vec<String>>,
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
            "date" | "sender" | "subject" | "folder" | "size" | "unread" | "flagged" | "sent"
            | "to" | "cc" | "importance" | "conversation" | "message_class" => {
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
        self.folder_pane_mode = match self.folder_pane_mode.as_str() {
            "condensed" => "condensed".into(),
            "off" => "off".into(),
            _ => "normal".into(),
        };
        self.calendar_mode = match self.calendar_mode.as_str() {
            "day" | "workweek" | "week" | "month" => self.calendar_mode,
            _ => "month".into(),
        };
        self.people_mode = match self.people_mode.as_str() {
            "list" => "list".into(),
            _ => "people".into(),
        };
        self.list_columns = sanitize_list_columns(&self.list_columns);
        self.list_column_widths = self
            .list_column_widths
            .into_iter()
            .filter(|(k, _)| LIST_COLUMN_KEYS.contains(&k.as_str()))
            .map(|(k, w)| (k, w.clamp(LIST_COLUMN_MIN_WIDTH, LIST_COLUMN_MAX_WIDTH)))
            .collect();
        self.list_visible_columns = sanitize_visible_columns(&self.list_visible_columns);
        self.main_window = self.main_window.map(WindowGeometry::sanitized);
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
        if let Some(v) = patch.folder_pane_mode {
            self.folder_pane_mode = v;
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
        if let Some(v) = patch.list_columns {
            self.list_columns = v;
        }
        if let Some(v) = patch.list_column_widths {
            self.list_column_widths = v;
        }
        if let Some(v) = patch.list_visible_columns {
            self.list_visible_columns = v;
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

/// Keep known column keys once each, then append any missing ones in default
/// order. An empty list stays empty (meaning the default order).
pub fn sanitize_list_columns(cols: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in cols {
        if LIST_COLUMN_KEYS.contains(&c.as_str()) && !out.contains(c) {
            out.push(c.clone());
        }
    }
    if out.is_empty() {
        return out;
    }
    for k in LIST_COLUMN_KEYS {
        if !out.iter().any(|c| c == k) {
            out.push(k.to_string());
        }
    }
    out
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
            folder_pane_mode: Some("condensed".into()),
            ..Default::default()
        });
        assert_eq!(st.theme, "dark");
        assert_eq!(st.reader_zoom, 200);
        assert_eq!(st.sort_field, "date");
        assert_eq!(st.calendar_mode, "workweek");
        assert_eq!(st.people_mode, "list");
        assert_eq!(st.folders_width, Some(140));
        assert_eq!(st.folder_pane_mode, "condensed");
        st.apply_patch(UiStatePatch {
            folder_pane_mode: Some("bogus".into()),
            ..Default::default()
        });
        assert_eq!(st.folder_pane_mode, "normal");
        st.apply_patch(UiStatePatch {
            folder_pane_mode: Some("off".into()),
            ..Default::default()
        });
        assert_eq!(st.folder_pane_mode, "off");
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

    #[test]
    fn window_geometry_validates_multi_monitor_and_rejects_minimized() {
        let primary = MonitorRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let left_secondary = MonitorRect {
            x: -2560,
            y: 0,
            width: 2560,
            height: 1440,
        };

        // Valid position on negative-X left monitor is preserved.
        let saved_left = WindowGeometry {
            x: Some(-1800),
            y: Some(120),
            width: 1500,
            height: 920,
            maximized: false,
        };
        let v = validate_window_geometry(&saved_left, &[primary, left_secondary]);
        assert_eq!(v, saved_left);

        // When left monitor is unplugged, falls back to OS-centered placement and clamps size.
        let unplugged = validate_window_geometry(&saved_left, &[primary]);
        assert_eq!(unplugged.x, None);
        assert_eq!(unplugged.y, None);
        assert_eq!(unplugged.width, 1500);
        assert_eq!(unplugged.height, 920);

        // Windows minimized sentinel (-32000, -32000) is discarded by sanitize().
        let min_sentinel = WindowGeometry {
            x: Some(-32000),
            y: Some(-32000),
            width: 160,
            height: 28,
            maximized: false,
        }
        .sanitized();
        assert_eq!(min_sentinel.x, None);
        assert_eq!(min_sentinel.y, None);
        assert_eq!(min_sentinel.width, WINDOW_MIN_WIDTH);
        assert_eq!(min_sentinel.height, WINDOW_MIN_HEIGHT);

        // Maximized state is preserved across round-trip and validation.
        let max_saved = WindowGeometry {
            x: Some(100),
            y: Some(80),
            width: 1440,
            height: 900,
            maximized: true,
        };
        let v_max = validate_window_geometry(&max_saved, &[primary]);
        assert!(v_max.maximized);
        assert_eq!(v_max.x, Some(100));
    }
}

/// Known keys once each, in [`LIST_COLUMN_KEYS`] order, always with `subject`
/// and `folder`. An empty list stays empty (meaning the default set).
pub fn sanitize_visible_columns(cols: &[String]) -> Vec<String> {
    if !cols.iter().any(|c| LIST_COLUMN_KEYS.contains(&c.as_str())) {
        return Vec::new();
    }
    LIST_COLUMN_KEYS
        .iter()
        .filter(|k| matches!(**k, "subject" | "folder") || cols.iter().any(|c| c == *k))
        .map(|k| k.to_string())
        .collect()
}

#[cfg(test)]
mod list_column_tests {
    use super::*;

    #[test]
    fn column_order_is_cleaned_and_completed() {
        let got = sanitize_list_columns(&[
            "date".into(),
            "bogus".into(),
            "sender".into(),
            "date".into(),
        ]);
        assert_eq!(
            got,
            ["date", "sender", "subject", "folder", "size", "to", "cc", "sent", "importance", "conversation", "message_class"]
        );
        assert!(sanitize_list_columns(&[]).is_empty());
        assert!(sanitize_list_columns(&["bogus".into()]).is_empty());
    }

    #[test]
    fn column_patch_round_trips_and_clamps_widths() {
        let mut st = UiState::default();
        let patch: UiStatePatch = serde_json::from_value(serde_json::json!({
            "list_columns": ["size", "sender"],
            "list_column_widths": { "subject": 5, "date": 300, "nope": 99 }
        }))
        .unwrap();
        st.apply_patch(patch);
        assert_eq!(&st.list_columns[..5], ["size", "sender", "subject", "folder", "date"]);
        assert_eq!(st.list_columns.len(), LIST_COLUMN_KEYS.len());
        assert_eq!(st.list_column_widths.get("subject"), Some(&LIST_COLUMN_MIN_WIDTH));
        assert_eq!(st.list_column_widths.get("date"), Some(&300));
        assert!(!st.list_column_widths.contains_key("nope"));

        // Older state files without the fields still load.
        let old: UiState = serde_json::from_str(r#"{"theme":"dark"}"#).unwrap();
        assert!(old.list_columns.is_empty() && old.list_column_widths.is_empty());

        // Reset: empty order and widths.
        let reset: UiStatePatch = serde_json::from_value(serde_json::json!({
            "list_columns": [], "list_column_widths": {}
        }))
        .unwrap();
        st.apply_patch(reset);
        assert!(st.list_columns.is_empty() && st.list_column_widths.is_empty());
    }

    #[test]
    fn field_chooser_visible_columns() {
        // Chosen fields keep subject and folder, drop unknown keys, use column-key order.
        let got = sanitize_visible_columns(&["importance".into(), "sender".into(), "bogus".into(), "sender".into()]);
        assert_eq!(got, ["sender", "subject", "folder", "importance"]);
        assert!(sanitize_visible_columns(&[]).is_empty());
        assert!(sanitize_visible_columns(&["bogus".into()]).is_empty());

        let mut st = UiState::default();
        st.apply_patch(serde_json::from_value(serde_json::json!({
            "list_visible_columns": ["to", "date"], "sort_field": "importance"
        })).unwrap());
        assert_eq!(st.list_visible_columns, ["subject", "folder", "date", "to"]);
        assert_eq!(st.sort_field, "importance");
        st.apply_patch(serde_json::from_value(serde_json::json!({ "list_visible_columns": [] })).unwrap());
        assert!(st.list_visible_columns.is_empty(), "reset to the default set");
    }
}