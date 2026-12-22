#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app_log;
mod gpu_select;
mod portal;
mod remote_img;
mod sample_pst;
mod secret_probe;
mod sync_engine;
mod tray;
mod commands;

// Re-export cross-module helpers so command submodules can call shared utilities via use crate::*;
use commands::calendar::{get_microsoft_account_and_token, poll_reminders_inner};
use commands::compose::{
    build_recipient_directory_for_account, guess_mime_from_filename, now_unix_secs,
    seed_recent_recipients_from_account, split_email_list,
};
use commands::junk::{
    evaluate_pst_message, find_folder_by_names, move_nids_to_named_folder, spam_exception_key,
    store_own_email,
};
use commands::mail::{
    build_folder_tree, sanitize_attachment_filename, write_file_safely_no_symlink,
};
use commands::scheduler::spawn_background_sync_scheduler;
use commands::ui::ActiveMessageCache;

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use base64::Engine;
use oo_auth::{OAuthClient, OsSecretStore, TokenManager};
use oo_domain::{
    AccountConfig, AccountProvider, AppPaths, AppSettings, CalendarEvent, CalendarSummary,
    CheckNamesResult, ContactFolderSummary, ContactItem, FlagStatus, FolderOrderStore, FolderRole,
    OutlookOptions, RecentRecipientsStore, RecipientEntry, RecipientSource, ReminderItem,
    RemindersStateStore, TrustCenterSettings, UiState, avatar_color, avatar_initials, format_bytes,
    format_from_display, format_reader_date_local, is_valid_email, merge_recipients,
    parse_display_address, resolve_recipient_names, split_recipient_tokens,
};
use oo_gmail::{GmailClient, MimeAttachment, OutgoingMimeMessage, build_rfc2822_mime};
use oo_graph::{GRAPH_MAX_ATTACHMENT_BYTES, GraphClient, GraphContactUpsert};
use oo_html::{
    ComposeSanitizeMode, DecodedPixelBudget, HtmlImageSource, MAXIMUM_HTML_LENGTH, MAXIMUM_READ_HTML_LENGTH,
    MAXIMUM_IMAGE_BYTES, MAXIMUM_IMAGE_SOURCES, SanitizeStats, ServedImageSlot,
    plain_text_to_safe_html, prepare_outgoing_compose_html, sanitize_compose_html,
    sanitize_compose_html_for_editor, sanitize_email_html_progressive, try_parse_link,
    validate_image,
};
use oo_junk::{
    InboxSpamCheckState, JunkAction, JunkCleanerConfig, JunkEngine, JunkKeywords, JunkLists,
    JunkRuleOptions, JunkVerdict, MessageInspectInput, RULE_CATALOG, RuleMeta, append_cleaner_log,
    import_junk_lists_from_ost_readonly, import_legacy_cleaner_file, read_cleaner_log,
};
use oo_mirror::{AccountMirror, MappedMessage};
use openpst_rs::{
    AttachmentInfo, CheckReport, FixReport, FolderInfo, ImportAttachment, ImportMessage,
    ImportRecipient, MsgRow, Pst, SearchHit, VerifyReport,
};
use serde::{Deserialize, Serialize};
use oo_ipc::{
    AccountAuthState, ActionResult, AppLogSnapshot, ComposeAttachmentDto, CreateFolderResult,
    DataFileRow, DraftComposeData, EnvInfo, JunkListsSummary, OAuthConfigStatus, SaveDraftResult,
    StoreSummary, SyncSummary, TransferResultDto,
};
use sync_engine::{OutgoingComposeFile, OutgoingComposePayload, StoredOAuthConfig};
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};

const MAX_CACHED_MESSAGES: usize = 24;
const MAX_CACHE_BYTES: usize = 64 * 1024 * 1024;
const MAX_RENDERED_MSG_CACHE: usize = 16;
const MAX_COMPOSE_INLINE_TOTAL_BYTES: usize = 24 * 1024 * 1024;

#[cfg(target_os = "windows")]
fn image_scheme_origin() -> &'static str {
    "http://oo-img.localhost"
}

#[cfg(not(target_os = "windows"))]
fn image_scheme_origin() -> &'static str {
    "oo-img://localhost"
}

