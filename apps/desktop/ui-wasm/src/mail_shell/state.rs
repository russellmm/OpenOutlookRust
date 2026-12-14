//! Shared core application state, DTOs, theme/zoom/splitters, floating popup/context
//! menus, classic ribbon & Backstage switching, and store/target selection helpers.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

use js_sys::{Function, Reflect};
use wasm_bindgen_futures::spawn_local;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{
    Element, HtmlButtonElement, HtmlElement, HtmlIFrameElement, HtmlSelectElement, MouseEvent,
    PointerEvent,
};

use crate::main_dialogs::{doc, get_el, set_hidden, set_input_val, set_text};
use crate::tauri::{self, ClosureBag};

thread_local! {
    static POPUP_CLOSURES: RefCell<ClosureBag> = RefCell::new(ClosureBag::default());
}

// ==================== SHARED DTO TYPES ====================

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FolderInfo {
    #[serde(default)]
    pub nid: u32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub unread_count: u32,
    #[serde(default)]
    pub total_count: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FolderNode {
    #[serde(default)]
    pub info: FolderInfo,
    #[serde(default)]
    pub children: Vec<FolderNode>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MountedStore {
    #[serde(default)]
    pub store_id: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub writable: bool,
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub ipm_root: u32,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub folders: Vec<FolderNode>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AccountInfo {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub sync_months: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MessageRow {
    #[serde(default)]
    pub nid: u32,
    #[serde(default)]
    pub store_id: Option<String>,
    #[serde(default)]
    pub folder_nid: Option<u32>,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub sender: String,
    #[serde(default)]
    pub sender_name: Option<String>,
    #[serde(default)]
    pub sender_email: Option<String>,
    #[serde(default)]
    pub received_iso: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub flags: u32,
    #[serde(default)]
    pub is_read: Option<bool>,
    #[serde(default)]
    pub has_attachments: bool,
    #[serde(default)]
    pub flag_status: u32,
    /// Field Chooser columns.
    #[serde(default, deserialize_with = "crate::tauri::null_as_default")]
    pub to: String,
    #[serde(default, deserialize_with = "crate::tauri::null_as_default")]
    pub cc: String,
    #[serde(default = "normal_importance")]
    pub importance: i32,
    #[serde(default, deserialize_with = "crate::tauri::null_as_default")]
    pub topic: String,
    #[serde(default, deserialize_with = "crate::tauri::null_as_default")]
    pub message_class: String,
    /// Client-side resolved store id (`row.store_id || active_store_id`).
    #[serde(skip)]
    pub resolved_store_id: String,
}

fn normal_importance() -> i32 {
    1
}

impl MessageRow {
    pub fn is_unread(&self) -> bool {
        if let Some(read) = self.is_read {
            !read
        } else {
            (self.flags & 0x01) == 0
        }
    }

    pub fn display_sender(&self) -> &str {
        if !self.sender.is_empty() {
            &self.sender
        } else if let Some(ref sn) = self.sender_name {
            if !sn.is_empty() {
                return sn;
            }
            self.sender_email.as_deref().unwrap_or("(Unknown)")
        } else {
            self.sender_email.as_deref().unwrap_or("(Unknown)")
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ArrangedItem {
    #[serde(default)]
    pub i: usize,
    #[serde(default)]
    pub date_text: String,
    #[serde(default, deserialize_with = "crate::tauri::null_as_default")]
    pub sent_text: String,
    #[serde(default)]
    pub location: String,
    #[serde(default)]
    pub size_text: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ArrangedGroup {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub start: usize,
    #[serde(default)]
    pub count: usize,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ArrangedList {
    #[serde(default)]
    pub items: Vec<ArrangedItem>,
    #[serde(default)]
    pub groups: Vec<ArrangedGroup>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ArrangedMessagesResp {
    #[serde(default)]
    pub rows: Vec<MessageRow>,
    #[serde(default)]
    pub arranged: ArrangedList,
    #[serde(default)]
    pub junk_role: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AttachmentInfo {
    #[serde(default)]
    pub index: usize,
    #[serde(default)]
    pub filename: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub hidden: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct SanitizeStatsDto {
    #[serde(default)]
    pub phishing_warning: Option<String>,
    #[serde(default)]
    pub remote_images_blocked: u32,
    #[serde(default)]
    pub inline_images_resolved: u32,
    #[serde(default)]
    pub remote_images_loaded: u32,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct JunkVerdictDto {
    #[serde(default)]
    pub is_junk: bool,
    #[serde(default)]
    pub score: i32,
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RenderedMessage {
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub sender_name: String,
    #[serde(default)]
    pub sender_email: String,
    #[serde(default)]
    pub from_display: String,
    #[serde(default)]
    pub avatar_initials: String,
    #[serde(default)]
    pub avatar_color: String,
    #[serde(default)]
    pub to: String,
    #[serde(default)]
    pub received_iso: String,
    #[serde(default)]
    pub sent_iso: String,
    #[serde(default)]
    pub formatted_date: String,
    #[serde(default)]
    pub safe_html: String,
    #[serde(default)]
    pub plain_text: String,
    #[serde(default)]
    pub remote_loaded: bool,
    #[serde(default)]
    pub attachments: Vec<AttachmentInfo>,
    #[serde(default)]
    pub attachment_size_texts: Vec<String>,
    #[serde(default)]
    pub stats: Option<SanitizeStatsDto>,
    #[serde(default)]
    pub junk_verdict: Option<JunkVerdictDto>,
}

pub use oo_ipc::EnvInfo;

#[derive(Debug, Clone, Default, Deserialize)]
pub struct UiStateDto {
    #[serde(default)]
    pub theme: String,
    #[serde(default)]
    pub list_density: String,
    #[serde(default)]
    pub sort_field: String,
    #[serde(default)]
    pub sort_dir: String,
    #[serde(default)]
    pub group_by_date: Option<bool>,
    #[serde(default)]
    pub reader_zoom: Option<u32>,
    #[serde(default)]
    pub folders_width: Option<u32>,
    #[serde(default)]
    pub list_width: Option<u32>,
    #[serde(default)]
    pub folder_pane_mode: String,
    #[serde(default)]
    pub collapsed_stores: Vec<String>,
    #[serde(default)]
    pub collapsed_folders: Vec<String>,
    #[serde(default)]
    pub list_columns: Vec<String>,
    #[serde(default)]
    pub list_column_widths: BTreeMap<String, u32>,
    #[serde(default)]
    pub list_visible_columns: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ArrangeOpts {
    pub sort_field: String,
    pub sort_dir: String,
    pub filter: String,
    pub group_by_date: bool,
}

#[derive(Debug, Clone)]
pub struct FlatFolderEntry {
    pub nid: u32,
    pub name: String,
    pub unread_count: u32,
    pub depth: usize,
    pub parent_key: String,
    pub child_key: String,
    pub has_children: bool,
}

// ==================== APPLICATION STATE ====================

pub struct AppShellState {
    pub mounted_stores: Vec<MountedStore>,
    pub connected_accounts: Vec<AccountInfo>,
    /// Live per-account OAuth expiry reasons (`account_id -> redacted error`) populated from `get_account_auth_states`.
    pub auth_expired: HashMap<String, String>,
    pub active_store_id: Option<String>,
    pub active_folder_nid: Option<u32>,
    pub active_folder_name: String,
    pub active_messages: Vec<MessageRow>,
    pub arranged_indices: Vec<usize>,
    pub arranged_meta: HashMap<usize, ArrangedItem>,
    pub arrange_seq: u32,
    pub active_msg_nid: Option<u32>,
    pub active_msg_store_id: Option<String>,
    pub active_rendered_msg: Option<RenderedMessage>,
    pub active_search_query: String,
    pub cached_env_info: Option<EnvInfo>,
    pub cached_app_settings: Option<Value>,

    // Preferences
    pub ui_theme: String,
    pub list_density: String,
    pub list_filter: String,
    pub sort_field: String,
    pub sort_dir: String,
    pub group_by_date: bool,
    pub show_plain_text: bool,
    pub reader_zoom: u32,
    pub saved_folders_width: Option<u32>,
    pub saved_list_width: Option<u32>,
    pub folder_pane_mode: String,
    pub list_columns: Vec<String>,
    pub list_column_widths: BTreeMap<String, u32>,
    pub list_visible_columns: Vec<String>,
    pub suppress_col_click_until: f64,
    pub active_folder_junk_role: Option<String>,

    // Selection, Spam, Collapses
    pub checked_nids: BTreeSet<u32>,
    pub spam_hit_nids: BTreeSet<u32>,
    pub spam_hit_reasons: HashMap<u32, String>,
    pub selection_anchor_nid: Option<u32>,
    pub collapsed_groups: BTreeSet<String>,
    pub collapsed_stores: BTreeSet<String>,
    pub collapsed_folders: BTreeSet<String>,

    // Reading pane & timers
    pub mark_read_timer: Option<i32>,
    pub read_seq: u32,
    pub shown_msg_nid: Option<u32>,
    pub shown_msg_store_id: Option<String>,

    // Ribbon / Views
    pub last_mail_ribbon_tab: String,
    pub active_main_view: String,

    // Suppression timestamps (ms from js_sys::Date::now())
    pub suppress_next_row_click_until: f64,
    pub suppress_next_context_menu_until: f64,
    pub suppress_next_folder_click_until: f64,
    pub suppress_next_root_click_until: f64,

    // Shift-arrow/drag last target
    pub shift_last_target_nid: Option<u32>,
    pub any_drag_active: bool,
}

impl Default for AppShellState {
    fn default() -> Self {
        Self {
            mounted_stores: Vec::new(),
            connected_accounts: Vec::new(),
            auth_expired: HashMap::new(),
            active_store_id: None,
            active_folder_nid: None,
            active_folder_name: String::new(),
            active_messages: Vec::new(),
            arranged_indices: Vec::new(),
            arranged_meta: HashMap::new(),
            arrange_seq: 0,
            active_msg_nid: None,
            active_msg_store_id: None,
            active_rendered_msg: None,
            active_search_query: String::new(),
            cached_env_info: None,
            cached_app_settings: None,
            ui_theme: "light".to_string(),
            list_density: "grid".to_string(),
            list_filter: "all".to_string(),
            sort_field: "date".to_string(),
            sort_dir: "desc".to_string(),
            group_by_date: true,
            show_plain_text: false,
            reader_zoom: 100,
            saved_folders_width: None,
            saved_list_width: None,
            folder_pane_mode: "normal".to_string(),
            list_columns: Vec::new(),
            list_column_widths: BTreeMap::new(),
            list_visible_columns: Vec::new(),
            suppress_col_click_until: 0.0,
            active_folder_junk_role: None,
            checked_nids: BTreeSet::new(),
            spam_hit_nids: BTreeSet::new(),
            spam_hit_reasons: HashMap::new(),
            selection_anchor_nid: None,
            collapsed_groups: BTreeSet::new(),
            collapsed_stores: BTreeSet::new(),
            collapsed_folders: BTreeSet::new(),
            mark_read_timer: None,
            read_seq: 0,
            shown_msg_nid: None,
            shown_msg_store_id: None,
            last_mail_ribbon_tab: "home".to_string(),
            active_main_view: "mail".to_string(),
            suppress_next_row_click_until: 0.0,
            suppress_next_context_menu_until: 0.0,
            suppress_next_folder_click_until: 0.0,
            suppress_next_root_click_until: 0.0,
            shift_last_target_nid: None,
            any_drag_active: false,
        }
    }
}

pub type ShellCtx = Rc<RefCell<AppShellState>>;

impl AppShellState {
    pub fn get_active_store(&self) -> Option<&MountedStore> {
        if let Some(ref sid) = self.active_store_id {
            if let Some(s) = self.mounted_stores.iter().find(|s| &s.store_id == sid) {
                return Some(s);
            }
        }
        self.mounted_stores.first()
    }

    pub fn get_store_by_id(&self, store_id: &str) -> Option<&MountedStore> {
        self.mounted_stores.iter().find(|s| s.store_id == store_id)
    }

    pub fn current_arrange_opts(&self) -> ArrangeOpts {
        ArrangeOpts {
            sort_field: self.sort_field.clone(),
            sort_dir: self.sort_dir.clone(),
            filter: self.list_filter.clone(),
            group_by_date: self.group_by_date,
        }
    }

    /// Targets for the spam info bar buttons: the ticked messages, or every
    /// flagged spam hit when nothing is ticked.
    pub fn spam_bar_target_nids(&self) -> Vec<u32> {
        if !self.checked_nids.is_empty() {
            self.checked_nids.iter().copied().collect()
        } else {
            self.spam_hit_nids.iter().copied().collect()
        }
    }

    pub fn get_effective_target_nids(&self) -> Vec<u32> {
        if !self.checked_nids.is_empty() {
            return self.checked_nids.iter().copied().collect();
        }
        if let Some(nid) = self.active_msg_nid {
            return vec![nid];
        }
        Vec::new()
    }

    pub fn get_effective_target_store_id(&self) -> Option<String> {
        if !self.checked_nids.is_empty() {
            for nid in &self.checked_nids {
                if let Some(row) = self.active_messages.iter().find(|r| r.nid == *nid) {
                    if !row.resolved_store_id.is_empty() {
                        return Some(row.resolved_store_id.clone());
                    }
                    if let Some(ref sid) = row.store_id {
                        if !sid.is_empty() {
                            return Some(sid.clone());
                        }
                    }
                }
            }
            return self
                .active_store_id
                .clone()
                .or_else(|| self.active_msg_store_id.clone());
        }
        self.active_msg_store_id
            .clone()
            .or_else(|| self.active_store_id.clone())
    }

    pub fn get_effective_targets_by_store(&self) -> BTreeMap<String, Vec<u32>> {
        let mut by_store: BTreeMap<String, Vec<u32>> = BTreeMap::new();
        if !self.checked_nids.is_empty() {
            for nid in &self.checked_nids {
                let row_sid = self
                    .active_messages
                    .iter()
                    .find(|r| r.nid == *nid)
                    .and_then(|r| {
                        if !r.resolved_store_id.is_empty() {
                            Some(r.resolved_store_id.clone())
                        } else {
                            r.store_id.clone()
                        }
                    });
                let sid = row_sid
                    .or_else(|| self.active_store_id.clone())
                    .or_else(|| self.active_msg_store_id.clone());
                if let Some(s) = sid {
                    by_store.entry(s).or_default().push(*nid);
                }
            }
            return by_store;
        }
        if let Some(nid) = self.active_msg_nid {
            let sid = self
                .active_msg_store_id
                .clone()
                .or_else(|| self.active_store_id.clone());
            if let Some(s) = sid {
                by_store.entry(s).or_default().push(nid);
            }
        }
        by_store
    }

    pub fn build_dialog_snapshot(&self) -> Value {
        let active_msg = self.active_rendered_msg.as_ref().map(|m| {
            json!({
                "subject": m.subject,
                "attachments": m.attachments,
            })
        });
        let env_info = self.cached_env_info.as_ref().map(|e| {
            json!({
                "app_version": e.app_version,
                "build_revision": e.revision_str(),
                "build_timestamp": e.build_timestamp,
                "openpst_version": e.openpst_version,
                "os": e.os,
                "arch": e.arch,
                "xdg_session_type": e.xdg_session(),
            })
        });
        json!({
            "active_store_id": self.active_store_id,
            "active_folder_nid": self.active_folder_nid,
            "active_folder_name": self.active_folder_name,
            "active_msg_store_id": self.active_msg_store_id,
            "active_msg_nid": self.active_msg_nid,
            "active_rendered_msg": active_msg,
            "connected_accounts": self.connected_accounts,
            "auth_expired": self.auth_expired,
            "mounted_stores": self.mounted_stores,
            "ui_theme": self.ui_theme,
            "cached_env_info": env_info,
            "cached_app_settings": self.cached_app_settings,
        })
    }
}

// ==================== SHARED HELPERS ====================

pub fn flatten_folders(
    nodes: &[FolderNode],
    depth: usize,
    out: &mut Vec<FlatFolderEntry>,
    store_id: &str,
    parent_nid: u32,
) {
    let parent_key = format!("{store_id}|{parent_nid}");
    for n in nodes {
        let child_key = n.info.nid.to_string();
        let has_children = !n.children.is_empty();
        out.push(FlatFolderEntry {
            nid: n.info.nid,
            name: n.info.name.clone(),
            unread_count: n.info.unread_count,
            depth,
            parent_key: parent_key.clone(),
            child_key,
            has_children,
        });
        if has_children {
            flatten_folders(&n.children, depth + 1, out, store_id, n.info.nid);
        }
    }
}

pub fn find_folder_in_store(store: &MountedStore, name_lower: &str) -> Option<FlatFolderEntry> {
    let mut flat = Vec::new();
    flatten_folders(&store.folders, 0, &mut flat, &store.store_id, store.ipm_root);
    flat.into_iter()
        .find(|f| f.name.to_ascii_lowercase() == name_lower)
}

pub fn format_bytes_mail(n: u64) -> String {
    if n == 0 {
        return String::new();
    }
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{} KB", ((n as f64) / 1024.0).round() as u64)
    } else if n < 1024 * 1024 * 1024 {
        let mb = (n as f64) / (1024.0 * 1024.0);
        if mb >= 100.0 {
            format!("{} MB", mb.round() as u64)
        } else {
            format!("{mb:.1} MB")
        }
    } else {
        format!("{:.1} GB", (n as f64) / (1024.0 * 1024.0 * 1024.0))
    }
}

/// Bring a message row into view the way Outlook does: scroll only when the row is
/// off screen, and only as far as needed. A plain `scroll_into_view()` aligns the
/// row with the top of the list, so arrowing down pushed the newest mail out of sight.
pub fn scroll_row_into_view(row: &web_sys::Element) {
    let opts = web_sys::ScrollIntoViewOptions::new();
    opts.set_block(web_sys::ScrollLogicalPosition::Nearest);
    row.scroll_into_view_with_scroll_into_view_options(&opts);
}

pub fn set_status(msg: &str) {
    set_text("status-left", msg);
}

pub fn set_sync_status(txt: &str) {
    if let Some(el) = get_el::<Element>("status-sync") {
        el.set_text_content(Some(txt));
        let cls = if txt.starts_with('⚠') && txt.to_ascii_lowercase().contains("sign-in") {
            "status-sync-btn status-sync-err"
        } else if txt.starts_with('⚠') {
            "status-sync-btn status-sync-warn"
        } else {
            "status-sync-btn status-sync-ok"
        };
        el.set_class_name(cls);
    }
}

const MAX_DIAG_LOG_DOM_LINES: u32 = 500;

fn append_diag_line_raw(text: &str, level: &str) {
    if let (Some(diag), Some(d)) = (get_el::<Element>("diag-log"), doc()) {
        if let Ok(div) = d.create_element("div") {
            div.set_class_name(&format!("log-line {level}"));
            div.set_text_content(Some(text));
            let _ = diag.append_child(&div);
            while diag.child_element_count() > MAX_DIAG_LOG_DOM_LINES {
                if let Some(first) = diag.first_element_child() {
                    let _ = diag.remove_child(&first);
                } else {
                    break;
                }
            }
            diag.set_scroll_top(diag.scroll_height());
        }
    }
}

pub fn append_app_log_entry(entry: &oo_ipc::AppLogEntry) {
    let ts_part = if entry.ts.is_empty() {
        String::new()
    } else {
        format!("[{}] ", entry.ts)
    };
    let src_part = if entry.source.is_empty() {
        String::new()
    } else {
        format!("[{}] ", entry.source)
    };
    let lvl = match entry.level.as_str() {
        "ok" | "warn" | "err" => entry.level.as_str(),
        _ => "info",
    };
    append_diag_line_raw(&format!("{ts_part}{src_part}{}", entry.message), lvl);
}

pub async fn refresh_app_log_async() {
    #[derive(Serialize)]
    struct LimitArg {
        limit: usize,
    }
    if let Ok(snap) = tauri::invoke::<_, oo_ipc::AppLogSnapshot>(
        "get_app_log",
        &LimitArg { limit: 300 },
    )
    .await
    {
        if !snap.path.is_empty() {
            set_text("diag-log-path", &format!("Log file: {}", snap.path));
        }
        if let Some(diag) = get_el::<Element>("diag-log") {
            diag.set_inner_html("");
        }
        for entry in &snap.entries {
            append_app_log_entry(entry);
        }
    }
}

pub fn refresh_app_log() {
    spawn_local(async move {
        refresh_app_log_async().await;
    });
}

pub fn log(msg: &str, level: &str) {
    let ts = js_sys::Date::new_0()
        .to_locale_time_string("en-US")
        .as_string()
        .unwrap_or_default();
    append_diag_line_raw(&format!("[{ts}] {msg}"), level);
    set_status(msg);
}

pub fn persist_ui_state(patch: Value) {
    spawn_local(async move {
        let _ = tauri::invoke_unit("update_ui_state", &json!({ "patch": patch })).await;
    });
}

pub fn save_collapsed_stores(ctx: &ShellCtx) {
    let list: Vec<String> = ctx.borrow().collapsed_stores.iter().cloned().collect();
    persist_ui_state(json!({ "collapsed_stores": list }));
}

pub fn save_collapsed_folders(ctx: &ShellCtx) {
    let list: Vec<String> = ctx.borrow().collapsed_folders.iter().cloned().collect();
    persist_ui_state(json!({ "collapsed_folders": list }));
}

pub fn apply_theme(ctx: &ShellCtx, theme: &str, persist: bool) {
    let clean = if theme == "dark" { "dark" } else { "light" };
    ctx.borrow_mut().ui_theme = clean.to_string();
    if let Some(root) = doc().and_then(|d| d.document_element()) {
        if clean == "dark" {
            let _ = root.set_attribute("data-theme", "dark");
        } else {
            let _ = root.remove_attribute("data-theme");
        }
    }
    if persist {
        persist_ui_state(json!({ "theme": clean }));
    }
    set_text("theme-top-label", if clean == "dark" { "Dark" } else { "Light" });
    if let Some(bs_sel) = get_el::<HtmlSelectElement>("bs-theme-select") {
        if bs_sel.value() != clean {
            bs_sel.set_value(clean);
        }
    }
}

pub fn apply_text_size(size: &str) {
    let clean = match size {
        "small" | "large" => size,
        _ => "normal",
    };
    if let Some(root) = doc().and_then(|d| d.document_element()) {
        if clean == "normal" {
            let _ = root.remove_attribute("data-text-size");
        } else {
            let _ = root.set_attribute("data-text-size", clean);
        }
    }
}

pub fn apply_runtime_options(ctx: &ShellCtx, settings: Value) {
    let theme_opt = settings
        .get("options")
        .and_then(|o| o.get("theme"))
        .and_then(|v| v.as_str())
        .map(String::from);
    let text_size = settings
        .get("options")
        .and_then(|o| o.get("text_size"))
        .and_then(|v| v.as_str())
        .unwrap_or("normal")
        .to_string();
    let search_scope = settings
        .get("options")
        .and_then(|o| o.get("default_search_scope"))
        .and_then(|v| v.as_str())
        .map(String::from);

    ctx.borrow_mut().cached_app_settings = Some(settings);
    if let Some(t) = theme_opt {
        if t == "dark" || t == "light" {
            apply_theme(ctx, &t, true);
        }
    }
    apply_text_size(&text_size);
    if let Some(sc) = search_scope {
        if matches!(sc.as_str(), "all" | "folder" | "body") {
            set_input_val("search-scope", &sc);
        }
    }
}

pub fn apply_reader_zoom(ctx: &ShellCtx, pct: f64, persist: bool) {
    let snapped = ((if pct.is_finite() && pct > 0.0 { pct } else { 100.0 } / 5.0).round() as i32 * 5)
        .clamp(50, 200) as u32;
    ctx.borrow_mut().reader_zoom = snapped;
    if persist {
        persist_ui_state(json!({ "reader_zoom": snapped }));
    }
    set_input_val("reader-zoom", &snapped.to_string());
    set_text("reader-zoom-pct", &format!("{snapped}%"));
    let scale = snapped as f64 / 100.0;
    if let Some(frame) = get_el::<HtmlIFrameElement>("reader-frame") {
        let st = frame.style();
        if (scale - 1.0).abs() < f64::EPSILON {
            let _ = st.set_property("transform", "");
            let _ = st.set_property("width", "100%");
            let _ = st.set_property("height", "100%");
        } else {
            let inv = format!("{:.2}%", 100.0 / scale);
            let _ = st.set_property("transform", &format!("scale({scale})"));
            let _ = st.set_property("width", &inv);
            let _ = st.set_property("height", &inv);
        }
    }
    if let Some(plain) = get_el::<HtmlElement>("reader-plaintext") {
        let st = plain.style();
        if (scale - 1.0).abs() < f64::EPSILON {
            let _ = st.set_property("font-size", "");
        } else {
            let _ = st.set_property("font-size", &format!("{:.1}px", 13.0 * scale));
        }
    }
}

pub fn update_store_metadata(ctx: &ShellCtx) {
    let guard = ctx.borrow();
    let Some(active) = guard.get_active_store() else {
        set_text("badge-store", "No mailbox open");
        set_sync_status("✓ Ready");
        return;
    };
    let mode = if active.writable { "Writable" } else { "Read-Only" };
    set_text(
        "badge-store",
        &format!(
            "{} open · Active: {} ({mode})",
            guard.mounted_stores.len(),
            active.display_name
        ),
    );
    if let Some(av) = get_el::<HtmlElement>("btn-avatar-accounts") {
        let acct = active
            .account_id
            .as_deref()
            .and_then(|aid| guard.connected_accounts.iter().find(|a| a.id == aid))
            .or_else(|| guard.connected_accounts.first());
        if let Some(a) = acct {
            av.set_text_content(Some(&crate::main_dialogs::initials_from(
                &a.display_name,
                &a.email,
            )));
            av.set_title(&format!("{} — Click for Account Settings", a.email));
        } else {
            av.set_text_content(Some("O"));
            av.set_title("Account Settings & Backstage");
        }
    }
}

pub fn update_reminders_badge(count: usize) {
    set_hidden("status-reminders-btn", count == 0);
    set_text(
        "status-reminders-btn",
        &format!("🔔 {count} Reminder{}", if count == 1 { "" } else { "s" }),
    );
    let rem_label = if count > 0 {
        format!("Reminders ({count})")
    } else {
        "Reminders".to_string()
    };
    set_text("rib-cal-rem-label", &rem_label);
}

// ==================== FLOATING POPUP / CONTEXT MENU ====================

pub struct MenuItem {
    pub sep: bool,
    pub label: String,
    pub right: Option<String>,
    pub active: bool,
    pub disabled: bool,
    pub danger: bool,
    pub on_click: Option<Box<dyn FnMut()>>,
}

impl MenuItem {
    pub fn sep() -> Self {
        Self {
            sep: true,
            label: String::new(),
            right: None,
            active: false,
            disabled: false,
            danger: false,
            on_click: None,
        }
    }

    pub fn action(label: impl Into<String>, on_click: impl FnMut() + 'static) -> Self {
        Self {
            sep: false,
            label: label.into(),
            right: None,
            active: false,
            disabled: false,
            danger: false,
            on_click: Some(Box::new(on_click)),
        }
    }

    pub fn right(mut self, r: impl Into<String>) -> Self {
        let s = r.into();
        if !s.is_empty() {
            self.right = Some(s);
        }
        self
    }

    pub fn active(mut self, a: bool) -> Self {
        self.active = a;
        self
    }

    pub fn disabled(mut self, d: bool) -> Self {
        self.disabled = d;
        self
    }

    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
}

pub fn close_popup_menu() {
    if let Some(el) = get_el::<Element>("popup-menu") {
        let _ = el.class_list().add_1("hidden");
        el.set_inner_html("");
    }
    POPUP_CLOSURES.with(|b| b.borrow_mut().clear_deferred());
}

fn render_popup_items(items: Vec<MenuItem>) {
    let (Some(menu), Some(d)) = (get_el::<Element>("popup-menu"), doc()) else {
        return;
    };
    menu.set_inner_html("");
    POPUP_CLOSURES.with(|b| b.borrow_mut().clear_deferred());
    for item in items {
        if item.sep {
            if let Ok(sep) = d.create_element("div") {
                sep.set_class_name("popup-menu-sep");
                let _ = menu.append_child(&sep);
            }
            continue;
        }
        let Ok(b_el) = d.create_element("button") else {
            continue;
        };
        let Ok(btn) = b_el.dyn_into::<HtmlButtonElement>() else {
            continue;
        };
        btn.set_type("button");
        btn.set_class_name(if item.active {
            "popup-menu-item active"
        } else {
            "popup-menu-item"
        });
        if item.disabled {
            btn.set_disabled(true);
            let _ = btn.style().set_property("opacity", "0.45");
            let _ = btn.style().set_property("cursor", "default");
        }
        if item.danger {
            let _ = btn.style().set_property("color", "var(--danger)");
        }
        btn.set_text_content(Some(&item.label));
        if let Some(rtxt) = item.right {
            if let Ok(sp) = d.create_element("span") {
                let _ = sp.set_attribute("style", "font-size:11px;opacity:0.7;");
                sp.set_text_content(Some(&rtxt));
                let _ = btn.append_child(&sp);
            }
        }
        let disabled = item.disabled;
        let mut cb_opt = item.on_click;
        let cl = Closure::<dyn FnMut(MouseEvent)>::new(move |e: MouseEvent| {
            e.stop_propagation();
            if disabled {
                return;
            }
            close_popup_menu();
            if let Some(f) = cb_opt.as_mut() {
                f();
            }
        });
        let _ = btn.add_event_listener_with_callback("click", cl.as_ref().unchecked_ref());
        POPUP_CLOSURES.with(|b| b.borrow_mut().push(cl));
        let _ = menu.append_child(&btn);
    }
}

pub fn open_popup_menu(anchor: &Element, items: Vec<MenuItem>) {
    render_popup_items(items);
    let Some(menu) = get_el::<HtmlElement>("popup-menu") else {
        return;
    };
    let _ = menu.class_list().remove_1("hidden");
    let rect = anchor.get_bounding_client_rect();
    let win_w = web_sys::window()
        .and_then(|w| w.inner_width().ok())
        .and_then(|v| v.as_f64())
        .unwrap_or(1280.0);
    let win_h = web_sys::window()
        .and_then(|w| w.inner_height().ok())
        .and_then(|v| v.as_f64())
        .unwrap_or(800.0);
    let menu_w = (menu.offset_width() as f64).max(195.0);
    let menu_h = menu.offset_height() as f64;
    let left = (win_w - menu_w - 8.0).min(rect.left().max(6.0));
    let top = (win_h - menu_h - 8.0).min(rect.bottom() + 3.0).max(6.0);
    let _ = menu.style().set_property("left", &format!("{left}px"));
    let _ = menu.style().set_property("top", &format!("{top}px"));
}

pub fn open_context_menu_at(client_x: f64, client_y: f64, items: Vec<MenuItem>) {
    render_popup_items(items);
    let Some(menu) = get_el::<HtmlElement>("popup-menu") else {
        return;
    };
    let _ = menu.class_list().remove_1("hidden");
    let win_w = web_sys::window()
        .and_then(|w| w.inner_width().ok())
        .and_then(|v| v.as_f64())
        .unwrap_or(1280.0);
    let win_h = web_sys::window()
        .and_then(|w| w.inner_height().ok())
        .and_then(|v| v.as_f64())
        .unwrap_or(800.0);
    let menu_w = (menu.offset_width() as f64).max(205.0);
    let menu_h = menu.offset_height() as f64;
    let left = (win_w - menu_w - 8.0).min(client_x.max(6.0));
    let top = (win_h - menu_h - 8.0).min(client_y.max(6.0));
    let _ = menu.style().set_property("left", &format!("{left}px"));
    let _ = menu.style().set_property("top", &format!("{top}px"));
}

/// Opens popup menu from JS-constructed item array (used by `main_dialogs` via `window.OO.openPopupMenu`).
pub fn open_popup_menu_from_js(anchor: &Element, js_items: &JsValue) {
    let Ok(arr) = js_items.clone().dyn_into::<js_sys::Array>() else {
        return;
    };
    let mut items = Vec::new();
    for i in 0..arr.length() {
        let obj = arr.get(i);
        let is_sep = Reflect::get(&obj, &JsValue::from_str("sep"))
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if is_sep {
            items.push(MenuItem::sep());
            continue;
        }
        let label = Reflect::get(&obj, &JsValue::from_str("label"))
            .ok()
            .and_then(|v| v.as_string())
            .unwrap_or_default();
        let right = Reflect::get(&obj, &JsValue::from_str("right"))
            .ok()
            .and_then(|v| v.as_string());
        let active = Reflect::get(&obj, &JsValue::from_str("active"))
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let disabled = Reflect::get(&obj, &JsValue::from_str("disabled"))
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let danger = Reflect::get(&obj, &JsValue::from_str("danger"))
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let on_click_fn = Reflect::get(&obj, &JsValue::from_str("onClick"))
            .ok()
            .and_then(|v| v.dyn_into::<Function>().ok());
        let mut mi = MenuItem::action(label, move || {
            if let Some(ref f) = on_click_fn {
                let _ = f.call0(&JsValue::NULL);
            }
        })
        .active(active)
        .disabled(disabled);
        if let Some(r) = right {
            mi = mi.right(r);
        }
        if danger {
            mi = mi.danger();
        }
        items.push(mi);
    }
    open_popup_menu(anchor, items);
}

// ==================== RIBBON, BACKSTAGE & MODULE SWITCHING ====================

pub fn switch_ribbon_tab(ctx: &ShellCtx, tab_id: &str) {
    if matches!(tab_id, "home" | "send" | "folder" | "view" | "help") {
        ctx.borrow_mut().last_mail_ribbon_tab = tab_id.to_string();
    }
    let Some(d) = doc() else {
        return;
    };
    if let Ok(tabs) = d.query_selector_all(".ribbon-tab[data-ribbon]") {
        for i in 0..tabs.length() {
            if let Some(t) = tabs.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                let act = t.get_attribute("data-ribbon").as_deref() == Some(tab_id);
                let _ = if act {
                    t.class_list().add_1("active")
                } else {
                    t.class_list().remove_1("active")
                };
            }
        }
    }
    let want_id = format!("rib-{tab_id}");
    if let Ok(panels) = d.query_selector_all(".ribbon-panel") {
        for i in 0..panels.length() {
            if let Some(p) = panels.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                let hide = p.id() != want_id;
                let _ = if hide {
                    p.class_list().add_1("hidden")
                } else {
                    p.class_list().remove_1("hidden")
                };
            }
        }
    }
}

pub fn sync_ribbon_for_module(ctx: &ShellCtx, module: &str) {
    let effective = match module {
        "calendar" => "calendar",
        "people" => "people",
        _ => "mail",
    };
    if let Some(d) = doc() {
        if let Ok(tabs) = d.query_selector_all(".ribbon-tab[data-mod]") {
            for i in 0..tabs.length() {
                if let Some(t) = tabs.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                    let hide = t.get_attribute("data-mod").as_deref() != Some(effective);
                    let _ = if hide {
                        t.class_list().add_1("hidden")
                    } else {
                        t.class_list().remove_1("hidden")
                    };
                }
            }
        }
    }
    let tab = match effective {
        "calendar" => "cal-home".to_string(),
        "people" => "ppl-home".to_string(),
        _ => {
            let last = ctx.borrow().last_mail_ribbon_tab.clone();
            if last.is_empty() {
                "home".to_string()
            } else {
                last
            }
        }
    };
    switch_ribbon_tab(ctx, &tab);
}

pub fn switch_backstage_section(section: &str) {
    if let Some(d) = doc() {
        if let Ok(btns) = d.query_selector_all(".backstage-nav-btn[data-bs]") {
            for i in 0..btns.length() {
                if let Some(b) = btns.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                    let act = b.get_attribute("data-bs").as_deref() == Some(section);
                    let _ = if act {
                        b.class_list().add_1("active")
                    } else {
                        b.class_list().remove_1("active")
                    };
                }
            }
        }
        let want = format!("bs-{section}");
        if let Ok(secs) = d.query_selector_all(".backstage-section") {
            for i in 0..secs.length() {
                if let Some(s) = secs.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                    let hide = s.id() != want;
                    let _ = if hide {
                        s.class_list().add_1("hidden")
                    } else {
                        s.class_list().remove_1("hidden")
                    };
                }
            }
        }
    }
    match section {
        "security" => {
            crate::main_dialogs::refresh_junk_security_view();
        }
        "saveas" | "attachments" | "print" => {
            crate::main_dialogs::refresh_backstage_message_pages();
        }
        "officeaccount" => {
            crate::main_dialogs::refresh_office_account_page();
        }
        "diagnostics" => {
            refresh_app_log();
        }
        _ => {}
    }
}

pub fn open_backstage(ctx: &ShellCtx, section: &str) {
    set_hidden("backstage", false);
    crate::main_dialogs::refresh_backstage_info_header();
    switch_backstage_section(section);
    crate::mail_shell::actions::refresh_accounts_view(ctx);
}

pub fn close_backstage() {
    set_hidden("backstage", true);
}

pub fn switch_main_view(ctx: &ShellCtx, view: &str) {
    ctx.borrow_mut().active_main_view = view.to_string();
    if let Some(d) = doc() {
        if let Ok(btns) = d.query_selector_all(".rail-btn[data-view]") {
            for i in 0..btns.length() {
                if let Some(btn) = btns.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                    let act = btn.get_attribute("data-view").as_deref() == Some(view);
                    let _ = if act {
                        btn.class_list().add_1("active")
                    } else {
                        btn.class_list().remove_1("active")
                    };
                }
            }
        }
    }
    if view == "flagged" {
        sync_ribbon_for_module(ctx, "mail");
        set_hidden("view-mail", false);
        set_hidden("view-calendar", true);
        set_hidden("view-people", true);
        ctx.borrow_mut().list_filter = "flagged".to_string();
        crate::mail_shell::list::sync_filter_tabs_ui(ctx);
        crate::mail_shell::list::render_message_list(ctx, None);
        set_status("Showing flagged follow-up messages");
        return;
    }
    if view == "mail" && ctx.borrow().list_filter == "flagged" {
        ctx.borrow_mut().list_filter = "all".to_string();
        crate::mail_shell::list::sync_filter_tabs_ui(ctx);
        crate::mail_shell::list::render_message_list(ctx, None);
    }
    sync_ribbon_for_module(ctx, view);
    set_hidden("view-mail", view != "mail");
    set_hidden("view-calendar", view != "calendar");
    set_hidden("view-people", view != "people");
    if view == "calendar" {
        crate::calendar::on_activate();
    }
    if view == "people" {
        crate::people::on_activate();
    }
}

// ==================== RESIZABLE SPLIT PANES ====================

fn get_max_folders_width() -> f64 {
    let win_w = web_sys::window()
        .and_then(|w| w.inner_width().ok())
        .and_then(|v| v.as_f64())
        .unwrap_or(1280.0);
    (win_w - 520.0).clamp(200.0, 520.0)
}

fn get_max_list_width() -> f64 {
    let win_w = web_sys::window()
        .and_then(|w| w.inner_width().ok())
        .and_then(|v| v.as_f64())
        .unwrap_or(1280.0);
    let fw = get_el::<Element>("pane-folders")
        .filter(|p| !p.class_list().contains("hidden"))
        .map(|p| {
            let w = p.get_bounding_client_rect().width();
            if w > 0.0 { w } else { 226.0 }
        })
        .unwrap_or(0.0);
    (win_w - 46.0 - fw - 220.0).max(360.0)
}

type PtrSlot = Rc<RefCell<Option<Closure<dyn FnMut(PointerEvent)>>>>;

fn wire_splitter(
    splitter_id: &str,
    pane_id: &str,
    css_var: &'static str,
    min_w: f64,
    get_max_w: fn() -> f64,
    ui_state_field: &'static str,
) {
    let (Some(splitter), Some(pane)) = (get_el::<Element>(splitter_id), get_el::<Element>(pane_id)) else {
        return;
    };
    let spl_c = splitter.clone();
    let pane_c = pane.clone();
    let on_down = Closure::<dyn FnMut(PointerEvent)>::new(move |e: PointerEvent| {
        if e.button() != 0 {
            return;
        }
        e.prevent_default();
        let Some(win) = web_sys::window() else {
            return;
        };
        let start_x = e.client_x() as f64;
        let start_w = pane_c.get_bounding_client_rect().width();
        let _ = spl_c.class_list().add_1("dragging");
        if let Some(body) = doc().and_then(|d| d.body()) {
            let _ = body.class_list().add_1("resizing-panes");
        }

        let mv_slot: PtrSlot = Rc::new(RefCell::new(None));
        let up_slot: PtrSlot = Rc::new(RefCell::new(None));

        let on_move = Closure::<dyn FnMut(PointerEvent)>::new(move |ev: PointerEvent| {
            let max_w = get_max_w();
            let next_w = (start_w + (ev.client_x() as f64 - start_x))
                .clamp(min_w, max_w)
                .round() as i32;
            if let Some(root) = doc()
                .and_then(|d| d.document_element())
                .and_then(|e| e.dyn_into::<HtmlElement>().ok())
            {
                let _ = root.style().set_property(css_var, &format!("{next_w}px"));
            }
        });

        let win_up = win.clone();
        let spl_up = spl_c.clone();
        let pane_up = pane_c.clone();
        let mv_ref = Rc::clone(&mv_slot);
        let up_ref = Rc::clone(&up_slot);
        let on_end = Closure::<dyn FnMut(PointerEvent)>::new(move |_| {
            let _ = spl_up.class_list().remove_1("dragging");
            if let Some(body) = doc().and_then(|d| d.body()) {
                let _ = body.class_list().remove_1("resizing-panes");
            }
            if let Some(ref m) = *mv_ref.borrow() {
                let _ = win_up
                    .remove_event_listener_with_callback("pointermove", m.as_ref().unchecked_ref());
            }
            if let Some(ref u) = *up_ref.borrow() {
                let _ = win_up
                    .remove_event_listener_with_callback("pointerup", u.as_ref().unchecked_ref());
                let _ = win_up
                    .remove_event_listener_with_callback("pointercancel", u.as_ref().unchecked_ref());
            }
            *mv_ref.borrow_mut() = None;
            *up_ref.borrow_mut() = None;
            let final_w = pane_up.get_bounding_client_rect().width().round() as u32;
            persist_ui_state(json!({ ui_state_field: final_w }));
        });

        let _ = win.add_event_listener_with_callback("pointermove", on_move.as_ref().unchecked_ref());
        let _ = win.add_event_listener_with_callback("pointerup", on_end.as_ref().unchecked_ref());
        let _ = win.add_event_listener_with_callback("pointercancel", on_end.as_ref().unchecked_ref());
        *mv_slot.borrow_mut() = Some(on_move);
        *up_slot.borrow_mut() = Some(on_end);
    });
    let _ = splitter.add_event_listener_with_callback("pointerdown", on_down.as_ref().unchecked_ref());
    on_down.forget();
}

pub fn apply_folder_pane_mode(ctx: &ShellCtx, mode: &str, persist: bool) {
    let normalized = match mode {
        "condensed" => "condensed",
        "off" => "off",
        _ => "normal",
    };
    ctx.borrow_mut().folder_pane_mode = normalized.to_string();

    if let Some(pane) = get_el::<Element>("pane-folders") {
        let cl = pane.class_list();
        let _ = if normalized == "off" {
            cl.add_1("hidden")
        } else {
            cl.remove_1("hidden")
        };
        let _ = if normalized == "condensed" {
            cl.add_1("condensed")
        } else {
            cl.remove_1("condensed")
        };
    }
    if let Some(spl) = get_el::<Element>("split-folders-list") {
        let cl = spl.class_list();
        let _ = if normalized == "off" {
            cl.add_1("hidden")
        } else {
            cl.remove_1("hidden")
        };
        let _ = if normalized == "condensed" {
            cl.add_1("locked")
        } else {
            cl.remove_1("locked")
        };
    }
    if let Some(btn) = get_el::<Element>("rib-toggle-folders") {
        let _ = if normalized == "off" {
            btn.class_list().remove_1("active-toggle")
        } else {
            btn.class_list().add_1("active-toggle")
        };
    }
    if let Some(btn) = get_el::<Element>("btn-folders-collapse") {
        if normalized == "condensed" {
            btn.set_text_content(Some("»"));
            let _ = btn.set_attribute("title", "Expand Folder Pane");
        } else {
            btn.set_text_content(Some("«"));
            let _ = btn.set_attribute("title", "Condense Folder Pane");
        }
    }
    if persist {
        persist_ui_state(json!({ "folder_pane_mode": normalized }));
    }
}

pub fn init_resizable_panes(ctx: &ShellCtx) {
    if let Some(root) = doc()
        .and_then(|d| d.document_element())
        .and_then(|e| e.dyn_into::<HtmlElement>().ok())
    {
        let (fw, lw) = {
            let g = ctx.borrow();
            (g.saved_folders_width, g.saved_list_width)
        };
        if let Some(w) = fw.filter(|&w| w >= 150) {
            let clamped = (w as f64).min(get_max_folders_width()) as u32;
            let _ = root.style().set_property("--w-folders", &format!("{clamped}px"));
        }
        if let Some(w) = lw.filter(|&w| w >= 280) {
            let clamped = (w as f64).min(get_max_list_width()) as u32;
            let _ = root.style().set_property("--w-list", &format!("{clamped}px"));
        }
    }

    wire_splitter(
        "split-folders-list",
        "pane-folders",
        "--w-folders",
        150.0,
        get_max_folders_width,
        "folders_width",
    );
    wire_splitter(
        "split-list-reader",
        "pane-list",
        "--w-list",
        280.0,
        get_max_list_width,
        "list_width",
    );

    if let Some(win) = web_sys::window() {
        let on_resize = Closure::<dyn FnMut(web_sys::Event)>::new(move |_| {
            let Some(win) = web_sys::window() else {
                return;
            };
            let Some(root_el) = doc().and_then(|d| d.document_element()) else {
                return;
            };
            if let Ok(Some(cs)) = win.get_computed_style(&root_el) {
                if let Ok(val) = cs.get_property_value("--w-list") {
                    let cur: f64 = val.trim().trim_end_matches("px").parse().unwrap_or(0.0);
                    let max_l = get_max_list_width();
                    if cur > max_l {
                        if let Ok(root_h) = root_el.dyn_into::<HtmlElement>() {
                            let _ = root_h
                                .style()
                                .set_property("--w-list", &format!("{}px", max_l as u32));
                        }
                    }
                }
            }
        });
        let _ = win.add_event_listener_with_callback("resize", on_resize.as_ref().unchecked_ref());
        on_resize.forget();
    }
}

pub fn clear_selection_ranges() {
    if let Some(sel) = web_sys::window().and_then(|w| w.get_selection().ok().flatten()) {
        let _ = sel.remove_all_ranges();
    }
}