fn lock_recover<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn generate_random_token() -> String {
    let mut bytes = [0u8; 16];
    if getrandom::getrandom(&mut bytes).is_err() {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        bytes[..16].copy_from_slice(&t.to_le_bytes());
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Separate Rust config filenames inside `AppPaths` so Phase 2 never clobbers an
/// existing Avalonia `settings.json` / `junk-*.json` on the same machine.
struct RustConfigFiles {
    settings: PathBuf,
    junk_lists: PathBuf,
    junk_keywords: PathBuf,
    junk_cleaner: PathBuf,
    inbox_spam_check: PathBuf,
    junk_cleaner_log: PathBuf,
    app_log: PathBuf,
    recent_recipients: PathBuf,
    folder_order: PathBuf,
    reminders_state: PathBuf,
    ui_state: PathBuf,
    custom_dict: PathBuf,
    oauth_rust: PathBuf,
    oauth_legacy: PathBuf,
    mirrors_dir: PathBuf,
}

impl RustConfigFiles {
    fn resolve() -> Self {
        let paths = AppPaths::resolve()
            .unwrap_or_else(|_| AppPaths::from_root(std::env::temp_dir().join("openoutlook-rust")));
        Self {
            settings: paths.config_dir.join("openoutlook-rust-settings.json"),
            junk_lists: paths.config_dir.join("openoutlook-rust-junk-lists.json"),
            junk_keywords: paths.config_dir.join("openoutlook-rust-junk-keywords.json"),
            junk_cleaner: paths.config_dir.join("openoutlook-rust-junk-cleaner.json"),
            inbox_spam_check: paths
                .config_dir
                .join("openoutlook-rust-inbox-spam-check.json"),
            junk_cleaner_log: paths
                .state_dir
                .join("openoutlook-rust-junk-cleaner.log"),
            app_log: paths.state_dir.join("openoutlook-rust.log"),
            recent_recipients: paths
                .config_dir
                .join("openoutlook-rust-recent-recipients.json"),
            folder_order: paths
                .config_dir
                .join("openoutlook-rust-folder-order.json"),
            reminders_state: paths
                .config_dir
                .join("openoutlook-rust-reminders-state.json"),
            ui_state: paths.config_dir.join("openoutlook-rust-ui-state.json"),
            custom_dict: paths
                .config_dir
                .join("openoutlook-rust-custom-dict.txt"),
            oauth_rust: paths.config_dir.join("openoutlook-rust-oauth.json"),
            oauth_legacy: paths.config_dir.join("openoutlook-oauth.json"),
            mirrors_dir: paths.data_dir.join("rust-mirrors"),
        }
    }
}

/// Deletes a temporary sample PST file AFTER `Pst` has closed its OS file handle.
struct SamplePstCleanup(Option<PathBuf>);

impl Drop for SamplePstCleanup {
    fn drop(&mut self) {
        if let Some(ref path) = self.0 {
            let _ = std::fs::remove_file(path);
        }
    }
}

enum OpenStore {
    RawPst {
        // Field order matters: `pst` drops first (closing the file), then `_cleanup` deletes
        // the temporary sample file if `is_sample` is true.
        pst: Box<Pst>,
        is_sample: bool,
        allow_editing: bool,
        _cleanup: SamplePstCleanup,
    },
    AccountMirror {
        account_id: String,
        mirror: Box<AccountMirror>,
    },
}

impl OpenStore {
    fn pst(&self) -> &Pst {
        match self {
            Self::RawPst { pst, .. } => pst,
            Self::AccountMirror { mirror, .. } => mirror.pst(),
        }
    }

    fn pst_mut(&mut self) -> Option<&mut Pst> {
        match self {
            Self::RawPst {
                pst,
                is_sample,
                allow_editing,
                ..
            } if (*is_sample || *allow_editing) && pst.is_writable() => Some(pst),
            _ => None,
        }
    }

    fn is_writable_store(&self) -> bool {
        match self {
            Self::RawPst {
                pst,
                is_sample,
                allow_editing,
                ..
            } => (*is_sample || *allow_editing) && pst.is_writable(),
            Self::AccountMirror { .. } => true,
        }
    }

    fn active_account_id(&self) -> Option<&str> {
        match self {
            Self::AccountMirror { account_id, .. } => Some(account_id.as_str()),
            Self::RawPst { .. } => None,
        }
    }
}

struct MountedStore {
    store_id: String,
    display_name: String,
    path: String,
    kind: String, // "account" | "pst" | "sample"
    store: OpenStore,
}

#[derive(Default)]
struct StoreRegistry {
    mounted: HashMap<String, MountedStore>,
    order: Vec<String>,
    active_store_id: Option<String>,
}

impl StoreRegistry {
    fn resolve_id(&self, store_id: Option<&str>) -> Result<String, String> {
        if let Some(id) = store_id.filter(|s| !s.trim().is_empty()) {
            if self.mounted.contains_key(id) {
                return Ok(id.to_string());
            }
            return Err(format!("Store '{id}' is not currently mounted."));
        }
        if let Some(ref active) = self.active_store_id {
            if self.mounted.contains_key(active) {
                return Ok(active.clone());
            }
        }
        if let Some(first) = self.order.iter().find(|id| self.mounted.contains_key(*id)) {
            return Ok(first.clone());
        }
        Err("No mailbox or PST store is open".to_string())
    }

    fn get(&self, store_id: Option<&str>) -> Result<&OpenStore, String> {
        let id = self.resolve_id(store_id)?;
        self.mounted
            .get(&id)
            .map(|m| &m.store)
            .ok_or_else(|| "No mailbox or PST store is open".to_string())
    }

    fn get_mut(&mut self, store_id: Option<&str>) -> Result<&mut OpenStore, String> {
        let id = self.resolve_id(store_id)?;
        self.mounted
            .get_mut(&id)
            .map(|m| &mut m.store)
            .ok_or_else(|| "No mailbox or PST store is open".to_string())
    }

    fn insert_or_replace(&mut self, entry: MountedStore, make_active: bool) {
        let id = entry.store_id.clone();
        if !self.order.iter().any(|existing| existing == &id) {
            self.order.push(id.clone());
        }
        self.mounted.insert(id.clone(), entry);
        if make_active || self.active_store_id.is_none() {
            self.active_store_id = Some(id);
        }
    }

    fn remove(&mut self, store_id: &str) -> Option<MountedStore> {
        let removed = self.mounted.remove(store_id);
        self.order.retain(|id| id != store_id);
        if self.active_store_id.as_deref() == Some(store_id) {
            self.active_store_id = self.order.first().cloned();
        }
        removed
    }

    fn apply_order(&mut self, preferred: &[String]) {
        let mut next_order = Vec::with_capacity(self.order.len());
        for id in preferred {
            if self.mounted.contains_key(id) && !next_order.contains(id) {
                next_order.push(id.clone());
            }
        }
        for id in &self.order {
            if self.mounted.contains_key(id) && !next_order.contains(id) {
                next_order.push(id.clone());
            }
        }
        self.order = next_order;
    }

    fn active_account_id(&self) -> Option<String> {
        self.active_store_id
            .as_deref()
            .and_then(|id| self.mounted.get(id))
            .and_then(|m| m.store.active_account_id())
            .map(str::to_string)
    }

    fn build_tree_list(&self) -> Vec<MountedStoreTree> {
        let mut out = Vec::with_capacity(self.order.len());
        for id in &self.order {
            if let Some(m) = self.mounted.get(id) {
                out.push(build_mounted_store_tree(m));
            }
        }
        out
    }
}

struct RegistryMirrorHost<'a> {
    stores: &'a Mutex<StoreRegistry>,
    store_id: String,
}

impl sync_engine::MirrorHost for RegistryMirrorHost<'_> {
    fn with_mirror<T>(&self, f: impl FnOnce(&mut AccountMirror) -> T) -> Result<T, String> {
        let mut reg = lock_recover(self.stores);
        match reg.mounted.get_mut(&self.store_id) {
            Some(entry) => match &mut entry.store {
                OpenStore::AccountMirror { mirror, .. } => Ok(f(mirror)),
                _ => Err("Unexpected store state".into()),
            },
            None => Err(format!("Store '{}' is no longer mounted.", self.store_id)),
        }
    }
}

fn ensure_account_mounted(
    stores: &Mutex<StoreRegistry>,
    mirrors_dir: &std::path::Path,
    account: &AccountConfig,
) -> Result<String, String> {
    let sid = account_store_id(&account.id);
    let mut reg = lock_recover(stores);
    if reg.mounted.contains_key(&sid) {
        return Ok(sid);
    }
    let mirror = AccountMirror::open_or_create(
        mirrors_dir,
        &account.id,
        &account.email,
        &account.display_name,
        account.sync_months,
    )
    .map_err(|e| e.to_string())?;
    let path = mirror.pst_path().display().to_string();
    reg.insert_or_replace(
        MountedStore {
            store_id: sid.clone(),
            display_name: account.email.clone(),
            path,
            kind: "account".into(),
            store: OpenStore::AccountMirror {
                account_id: account.id.clone(),
                mirror: Box::new(mirror),
            },
        },
        false,
    );
    Ok(sid)
}

fn account_store_id(account_id: &str) -> String {
    format!("acct:{account_id}")
}

fn pst_store_id(path: &std::path::Path) -> String {
    format!("pst:{}", path.display())
}

fn build_mounted_store_tree(m: &MountedStore) -> MountedStoreTree {
    let pst = m.store.pst();
    let start = if pst.ipm_root() != 0 {
        pst.ipm_root()
    } else {
        pst.root_folder()
    };
    let folders = match &m.store {
        OpenStore::AccountMirror { mirror, .. } => {
            let mapped = mirror
                .sync_db()
                .list_folders()
                .ok()
                .map(|fs| {
                    let mut map = HashMap::new();
                    for f in fs {
                        map.insert(f.pst_nid, f.display_name);
                    }
                    map
                })
                .unwrap_or_default();
            if mapped.is_empty() {
                build_folder_tree(pst, start, 0, None).unwrap_or_default()
            } else {
                build_folder_tree(pst, start, 0, Some(&mapped)).unwrap_or_default()
            }
        }
        OpenStore::RawPst { .. } => build_folder_tree(pst, start, 0, None).unwrap_or_default(),
    };

    MountedStoreTree {
        store_id: m.store_id.clone(),
        display_name: m.display_name.clone(),
        path: m.path.clone(),
        kind: m.kind.clone(),
        writable: m.store.is_writable_store(),
        is_sample: matches!(m.store, OpenStore::RawPst { is_sample: true, .. }),
        account_id: m.store.active_account_id().map(str::to_string),
        journal_pending: pst.journal_pending(),
        ipm_root: pst.ipm_root(),
        folders,
    }
}

enum CachedSlot {
    Ready {
        mime_type: &'static str,
        bytes: Arc<Vec<u8>>,
    },
    PendingRemote {
        url: String,
    },
}

enum SlotLookup {
    Ready {
        mime_type: &'static str,
        bytes: Arc<Vec<u8>>,
    },
    PendingRemote {
        url: String,
        remote_bytes_used: Arc<AtomicUsize>,
        pixel_budget: Arc<DecodedPixelBudget>,
    },
}

struct CachedMessageImages {
    slots: Vec<CachedSlot>,
    total_bytes: usize,
    remote_bytes_used: Arc<AtomicUsize>,
    pixel_budget: Arc<DecodedPixelBudget>,
}

#[derive(Default)]
struct ImageCache {
    lru: VecDeque<String>,
    entries: HashMap<String, CachedMessageImages>,
    total_bytes: usize,
}

impl ImageCache {
    fn clear(&mut self) {
        self.lru.clear();
        self.entries.clear();
        self.total_bytes = 0;
    }

    fn contains_token(&self, token: &str) -> bool {
        self.entries.contains_key(token)
    }

    fn insert_slots(
        &mut self,
        token: String,
        slots: Vec<CachedSlot>,
        remaining_pixel_budget: DecodedPixelBudget,
    ) {
        let entry_bytes: usize = slots
            .iter()
            .map(|s| match s {
                CachedSlot::Ready { bytes, .. } => bytes.len(),
                CachedSlot::PendingRemote { .. } => 0,
            })
            .sum();
        if let Some(old) = self.entries.remove(&token) {
            self.total_bytes = self.total_bytes.saturating_sub(old.total_bytes);
            self.lru.retain(|k| k != &token);
        }

        while self.lru.len() >= MAX_CACHED_MESSAGES
            || (self.total_bytes.saturating_add(entry_bytes) > MAX_CACHE_BYTES
                && !self.lru.is_empty())
        {
            if let Some(evicted_key) = self.lru.pop_front() {
                if let Some(evicted) = self.entries.remove(&evicted_key) {
                    self.total_bytes = self.total_bytes.saturating_sub(evicted.total_bytes);
                }
            }
        }

        self.total_bytes = self.total_bytes.saturating_add(entry_bytes);
        self.lru.push_back(token.clone());
        self.entries.insert(
            token,
            CachedMessageImages {
                slots,
                total_bytes: entry_bytes,
                remote_bytes_used: Arc::new(AtomicUsize::new(0)),
                pixel_budget: Arc::new(remaining_pixel_budget),
            },
        );
    }

    fn get_and_touch(&mut self, token: &str, idx: usize) -> Option<SlotLookup> {
        let lookup = {
            let entry = self.entries.get(token)?;
            let slot = entry.slots.get(idx)?;
            match slot {
                CachedSlot::Ready { mime_type, bytes } => SlotLookup::Ready {
                    mime_type,
                    bytes: Arc::clone(bytes),
                },
                CachedSlot::PendingRemote { url } => SlotLookup::PendingRemote {
                    url: url.clone(),
                    remote_bytes_used: Arc::clone(&entry.remote_bytes_used),
                    pixel_budget: Arc::clone(&entry.pixel_budget),
                },
            }
        };
        if self.lru.back().map(String::as_str) != Some(token) {
            self.lru.retain(|k| k != token);
            self.lru.push_back(token.to_string());
        }
        Some(lookup)
    }

    fn promote_slot_to_ready(
        &mut self,
        token: &str,
        idx: usize,
        mime_type: &'static str,
        bytes: Arc<Vec<u8>>,
    ) {
        let Some(entry) = self.entries.get_mut(token) else {
            return;
        };
        let Some(slot) = entry.slots.get_mut(idx) else {
            return;
        };
        if matches!(slot, CachedSlot::PendingRemote { .. }) {
            let added = bytes.len();
            *slot = CachedSlot::Ready { mime_type, bytes };
            entry.total_bytes = entry.total_bytes.saturating_add(added);
            self.total_bytes = self.total_bytes.saturating_add(added);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct RenderedCacheKey {
    store_id: String,
    msg_nid: u32,
    should_load_external: bool,
    epoch: u64,
}

struct CachedRenderedEntry {
    token: Option<String>,
    message: RenderedMessage,
}

#[derive(Default)]
struct RenderedMessageCache {
    lru: VecDeque<RenderedCacheKey>,
    entries: HashMap<RenderedCacheKey, CachedRenderedEntry>,
}

impl RenderedMessageCache {
    fn clear(&mut self) {
        self.lru.clear();
        self.entries.clear();
    }

    fn get(&mut self, key: &RenderedCacheKey) -> Option<(Option<String>, RenderedMessage)> {
        let out = self
            .entries
            .get(key)
            .map(|e| (e.token.clone(), e.message.clone()))?;
        if self.lru.back() != Some(key) {
            self.lru.retain(|k| k != key);
            self.lru.push_back(key.clone());
        }
        Some(out)
    }

    fn insert(&mut self, key: RenderedCacheKey, token: Option<String>, message: RenderedMessage) {
        if self.entries.remove(&key).is_some() {
            self.lru.retain(|k| k != &key);
        }
        while self.lru.len() >= MAX_RENDERED_MSG_CACHE {
            if let Some(evicted) = self.lru.pop_front() {
                self.entries.remove(&evicted);
            }
        }
        self.lru.push_back(key.clone());
        self.entries
            .insert(key, CachedRenderedEntry { token, message });
    }
}

struct AppState {
    stores: Arc<Mutex<StoreRegistry>>,
    image_cache: Arc<Mutex<ImageCache>>,
    remote_img_cache: Arc<remote_img::RemoteImageCache>,
    rendered_cache: Mutex<RenderedMessageCache>,
    render_epoch: AtomicU64,
    config_files: RustConfigFiles,
    app_log: Arc<app_log::AppLogger>,
    auth_tracker: Mutex<app_log::AccountAuthTracker>,
    settings: Mutex<AppSettings>,
    oauth_config: Mutex<StoredOAuthConfig>,
    token_mgr: Arc<TokenManager>,
    junk_lists: Mutex<JunkLists>,
    junk_keywords: Mutex<JunkKeywords>,
    junk_cleaner: Mutex<JunkCleanerConfig>,
    spam_check_state: Mutex<InboxSpamCheckState>,
    recent_recipients: Mutex<RecentRecipientsStore>,
    folder_orders: Mutex<FolderOrderStore>,
    reminders_state: Mutex<RemindersStateStore>,
    ui_state: Mutex<UiState>,
    custom_dict: Mutex<oo_spell::CustomDictionary>,
    active_messages: Mutex<ActiveMessageCache>,
    spam_check_cache: Mutex<HashMap<String, commands::junk::CachedSpamCheck>>,
    active_reminders: Mutex<Vec<ReminderItem>>,
    popup_shown_reminder_keys: Mutex<BTreeSet<String>>,
    contact_photos: Mutex<HashMap<String, Option<String>>>,
    calendar_events: Mutex<Vec<CalendarEvent>>,
    contacts: Mutex<Vec<ContactItem>>,
    next_compose_id: AtomicU64,
    next_reader_id: AtomicU64,
    second_instance_count: AtomicU64,
    sync_lock: Arc<tokio::sync::Mutex<()>>,
    tray_indicator: Mutex<tray::TrayMailIndicator>,
    window_restore_done: AtomicBool,
    window_save_seq: AtomicU64,
    startup_inbox_refresh_started: AtomicBool,
    tray_available: AtomicBool,
    is_exiting: AtomicBool,
}

const EMBEDDED_OAUTH_JSON: &str = include_str!(concat!(env!("OUT_DIR"), "/embedded_oauth.json"));

impl AppState {
    fn new() -> Self {
        let config_files = RustConfigFiles::resolve();
        let settings = AppSettings::load_or_default(&config_files.settings).unwrap_or_default();
        let oauth_config = StoredOAuthConfig::load_with_embedded(
            &config_files.oauth_rust,
            &config_files.oauth_legacy,
            EMBEDDED_OAUTH_JSON,
        );
        let junk_lists = JunkLists::load_or_default(&config_files.junk_lists).unwrap_or_default();
        let junk_keywords =
            JunkKeywords::load_or_default(&config_files.junk_keywords).unwrap_or_default();
        let junk_cleaner =
            JunkCleanerConfig::load_or_default(&config_files.junk_cleaner).unwrap_or_default();
        let spam_check_state =
            InboxSpamCheckState::load_or_default(&config_files.inbox_spam_check)
                .unwrap_or_default();
        let recent_recipients =
            RecentRecipientsStore::load_or_default(&config_files.recent_recipients);
        let folder_orders = FolderOrderStore::load_or_default(&config_files.folder_order);
        let reminders_state =
            RemindersStateStore::load_or_default(&config_files.reminders_state);
        let ui_state = UiState::load_or_default(&config_files.ui_state);
        let custom_dict = oo_spell::CustomDictionary::load_or_default(&config_files.custom_dict);
        let app_log = Arc::new(app_log::AppLogger::new(config_files.app_log.clone()));

        let secret_store = Arc::new(OsSecretStore::new("OpenOutlookRust"));
        let oauth_client = OAuthClient::new().expect("OAuthClient init");
        let token_mgr = Arc::new(TokenManager::new(secret_store, oauth_client));

        Self {
            stores: Arc::new(Mutex::new(StoreRegistry::default())),
            image_cache: Arc::new(Mutex::new(ImageCache::default())),
            remote_img_cache: Arc::new(remote_img::RemoteImageCache::new()),
            rendered_cache: Mutex::new(RenderedMessageCache::default()),
            render_epoch: AtomicU64::new(1),
            config_files,
            app_log,
            auth_tracker: Mutex::new(app_log::AccountAuthTracker::default()),
            settings: Mutex::new(settings),
            oauth_config: Mutex::new(oauth_config),
            token_mgr,
            junk_lists: Mutex::new(junk_lists),
            junk_keywords: Mutex::new(junk_keywords),
            junk_cleaner: Mutex::new(junk_cleaner),
            spam_check_state: Mutex::new(spam_check_state),
            recent_recipients: Mutex::new(recent_recipients),
            folder_orders: Mutex::new(folder_orders),
            reminders_state: Mutex::new(reminders_state),
            ui_state: Mutex::new(ui_state),
            custom_dict: Mutex::new(custom_dict),
            active_messages: Mutex::new(ActiveMessageCache::default()),
            spam_check_cache: Mutex::new(HashMap::new()),
            active_reminders: Mutex::new(Vec::new()),
            popup_shown_reminder_keys: Mutex::new(BTreeSet::new()),
            contact_photos: Mutex::new(HashMap::new()),
            calendar_events: Mutex::new(Vec::new()),
            contacts: Mutex::new(Vec::new()),
            next_compose_id: AtomicU64::new(1),
            next_reader_id: AtomicU64::new(1),
            second_instance_count: AtomicU64::new(0),
            sync_lock: Arc::new(tokio::sync::Mutex::new(())),
            tray_indicator: Mutex::new(tray::TrayMailIndicator::default()),
            window_restore_done: AtomicBool::new(false),
            window_save_seq: AtomicU64::new(0),
            startup_inbox_refresh_started: AtomicBool::new(false),
            tray_available: AtomicBool::new(false),
            is_exiting: AtomicBool::new(false),
        }
    }

    fn bump_render_epoch(&self) {
        self.render_epoch.fetch_add(1, Ordering::Relaxed);
        lock_recover(&self.rendered_cache).clear();
        lock_recover(&self.spam_check_cache).clear();
    }

    fn junk_engine(&self) -> JunkEngine {
        let lists = lock_recover(&self.junk_lists).clone();
        let keywords = lock_recover(&self.junk_keywords).clone();
        JunkEngine::new(lists, keywords)
    }

    fn contact_email_set(&self) -> BTreeSet<String> {
        lock_recover(&self.contacts)
            .iter()
            .flat_map(|c| c.emails.iter())
            .map(|e| e.trim().to_ascii_lowercase())
            .filter(|e| e.contains('@'))
            .collect()
    }
}

/// Reconciles the tray new-mail indicator and taskbar/dock unread badge against actual unread
/// Inbox messages in mounted account stores according to `options.taskbar_envelope_icon`.
/// Never holds any mutex across Tauri/Win32 UI calls (dispatches visual updates via
/// `run_on_main_thread` after releasing all locks to prevent cross-thread deadlocks).
fn reconcile_tray_indicator(app: &AppHandle, state: &AppState) {
    let enabled = lock_recover(&state.settings).options.taskbar_envelope_icon;

    // Read unread Inbox NIDs first WITHOUT holding `state.tray_indicator` so lock ordering
    // never nests `tray_indicator` and `stores`.
    let (total_account_inbox_unread, inbox_unread_by_store) = {
        let reg = lock_recover(&state.stores);
        let mut total_unread: usize = 0;
        let mut by_store: HashMap<String, std::collections::HashSet<u32>> = HashMap::new();
        for (sid, entry) in &reg.mounted {
            let mut set = std::collections::HashSet::new();
            if let Some(inbox_nid) = find_folder_by_names(entry.store.pst(), &["Inbox"]) {
                if let Ok(unread) = entry.store.pst().unread_nids(inbox_nid) {
                    set.extend(unread);
                }
            }
            if entry.kind == "account" {
                total_unread = total_unread.saturating_add(set.len());
            }
            by_store.insert(sid.clone(), set);
        }
        (total_unread, by_store)
    };

    let update = {
        let mut ind = lock_recover(&state.tray_indicator);
        if ind.new_mail_count() > 0 {
            ind.retain(|sid, nid| match inbox_unread_by_store.get(sid) {
                Some(unread_set) => unread_set.contains(&nid),
                None => true,
            });
        }
        tray::compute_tray_visual_update(&mut ind, enabled, total_account_inbox_unread)
    };

    if let Some(upd) = update {
        tray::apply_tray_visual_update(app, upd);
    }
}

fn record_new_inbox_mail(app: &AppHandle, state: &AppState, store_id: &str, unread_nids: &[u32]) {
    if !unread_nids.is_empty() {
        lock_recover(&state.tray_indicator).record_new_mail(store_id, unread_nids);
    }
    reconcile_tray_indicator(app, state);
}

/// Appends a secret-redacted record to `openoutlook-rust.log` and streams it live to the UI.
pub(crate) fn log_app_event(
    app: &AppHandle,
    state: &AppState,
    level: &str,
    source: &str,
    message: impl AsRef<str>,
) {
    let entry = state.app_log.append(level, source, message.as_ref());
    let _ = app.emit("app-log", &entry);
}

/// Marks an account's OAuth session as expired/revoked and notifies open windows to refresh UI.
pub(crate) fn mark_account_auth_expired(
    app: &AppHandle,
    state: &AppState,
    account_id: &str,
    reason: &str,
) {
    let changed = lock_recover(&state.auth_tracker).mark_expired(account_id, reason);
    if changed {
        let _ = app.emit("account-auth-changed", account_id);
    }
}

/// Clears any expired OAuth state for an account and notifies open windows if it changed.
pub(crate) fn clear_account_auth_expired(app: &AppHandle, state: &AppState, account_id: &str) {
    let changed = lock_recover(&state.auth_tracker).clear(account_id);
    if changed {
        let _ = app.emit("account-auth-changed", account_id);
    }
}

#[derive(Debug, Serialize)]
struct MountedStoreTree {
    store_id: String,
    display_name: String,
    path: String,
    kind: String,
    writable: bool,
    is_sample: bool,
    account_id: Option<String>,
    journal_pending: bool,
    ipm_root: u32,
    folders: Vec<FolderNode>,
}

#[derive(Debug, Serialize)]
struct MultiStoreSearchHit {
    store_id: String,
    store_name: String,
    #[serde(flatten)]
    hit: SearchHit,
}

#[derive(Debug, Serialize)]
struct FolderNode {
    info: FolderInfo,
    children: Vec<FolderNode>,
}

#[derive(Debug, Clone, Serialize)]
struct RenderedMessage {
    nid: u32,
    subject: String,
    sender_name: String,
    sender_email: String,
    from_display: String,
    avatar_initials: String,
    avatar_color: String,
    formatted_date: String,
    to: String,
    cc: String,
    sent_iso: Option<String>,
    received_iso: Option<String>,
    attachments: Vec<AttachmentInfo>,
    attachment_size_texts: Vec<String>,
    safe_html: String,
    plain_text: String,
    external_sources: Vec<HtmlImageSource>,
    stats: SanitizeStats,
    remote_loaded: bool,
    sender_trusted: bool,
    remote_errors: Vec<String>,
    junk_verdict: JunkVerdict,
}

#[derive(Debug, Serialize)]
struct PstHealthReport {
    check: CheckReport,
    verify: VerifyReport,
    check_text: String,
    verify_text: String,
}

#[derive(Debug, Serialize)]
struct FolderJunkHit {
    nid: u32,
    subject: String,
    sender: String,
    verdict: JunkVerdict,
    moved_to_junk: bool,
}

#[derive(Debug, Serialize)]
struct FolderJunkScanResult {
    scanned: usize,
    flagged: usize,
    moved: usize,
    hits: Vec<FolderJunkHit>,
}

#[derive(Debug, Deserialize)]
struct ComposeInlineImage {
    filename: String,
    cid: String,
    base64_data: String,
}

#[derive(Debug, Serialize)]
struct RecipientDirectoryDto {
    account_label: String,
    contacts: Vec<RecipientEntry>,
    recent: Vec<RecipientEntry>,
    merged: Vec<RecipientEntry>,
}

#[derive(Debug, Serialize)]
struct CheckAllNamesDto {
    to: CheckNamesResult,
    cc: CheckNamesResult,
    bcc: CheckNamesResult,
    total_resolved: usize,
    total_unresolved: usize,
}


fn build_error_response(status: u16, msg: &str) -> tauri::http::Response<Vec<u8>> {
    tauri::http::Response::builder()
        .status(status)
        .header("Content-Type", "text/plain; charset=utf-8")
        .header("X-Content-Type-Options", "nosniff")
        .header("Cache-Control", "no-store")
        .body(msg.as_bytes().to_vec())
        .unwrap_or_else(|_| tauri::http::Response::new(b"Internal error".to_vec()))
}

fn install_crash_log_hook(crash_log_path: PathBuf) {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(parent) = crash_log_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let thread = std::thread::current();
        let tname = thread.name().unwrap_or("unnamed");
        let bt = std::backtrace::Backtrace::force_capture();
        let entry = format!(
            "\n=== OpenOutlookRust PANIC (unix={ts}, thread={tname}) ===\n{info}\n{bt}\n"
        );
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&crash_log_path)
        {
            use std::io::Write;
            let _ = f.write_all(entry.as_bytes());
        }
        prev(info);
    }));
}

fn restore_main_window_geometry(app: &AppHandle, state: &AppState) {
    let saved = lock_recover(&state.ui_state).main_window.clone();
    let Some(win) = app.get_webview_window("main") else {
        state.window_restore_done.store(true, Ordering::Release);
        return;
    };
    if let Some(saved_geom) = saved {
        let monitors: Vec<oo_domain::ui_state::MonitorRect> = win
            .available_monitors()
            .unwrap_or_default()
            .into_iter()
            .map(|m| oo_domain::ui_state::MonitorRect {
                x: m.position().x,
                y: m.position().y,
                width: m.size().width,
                height: m.size().height,
            })
            .collect();
        let geom = oo_domain::ui_state::validate_window_geometry(&saved_geom, &monitors);
        let _ = win.set_size(tauri::PhysicalSize::new(geom.width, geom.height));
        if let (Some(x), Some(y)) = (geom.x, geom.y) {
            let _ = win.set_position(tauri::PhysicalPosition::new(x, y));
        }
        let _ = win.show();
        let _ = win.unminimize();
        if geom.maximized {
            let _ = win.maximize();
        }
        let _ = win.set_focus();
    } else {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
    state.window_restore_done.store(true, Ordering::Release);
}

/// Captures the main window's position, size, and maximized flag into `AppState::ui_state`
/// without holding any mutex across Win32/GTK window queries. When `save_to_disk` is true,
/// atomically persists `openoutlook-rust-ui-state.json`.
pub(crate) fn capture_main_window_geometry(app: &AppHandle, state: &AppState, save_to_disk: bool) {
    if !state.window_restore_done.load(Ordering::Acquire) {
        return;
    }
    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    if !win.is_visible().unwrap_or(true) || win.is_minimized().unwrap_or(false) {
        return;
    }
    let maximized = win.is_maximized().unwrap_or(false);
    let normal_bounds = if maximized {
        None
    } else {
        win.inner_size()
            .ok()
            .filter(|s| s.width >= 300 && s.height >= 200)
            .map(|size| {
                let pos = win.outer_position().ok().filter(|p| {
                    p.x > -16_000 && p.x < 32_000 && p.y > -16_000 && p.y < 32_000
                });
                (pos.map(|p| p.x), pos.map(|p| p.y), size.width, size.height)
            })
    };

    let to_save = {
        let mut ui = lock_recover(&state.ui_state);
        let prev = ui.main_window.clone();
        let next = if maximized {
            // Preserve the last known un-maximized bounds so un-maximizing restores them.
            let mut base = prev.clone().unwrap_or_default();
            base.maximized = true;
            Some(base.sanitized())
        } else if let Some((x, y, width, height)) = normal_bounds {
            Some(
                oo_domain::ui_state::WindowGeometry {
                    x,
                    y,
                    width,
                    height,
                    maximized: false,
                }
                .sanitized(),
            )
        } else {
            prev.clone()
        };
        let changed = next != prev;
        if changed {
            ui.main_window = next;
        }
        if save_to_disk && (changed || ui.main_window.is_some()) {
            Some(ui.clone())
        } else {
            None
        }
    };

    if let Some(snapshot) = to_save {
        let _ = snapshot.save_atomic(&state.config_files.ui_state);
    }
}

pub(crate) fn should_close_to_tray(
    close_to_tray_opt: bool,
    tray_available: bool,
    is_exiting: bool,
) -> bool {
    close_to_tray_opt && tray_available && !is_exiting
}

pub(crate) fn request_clean_exit(app: &AppHandle, state: &AppState) {
    state.is_exiting.store(true, Ordering::Release);
    capture_main_window_geometry(app, state, true);
    let cleared = lock_recover(&state.tray_indicator).clear_dock_badge_state();
    if cleared {
        tray::clear_dock_badge_ui(app);
    }
    app.exit(0);
}

fn schedule_debounced_window_geometry_save(app: &AppHandle, state: &AppState) {
    if !state.window_restore_done.load(Ordering::Acquire) {
        return;
    }
    let seq = state.window_save_seq.fetch_add(1, Ordering::AcqRel) + 1;
    let app_clone = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(600)).await;
        if let Some(st) = app_clone.try_state::<AppState>() {
            if st.window_save_seq.load(Ordering::Acquire) == seq {
                let snapshot = lock_recover(&st.ui_state).clone();
                let path = st.config_files.ui_state.clone();
                let _ = tauri::async_runtime::spawn_blocking(move || snapshot.save_atomic(&path))
                    .await;
            }
        }
    });
}

fn main() {
    portal::remember_environment();
    // Load saved GPU preference before GTK/WebKit or worker threads start so WebKitGTK
    // binds to the chosen GPU (or default display GPU) and avoids headless LLM GPUs.
    let early_cfg = RustConfigFiles::resolve();
    if let Some(state_dir) = early_cfg.junk_cleaner_log.parent() {
        install_crash_log_hook(state_dir.join("openoutlook-rust-crash.log"));
    }
    let early_opts = AppSettings::load_or_default(&early_cfg.settings)
        .unwrap_or_default()
        .options;
    gpu_select::configure_webkit_render_device(
        &early_opts.webkit_gpu_preference,
        early_opts.webkit_disable_dmabuf_on_nvidia_wayland,
    );
    portal::use_desktop_file_boxes();

    let app_state = AppState::new();
    let cache_for_protocol = Arc::clone(&app_state.image_cache);
    let remote_cache_for_protocol = Arc::clone(&app_state.remote_img_cache);

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, cwd| {
            if let Some(st) = app.try_state::<AppState>() {
                let count = st.second_instance_count.fetch_add(1, Ordering::Relaxed) + 1;
                let _ = app.emit(
                    "second-instance",
                    serde_json::json!({
                        "count": count,
                        "args": args,
                        "cwd": cwd,
                    }),
                );
            }
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.show();
                let _ = win.unminimize();
                let _ = win.set_focus();
            }
        }))
        .manage(app_state)
        .setup(|app| {
            eprintln!("[openoutlook] setup() starting");
            if let Some(st) = app.try_state::<AppState>() {
                restore_main_window_geometry(app.handle(), &st);
                lock_recover(&st.tray_indicator).start_dock_badge_publisher();
            } else if let Some(win) = app.get_webview_window("main") {
                let _ = win.show();
                let _ = win.unminimize();
                let _ = win.set_focus();
            }
            match tray::setup_tray(
                app,
                |app_handle| {
                    let st = app_handle.try_state::<AppState>()?;
                    let ind = lock_recover(&st.tray_indicator);
                    if ind.new_mail_count() > 0 {
                        ind.latest_store()
                    } else {
                        None
                    }
                },
                |app_handle| {
                    if let Some(st) = app_handle.try_state::<AppState>() {
                        lock_recover(&st.tray_indicator).clear_all();
                        reconcile_tray_indicator(app_handle, &st);
                    }
                },
            ) {
                Ok(()) => {
                    if let Some(st) = app.try_state::<AppState>() {
                        st.tray_available.store(true, Ordering::Release);
                    }
                }
                Err(err) => {
                    eprintln!("[openoutlook] tray icon unavailable: {err}");
                }
            }
            spawn_background_sync_scheduler(app.handle().clone());
            // Clean up stale temporary attachment extraction folders (>24h old) in the background.
            tauri::async_runtime::spawn_blocking(|| {
                let tmp = std::env::temp_dir();
                let cutoff = std::time::SystemTime::now()
                    .checked_sub(Duration::from_secs(24 * 60 * 60));
                if let (Some(cutoff), Ok(entries)) = (cutoff, std::fs::read_dir(&tmp)) {
                    for entry in entries.flatten() {
                        let name = entry.file_name();
                        if name.to_string_lossy().starts_with("openoutlook-att-") {
                            if let Ok(meta) = entry.metadata() {
                                if meta.is_dir()
                                    && meta.modified().map(|m| m < cutoff).unwrap_or(false)
                                {
                                    let _ = std::fs::remove_dir_all(entry.path());
                                }
                            }
                        }
                    }
                }
            });
            Ok(())
        })
        .on_window_event(|win, event| {
            if win.label() != "main" {
                return;
            }
            match event {
                tauri::WindowEvent::Moved(_) | tauri::WindowEvent::Resized(_) => {
                    let app = win.app_handle();
                    if let Some(st) = app.try_state::<AppState>() {
                        capture_main_window_geometry(app, &st, false);
                        schedule_debounced_window_geometry_save(app, &st);
                    }
                }
                tauri::WindowEvent::CloseRequested { api, .. } => {
                    let app = win.app_handle();
                    if let Some(st) = app.try_state::<AppState>() {
                        capture_main_window_geometry(app, &st, true);
                        let close_to_tray = lock_recover(&st.settings).options.close_to_tray;
                        let tray_ok = st.tray_available.load(Ordering::Acquire);
                        let exiting = st.is_exiting.load(Ordering::Acquire);
                        if should_close_to_tray(close_to_tray, tray_ok, exiting) {
                            api.prevent_close();
                            let _ = win.hide();
                        }
                    }
                }
                _ => {}
            }
        })
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .register_asynchronous_uri_scheme_protocol("oo-img", move |_ctx, request, responder| {
            let path = request.uri().path().trim_start_matches('/');
            let parts: Vec<&str> = path.split('/').collect();
            if parts.len() != 3 || parts[0] != "msg" {
                responder.respond(build_error_response(404, "Not found"));
                return;
            }
            let token = parts[1].to_string();
            if token.len() != 32 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
                responder.respond(build_error_response(400, "Invalid token"));
                return;
            }
            let Ok(idx) = parts[2].parse::<usize>() else {
                responder.respond(build_error_response(400, "Invalid index"));
                return;
            };

            let lookup = {
                let mut guard = lock_recover(&cache_for_protocol);
                guard.get_and_touch(&token, idx)
            };

            let respond_img = |mime_type: &'static str, bytes: Vec<u8>| {
                tauri::http::Response::builder()
                    .status(200)
                    .header("Content-Type", mime_type)
                    .header("X-Content-Type-Options", "nosniff")
                    .header("Cache-Control", "private, max-age=300")
                    .body(bytes)
                    .unwrap_or_else(|_| build_error_response(500, "Response build error"))
            };

            match lookup {
                None => responder.respond(build_error_response(404, "Image expired or not found")),
                Some(SlotLookup::Ready { mime_type, bytes }) => {
                    responder.respond(respond_img(mime_type, (*bytes).clone()));
                }
                Some(SlotLookup::PendingRemote {
                    url,
                    remote_bytes_used,
                    pixel_budget,
                }) => {
                    // Fast synchronous cache hit path: zero Tokio task spawn!
                    if let Some(cached_res) = remote_cache_for_protocol.get_cached(&url) {
                        match cached_res {
                            Ok(img) => {
                                if !pixel_budget.try_reserve(img.preview_pixels()) {
                                    responder.respond(build_error_response(
                                        403,
                                        "Message pixel budget exceeded",
                                    ));
                                    return;
                                }
                                lock_recover(&cache_for_protocol).promote_slot_to_ready(
                                    &token,
                                    idx,
                                    img.mime_type,
                                    Arc::clone(&img.bytes),
                                );
                                responder.respond(respond_img(img.mime_type, (*img.bytes).clone()));
                            }
                            Err(_) => {
                                responder
                                    .respond(build_error_response(502, "Remote image unavailable"));
                            }
                        }
                        return;
                    }

                    let remote_cache = Arc::clone(&remote_cache_for_protocol);
                    let img_cache = Arc::clone(&cache_for_protocol);
                    tauri::async_runtime::spawn(async move {
                        let used = remote_bytes_used.load(Ordering::Relaxed);
                        let remaining =
                            remote_img::MAXIMUM_MESSAGE_REMOTE_BYTES.saturating_sub(used);
                        if remaining == 0 {
                            responder.respond(build_error_response(
                                413,
                                "Message remote image byte budget exhausted",
                            ));
                            return;
                        }
                        match remote_cache.get_or_fetch(&url, remaining).await {
                            Ok(img) => {
                                let prev = remote_bytes_used
                                    .fetch_add(img.bytes.len(), Ordering::Relaxed);
                                if prev.saturating_add(img.bytes.len())
                                    > remote_img::MAXIMUM_MESSAGE_REMOTE_BYTES
                                {
                                    responder.respond(build_error_response(
                                        413,
                                        "Message remote image byte budget exceeded",
                                    ));
                                    return;
                                }
                                if !pixel_budget.try_reserve(img.preview_pixels()) {
                                    responder.respond(build_error_response(
                                        403,
                                        "Message pixel budget exceeded",
                                    ));
                                    return;
                                }
                                lock_recover(&img_cache).promote_slot_to_ready(
                                    &token,
                                    idx,
                                    img.mime_type,
                                    Arc::clone(&img.bytes),
                                );
                                responder.respond(respond_img(img.mime_type, (*img.bytes).clone()));
                            }
                            Err(_) => {
                                responder
                                    .respond(build_error_response(502, "Remote image fetch failed"));
                            }
                        }
                    });
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            // Settings & Environment
            commands::settings::get_env_info,
            commands::settings::get_settings,
            commands::settings::save_outlook_options,
            commands::settings::import_original_openoutlook_options,
            commands::settings::open_external_url,
            commands::settings::get_gpu_info,
            commands::settings::exit_app,
            commands::settings::probe_secret_store,
            commands::settings::get_app_log,
            commands::settings::clear_app_log,
            commands::settings::open_app_log_folder,
            // Accounts, Stores & PST Data Files
            commands::accounts::list_accounts,
            commands::accounts::get_account_auth_states,
            commands::accounts::get_oauth_config_status,
            commands::accounts::save_oauth_config,
            commands::accounts::start_oauth_signin,
            commands::accounts::mount_all_stores,
            commands::accounts::list_mounted_stores,
            commands::accounts::list_data_files,
            commands::accounts::set_default_account,
            commands::accounts::set_account_sync_window,
            commands::accounts::reorder_accounts,
            commands::accounts::create_new_pst,
            commands::accounts::open_pst_by_path,
            commands::accounts::set_pst_editable_mode,
            commands::accounts::open_file_location,
            commands::accounts::repair_pst_store,
            commands::accounts::set_active_store,
            commands::accounts::reorder_stores,
            commands::accounts::detach_store,
            commands::accounts::open_account_mirror,
            commands::accounts::remove_account,
            commands::accounts::sync_account,
            commands::accounts::create_sample_pst,
            commands::accounts::open_pst_readonly,
            // Calendar & Reminders
            commands::calendar::get_calendar_events,
            commands::calendar::list_calendars,
            commands::calendar::fetch_calendar_events,
            commands::calendar::delete_calendar_event,
            commands::calendar::get_reminders,
            commands::calendar::poll_reminders_now,
            commands::calendar::open_reminders_window,
            commands::calendar::focus_calendar_date,
            commands::calendar::dismiss_reminders,
            commands::calendar::snooze_reminders,
            // People (Contacts)
            commands::people::get_contacts,
            commands::people::list_contact_folders,
            commands::people::fetch_contacts,
            commands::people::save_contact,
            commands::people::delete_contact,
            commands::people::upload_contact_photo,
            // Junk Cleaner, Lists & Trust Center
            commands::junk::get_junk_summary,
            commands::junk::get_junk_options,
            commands::junk::save_junk_options,
            commands::junk::save_junk_cleaner_config,
            commands::junk::save_junk_keywords,
            commands::junk::add_junk_keywords,
            commands::junk::import_junk_list_txt,
            commands::junk::export_junk_list_txt,
            commands::junk::import_legacy_cleaner_config,
            commands::junk::import_original_openoutlook_junk,
            commands::junk::open_junk_keywords_file,
            commands::junk::get_junk_cleaner_log,
            commands::junk::run_inbox_spam_check,
            commands::junk::record_spam_check_exception,
            commands::junk::preview_clean_junk,
            commands::junk::execute_clean_junk,
            commands::junk::junk_action_message,
            commands::junk::import_ost_junk_lists,
            commands::junk::trust_sender,
            commands::junk::trust_domain,
            commands::junk::remove_trusted_sender,
            commands::junk::remove_trusted_domain,
            commands::junk::mark_sender_safe,
            commands::junk::mark_sender_blocked,
            // Mail, Folders, Transfers & Attachments
            commands::mail::get_messages,
            commands::mail::check_pst_health,
            commands::mail::scan_folder_junk,
            commands::mail::read_message,
            commands::mail::set_message_state,
            commands::mail::delete_messages,
            commands::mail::move_messages,
            commands::mail::transfer_messages,
            commands::mail::reorder_child_folders,
            commands::mail::create_folder,
            commands::mail::rename_folder,
            commands::mail::delete_folder,
            commands::mail::empty_deleted_items,
            commands::mail::load_more_folder_messages,
            commands::mail::save_attachment,
            commands::mail::open_attachment,
            commands::mail::export_message_eml,
            commands::mail::get_message_properties,
            commands::mail::get_folder_properties,
            commands::mail::open_message_window,
            // Compose & Recipients
            commands::compose::open_compose_window,
            commands::compose::get_recipient_directory,
            commands::compose::check_recipient_names,
            commands::compose::remove_recent_recipient,
            commands::compose::inspect_attach_file,
            commands::compose::load_draft_for_compose,
            commands::compose::load_reply_forward_data,
            commands::compose::save_compose_draft,
            commands::compose::send_compose_message,
            commands::compose::check_compose_spelling,
            commands::compose::add_word_to_custom_dictionary,
            commands::compose::close_compose_window,
            // Migrated UI ViewModel / State Commands
            commands::ui::get_ui_state,
            commands::ui::update_ui_state,
            commands::ui::get_arranged_messages,
            commands::ui::search_arranged_messages,
            commands::ui::rearrange_active_messages,
            commands::ui::update_cached_message_state,
            commands::ui::compute_neighbor_selection,
            commands::ui::get_reminders_view,
            commands::ui::suggest_recipient_input,
            commands::ui::filter_recipient_book,
            commands::ui::edit_recipient_field,
            commands::ui::convert_compose_body,
            commands::ui::build_compose_signature_html,
            commands::ui::build_compose_table_html,
            commands::ui::preflight_compose_send,
            commands::ui::compute_calendar_view,
            commands::ui::step_calendar_view_dates,
            commands::ui::shift_calendar_mini_month,
            commands::ui::iso_to_calendar_date_key,
            commands::ui::format_calendar_event_for_editor,
            commands::ui::save_calendar_event_form,
            commands::ui::arrange_contacts_view,
            commands::ui::fetch_contact_photos_batch,
            commands::ui::mutate_junk_options_list,
        ])
        .build(tauri::generate_context!())
        .expect("error while building OpenOutlookRust")
        .run(|app_handle, event| {
            if let tauri::RunEvent::Exit = event {
                if let Some(state) = app_handle.try_state::<AppState>() {
                    let cleared = lock_recover(&state.tray_indicator).clear_dock_badge_state();
                    if cleared {
                        tray::clear_dock_badge_ui(app_handle);
                    }
                    // Drop all mounted PST/AccountMirror handles cleanly so `.lck` files
                    // are always removed and SQLite WALs flushed on exit.
                    let mut reg = lock_recover(&state.stores);
                    reg.mounted.clear();
                    reg.order.clear();
                    reg.active_store_id = None;
                }
            }
        });
}

#[cfg(test)]
mod real_pst_tests {
    use super::*;
    use crate::commands::compose::extract_sanitizable_body;
    use crate::commands::mail::build_eml_bytes_from_pst_message;

    fn walk(pst: &Pst, nodes: &[FolderNode], stats: &mut (usize, usize, usize, usize, usize)) {
        for n in nodes {
            stats.0 += 1;
            for row in pst.messages(n.info.nid).expect("message list") {
                let msg = pst.open_message(row.nid).expect("open message");
                let (body, _images) = extract_sanitizable_body(&msg);
                // EML has no size cap (only uploads do); count the messages a 25 MB upload limit would refuse
                let eml = build_eml_bytes_from_pst_message(&msg).unwrap_or_else(|e| panic!("eml for 0x{:x}: {e}", row.nid));
                if eml.len() > oo_gmail::GMAIL_MAX_MIME_BYTES {
                    stats.4 += 1;
                }
                let _ = openpst_rs::filetime_to_iso(msg.received());
                stats.1 += 1;
                stats.2 += body.len();
                stats.3 += eml.len();
            }
            walk(pst, &n.children, stats);
        }
    }

    /// Reads a real Outlook PST through the app's own code paths (folder tree, message list, body extraction, EML export,
    /// check, verify), read-only. `cargo test -p openoutlook-desktop real_pst -- --ignored`, with OO_TEST_PST set to a
    /// COPY of a PST (default F:/PSTWork/h2_orig.pst).
    #[test]
    #[ignore = "needs a real PST (OO_TEST_PST)"]
    fn real_pst_reads_through_app_paths() {
        let path = std::env::var("OO_TEST_PST").unwrap_or_else(|_| "F:/PSTWork/h2_orig.pst".into());
        let pst = Pst::open(&path, false).expect("open read-only");
        let tree = build_folder_tree(&pst, pst.ipm_root(), 0, None).expect("folder tree");
        let mut stats = (0, 0, 0, 0, 0);
        walk(&pst, &tree, &mut stats);
        let (check, _) = pst.check().expect("check");
        let verify = pst.verify().expect("verify");
        eprintln!(
            "folders {} messages {} body bytes {} eml bytes {} (over 25 MB: {}); check problems {}; verify problems {} (crc {}) over {} blocks",
            stats.0, stats.1, stats.2, stats.3, stats.4, check.problems, verify.problems, verify.crc_errors, verify.blocks
        );
        // check problems are the file's own (h2_orig has 1, the C engine reports the same); reading must work regardless
        assert!(stats.1 > 0);
        assert_eq!(verify.problems, 0);
    }
}

#[cfg(test)]
mod store_registry_tests {
    use super::*;
    use crate::sync_engine::MirrorHost;

    #[test]
    fn detached_mirror_host_keeps_all_accounts_mounted_and_stops_after_detach() {
        let tmp = std::env::temp_dir().join(format!(
            "oo-detached-mirror-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let stores = Mutex::new(StoreRegistry::default());
        let ms_acct = AccountConfig {
            id: "ms:user@hotmail.com".into(),
            provider: AccountProvider::Microsoft,
            email: "user@hotmail.com".into(),
            display_name: "Hotmail User".into(),
            sync_months: 12,
            pst_path: None,
            enabled: true,
            read_only: false,
            auto_check_minutes: 1,
        };
        let gm_acct = AccountConfig {
            id: "google:user@gmail.com".into(),
            provider: AccountProvider::Google,
            email: "user@gmail.com".into(),
            display_name: "Gmail User".into(),
            sync_months: 12,
            pst_path: None,
            enabled: true,
            read_only: false,
            auto_check_minutes: 1,
        };

        let ms_sid = ensure_account_mounted(&stores, &tmp, &ms_acct).expect("mount ms");
        let gm_sid = ensure_account_mounted(&stores, &tmp, &gm_acct).expect("mount gmail");

        let host = RegistryMirrorHost {
            stores: &stores,
            store_id: gm_sid.clone(),
        };

        // Update Gmail mirror via RegistryMirrorHost while verifying both stores stay mounted
        host.with_mirror(|m| {
            m.sync_db().set_meta("initial_sync_done", "1").unwrap();
        })
        .expect("with_mirror succeeds while mounted");

        let trees = lock_recover(&stores).build_tree_list();
        let ids: Vec<&str> = trees.iter().map(|t| t.store_id.as_str()).collect();
        assert_eq!(ids, vec![ms_sid.as_str(), gm_sid.as_str()]);

        // Detaching Gmail causes subsequent host.with_mirror calls to fail cleanly without resurrecting it
        lock_recover(&stores).remove(&gm_sid);
        assert!(host.with_mirror(|_| ()).is_err());
        let trees_after = lock_recover(&stores).build_tree_list();
        assert_eq!(trees_after.len(), 1);
        assert_eq!(trees_after[0].store_id, ms_sid);

        drop(stores);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn layer15_rendered_cache_epoch_and_active_message_cache() {
        let (pst_path, pst) = sample_pst::create_sample_pst_file().expect("sample pst");
        let ipm = pst.ipm_root();
        let inbox_nid = pst.folder_find(ipm, "Inbox").expect("Inbox");
        let rows = pst.messages(inbox_nid).expect("messages");
        assert!(!rows.is_empty());

        // 1. RenderedMessageCache hit + epoch invalidation
        let mut rcache = RenderedMessageCache::default();
        let clean_verdict = JunkEngine::new(JunkLists::default(), JunkKeywords::default())
            .evaluate(&MessageInspectInput {
                sender_name: "Sender",
                sender_email: "sender@example.com",
                to: "me@example.com",
                subject: "Hello",
                transport_headers: Some("Authentication-Results: compauth=pass spf=pass dkim=pass"),
                own_address: Some("me@example.com"),
                ..Default::default()
            });
        let dummy = RenderedMessage {
            nid: rows[0].nid,
            subject: rows[0].subject.clone(),
            sender_name: rows[0].sender.clone(),
            sender_email: "sender@example.com".into(),
            from_display: rows[0].sender.clone(),
            avatar_initials: "SE".into(),
            avatar_color: "#0078d4".into(),
            formatted_date: "12/10/2026".into(),
            to: "me@example.com".into(),
            cc: String::new(),
            sent_iso: None,
            received_iso: None,
            attachments: Vec::new(),
            attachment_size_texts: Vec::new(),
            safe_html: "<p>Safe</p>".into(),
            plain_text: "Safe".into(),
            external_sources: Vec::new(),
            stats: SanitizeStats {
                total_images_found: 0,
                inline_images_resolved: 0,
                remote_images_blocked: 0,
                remote_images_loaded: 0,
                tracking_pixels_filtered: 0,
                css_beacon_rules_filtered: 0,
                scripts_stripped: 0,
                phishing_warning: None,
            },
            remote_loaded: false,
            sender_trusted: false,
            remote_errors: Vec::new(),
            junk_verdict: clean_verdict,
        };
        let key = RenderedCacheKey {
            store_id: "sample:1".into(),
            msg_nid: rows[0].nid,
            should_load_external: false,
            epoch: 1,
        };
        rcache.insert(key.clone(), None, dummy);
        assert!(rcache.get(&key).is_some());
        rcache.clear();
        assert!(rcache.get(&key).is_none());

        // 2. ActiveMessageCache arrange + neighbor selection
        let mut active = ActiveMessageCache {
            rows: rows
                .iter()
                .cloned()
                .map(|r| {
                    commands::ui::CachedMessageRow::from_msg_row("sample:1", "Sample", inbox_nid, r)
                })
                .collect(),
            ..Default::default()
        };
        let arranged = active.arrange(&oo_domain::message_view::ArrangeOptions::default());
        assert_eq!(arranged.items.len(), rows.len());
        let removed_nid = active.rows[arranged.items[0].i as usize].nid;
        let ordered_rows: Vec<(String, u32)> = arranged
            .items
            .iter()
            .map(|it| {
                let row = &active.rows[it.i as usize];
                (row.store_id.clone(), row.nid)
            })
            .collect();
        let next = oo_domain::message_view::compute_neighbor_after_removal(
            &ordered_rows,
            Some(("sample:1", removed_nid)),
            "sample:1",
            &[removed_nid],
        );
        if ordered_rows.len() > 1 {
            assert_eq!(next, Some(ordered_rows[1].clone()));
        }

        drop(pst);
        let _ = std::fs::remove_file(&pst_path);
    }

    #[test]
    fn layer15_pst_backup_and_writable_reopen_roundtrip() {
        let tmp = std::env::temp_dir().join(format!(
            "oo_l15_pst_edit_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let pst_path = tmp.join("EditableArchive.pst");
        Pst::create(&pst_path, "Editable Archive").expect("create pst");

        // Open read-only first, verify writes are refused
        let ro = Pst::open(&pst_path, false).expect("open ro");
        assert!(!ro.is_writable());
        drop(ro);

        // Unlocked backup copy + writable reopen (mirrors set_pst_editable_mode)
        let mut bak_os = pst_path.as_os_str().to_os_string();
        bak_os.push(".bak");
        let bak_path = PathBuf::from(bak_os);
        std::fs::copy(&pst_path, &bak_path).expect("copy backup");
        assert_eq!(
            std::fs::read(&pst_path).unwrap(),
            std::fs::read(&bak_path).unwrap()
        );

        let mut rw = Pst::open(&pst_path, true).expect("open rw");
        assert!(rw.is_writable());
        let ipm = rw.ipm_root();
        let created = rw
            .folder_create(ipm, "Projects", None)
            .expect("create folder");
        assert_ne!(created, 0);
        let (check, _) = rw.check().expect("check");
        let verify = rw.verify().expect("verify");
        assert_eq!(check.problems, 0);
        assert_eq!(verify.problems, 0);

        drop(rw);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn close_to_tray_requires_option_and_tray_and_not_exiting() {
        assert!(!should_close_to_tray(false, true, false));
        assert!(!should_close_to_tray(true, false, false));
        assert!(!should_close_to_tray(true, true, true));
        assert!(should_close_to_tray(true, true, false));
    }
}
