#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod gpu_select;
mod remote_img;
mod sample_pst;
mod secret_probe;
mod sync_engine;
mod tray;

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use base64::Engine;
use oo_auth::{OAuthClient, OsSecretStore, TokenManager};
use oo_domain::{
    AccountConfig, AccountProvider, AppPaths, AppSettings, CalendarEvent, CalendarSummary,
    CheckNamesResult, ContactFolderSummary, ContactItem, FlagStatus, FolderOrderStore, FolderRole,
    OutlookOptions, RecentRecipientsStore, RecipientEntry, RecipientSource, ReminderItem,
    RemindersStateStore, TrustCenterSettings, is_valid_email, merge_recipients,
    parse_display_address, resolve_recipient_names, split_recipient_tokens,
};
use oo_gmail::{GmailClient, MimeAttachment, OutgoingMimeMessage, build_rfc2822_mime};
use oo_graph::{
    GRAPH_MAX_ATTACHMENT_BYTES, GraphCalendarEventUpsert, GraphClient, GraphContactUpsert,
};
use oo_html::{
    ComposeSanitizeMode, HtmlImageSource, MAXIMUM_HTML_LENGTH, MAXIMUM_IMAGE_BYTES,
    MAXIMUM_IMAGE_SOURCES, ResolvedImage, SanitizeStats, plain_text_to_safe_html,
    sanitize_compose_html, sanitize_email_html, try_parse_link, validate_image,
};
use oo_junk::{
    InboxSpamCheckState, JunkAction, JunkCleanerConfig, JunkEngine, JunkKeywords, JunkLists,
    JunkRuleOptions, JunkVerdict, MessageInspectInput, RULE_CATALOG, RuleMeta, append_cleaner_log,
    import_junk_lists_from_ost_readonly, import_legacy_cleaner_file, read_cleaner_log,
};
use oo_mirror::{AccountMirror, MappedMessage};
use openpst_rs::{
    AttachmentInfo, CheckReport, FixReport, FolderInfo, ImportAttachment, ImportMessage,
    ImportRecipient, MsgRow, Pst, SearchHit, SearchOptions, VerifyReport,
};
use serde::{Deserialize, Serialize};
use sync_engine::{
    OAuthConfigStatus, OutgoingComposeFile, OutgoingComposePayload, StoredOAuthConfig, SyncSummary,
};
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_opener::OpenerExt;

const MAX_CACHED_MESSAGES: usize = 24;
const MAX_CACHE_BYTES: usize = 64 * 1024 * 1024;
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
    recent_recipients: PathBuf,
    folder_order: PathBuf,
    reminders_state: PathBuf,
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
            recent_recipients: paths
                .config_dir
                .join("openoutlook-rust-recent-recipients.json"),
            folder_order: paths
                .config_dir
                .join("openoutlook-rust-folder-order.json"),
            reminders_state: paths
                .config_dir
                .join("openoutlook-rust-reminders-state.json"),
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

struct CachedMessageImages {
    images: Vec<ResolvedImage>,
    total_bytes: usize,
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

    fn insert(&mut self, token: String, images: Vec<ResolvedImage>) {
        let entry_bytes: usize = images.iter().map(|i| i.bytes.len()).sum();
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
                images,
                total_bytes: entry_bytes,
            },
        );
    }

    fn get_and_touch(&mut self, token: &str, idx: usize) -> Option<(&'static str, Vec<u8>)> {
        let found = self
            .entries
            .get(token)
            .and_then(|entry| entry.images.get(idx))
            .map(|img| (img.mime_type, img.bytes.clone()))?;
        if self.lru.back().map(String::as_str) != Some(token) {
            self.lru.retain(|k| k != token);
            self.lru.push_back(token.to_string());
        }
        Some(found)
    }
}

struct AppState {
    stores: Arc<Mutex<StoreRegistry>>,
    image_cache: Arc<Mutex<ImageCache>>,
    config_files: RustConfigFiles,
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
    active_reminders: Mutex<Vec<ReminderItem>>,
    contact_photos: Mutex<HashMap<String, Option<String>>>,
    calendar_events: Mutex<Vec<CalendarEvent>>,
    contacts: Mutex<Vec<ContactItem>>,
    next_compose_id: AtomicU64,
    next_reader_id: AtomicU64,
    second_instance_count: AtomicU64,
    sync_lock: Arc<tokio::sync::Mutex<()>>,
    tray_indicator: Mutex<tray::TrayMailIndicator>,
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

        let secret_store = Arc::new(OsSecretStore::new("OpenOutlookRust"));
        let oauth_client = OAuthClient::new().expect("OAuthClient init");
        let token_mgr = Arc::new(TokenManager::new(secret_store, oauth_client));

        Self {
            stores: Arc::new(Mutex::new(StoreRegistry::default())),
            image_cache: Arc::new(Mutex::new(ImageCache::default())),
            config_files,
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
            active_reminders: Mutex::new(Vec::new()),
            contact_photos: Mutex::new(HashMap::new()),
            calendar_events: Mutex::new(Vec::new()),
            contacts: Mutex::new(Vec::new()),
            next_compose_id: AtomicU64::new(1),
            next_reader_id: AtomicU64::new(1),
            second_instance_count: AtomicU64::new(0),
            sync_lock: Arc::new(tokio::sync::Mutex::new(())),
            tray_indicator: Mutex::new(tray::TrayMailIndicator::default()),
        }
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
/// Callers MUST NOT hold `state.stores`, `state.settings`, or `state.tray_indicator` locks.
fn reconcile_tray_indicator(app: &AppHandle, state: &AppState) {
    let enabled = lock_recover(&state.settings).options.taskbar_envelope_icon;
    let mut ind = lock_recover(&state.tray_indicator);

    let (total_account_inbox_unread, inbox_unread_by_store) = {
        let reg = lock_recover(&state.stores);
        let mut total_unread: usize = 0;
        let mut by_store: HashMap<String, std::collections::HashSet<u32>> = HashMap::new();
        for (sid, entry) in &reg.mounted {
            let mut set = std::collections::HashSet::new();
            if let Some(inbox_nid) = find_folder_by_names(entry.store.pst(), &["Inbox"]) {
                if let Ok(rows) = entry.store.pst().messages(inbox_nid) {
                    for r in rows {
                        if !r.is_read {
                            set.insert(r.nid);
                        }
                    }
                }
            }
            if entry.kind == "account" {
                total_unread = total_unread.saturating_add(set.len());
            }
            by_store.insert(sid.clone(), set);
        }
        (total_unread, by_store)
    };

    if ind.new_mail_count() > 0 {
        ind.retain(|sid, nid| match inbox_unread_by_store.get(sid) {
            Some(unread_set) => unread_set.contains(&nid),
            None => true,
        });
    }

    tray::apply_tray_visuals(app, &mut ind, enabled, total_account_inbox_unread);
}

fn record_new_inbox_mail(app: &AppHandle, state: &AppState, store_id: &str, unread_nids: &[u32]) {
    if !unread_nids.is_empty() {
        lock_recover(&state.tray_indicator).record_new_mail(store_id, unread_nids);
    }
    reconcile_tray_indicator(app, state);
}

#[derive(Debug, Serialize)]
struct EnvInfo {
    app_version: String,
    build_revision: String,
    build_timestamp: String,
    os: String,
    arch: String,
    openpst_version: String,
    image_scheme_origin: String,
    xdg_session_type: Option<String>,
    wayland_display: Option<String>,
    webkit_disable_dmabuf: Option<String>,
    second_instance_count: u64,
}

#[derive(Debug, Serialize)]
struct StoreSummary {
    store_id: String,
    path: String,
    display_name: String,
    writable: bool,
    is_sample: bool,
    account_id: Option<String>,
    journal_pending: bool,
    ipm_root: u32,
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

#[derive(Debug, Serialize)]
struct RenderedMessage {
    nid: u32,
    subject: String,
    sender_name: String,
    sender_email: String,
    to: String,
    cc: String,
    sent_iso: Option<String>,
    received_iso: Option<String>,
    attachments: Vec<AttachmentInfo>,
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
struct ActionResult {
    ok: bool,
    simulated: bool,
    message: String,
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

#[derive(Debug, Serialize)]
struct JunkListsSummary {
    safe_senders: usize,
    safe_domains: usize,
    blocked_senders: usize,
    blocked_domains: usize,
    keywords_count: usize,
    threshold: u32,
}

#[derive(Debug, Deserialize)]
struct ComposeInlineImage {
    filename: String,
    cid: String,
    base64_data: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ComposeAttachmentDto {
    id: String,
    filename: String,
    mime_type: String,
    size_bytes: u64,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    base64_data: Option<String>,
    #[serde(default)]
    source_store_id: Option<String>,
    #[serde(default)]
    source_msg_nid: Option<u32>,
    #[serde(default)]
    source_att_index: Option<u32>,
}

#[derive(Debug, Serialize)]
struct SaveDraftResult {
    saved: bool,
    nid: Option<u32>,
    server_draft_id: Option<String>,
    message: String,
}

#[derive(Debug, Serialize)]
struct DraftComposeData {
    nid: Option<u32>,
    to: String,
    cc: String,
    bcc: String,
    subject: String,
    html: String,
    in_reply_to: Option<String>,
    references: Option<String>,
    server_draft_id: Option<String>,
    attachments: Vec<ComposeAttachmentDto>,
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

#[tauri::command]
fn get_env_info(state: State<'_, AppState>) -> EnvInfo {
    EnvInfo {
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        build_revision: env!("OO_BUILD_REVISION").to_string(),
        build_timestamp: env!("OO_BUILD_TIMESTAMP").to_string(),
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        openpst_version: openpst_rs::version().to_string(),
        image_scheme_origin: image_scheme_origin().to_string(),
        xdg_session_type: std::env::var("XDG_SESSION_TYPE").ok(),
        wayland_display: std::env::var("WAYLAND_DISPLAY").ok(),
        webkit_disable_dmabuf: std::env::var("WEBKIT_DISABLE_DMABUF_RENDERER").ok(),
        second_instance_count: state.second_instance_count.load(Ordering::Relaxed),
    }
}

#[tauri::command]
fn get_settings(state: State<'_, AppState>) -> AppSettings {
    lock_recover(&state.settings).clone()
}

#[tauri::command]
fn save_outlook_options(
    options: OutlookOptions,
    trust_center: TrustCenterSettings,
    confirm_permanent_delete: bool,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<AppSettings, String> {
    let saved = {
        let mut settings = lock_recover(&state.settings);
        let clean = options.sanitized();
        settings.mark_read_delay_ms = clean.read_pane_wait_seconds.saturating_mul(1000);
        settings.confirm_permanent_delete = confirm_permanent_delete;
        settings.options = clean;

        // Update Trust Center policy fields while preserving any trusted senders/domains added separately.
        settings.trust_center.block_external_images = trust_center.block_external_images;
        settings.trust_center.permit_safe_senders_download =
            trust_center.permit_safe_senders_download;
        settings.trust_center.block_encrypted_images = trust_center.block_encrypted_images;
        settings.trust_center.picture_memory_megapixels = match trust_center.picture_memory_megapixels
        {
            128 => 128,
            256 => 256,
            _ => 64,
        };
        settings.trust_center.filter_tracking_pixels = trust_center.filter_tracking_pixels;
        settings.trust_center.filter_css_beacons = trust_center.filter_css_beacons;

        settings
            .save_atomic(&state.config_files.settings)
            .map_err(|e| e.to_string())?;
        settings.clone()
    };
    reconcile_tray_indicator(&app, &state);
    Ok(saved)
}

#[tauri::command]
fn import_original_openoutlook_options(
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<AppSettings, String> {
    let orig_dir = state
        .config_files
        .settings
        .parent()
        .ok_or_else(|| "Could not determine OpenOutlook config directory".to_string())?;
    let orig_path = orig_dir.join("options.json");
    let raw = std::fs::read_to_string(&orig_path).map_err(|e| {
        format!(
            "Could not read original OpenOutlook options at '{}': {e}",
            orig_path.display()
        )
    })?;
    let val: serde_json::Value = serde_json::from_str(&raw)
        .map_err(|e| format!("Failed parsing original OpenOutlook options.json: {e}"))?;

    let b = |k: &str, def: bool| val.get(k).and_then(|v| v.as_bool()).unwrap_or(def);
    let u = |k: &str, def: u32| {
        val.get(k)
            .and_then(|v| v.as_u64())
            .map(|n| n as u32)
            .unwrap_or(def)
    };
    let s = |k: &str, def: &str| {
        val.get(k)
            .and_then(|v| v.as_str())
            .filter(|t| !t.trim().is_empty())
            .unwrap_or(def)
            .to_string()
    };

    let mut settings = lock_recover(&state.settings);
    let mut o = settings.options.clone();
    o.pst_backup_before_editing = b("PstBackupBeforeEditing", o.pst_backup_before_editing);
    o.compose_format = s("ComposeFormat", &o.compose_format);
    o.check_spelling_before_sending = b("CheckSpellingBeforeSending", o.check_spelling_before_sending);
    o.ignore_original_in_reply = b("IgnoreOriginalInReply", o.ignore_original_in_reply);
    o.play_sound = b("PlaySound", o.play_sound);
    o.change_mouse_pointer = b("ChangeMousePointer", o.change_mouse_pointer);
    o.taskbar_envelope_icon = b("TaskbarEnvelopeIcon", o.taskbar_envelope_icon);
    o.desktop_alert = b("DesktopAlert", o.desktop_alert);
    o.cleanup_recreate_hierarchy = b("CleanUpRecreateHierarchy", o.cleanup_recreate_hierarchy);
    o.cleanup_dont_move_unread = b("CleanUpDontMoveUnread", o.cleanup_dont_move_unread);
    o.cleanup_dont_move_categorized = b("CleanUpDontMoveCategorized", o.cleanup_dont_move_categorized);
    o.cleanup_dont_move_flagged = b("CleanUpDontMoveFlagged", o.cleanup_dont_move_flagged);
    o.cleanup_dont_move_signed = b("CleanUpDontMoveSigned", o.cleanup_dont_move_signed);
    o.cleanup_reply_keeps_original = b("CleanUpReplyKeepsOriginal", o.cleanup_reply_keeps_original);
    o.show_suggested_replies = b("ShowSuggestedReplies", o.show_suggested_replies);
    o.open_replies_in_new_window = b("OpenRepliesInNewWindow", o.open_replies_in_new_window);
    o.close_original_when_replying = b("CloseOriginalWhenReplying", o.close_original_when_replying);
    o.when_replying = s("WhenReplying", &o.when_replying);
    o.when_forwarding = s("WhenForwarding", &o.when_forwarding);
    o.auto_save_unsent = b("AutoSaveUnsent", o.auto_save_unsent);
    o.auto_save_minutes = u("AutoSaveMinutes", o.auto_save_minutes);
    o.unsent_save_folder = s("UnsentSaveFolder", &o.unsent_save_folder);
    o.reply_saves_to_same_folder = b("ReplySavesToSameFolder", o.reply_saves_to_same_folder);
    o.save_forwarded_messages = b("SaveForwardedMessages", o.save_forwarded_messages);
    o.save_sent_copies = b("SaveSentCopies", o.save_sent_copies);
    o.use_unicode_format = b("UseUnicodeFormat", o.use_unicode_format);
    o.default_importance = s("DefaultImportance", &o.default_importance);
    o.default_sensitivity = s("DefaultSensitivity", &o.default_sensitivity);
    o.mark_expired = b("MarkExpired", o.mark_expired);
    o.expire_after_days = u("ExpireAfterDays", o.expire_after_days);
    o.always_use_default_account = b("AlwaysUseDefaultAccount", o.always_use_default_account);
    o.commas_separate_recipients = b("CommasSeparateRecipients", o.commas_separate_recipients);
    o.automatic_name_checking = b("AutomaticNameChecking", o.automatic_name_checking);
    o.delete_meeting_responses = b("DeleteMeetingResponses", o.delete_meeting_responses);
    o.ctrl_enter_sends = b("CtrlEnterSends", o.ctrl_enter_sends);
    o.use_auto_complete_list = b("UseAutoCompleteList", o.use_auto_complete_list);
    o.warn_missing_attachment = b("WarnMissingAttachment", o.warn_missing_attachment);
    o.mention_suggestions = b("MentionSuggestions", o.mention_suggestions);
    o.request_delivery_receipt = b("RequestDeliveryReceipt", o.request_delivery_receipt);
    o.request_read_receipt = b("RequestReadReceipt", o.request_read_receipt);
    o.read_receipt_policy = s("ReadReceiptPolicy", &o.read_receipt_policy);
    o.auto_process_meetings = b("AutoProcessMeetings", o.auto_process_meetings);
    o.auto_update_sent_item = b("AutoUpdateSentItem", o.auto_update_sent_item);
    o.update_then_delete_responses = b("UpdateThenDeleteResponses", o.update_then_delete_responses);
    o.move_receipts_after_update = b("MoveReceiptsAfterUpdate", o.move_receipts_after_update);
    o.use_css = b("UseCss", o.use_css);
    o.reduce_message_size = b("ReduceMessageSize", o.reduce_message_size);
    o.uuencode_attachments = b("UuencodeAttachments", o.uuencode_attachments);
    o.wrap_at_character = u("WrapAtCharacter", o.wrap_at_character);
    o.remove_extra_line_breaks = b("RemoveExtraLineBreaks", o.remove_extra_line_breaks);
    o.rich_text_to_internet = s("RichTextToInternet", &o.rich_text_to_internet);
    o.show_paste_options = b("ShowPasteOptions", o.show_paste_options);
    o.show_next_previous_links = b("ShowNextPreviousLinks", o.show_next_previous_links);
    o.dont_auto_expand_conversations = b("DontAutoExpandConversations", o.dont_auto_expand_conversations);
    o.after_move_or_delete = s("AfterMoveOrDelete", &o.after_move_or_delete);
    o.mark_read_when_deleted = b("MarkReadWhenDeleted", o.mark_read_when_deleted);
    o.highlight_flagged_items = b("HighlightFlaggedItems", o.highlight_flagged_items);
    o.reader_colors_as_written = b("ReaderColorsAsWritten", o.reader_colors_as_written);
    o.read_pane_mark_on_view = b("ReadPaneMarkOnView", o.read_pane_mark_on_view);
    o.read_pane_wait_seconds = u("ReadPaneWaitSeconds", o.read_pane_wait_seconds);
    o.read_pane_mark_on_selection_change = b("ReadPaneMarkOnSelectionChange", o.read_pane_mark_on_selection_change);
    o.read_pane_single_key_reading = b("ReadPaneSingleKeyReading", o.read_pane_single_key_reading);
    o.read_pane_full_screen_portrait = b("ReadPaneFullScreenPortrait", o.read_pane_full_screen_portrait);
    o.read_pane_always_preview = b("ReadPaneAlwaysPreview", o.read_pane_always_preview);
    o.spell_ignore_uppercase = b("SpellIgnoreUppercase", o.spell_ignore_uppercase);
    o.spell_ignore_numbers = b("SpellIgnoreNumbers", o.spell_ignore_numbers);
    o.spell_ignore_internet_addresses = b("SpellIgnoreInternetAddresses", o.spell_ignore_internet_addresses);
    o.spell_flag_repeated_words = b("SpellFlagRepeatedWords", o.spell_flag_repeated_words);
    o.spell_french_accented_uppercase = b("SpellFrenchAccentedUppercase", o.spell_french_accented_uppercase);
    o.spell_main_dictionary_only = b("SpellMainDictionaryOnly", o.spell_main_dictionary_only);
    o.french_mode = s("FrenchMode", &o.french_mode);
    o.spanish_mode = s("SpanishMode", &o.spanish_mode);
    o.spell_check_as_you_type = b("SpellCheckAsYouType", o.spell_check_as_you_type);
    o.spell_mark_grammar_errors = b("SpellMarkGrammarErrors", o.spell_mark_grammar_errors);
    o.spell_frequently_confused_words = b("SpellFrequentlyConfusedWords", o.spell_frequently_confused_words);
    o.spell_grammar_with_spelling = b("SpellGrammarWithSpelling", o.spell_grammar_with_spelling);
    o.show_reminders = b("ShowReminders", o.show_reminders);
    o.reminder_sound = b("ReminderSound", o.reminder_sound);
    o.reminder_look_back_days = u("ReminderLookBackDays", o.reminder_look_back_days);
    o.reminder_check_minutes = u("ReminderCheckMinutes", o.reminder_check_minutes);
    o.new_mail_check_enabled = b("NewMailCheckEnabled", o.new_mail_check_enabled);
    o.new_mail_check_minutes = u("NewMailCheckMinutes", o.new_mail_check_minutes);

    settings.options = o.sanitized();
    settings.mark_read_delay_ms = settings.options.read_pane_wait_seconds.saturating_mul(1000);
    settings.trust_center.block_external_images =
        b("TrustDontDownloadPictures", settings.trust_center.block_external_images);
    settings.trust_center.block_encrypted_images =
        b("TrustDontDownloadSignedPictures", settings.trust_center.block_encrypted_images);
    settings.trust_center.picture_memory_megapixels = match u(
        "TrustPictureMemoryMegapixels",
        settings.trust_center.picture_memory_megapixels,
    ) {
        128 => 128,
        256 => 256,
        _ => 64,
    };

    settings
        .save_atomic(&state.config_files.settings)
        .map_err(|e| e.to_string())?;
    let cloned = settings.clone();
    drop(settings);
    reconcile_tray_indicator(&app, &state);
    Ok(cloned)
}

#[tauri::command]
fn list_accounts(state: State<'_, AppState>) -> Vec<AccountConfig> {
    lock_recover(&state.settings).accounts.clone()
}

#[tauri::command]
fn get_oauth_config_status(state: State<'_, AppState>) -> OAuthConfigStatus {
    lock_recover(&state.oauth_config).to_status(&state.config_files.oauth_rust)
}

#[tauri::command]
fn save_oauth_config(
    microsoft_client_id: String,
    microsoft_tenant: String,
    google_client_id: String,
    google_client_secret: Option<String>,
    state: State<'_, AppState>,
) -> Result<OAuthConfigStatus, String> {
    let mut cfg = lock_recover(&state.oauth_config);
    cfg.microsoft_client_id = non_empty_opt(&microsoft_client_id);
    cfg.microsoft_tenant = non_empty_opt(&microsoft_tenant);
    cfg.google_client_id = non_empty_opt(&google_client_id);
    if let Some(sec) = google_client_secret {
        if !sec.trim().is_empty() {
            cfg.google_client_secret = Some(sec.trim().to_string());
        }
    }
    cfg.save_atomic(&state.config_files.oauth_rust)?;
    Ok(cfg.to_status(&state.config_files.oauth_rust))
}

fn non_empty_opt(s: &str) -> Option<String> {
    let t = s.trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

#[tauri::command]
async fn start_oauth_signin(
    provider: String,
    email_hint: Option<String>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<AccountConfig, String> {
    let prov = match provider.to_ascii_lowercase().as_str() {
        "microsoft" => AccountProvider::Microsoft,
        "google" => AccountProvider::Google,
        other => return Err(format!("Unsupported OAuth provider: {other}")),
    };
    let provider_cfg = lock_recover(&state.oauth_config).provider_config(prov)?;
    let mirrors_dir = state.config_files.mirrors_dir.clone();
    let token_mgr = Arc::clone(&state.token_mgr);
    let app_for_browser = app.clone();

    let account = sync_engine::run_oauth_signin(
        prov,
        email_hint.as_deref(),
        &provider_cfg,
        &token_mgr,
        &mirrors_dir,
        move |auth_url| {
            let safe = try_parse_link(auth_url)
                .ok_or_else(|| "OAuth authorize URL failed validation".to_string())?;
            app_for_browser
                .opener()
                .open_url(&safe, None::<&str>)
                .map_err(|e| format!("Failed launching browser for OAuth sign-in: {e}"))
        },
    )
    .await?;

    // Persist non-secret AccountConfig into openoutlook-rust-settings.json
    {
        let mut settings = lock_recover(&state.settings);
        if let Some(existing) = settings.accounts.iter_mut().find(|a| a.id == account.id) {
            *existing = account.clone();
        } else {
            settings.accounts.push(account.clone());
        }
        settings
            .save_atomic(&state.config_files.settings)
            .map_err(|e| e.to_string())?;
    }

    let _ = app.emit("accounts-updated", &account.id);
    Ok(account)
}

#[tauri::command]
fn mount_all_stores(
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<Vec<MountedStoreTree>, String> {
    let (accounts, pinned_psts, editable_psts, saved_order) = {
        let settings = lock_recover(&state.settings);
        (
            settings.accounts.clone(),
            settings.pinned_pst_paths.clone(),
            settings.editable_pst_paths.clone(),
            settings.store_order.clone(),
        )
    };

    let mut reg = lock_recover(&state.stores);
    for account in accounts {
        let sid = account_store_id(&account.id);
        if reg.mounted.contains_key(&sid) {
            continue;
        }
        match AccountMirror::open_or_create(
            &state.config_files.mirrors_dir,
            &account.id,
            &account.email,
            &account.display_name,
            account.sync_months,
        ) {
            Ok(mirror) => {
                let path = mirror.pst_path().display().to_string();
                reg.insert_or_replace(
                    MountedStore {
                        store_id: sid,
                        display_name: account.email.clone(),
                        path,
                        kind: "account".into(),
                        store: OpenStore::AccountMirror {
                            account_id: account.id,
                            mirror: Box::new(mirror),
                        },
                    },
                    false,
                );
            }
            Err(err) => {
                eprintln!(
                    "[openoutlook] failed to mount account mirror '{}': {err}",
                    account.email
                );
            }
        }
    }

    for pb in pinned_psts {
        let sid = pst_store_id(&pb);
        if reg.mounted.contains_key(&sid) {
            continue;
        }
        let is_ost = pb
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("ost"));
        let want_editable = !is_ost && editable_psts.iter().any(|p| p == &pb);
        let opened = if want_editable {
            Pst::open(&pb, true)
                .map(|p| (p, true))
                .or_else(|_| Pst::open(&pb, false).map(|p| (p, false)))
        } else {
            Pst::open(&pb, false).map(|p| (p, false))
        };
        if let Ok((pst, allow_editing)) = opened {
            let name = pst.display_name().to_string();
            let display_name = if name.trim().is_empty() {
                pb.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| pb.display().to_string())
            } else {
                name
            };
            reg.insert_or_replace(
                MountedStore {
                    store_id: sid,
                    display_name,
                    path: pb.display().to_string(),
                    kind: "pst".into(),
                    store: OpenStore::RawPst {
                        pst: Box::new(pst),
                        is_sample: false,
                        allow_editing,
                        _cleanup: SamplePstCleanup(None),
                    },
                },
                false,
            );
        }
    }

    reg.apply_order(&saved_order);
    if reg.active_store_id.is_none() {
        reg.active_store_id = reg.order.first().cloned();
    }
    let mut trees = reg.build_tree_list();
    drop(reg);
    sort_store_trees(&mut trees, &state);
    reconcile_tray_indicator(&app, &state);
    Ok(trees)
}

#[tauri::command]
fn list_mounted_stores(state: State<'_, AppState>) -> Vec<MountedStoreTree> {
    let mut trees = lock_recover(&state.stores).build_tree_list();
    sort_store_trees(&mut trees, &state);
    trees
}

/// Puts each store's folders in folder-pane order (saved drag order, well-known folders, name) so the frontend
/// only has to walk the tree.
fn sort_store_trees(trees: &mut [MountedStoreTree], state: &AppState) {
    let orders = lock_recover(&state.folder_orders);
    for tree in trees.iter_mut() {
        sort_folder_nodes(&mut tree.folders, &tree.store_id, tree.ipm_root, true, &orders);
    }
}

fn sort_folder_nodes(
    nodes: &mut [FolderNode],
    store_id: &str,
    parent_nid: u32,
    top_level: bool,
    orders: &oo_domain::FolderOrderStore,
) {
    let parent_key = format!("{store_id}|{parent_nid}");
    nodes.sort_by(|a, b| {
        oo_domain::message_view::folder_sibling_cmp(
            orders,
            &parent_key,
            top_level,
            (a.info.nid, &a.info.name),
            (b.info.nid, &b.info.name),
        )
    });
    for node in nodes.iter_mut() {
        sort_folder_nodes(&mut node.children, store_id, node.info.nid, false, orders);
    }
}

/// Filters, sorts and date-groups the message list for display (dates in the local time zone).
#[tauri::command]
fn arrange_message_list(
    rows: Vec<oo_domain::message_view::ListRow>,
    opts: oo_domain::message_view::ArrangeOptions,
) -> oo_domain::message_view::ArrangedList {
    oo_domain::message_view::arrange_messages_local(&rows, &opts)
}

#[tauri::command]
fn set_active_store(store_id: String, state: State<'_, AppState>) -> Result<(), String> {
    let mut reg = lock_recover(&state.stores);
    if !reg.mounted.contains_key(&store_id) {
        return Err(format!("Store '{store_id}' is not mounted."));
    }
    reg.active_store_id = Some(store_id);
    Ok(())
}

#[tauri::command]
fn reorder_stores(store_ids: Vec<String>, state: State<'_, AppState>) -> Result<Vec<MountedStoreTree>, String> {
    let trees = {
        let mut reg = lock_recover(&state.stores);
        reg.apply_order(&store_ids);
        let final_order = reg.order.clone();
        let mut trees = reg.build_tree_list();
        drop(reg);
        sort_store_trees(&mut trees, &state);

        let mut settings = lock_recover(&state.settings);
        settings.store_order = final_order;
        settings
            .save_atomic(&state.config_files.settings)
            .map_err(|e| e.to_string())?;
        trees
    };
    Ok(trees)
}

#[tauri::command]
fn detach_store(
    store_id: String,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<String, String> {
    let removed = {
        let mut reg = lock_recover(&state.stores);
        reg.remove(&store_id)
    };
    let Some(entry) = removed else {
        return Err(format!("Store '{store_id}' is not open."));
    };
    if entry.kind == "pst" {
        let mut settings = lock_recover(&state.settings);
        let pb = PathBuf::from(&entry.path);
        settings.pinned_pst_paths.retain(|p| p != &pb);
        settings.editable_pst_paths.retain(|p| p != &pb);
        settings.store_order.retain(|id| id != &store_id);
        let _ = settings.save_atomic(&state.config_files.settings);
    }
    lock_recover(&state.tray_indicator).remove_store(&store_id);
    reconcile_tray_indicator(&app, &state);
    let _ = app.emit("store-updated", 0u32);
    Ok(format!("Closed '{}' (file kept on disk).", entry.display_name))
}

#[tauri::command]
fn open_account_mirror(
    account_id: String,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<StoreSummary, String> {
    let account = lock_recover(&state.settings)
        .accounts
        .iter()
        .find(|a| a.id == account_id)
        .cloned()
        .ok_or_else(|| format!("Account '{account_id}' not found"))?;
    let sid = account_store_id(&account.id);

    let mut reg = lock_recover(&state.stores);
    if let Some(existing) = reg.mounted.get(&sid) {
        let pst = existing.store.pst();
        let summary = StoreSummary {
            store_id: sid.clone(),
            path: existing.path.clone(),
            display_name: existing.display_name.clone(),
            writable: true,
            is_sample: false,
            account_id: Some(account.id),
            journal_pending: pst.journal_pending(),
            ipm_root: pst.ipm_root(),
        };
        reg.active_store_id = Some(sid);
        return Ok(summary);
    }

    let mirror = AccountMirror::open_or_create(
        &state.config_files.mirrors_dir,
        &account.id,
        &account.email,
        &account.display_name,
        account.sync_months,
    )
    .map_err(|e| e.to_string())?;

    let path = mirror.pst_path().display().to_string();
    let summary = StoreSummary {
        store_id: sid.clone(),
        path: path.clone(),
        display_name: account.email.clone(),
        writable: true,
        is_sample: false,
        account_id: Some(account.id.clone()),
        journal_pending: mirror.pst().journal_pending(),
        ipm_root: mirror.pst().ipm_root(),
    };

    reg.insert_or_replace(
        MountedStore {
            store_id: sid,
            display_name: account.email,
            path,
            kind: "account".into(),
            store: OpenStore::AccountMirror {
                account_id: account.id,
                mirror: Box::new(mirror),
            },
        },
        true,
    );
    drop(reg);
    reconcile_tray_indicator(&app, &state);
    Ok(summary)
}

#[tauri::command]
async fn remove_account(
    account_id: String,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<String, String> {
    let sid = account_store_id(&account_id);
    {
        let mut reg = lock_recover(&state.stores);
        if reg.remove(&sid).is_some() {
            lock_recover(&state.image_cache).clear();
        }
    }

    let _ = state.token_mgr.delete_tokens(&account_id).await;

    {
        let mut settings = lock_recover(&state.settings);
        let before = settings.accounts.len();
        settings.accounts.retain(|a| a.id != account_id);
        settings.store_order.retain(|id| id != &sid);
        if settings.accounts.len() < before {
            settings
                .save_atomic(&state.config_files.settings)
                .map_err(|e| e.to_string())?;
        }
    }
    lock_recover(&state.tray_indicator).remove_store(&sid);
    reconcile_tray_indicator(&app, &state);
    let _ = app.emit("accounts-updated", &account_id);
    Ok(format!(
        "Removed account '{account_id}' and cleared its OS keyring tokens (local mirror file kept on disk)."
    ))
}

#[tauri::command]
async fn sync_account(
    account_id: String,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<SyncSummary, String> {
    let sync_lock = Arc::clone(&state.sync_lock);
    let _sync_guard = sync_lock.lock().await;
    let account = lock_recover(&state.settings)
        .accounts
        .iter()
        .find(|a| a.id == account_id)
        .cloned()
        .ok_or_else(|| format!("Account '{account_id}' not found"))?;
    let provider_cfg = lock_recover(&state.oauth_config).provider_config(account.provider)?;
    let mirrors_dir = state.config_files.mirrors_dir.clone();
    let token_mgr = Arc::clone(&state.token_mgr);
    let sid = ensure_account_mounted(&state.stores, &mirrors_dir, &account)?;
    let host = RegistryMirrorHost {
        stores: &state.stores,
        store_id: sid.clone(),
    };

    let sync_res = match account.provider {
        AccountProvider::Microsoft => {
            sync_engine::sync_microsoft_account(&account, &host, &token_mgr, &provider_cfg).await
        }
        AccountProvider::Google => {
            sync_engine::sync_google_account(&account, &host, &token_mgr, &provider_cfg).await
        }
        AccountProvider::LocalPst => Err("Local PST accounts do not sync remotely".into()),
    };

    let output = sync_res?;
    if !output.calendar_events.is_empty() {
        let mut cal = lock_recover(&state.calendar_events);
        cal.retain(|e| e.account_id != account.id);
        cal.extend(output.calendar_events);
        cal.sort_by(|a, b| a.start_iso.cmp(&b.start_iso));
    }
    if !output.contacts.is_empty() {
        let mut people = lock_recover(&state.contacts);
        people.retain(|c| c.account_id != account.id);
        people.extend(output.contacts);
        people.sort_by_key(|a| a.display_name.to_ascii_lowercase());
    }

    // Seed recent recipients cache from this account's Sent Items after sync
    seed_recent_recipients_from_account(&state, &account.id, &account.email);

    record_new_inbox_mail(&app, &state, &sid, &output.new_unread_inbox_nids);

    let _ = app.emit("store-updated", 0u32);
    Ok(output.summary)
}

#[tauri::command]
fn get_calendar_events(state: State<'_, AppState>) -> Vec<CalendarEvent> {
    lock_recover(&state.calendar_events).clone()
}

#[tauri::command]
fn get_contacts(state: State<'_, AppState>) -> Vec<ContactItem> {
    lock_recover(&state.contacts).clone()
}

async fn get_microsoft_account_and_token(
    state: &AppState,
    account_id: Option<&str>,
) -> Result<(AccountConfig, String), String> {
    let (account, provider_cfg) = {
        let settings = lock_recover(&state.settings);
        let acct = account_id
            .filter(|s| !s.trim().is_empty())
            .and_then(|id| {
                settings
                    .accounts
                    .iter()
                    .find(|a| a.id == id && a.provider == AccountProvider::Microsoft)
                    .cloned()
            })
            .or_else(|| {
                settings
                    .accounts
                    .iter()
                    .find(|a| a.provider == AccountProvider::Microsoft)
                    .cloned()
            })
            .ok_or_else(|| {
                "No Microsoft 365 / Outlook.com account is connected for Calendar or People."
                    .to_string()
            })?;
        let cfg = lock_recover(&state.oauth_config).provider_config(AccountProvider::Microsoft)?;
        (acct, cfg)
    };
    let token_mgr = Arc::clone(&state.token_mgr);
    let token = token_mgr
        .get_valid_access_token(&account.id, &provider_cfg)
        .await
        .map_err(|e| format!("Microsoft OAuth token refresh failed: {e}"))?;
    Ok((account, token))
}

#[derive(Debug, Deserialize)]
struct CalendarEventInputDto {
    subject: String,
    start_iso: String,
    end_iso: String,
    #[serde(default)]
    is_all_day: bool,
    #[serde(default)]
    location: String,
    #[serde(default)]
    body_text: String,
    #[serde(default)]
    attendees: Vec<String>,
    #[serde(default)]
    show_as: String,
    #[serde(default = "default_true_dto")]
    is_reminder_on: bool,
    #[serde(default = "default_15_dto")]
    reminder_minutes_before_start: u32,
}

fn default_true_dto() -> bool {
    true
}

fn default_15_dto() -> u32 {
    15
}

#[derive(Debug, Deserialize)]
struct ReminderTargetDto {
    account_id: String,
    event_id: String,
    event_start_unix: i64,
}

#[derive(Debug, Deserialize)]
struct ContactInputDto {
    #[serde(default)]
    given_name: String,
    #[serde(default)]
    surname: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    company_name: String,
    #[serde(default)]
    job_title: String,
    #[serde(default)]
    emails: Vec<String>,
    #[serde(default)]
    mobile_phone: String,
    #[serde(default)]
    business_phones: Vec<String>,
    #[serde(default)]
    home_phones: Vec<String>,
    #[serde(default)]
    personal_notes: String,
}

#[tauri::command]
async fn list_calendars(
    account_id: Option<String>,
    state: State<'_, AppState>,
) -> Result<Vec<CalendarSummary>, String> {
    let (account, token) = get_microsoft_account_and_token(&state, account_id.as_deref()).await?;
    let graph = GraphClient::new().map_err(|e| e.to_string())?;
    graph
        .list_calendars(&token, &account.id)
        .await
        .map_err(|e| format!("Failed listing calendars: {e}"))
}

#[tauri::command]
async fn fetch_calendar_events(
    account_id: Option<String>,
    calendar_id: Option<String>,
    start_iso: String,
    end_iso: String,
    state: State<'_, AppState>,
) -> Result<Vec<CalendarEvent>, String> {
    let (account, token) = get_microsoft_account_and_token(&state, account_id.as_deref()).await?;
    let graph = GraphClient::new().map_err(|e| e.to_string())?;
    let events = graph
        .list_calendar_events_for_calendar(
            &token,
            &account.id,
            calendar_id.as_deref(),
            &start_iso,
            &end_iso,
        )
        .await
        .map_err(|e| format!("Failed fetching calendar events: {e}"))?;
    {
        let mut cache = lock_recover(&state.calendar_events);
        cache.retain(|e| {
            !(e.account_id == account.id
                && e.calendar_id.as_deref() == calendar_id.as_deref()
                && e.start_iso >= start_iso
                && e.start_iso <= end_iso)
        });
        cache.extend(events.clone());
        cache.sort_by(|a, b| a.start_iso.cmp(&b.start_iso));
    }
    Ok(events)
}

#[tauri::command]
async fn save_calendar_event(
    account_id: Option<String>,
    calendar_id: Option<String>,
    event_id: Option<String>,
    input: CalendarEventInputDto,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<CalendarEvent, String> {
    if input.subject.trim().is_empty() {
        return Err("Event subject cannot be empty.".into());
    }
    let (account, token) = get_microsoft_account_and_token(&state, account_id.as_deref()).await?;
    let graph = GraphClient::new().map_err(|e| e.to_string())?;
    let upsert = GraphCalendarEventUpsert {
        subject: input.subject.trim().to_string(),
        start_iso: input.start_iso.trim().to_string(),
        end_iso: input.end_iso.trim().to_string(),
        is_all_day: input.is_all_day,
        location: input.location.trim().to_string(),
        body_text: input.body_text,
        attendees: input
            .attendees
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        show_as: if input.show_as.trim().is_empty() {
            "busy".into()
        } else {
            input.show_as.trim().to_string()
        },
        is_reminder_on: input.is_reminder_on,
        reminder_minutes_before_start: input.reminder_minutes_before_start,
    };
    let saved = match event_id.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(eid) => graph
            .update_calendar_event(&token, &account.id, eid, calendar_id.as_deref(), &upsert)
            .await
            .map_err(|e| format!("Failed updating calendar event: {e}"))?,
        None => graph
            .create_calendar_event(&token, &account.id, calendar_id.as_deref(), &upsert)
            .await
            .map_err(|e| format!("Failed creating calendar event: {e}"))?,
    };
    {
        let mut cache = lock_recover(&state.calendar_events);
        cache.retain(|e| !(e.account_id == account.id && e.event_id == saved.event_id));
        cache.push(saved.clone());
        cache.sort_by(|a, b| a.start_iso.cmp(&b.start_iso));
    }
    let _ = app.emit("calendar-updated", &account.id);
    Ok(saved)
}

#[tauri::command]
async fn delete_calendar_event(
    account_id: Option<String>,
    event_id: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<bool, String> {
    if event_id.trim().is_empty() {
        return Err("Missing event_id.".into());
    }
    let (account, token) = get_microsoft_account_and_token(&state, account_id.as_deref()).await?;
    let graph = GraphClient::new().map_err(|e| e.to_string())?;
    graph
        .delete_calendar_event(&token, &event_id)
        .await
        .map_err(|e| format!("Failed deleting calendar event: {e}"))?;
    {
        let mut cache = lock_recover(&state.calendar_events);
        cache.retain(|e| !(e.account_id == account.id && e.event_id == event_id));
    }
    {
        let mut active = lock_recover(&state.active_reminders);
        let before = active.len();
        active.retain(|r| !(r.account_id == account.id && r.event_id == event_id));
        if active.len() != before {
            let snap = active.clone();
            drop(active);
            let _ = app.emit("reminders-updated", &snap);
        }
    }
    let _ = app.emit("calendar-updated", &account.id);
    Ok(true)
}

fn open_or_focus_reminders_window_sync(app: &AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("reminders") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
        return Ok(());
    }
    WebviewWindowBuilder::new(app, "reminders", WebviewUrl::App("reminders.html".into()))
        .title("Reminders — OpenOutlook")
        .inner_size(540.0, 430.0)
        .min_inner_size(440.0, 340.0)
        .resizable(true)
        .always_on_top(true)
        .build()
        .map_err(|e| format!("Failed opening Reminders window: {e}"))?;
    Ok(())
}

async fn poll_reminders_inner(
    app: &AppHandle,
    state: &AppState,
    auto_popup_on_new: bool,
) -> Vec<ReminderItem> {
    let (accounts, provider_cfg_opt, show_reminders, look_back_days) = {
        let settings = lock_recover(&state.settings);
        let accts: Vec<AccountConfig> = settings
            .accounts
            .iter()
            .filter(|a| a.provider == AccountProvider::Microsoft)
            .cloned()
            .collect();
        let cfg = lock_recover(&state.oauth_config)
            .provider_config(AccountProvider::Microsoft)
            .ok();
        (
            accts,
            cfg,
            settings.options.show_reminders,
            i64::from(settings.options.reminder_look_back_days.clamp(1, 90)),
        )
    };
    let Some(provider_cfg) = provider_cfg_opt else {
        return lock_recover(&state.active_reminders).clone();
    };
    if accounts.is_empty() {
        return Vec::new();
    }

    let now = now_unix_secs();
    let start_iso = sync_engine::unix_to_iso_utc(now - look_back_days * 86_400);
    let end_iso = sync_engine::unix_to_iso_utc(now + 86_400);
    let token_mgr = Arc::clone(&state.token_mgr);
    let Ok(graph) = GraphClient::new() else {
        return lock_recover(&state.active_reminders).clone();
    };

    let mut collected: Vec<ReminderItem> = Vec::new();
    for acct in &accounts {
        let Ok(token) = token_mgr
            .get_valid_access_token(&acct.id, &provider_cfg)
            .await
        else {
            continue;
        };
        if let Ok(items) = graph
            .list_reminders(&token, &acct.id, &acct.email, &start_iso, &end_iso)
            .await
        {
            collected.extend(items);
        }
    }

    let due: Vec<ReminderItem> = {
        let rem_state = lock_recover(&state.reminders_state);
        let mut filtered: Vec<ReminderItem> = collected
            .into_iter()
            .filter(|r| r.fire_time_unix <= now + 60 && !rem_state.is_suppressed(&r.key(), now))
            .collect();
        filtered.sort_by_key(|r| r.event_start_unix);
        filtered
    };

    let has_new_due = {
        let mut active = lock_recover(&state.active_reminders);
        let prev_keys: BTreeSet<String> = active.iter().map(ReminderItem::key).collect();
        let new_found = due.iter().any(|r| !prev_keys.contains(&r.key()));
        *active = due.clone();
        new_found
    };

    let _ = app.emit("reminders-updated", &due);

    if auto_popup_on_new && show_reminders && has_new_due && !due.is_empty() {
        let _ = open_or_focus_reminders_window_sync(app);
    }

    due
}

#[tauri::command]
fn get_reminders(state: State<'_, AppState>) -> Vec<ReminderItem> {
    lock_recover(&state.active_reminders).clone()
}

#[tauri::command]
async fn poll_reminders_now(
    open_if_due: Option<bool>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Vec<ReminderItem>, String> {
    Ok(poll_reminders_inner(&app, &state, open_if_due.unwrap_or(false)).await)
}

#[tauri::command]
async fn open_reminders_window(app: AppHandle) -> Result<(), String> {
    open_or_focus_reminders_window_sync(&app)
}

#[tauri::command]
fn focus_calendar_date(date_iso: String, app: AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
    let _ = app.emit("open-calendar-date", date_iso);
    Ok(())
}

#[tauri::command]
async fn dismiss_reminders(
    targets: Vec<ReminderTargetDto>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Vec<ReminderItem>, String> {
    let now = now_unix_secs();
    let provider_cfg_opt = lock_recover(&state.oauth_config)
        .provider_config(AccountProvider::Microsoft)
        .ok();
    let graph = GraphClient::new().ok();

    if let (Some(cfg), Some(g)) = (provider_cfg_opt, graph) {
        let token_mgr = Arc::clone(&state.token_mgr);
        let mut tokens: HashMap<String, String> = HashMap::new();
        for t in &targets {
            if !tokens.contains_key(&t.account_id) {
                if let Ok(tok) = token_mgr.get_valid_access_token(&t.account_id, &cfg).await {
                    tokens.insert(t.account_id.clone(), tok);
                }
            }
            if let Some(tok) = tokens.get(&t.account_id) {
                let _ = g.dismiss_reminder(tok, &t.event_id).await;
            }
        }
    }

    let keys: Vec<String> = targets
        .iter()
        .map(|t| format!("{}|{}|{}", t.account_id, t.event_id, t.event_start_unix))
        .collect();
    {
        let mut rem_state = lock_recover(&state.reminders_state);
        for k in &keys {
            rem_state.mark_dismissed(k.clone(), now);
        }
        let _ = rem_state.save_atomic(&state.config_files.reminders_state);
    }
    let remaining = {
        let key_set: BTreeSet<&str> = keys.iter().map(String::as_str).collect();
        let mut active = lock_recover(&state.active_reminders);
        active.retain(|r| !key_set.contains(r.key().as_str()));
        active.clone()
    };
    let _ = app.emit("reminders-updated", &remaining);
    Ok(remaining)
}

#[tauri::command]
async fn snooze_reminders(
    targets: Vec<ReminderTargetDto>,
    snooze_minutes: u32,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Vec<ReminderItem>, String> {
    let mins = i64::from(snooze_minutes.clamp(1, 43_200));
    let now = now_unix_secs();
    let until = now + mins * 60;
    let until_iso = sync_engine::unix_to_iso_utc(until);

    let provider_cfg_opt = lock_recover(&state.oauth_config)
        .provider_config(AccountProvider::Microsoft)
        .ok();
    let graph = GraphClient::new().ok();

    if let (Some(cfg), Some(g)) = (provider_cfg_opt, graph) {
        let token_mgr = Arc::clone(&state.token_mgr);
        let mut tokens: HashMap<String, String> = HashMap::new();
        for t in &targets {
            if !tokens.contains_key(&t.account_id) {
                if let Ok(tok) = token_mgr.get_valid_access_token(&t.account_id, &cfg).await {
                    tokens.insert(t.account_id.clone(), tok);
                }
            }
            if let Some(tok) = tokens.get(&t.account_id) {
                let _ = g.snooze_reminder(tok, &t.event_id, &until_iso).await;
            }
        }
    }

    let keys: Vec<String> = targets
        .iter()
        .map(|t| format!("{}|{}|{}", t.account_id, t.event_id, t.event_start_unix))
        .collect();
    {
        let mut rem_state = lock_recover(&state.reminders_state);
        for k in &keys {
            rem_state.mark_snoozed(k.clone(), until, now);
        }
        let _ = rem_state.save_atomic(&state.config_files.reminders_state);
    }
    let remaining = {
        let key_set: BTreeSet<&str> = keys.iter().map(String::as_str).collect();
        let mut active = lock_recover(&state.active_reminders);
        active.retain(|r| !key_set.contains(r.key().as_str()));
        active.clone()
    };
    let _ = app.emit("reminders-updated", &remaining);
    Ok(remaining)
}

#[tauri::command]
async fn list_contact_folders(
    account_id: Option<String>,
    state: State<'_, AppState>,
) -> Result<Vec<ContactFolderSummary>, String> {
    let (account, token) = get_microsoft_account_and_token(&state, account_id.as_deref()).await?;
    let graph = GraphClient::new().map_err(|e| e.to_string())?;
    graph
        .list_contact_folders(&token, &account.id)
        .await
        .map_err(|e| format!("Failed listing contact folders: {e}"))
}

#[tauri::command]
async fn fetch_contacts(
    account_id: Option<String>,
    folder_id: Option<String>,
    state: State<'_, AppState>,
) -> Result<Vec<ContactItem>, String> {
    let (account, token) = get_microsoft_account_and_token(&state, account_id.as_deref()).await?;
    let graph = GraphClient::new().map_err(|e| e.to_string())?;
    let mut contacts = graph
        .list_contacts_in_folder(&token, &account.id, folder_id.as_deref())
        .await
        .map_err(|e| format!("Failed fetching contacts: {e}"))?;
    contacts.sort_by_key(|c| c.display_name.to_ascii_lowercase());
    let is_default_folder = folder_id
        .as_deref()
        .is_none_or(|f| f.trim().is_empty() || f == "default");
    if is_default_folder {
        let mut cache = lock_recover(&state.contacts);
        cache.retain(|c| c.account_id != account.id);
        cache.extend(contacts.clone());
        cache.sort_by_key(|c| c.display_name.to_ascii_lowercase());
    }
    Ok(contacts)
}

#[tauri::command]
async fn save_contact(
    account_id: Option<String>,
    folder_id: Option<String>,
    contact_id: Option<String>,
    input: ContactInputDto,
    state: State<'_, AppState>,
) -> Result<ContactItem, String> {
    let display = if !input.display_name.trim().is_empty() {
        input.display_name.trim().to_string()
    } else {
        format!("{} {}", input.given_name.trim(), input.surname.trim())
            .trim()
            .to_string()
    };
    if display.is_empty() && input.emails.iter().all(|e| e.trim().is_empty()) {
        return Err("Enter a name or email address for the contact.".into());
    }
    let (account, token) = get_microsoft_account_and_token(&state, account_id.as_deref()).await?;
    let graph = GraphClient::new().map_err(|e| e.to_string())?;
    let upsert = GraphContactUpsert {
        given_name: input.given_name.trim().to_string(),
        surname: input.surname.trim().to_string(),
        display_name: if display.is_empty() {
            input
                .emails
                .iter()
                .find(|e| !e.trim().is_empty())
                .cloned()
                .unwrap_or_default()
        } else {
            display
        },
        company_name: input.company_name.trim().to_string(),
        job_title: input.job_title.trim().to_string(),
        emails: input
            .emails
            .into_iter()
            .map(|e| e.trim().to_string())
            .filter(|e| !e.is_empty())
            .collect(),
        mobile_phone: input.mobile_phone.trim().to_string(),
        business_phones: input
            .business_phones
            .into_iter()
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .collect(),
        home_phones: input
            .home_phones
            .into_iter()
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .collect(),
        personal_notes: input.personal_notes,
    };
    let saved = match contact_id.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(cid) => graph
            .update_contact(&token, &account.id, cid, folder_id.as_deref(), &upsert)
            .await
            .map_err(|e| format!("Failed updating contact: {e}"))?,
        None => graph
            .create_contact(&token, &account.id, folder_id.as_deref(), &upsert)
            .await
            .map_err(|e| format!("Failed creating contact: {e}"))?,
    };
    {
        let mut cache = lock_recover(&state.contacts);
        cache.retain(|c| !(c.account_id == account.id && c.contact_id == saved.contact_id));
        cache.push(saved.clone());
        cache.sort_by_key(|c| c.display_name.to_ascii_lowercase());
    }
    Ok(saved)
}

#[tauri::command]
async fn delete_contact(
    account_id: Option<String>,
    contact_id: String,
    state: State<'_, AppState>,
) -> Result<bool, String> {
    if contact_id.trim().is_empty() {
        return Err("Missing contact_id.".into());
    }
    let (account, token) = get_microsoft_account_and_token(&state, account_id.as_deref()).await?;
    let graph = GraphClient::new().map_err(|e| e.to_string())?;
    graph
        .delete_contact(&token, &contact_id)
        .await
        .map_err(|e| format!("Failed deleting contact: {e}"))?;
    {
        let mut cache = lock_recover(&state.contacts);
        cache.retain(|c| !(c.account_id == account.id && c.contact_id == contact_id));
    }
    lock_recover(&state.contact_photos).remove(&format!("{}|{contact_id}", account.id));
    Ok(true)
}

#[tauri::command]
async fn get_contact_photo(
    account_id: Option<String>,
    contact_id: String,
    state: State<'_, AppState>,
) -> Result<Option<String>, String> {
    if contact_id.trim().is_empty() {
        return Ok(None);
    }
    let (account, token) = get_microsoft_account_and_token(&state, account_id.as_deref()).await?;
    let cache_key = format!("{}|{contact_id}", account.id);
    if let Some(cached) = lock_recover(&state.contact_photos).get(&cache_key).cloned() {
        return Ok(cached);
    }
    let graph = GraphClient::new().map_err(|e| e.to_string())?;
    let data_url = match graph.get_contact_photo(&token, &contact_id).await {
        Ok(Some((_ct, bytes))) => {
            if let Ok(info) = validate_image(&bytes) {
                let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                Some(format!("data:{};base64,{b64}", info.mime_type))
            } else {
                None
            }
        }
        _ => None,
    };
    lock_recover(&state.contact_photos).insert(cache_key, data_url.clone());
    Ok(data_url)
}

#[tauri::command]
fn get_junk_summary(state: State<'_, AppState>) -> JunkListsSummary {
    let lists = lock_recover(&state.junk_lists);
    let kw = lock_recover(&state.junk_keywords);
    JunkListsSummary {
        safe_senders: lists.safe_senders.len(),
        safe_domains: lists.safe_domains.len(),
        blocked_senders: lists.blocked_senders.len(),
        blocked_domains: lists.blocked_domains.len(),
        keywords_count: kw.keywords.len(),
        threshold: kw.junk_threshold,
    }
}

#[tauri::command]
async fn import_ost_junk_lists(
    path: String,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let pb = PathBuf::from(&path);
    let imported = tauri::async_runtime::spawn_blocking(move || {
        import_junk_lists_from_ost_readonly(&pb)
    })
    .await
    .map_err(|e| format!("OST import worker failed: {e}"))?
    .map_err(|e| e.to_string())?;

    let mut lists = lock_recover(&state.junk_lists);
    let added = lists.merge_from(&imported);
    lists
        .save_atomic(&state.config_files.junk_lists)
        .map_err(|e| e.to_string())?;
    Ok(format!(
        "Read-only import from '{}' merged {added} new Safe/Blocked sender/domain entry(ies) (total safe={}, blocked={}).",
        path,
        lists.safe_senders.len() + lists.safe_domains.len(),
        lists.blocked_senders.len() + lists.blocked_domains.len()
    ))
}

#[tauri::command]
fn trust_sender(email: String, state: State<'_, AppState>) -> Result<AppSettings, String> {
    let mut settings = lock_recover(&state.settings);
    settings.trust_center.add_trusted_sender(&email);
    settings
        .save_atomic(&state.config_files.settings)
        .map_err(|e| e.to_string())?;
    Ok(settings.clone())
}

#[tauri::command]
fn trust_domain(domain: String, state: State<'_, AppState>) -> Result<AppSettings, String> {
    let clean = domain
        .rsplit_once('@')
        .map(|(_, d)| d)
        .unwrap_or(domain.as_str())
        .trim();
    let mut settings = lock_recover(&state.settings);
    settings.trust_center.add_trusted_domain(clean);
    settings
        .save_atomic(&state.config_files.settings)
        .map_err(|e| e.to_string())?;
    Ok(settings.clone())
}

#[tauri::command]
fn remove_trusted_sender(email: String, state: State<'_, AppState>) -> Result<AppSettings, String> {
    let mut settings = lock_recover(&state.settings);
    settings.trust_center.remove_trusted_sender(&email);
    settings
        .save_atomic(&state.config_files.settings)
        .map_err(|e| e.to_string())?;
    Ok(settings.clone())
}

#[tauri::command]
fn remove_trusted_domain(domain: String, state: State<'_, AppState>) -> Result<AppSettings, String> {
    let mut settings = lock_recover(&state.settings);
    settings.trust_center.remove_trusted_domain(&domain);
    settings
        .save_atomic(&state.config_files.settings)
        .map_err(|e| e.to_string())?;
    Ok(settings.clone())
}

#[tauri::command]
fn mark_sender_safe(email: String, state: State<'_, AppState>) -> Result<String, String> {
    let mut lists = lock_recover(&state.junk_lists);
    lists.add_safe_sender(&email);
    lists
        .save_atomic(&state.config_files.junk_lists)
        .map_err(|e| e.to_string())?;
    Ok(format!("Added '{email}' to Safe Senders"))
}

#[tauri::command]
fn mark_sender_blocked(email: String, state: State<'_, AppState>) -> Result<String, String> {
    let mut lists = lock_recover(&state.junk_lists);
    lists.add_blocked_sender(&email);
    lists
        .save_atomic(&state.config_files.junk_lists)
        .map_err(|e| e.to_string())?;
    Ok(format!("Added '{email}' to Blocked Senders"))
}

#[derive(Debug, Serialize)]
struct JunkOptionsBundle {
    lists: JunkLists,
    keywords: JunkKeywords,
    cleaner: JunkCleanerConfig,
    rule_catalog: &'static [RuleMeta],
    keywords_path: String,
    log_path: String,
}

#[derive(Debug, Serialize)]
struct SpamCheckHit {
    nid: u32,
    sender: String,
    subject: String,
    score: u32,
    threshold: u32,
    reason: String,
    rules: Vec<String>,
}

#[derive(Debug, Serialize)]
struct SpamCheckResult {
    enabled: bool,
    scanned: usize,
    hits: Vec<SpamCheckHit>,
}

#[derive(Debug, Serialize)]
struct CleanJunkPreviewItem {
    nid: u32,
    sender: String,
    subject: String,
    received_iso: Option<String>,
    score: u32,
    reason: String,
}

#[derive(Debug, Serialize)]
struct CleanJunkPreviewResult {
    store_id: String,
    store_name: String,
    scanned: usize,
    items: Vec<CleanJunkPreviewItem>,
}

fn find_folder_by_names(pst: &Pst, names: &[&str]) -> Option<u32> {
    let ipm = pst.ipm_root();
    for name in names {
        if let Ok(nid) = pst.folder_find(ipm, name) {
            return Some(nid);
        }
    }
    None
}

fn move_nids_to_named_folder(
    store: &mut OpenStore,
    nids: &[u32],
    candidate_names: &[&str],
) -> Result<(usize, String), String> {
    if nids.is_empty() {
        return Ok((0, String::new()));
    }
    let Some(dest_nid) = find_folder_by_names(store.pst(), candidate_names) else {
        return Err(format!(
            "Target folder ({}) not found in mailbox.",
            candidate_names.join(" / ")
        ));
    };
    let dest_name = store
        .pst()
        .folder_info(dest_nid)
        .map(|f| f.name)
        .unwrap_or_else(|_| candidate_names[0].to_string());
    match store {
        OpenStore::AccountMirror { mirror, .. } => {
            if let Some(remote_folder) = mirror
                .sync_db()
                .list_folders()
                .ok()
                .and_then(|fs| fs.into_iter().find(|f| f.pst_nid == dest_nid))
            {
                mirror
                    .local_move_messages(nids, &remote_folder.remote_id)
                    .map_err(|e| e.to_string())?;
                return Ok((nids.len(), dest_name));
            }
            mirror
                .pst_mut()
                .move_messages(nids, dest_nid)
                .map_err(|e| e.to_string())?;
            Ok((nids.len(), dest_name))
        }
        OpenStore::RawPst {
            pst,
            is_sample,
            allow_editing,
            ..
        } if (*is_sample || *allow_editing) && pst.is_writable() => {
            pst.move_messages(nids, dest_nid)
                .map_err(|e| e.to_string())?;
            Ok((nids.len(), dest_name))
        }
        _ => Err("Store is read-only; messages cannot be moved.".into()),
    }
}

fn spam_exception_key(store_id: &str, msg_nid: u32, internet_id: &str) -> String {
    let clean_id = internet_id.trim();
    if !clean_id.is_empty() {
        format!("{store_id}:imid:{clean_id}")
    } else {
        format!("{store_id}:nid:{msg_nid}")
    }
}

#[tauri::command]
fn get_junk_options(state: State<'_, AppState>) -> JunkOptionsBundle {
    JunkOptionsBundle {
        lists: lock_recover(&state.junk_lists).clone(),
        keywords: lock_recover(&state.junk_keywords).clone(),
        cleaner: lock_recover(&state.junk_cleaner).clone(),
        rule_catalog: RULE_CATALOG,
        keywords_path: state.config_files.junk_keywords.display().to_string(),
        log_path: state.config_files.junk_cleaner_log.display().to_string(),
    }
}

#[tauri::command]
fn save_junk_options(lists: JunkLists, state: State<'_, AppState>) -> Result<String, String> {
    lists
        .save_atomic(&state.config_files.junk_lists)
        .map_err(|e| e.to_string())?;
    *lock_recover(&state.junk_lists) = lists;
    Ok("Saved Junk E-mail Options.".into())
}

#[tauri::command]
fn save_junk_cleaner_config(
    mut config: JunkCleanerConfig,
    state: State<'_, AppState>,
) -> Result<JunkCleanerConfig, String> {
    config.clamp();
    config
        .save_atomic(&state.config_files.junk_cleaner)
        .map_err(|e| e.to_string())?;
    *lock_recover(&state.junk_cleaner) = config.clone();
    Ok(config)
}

#[tauri::command]
fn save_junk_keywords(
    keywords: JunkKeywords,
    state: State<'_, AppState>,
) -> Result<String, String> {
    keywords
        .save_atomic(&state.config_files.junk_keywords)
        .map_err(|e| e.to_string())?;
    *lock_recover(&state.junk_keywords) = keywords;
    Ok("Saved junk keywords & score threshold.".into())
}

#[tauri::command]
fn import_junk_list_txt(
    list_kind: String,
    path: String,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let text = std::fs::read_to_string(&path).map_err(|e| format!("Failed reading file: {e}"))?;
    let mut lists = lock_recover(&state.junk_lists);
    let added = lists.import_txt_lines(&list_kind, &text);
    lists
        .save_atomic(&state.config_files.junk_lists)
        .map_err(|e| e.to_string())?;
    Ok(format!("Imported {added} new entry(ies) into {list_kind}."))
}

#[tauri::command]
fn export_junk_list_txt(
    list_kind: String,
    dest_path: String,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let content = {
        let lists = lock_recover(&state.junk_lists);
        lists.export_txt_lines(&list_kind)
    };
    let dest = PathBuf::from(dest_path.trim());
    write_file_safely_no_symlink(&dest, content.as_bytes())?;
    Ok(format!("Exported {list_kind} to {}", dest.display()))
}

fn store_own_email(entry: &MountedStore) -> Option<&str> {
    if entry.kind == "account" && entry.display_name.contains('@') {
        Some(entry.display_name.as_str())
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn evaluate_pst_message(
    engine: &JunkEngine,
    msg: &openpst_rs::Message<'_>,
    flag_status: i32,
    own_address: Option<&str>,
    rules: &JunkRuleOptions,
    use_keywords: bool,
    custom_brands: &[String],
    contacts: &BTreeSet<String>,
) -> JunkVerdict {
    let sender_name = msg.sender_name();
    let sender_email = msg.sender_email();
    let representing_name = msg.str_prop(0x0042);
    let representing_email = msg.str_prop(0x0065);
    let to = msg.to();
    let cc = msg.cc();
    let bcc = msg.str_prop(0x0E02);
    let subject = msg.subject();
    let headers = msg.transport_headers();
    let preview = msg
        .text_body()
        .map(|t| t.chars().take(1024).collect::<String>());
    let importance = Some(msg.i64_prop(0x0017, 1) as i32);
    let is_flagged = Some(flag_status == 2 || msg.i64_prop(0x1090, 0) == 2);

    engine.evaluate_with_rules(
        &MessageInspectInput {
            sender_name: &sender_name,
            sender_email: &sender_email,
            representing_name: representing_name.as_deref(),
            representing_email: representing_email.as_deref(),
            to: &to,
            cc: if cc.trim().is_empty() { None } else { Some(cc.as_str()) },
            bcc: bcc.as_deref(),
            subject: &subject,
            transport_headers: headers.as_deref(),
            body_preview: preview.as_deref(),
            importance,
            is_flagged,
            own_address,
        },
        rules,
        use_keywords,
        if custom_brands.is_empty() {
            None
        } else {
            Some(custom_brands)
        },
        Some(contacts),
    )
}

#[tauri::command]
fn import_legacy_cleaner_config(
    path: String,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let imported = import_legacy_cleaner_file(std::path::Path::new(&path))
        .map_err(|e| format!("Legacy import failed: {e}"))?;
    let mut parts = Vec::new();

    if !imported.keywords.is_empty() {
        let mut kw = lock_recover(&state.junk_keywords);
        let before = kw.keywords.len();
        for entry in &imported.keywords {
            kw.add_keyword(&entry.phrase, entry.weight);
        }
        kw.save_atomic(&state.config_files.junk_keywords)
            .map_err(|e| e.to_string())?;
        let added = kw.keywords.len().saturating_sub(before);
        parts.push(format!(
            "{} keyword(s) ({added} new, total {})",
            imported.keywords.len(),
            kw.keywords.len()
        ));
    }

    if imported.rules.is_some() || !imported.brands.is_empty() {
        let mut cleaner = lock_recover(&state.junk_cleaner);
        if let Some(rules) = imported.rules {
            cleaner.junk_rules = rules;
            parts.push("19 Junk Cleaner rule flags".to_string());
        }
        if !imported.brands.is_empty() {
            cleaner.custom_brands = imported.brands;
            parts.push("custom brand list".to_string());
        }
        cleaner
            .save_atomic(&state.config_files.junk_cleaner)
            .map_err(|e| e.to_string())?;
    }

    let summary = if parts.is_empty() {
        format!("No portable keywords or rules found in '{path}'.")
    } else {
        format!("Imported {} from '{}'.", parts.join(" + "), path)
    };
    append_cleaner_log(&state.config_files.junk_cleaner_log, &summary);
    Ok(summary)
}

/// Strictly read-only import of the owner's existing OpenOutlook settings from `~/.config/OpenOutlook/`
/// (`junk-keywords.json`, `junk-cleaner.json`, `junk-lists.json`) into `openoutlook-rust-*` files.
#[tauri::command]
fn import_original_openoutlook_junk(state: State<'_, AppState>) -> Result<String, String> {
    let paths = AppPaths::resolve().map_err(|e| e.to_string())?;
    let mut parts = Vec::new();

    let orig_kw = paths.config_dir.join("junk-keywords.json");
    if orig_kw.exists() {
        if let Ok(bundle) = import_legacy_cleaner_file(&orig_kw) {
            if !bundle.keywords.is_empty() {
                let mut kw = lock_recover(&state.junk_keywords);
                let before = kw.keywords.len();
                for entry in &bundle.keywords {
                    kw.add_keyword(&entry.phrase, entry.weight);
                }
                kw.save_atomic(&state.config_files.junk_keywords)
                    .map_err(|e| e.to_string())?;
                let added = kw.keywords.len().saturating_sub(before);
                parts.push(format!("{added} new keyword(s) from junk-keywords.json"));
            }
        }
    }

    let orig_cleaner = paths.config_dir.join("junk-cleaner.json");
    if orig_cleaner.exists() {
        if let Ok(bundle) = import_legacy_cleaner_file(&orig_cleaner) {
            if !bundle.keywords.is_empty() {
                let mut kw = lock_recover(&state.junk_keywords);
                for entry in &bundle.keywords {
                    kw.add_keyword(&entry.phrase, entry.weight);
                }
                kw.save_atomic(&state.config_files.junk_keywords)
                    .map_err(|e| e.to_string())?;
            }
            if bundle.rules.is_some() || !bundle.brands.is_empty() {
                let mut cleaner = lock_recover(&state.junk_cleaner);
                if let Some(rules) = bundle.rules {
                    cleaner.junk_rules = rules;
                }
                if !bundle.brands.is_empty() {
                    cleaner.custom_brands = bundle.brands;
                }
                cleaner
                    .save_atomic(&state.config_files.junk_cleaner)
                    .map_err(|e| e.to_string())?;
                parts.push("19 rules from junk-cleaner.json".to_string());
            }
        }
    }

    let orig_lists = paths.config_dir.join("junk-lists.json");
    if orig_lists.exists() {
        if let Ok(raw) = std::fs::read_to_string(&orig_lists) {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
                let mut lists = lock_recover(&state.junk_lists);
                let mut merged = 0usize;
                let mut pull_list = |obj: &serde_json::Map<String, serde_json::Value>| {
                    for k in ["safeSenders", "SafeSenders", "safe_senders"] {
                        if let Some(arr) = obj.get(k).and_then(|v| v.as_array()) {
                            for s in arr.iter().filter_map(|v| v.as_str()) {
                                if let Some(d) = s.strip_prefix('@') {
                                    lists.add_safe_domain(d);
                                } else {
                                    lists.add_safe_sender(s);
                                }
                                merged += 1;
                            }
                        }
                    }
                    for k in ["safeRecipients", "SafeRecipients", "safe_recipients"] {
                        if let Some(arr) = obj.get(k).and_then(|v| v.as_array()) {
                            for s in arr.iter().filter_map(|v| v.as_str()) {
                                lists.add_safe_recipient(s);
                                merged += 1;
                            }
                        }
                    }
                    for k in ["blockedSenders", "BlockedSenders", "blocked_senders"] {
                        if let Some(arr) = obj.get(k).and_then(|v| v.as_array()) {
                            for s in arr.iter().filter_map(|v| v.as_str()) {
                                if let Some(d) = s.strip_prefix('@') {
                                    lists.add_blocked_domain(d);
                                } else {
                                    lists.add_blocked_sender(s);
                                }
                                merged += 1;
                            }
                        }
                    }
                    for k in ["blockedTlds", "BlockedTlds", "blockedTopLevelDomains", "blocked_tlds"] {
                        if let Some(arr) = obj.get(k).and_then(|v| v.as_array()) {
                            for s in arr.iter().filter_map(|v| v.as_str()) {
                                lists.add_blocked_tld(s);
                                merged += 1;
                            }
                        }
                    }
                };
                if let Some(obj) = val.as_object() {
                    pull_list(obj);
                    if let Some(accts) = obj.get("accounts").or_else(|| obj.get("Accounts")).and_then(|v| v.as_array()) {
                        for acct in accts.iter().filter_map(|v| v.as_object()) {
                            pull_list(acct);
                        }
                    }
                }
                if merged > 0 {
                    lists
                        .save_atomic(&state.config_files.junk_lists)
                        .map_err(|e| e.to_string())?;
                    parts.push(format!("{merged} Safe/Blocked entries from junk-lists.json"));
                }
            }
        }
    }

    let msg = if parts.is_empty() {
        format!(
            "No existing OpenOutlook junk config files found in {}.",
            paths.config_dir.display()
        )
    } else {
        format!(
            "Imported {} (read-only from {}).",
            parts.join(", "),
            paths.config_dir.display()
        )
    };
    append_cleaner_log(&state.config_files.junk_cleaner_log, &msg);
    Ok(msg)
}

#[tauri::command]
fn open_junk_keywords_file(state: State<'_, AppState>, app: AppHandle) -> Result<String, String> {
    let path = &state.config_files.junk_keywords;
    if !path.exists() {
        let kw = lock_recover(&state.junk_keywords).clone();
        kw.save_atomic(path).map_err(|e| e.to_string())?;
    }
    app.opener()
        .open_path(path.to_string_lossy().as_ref(), None::<&str>)
        .map_err(|e| format!("Failed opening keywords file: {e}"))?;
    Ok(format!("Opened {}", path.display()))
}

#[tauri::command]
fn get_junk_cleaner_log(state: State<'_, AppState>) -> Vec<String> {
    read_cleaner_log(&state.config_files.junk_cleaner_log, 200)
}

#[tauri::command]
async fn run_inbox_spam_check(
    store_id: Option<String>,
    folder_nid: u32,
    folder_role: String,
    force: Option<bool>,
    state: State<'_, AppState>,
) -> Result<SpamCheckResult, String> {
    let cleaner_cfg = lock_recover(&state.junk_cleaner).clone();
    let is_force = force.unwrap_or(false);
    if !is_force && (!cleaner_cfg.enabled || !cleaner_cfg.inbox_spam_check_enabled) {
        return Ok(SpamCheckResult {
            enabled: false,
            scanned: 0,
            hits: Vec::new(),
        });
    }
    let sid = {
        let reg = lock_recover(&state.stores);
        reg.resolve_id(store_id.as_deref())?
    };
    if let Some(acct_id) = sid.strip_prefix("acct:") {
        if !is_force && !cleaner_cfg.is_account_enabled(acct_id) {
            return Ok(SpamCheckResult {
                enabled: false,
                scanned: 0,
                hits: Vec::new(),
            });
        }
    }

    let engine = state.junk_engine();
    let contacts = state.contact_email_set();
    let exceptions = lock_recover(&state.spam_check_state).clone();
    let stores_arc = Arc::clone(&state.stores);
    let role_lower = folder_role.to_ascii_lowercase();

    tauri::async_runtime::spawn_blocking(move || -> Result<SpamCheckResult, String> {
        let reg = lock_recover(&stores_arc);
        let entry = reg
            .mounted
            .get(&sid)
            .ok_or_else(|| "Store not found".to_string())?;
        let own_email = store_own_email(entry);
        let store = &entry.store;
        let mut rows = store.pst().messages(folder_nid).map_err(|e| e.to_string())?;
        // Evaluate newest 200 messages first (matching OpenOutlook spec)
        rows.sort_by_key(|a| std::cmp::Reverse(a.received.max(a.sent)));
        rows.truncate(200);
        let scanned = rows.len();

        let (rules, use_keywords) = if role_lower == "junk" {
            (&cleaner_cfg.junk_rules, true)
        } else {
            (&cleaner_cfg.inbox_rules, cleaner_cfg.inbox_use_keywords)
        };

        let mut hits = Vec::new();
        for row in rows {
            let Ok(msg) = store.pst().open_message(row.nid) else {
                continue;
            };
            let internet_id = msg.str_prop(0x1035).unwrap_or_default();
            let exc_key = spam_exception_key(&sid, row.nid, &internet_id);
            if role_lower == "junk" {
                if exceptions.is_keep_in_junk(&exc_key) {
                    continue;
                }
            } else if exceptions.is_not_spam(&exc_key) {
                continue;
            }

            let sender_name = msg.sender_name();
            let sender_email = msg.sender_email();
            let subject = msg.subject();
            let verdict = evaluate_pst_message(
                &engine,
                &msg,
                row.flag_status,
                own_email,
                rules,
                use_keywords,
                &cleaner_cfg.custom_brands,
                &contacts,
            );
            drop(msg);
            if verdict.action == JunkAction::MarkJunk {
                hits.push(SpamCheckHit {
                    nid: row.nid,
                    sender: if sender_email.is_empty() {
                        sender_name
                    } else {
                        sender_email
                    },
                    subject,
                    score: verdict.score,
                    threshold: verdict.threshold,
                    reason: verdict.summary,
                    rules: verdict.matched_rules.into_iter().map(|r| r.id).collect(),
                });
            }
        }
        Ok(SpamCheckResult {
            enabled: true,
            scanned,
            hits,
        })
    })
    .await
    .map_err(|e| format!("Inbox spam check failed: {e}"))?
}

#[tauri::command]
fn record_spam_check_exception(
    store_id: Option<String>,
    msg_nid: u32,
    folder_role: String,
    is_exception: bool,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let (sid, internet_id) = {
        let reg = lock_recover(&state.stores);
        let sid = reg.resolve_id(store_id.as_deref())?;
        let imid = reg
            .get(Some(&sid))
            .ok()
            .and_then(|s| s.pst().open_message(msg_nid).ok())
            .and_then(|m| m.str_prop(0x1035))
            .unwrap_or_default();
        (sid, imid)
    };
    let key = spam_exception_key(&sid, msg_nid, &internet_id);
    let mut sc = lock_recover(&state.spam_check_state);
    if folder_role.eq_ignore_ascii_case("junk") {
        sc.set_keep_in_junk(&key, is_exception);
    } else {
        sc.set_not_spam(&key, is_exception);
    }
    sc.save_atomic(&state.config_files.inbox_spam_check)
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn preview_clean_junk(
    store_id: Option<String>,
    state: State<'_, AppState>,
) -> Result<CleanJunkPreviewResult, String> {
    let cleaner_cfg = lock_recover(&state.junk_cleaner).clone();
    let engine = state.junk_engine();
    let contacts = state.contact_email_set();
    let exceptions = lock_recover(&state.spam_check_state).clone();
    let stores_arc = Arc::clone(&state.stores);

    tauri::async_runtime::spawn_blocking(move || -> Result<CleanJunkPreviewResult, String> {
        let reg = lock_recover(&stores_arc);
        let sid = reg.resolve_id(store_id.as_deref())?;
        let entry = reg
            .mounted
            .get(&sid)
            .ok_or_else(|| "Store not found".to_string())?;
        let own_email = store_own_email(entry);
        let pst = entry.store.pst();
        let Some(junk_nid) = find_folder_by_names(pst, &["Junk Email", "Spam"]) else {
            return Err("No Junk Email / Spam folder found in this mailbox.".into());
        };
        let mut rows = pst.messages(junk_nid).map_err(|e| e.to_string())?;
        rows.sort_by_key(|a| std::cmp::Reverse(a.received.max(a.sent)));
        let scanned = rows.len();

        let mut items = Vec::new();
        for row in rows {
            if items.len() >= cleaner_cfg.auto_clean_max_moves {
                break;
            }
            let Ok(msg) = pst.open_message(row.nid) else {
                continue;
            };
            let internet_id = msg.str_prop(0x1035).unwrap_or_default();
            let exc_key = spam_exception_key(&sid, row.nid, &internet_id);
            if exceptions.is_keep_in_junk(&exc_key) {
                continue;
            }
            let sender_name = msg.sender_name();
            let sender_email = msg.sender_email();
            let subject = msg.subject();
            let verdict = evaluate_pst_message(
                &engine,
                &msg,
                row.flag_status,
                own_email,
                &cleaner_cfg.junk_rules,
                true,
                &cleaner_cfg.custom_brands,
                &contacts,
            );
            drop(msg);
            if verdict.action == JunkAction::MarkJunk {
                items.push(CleanJunkPreviewItem {
                    nid: row.nid,
                    sender: if sender_email.is_empty() {
                        sender_name
                    } else {
                        sender_email
                    },
                    subject,
                    received_iso: row.received_iso.or(row.sent_iso),
                    score: verdict.score,
                    reason: verdict.summary,
                });
            }
        }
        Ok(CleanJunkPreviewResult {
            store_id: sid,
            store_name: entry.display_name.clone(),
            scanned,
            items,
        })
    })
    .await
    .map_err(|e| format!("Clean Junk preview failed: {e}"))?
}

#[tauri::command]
fn execute_clean_junk(
    store_id: Option<String>,
    msg_nids: Vec<u32>,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<ActionResult, String> {
    if msg_nids.is_empty() {
        return Ok(ActionResult {
            ok: false,
            simulated: false,
            message: "No junk messages selected to clean.".into(),
        });
    }
    let mut reg = lock_recover(&state.stores);
    let sid = reg.resolve_id(store_id.as_deref())?;
    let store_name = reg
        .mounted
        .get(&sid)
        .map(|m| m.display_name.clone())
        .unwrap_or_default();
    let store = reg.get_mut(Some(&sid))?;
    let (moved, dest_name) =
        move_nids_to_named_folder(store, &msg_nids, &["Deleted Items", "Trash"])?;
    append_cleaner_log(
        &state.config_files.junk_cleaner_log,
        &format!("Clean Junk Now ({store_name}): moved {moved} message(s) to {dest_name}."),
    );
    let _ = app.emit("store-updated", 0u32);
    Ok(ActionResult {
        ok: true,
        simulated: false,
        message: format!("Moved {moved} junk message(s) to {dest_name}."),
    })
}

#[tauri::command]
fn junk_action_message(
    store_id: Option<String>,
    msg_nids: Vec<u32>,
    action: String,
    also_trust: Option<bool>,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<ActionResult, String> {
    if msg_nids.is_empty() {
        return Ok(ActionResult {
            ok: false,
            simulated: false,
            message: "No messages selected.".into(),
        });
    }
    let mut reg = lock_recover(&state.stores);
    let sid = reg.resolve_id(store_id.as_deref())?;
    let store = reg.get_mut(Some(&sid))?;

    let mut senders = BTreeSet::new();
    let mut recipients = BTreeSet::new();
    for &nid in &msg_nids {
        if let Ok(msg) = store.pst().open_message(nid) {
            let em = msg.sender_email().trim().to_ascii_lowercase();
            if em.contains('@') {
                senders.insert(em);
            }
            for addr in split_email_list(&msg.to()) {
                let norm = addr.trim().trim_matches(['<', '>']).to_ascii_lowercase();
                if norm.contains('@') {
                    recipients.insert(norm);
                }
            }
        }
    }

    let message = match action.as_str() {
        "block_sender" => {
            {
                let mut lists = lock_recover(&state.junk_lists);
                for s in &senders {
                    lists.add_blocked_sender(s);
                }
                lists
                    .save_atomic(&state.config_files.junk_lists)
                    .map_err(|e| e.to_string())?;
            }
            let moved_note = if store.is_writable_store() {
                match move_nids_to_named_folder(store, &msg_nids, &["Junk Email", "Spam"]) {
                    Ok((n, dest)) => format!(" and moved {n} message(s) to {dest}"),
                    Err(_) => String::new(),
                }
            } else {
                String::new()
            };
            format!("Blocked {} sender(s){moved_note}.", senders.len())
        }
        "never_block_sender" => {
            let mut lists = lock_recover(&state.junk_lists);
            for s in &senders {
                lists.add_safe_sender(s);
            }
            lists
                .save_atomic(&state.config_files.junk_lists)
                .map_err(|e| e.to_string())?;
            format!("Added {} sender(s) to Safe Senders.", senders.len())
        }
        "never_block_domain" => {
            let mut lists = lock_recover(&state.junk_lists);
            let mut count = 0usize;
            for s in &senders {
                if let Some((_, dom)) = s.rsplit_once('@') {
                    lists.add_safe_domain(dom);
                    count += 1;
                }
            }
            lists
                .save_atomic(&state.config_files.junk_lists)
                .map_err(|e| e.to_string())?;
            format!("Added {count} domain(s) to Safe Domains.")
        }
        "never_block_list" => {
            let mut lists = lock_recover(&state.junk_lists);
            for r in &recipients {
                lists.add_safe_recipient(r);
            }
            lists
                .save_atomic(&state.config_files.junk_lists)
                .map_err(|e| e.to_string())?;
            format!(
                "Added {} recipient/mailing-list address(es) to Safe Recipients.",
                recipients.len()
            )
        }
        "not_junk" => {
            if also_trust.unwrap_or(false) {
                let mut lists = lock_recover(&state.junk_lists);
                for s in &senders {
                    lists.add_safe_sender(s);
                }
                lists
                    .save_atomic(&state.config_files.junk_lists)
                    .map_err(|e| e.to_string())?;
            }
            let (moved, dest) = move_nids_to_named_folder(store, &msg_nids, &["Inbox"])?;
            if also_trust.unwrap_or(false) {
                format!("Moved {moved} message(s) to {dest} and added sender to Safe Senders.")
            } else {
                format!("Moved {moved} message(s) to {dest}.")
            }
        }
        other => return Err(format!("Unknown junk action: {other}")),
    };

    drop(reg);
    reconcile_tray_indicator(&app, &state);
    append_cleaner_log(&state.config_files.junk_cleaner_log, &message);
    let _ = app.emit("store-updated", 0u32);
    Ok(ActionResult {
        ok: true,
        simulated: false,
        message,
    })
}

#[tauri::command]
fn open_external_url(url: String, app: AppHandle) -> Result<(), String> {
    let safe_url = try_parse_link(&url).ok_or_else(|| {
        "Rejected link: only http://, https://, or mailto: URLs are allowed".to_string()
    })?;
    app.opener()
        .open_url(&safe_url, None::<&str>)
        .map_err(|e| format!("Failed opening external URL: {e}"))
}

#[tauri::command]
fn create_sample_pst(state: State<'_, AppState>) -> Result<StoreSummary, String> {
    let (path, pst) = sample_pst::create_spike_sample_pst().map_err(|e| e.to_string())?;
    let sid = "sample".to_string();
    let display_name = pst.display_name().to_string();
    let summary = StoreSummary {
        store_id: sid.clone(),
        path: path.display().to_string(),
        display_name: display_name.clone(),
        writable: pst.is_writable(),
        is_sample: true,
        account_id: None,
        journal_pending: pst.journal_pending(),
        ipm_root: pst.ipm_root(),
    };
    lock_recover(&state.stores).insert_or_replace(
        MountedStore {
            store_id: sid,
            display_name,
            path: path.display().to_string(),
            kind: "sample".into(),
            store: OpenStore::RawPst {
                pst: Box::new(pst),
                is_sample: true,
                allow_editing: true,
                _cleanup: SamplePstCleanup(Some(path)),
            },
        },
        true,
    );
    Ok(summary)
}

#[tauri::command]
fn open_pst_readonly(path: String, state: State<'_, AppState>) -> Result<StoreSummary, String> {
    let pb = PathBuf::from(&path);
    let sid = pst_store_id(&pb);

    // Always open user-selected PSTs strictly READ-ONLY so real files are never touched.
    // Mounted alongside all existing mailboxes (never closes your email accounts!).
    let pst = Pst::open(&pb, false).map_err(|e| e.to_string())?;
    let raw_name = pst.display_name().to_string();
    let display_name = if raw_name.trim().is_empty() {
        pb.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| pb.display().to_string())
    } else {
        raw_name
    };
    let summary = StoreSummary {
        store_id: sid.clone(),
        path: pb.display().to_string(),
        display_name: display_name.clone(),
        writable: false,
        is_sample: false,
        account_id: None,
        journal_pending: pst.journal_pending(),
        ipm_root: pst.ipm_root(),
    };

    lock_recover(&state.stores).insert_or_replace(
        MountedStore {
            store_id: sid,
            display_name,
            path: pb.display().to_string(),
            kind: "pst".into(),
            store: OpenStore::RawPst {
                pst: Box::new(pst),
                is_sample: false,
                allow_editing: false,
                _cleanup: SamplePstCleanup(None),
            },
        },
        true,
    );

    // Persist pinned PST path so it stays mounted in the folder tree across restarts
    let mut settings = lock_recover(&state.settings);
    if !settings.pinned_pst_paths.contains(&pb) {
        settings.pinned_pst_paths.push(pb);
        let _ = settings.save_atomic(&state.config_files.settings);
    }

    Ok(summary)
}

#[derive(Debug, Serialize)]
struct DataFileRow {
    store_id: String,
    name: String,
    location: String,
    size_bytes: u64,
    kind: String, // "account" | "pst" | "sample"
    status: String, // "up to date" | "editable" | "read-only"
    writable: bool,
    is_default: bool,
    can_enable_editing: bool,
    account_id: Option<String>,
}

#[derive(Debug, Serialize)]
struct PstRepairReport {
    store_name: String,
    applied: bool,
    check: CheckReport,
    verify: VerifyReport,
    fix: Option<FixReport>,
    check_text: String,
    verify_text: String,
}

#[tauri::command]
fn list_data_files(state: State<'_, AppState>) -> Vec<DataFileRow> {
    let default_acct_id = {
        let s = lock_recover(&state.settings);
        s.default_account_id
            .clone()
            .or_else(|| s.accounts.first().map(|a| a.id.clone()))
    };
    let reg = lock_recover(&state.stores);
    let mut rows = Vec::with_capacity(reg.order.len());
    for sid in &reg.order {
        let Some(m) = reg.mounted.get(sid) else {
            continue;
        };
        let size_bytes = std::fs::metadata(&m.path).map(|md| md.len()).unwrap_or(0);
        let writable = m.store.is_writable_store();
        let is_ost = std::path::Path::new(&m.path)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("ost"));
        let status = match m.kind.as_str() {
            "account" => "up to date".to_string(),
            _ if writable => "editable".to_string(),
            _ => "read-only".to_string(),
        };
        let account_id = m.store.active_account_id().map(str::to_string);
        let is_default = account_id.is_some() && account_id == default_acct_id;
        rows.push(DataFileRow {
            store_id: m.store_id.clone(),
            name: m.display_name.clone(),
            location: m.path.clone(),
            size_bytes,
            kind: m.kind.clone(),
            status,
            writable,
            is_default,
            can_enable_editing: m.kind == "pst" && !is_ost,
            account_id,
        });
    }
    rows
}

#[tauri::command]
fn set_default_account(
    account_id: String,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<String, String> {
    let mut settings = lock_recover(&state.settings);
    let acct = settings
        .accounts
        .iter()
        .find(|a| a.id == account_id)
        .ok_or_else(|| format!("Account '{account_id}' not found."))?
        .clone();
    settings.default_account_id = Some(account_id);
    settings
        .save_atomic(&state.config_files.settings)
        .map_err(|e| e.to_string())?;
    drop(settings);
    let _ = app.emit("accounts-updated", &acct.id);
    Ok(format!("Set '{}' as the default account.", acct.email))
}

/// Sets how much mail an account's local mirror keeps: `months` back (default 12), or the whole mailbox with 0. The next
/// sync downloads what the new window adds; a shorter window removes the local messages older than it.
#[tauri::command]
fn set_account_sync_window(
    account_id: String,
    months: u16,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<String, String> {
    if months > 600 {
        return Err("The sync window must be 0 (whole mailbox) to 600 months.".into());
    }
    let account = lock_recover(&state.settings)
        .accounts
        .iter()
        .find(|a| a.id == account_id)
        .cloned()
        .ok_or_else(|| format!("Account '{account_id}' not found."))?;
    if account.provider == AccountProvider::LocalPst {
        return Err("Only email accounts have a sync window.".into());
    }
    // mount with the current window first, so the mirror sees the change (restarts its delta rounds, trims if shorter)
    let sid = ensure_account_mounted(&state.stores, &state.config_files.mirrors_dir, &account)?;
    let removed = sync_engine::MirrorHost::with_mirror(&RegistryMirrorHost { stores: &state.stores, store_id: sid }, |m| m.set_sync_months(months, now_unix_secs()))?
        .map_err(|e| e.to_string())?;
    {
        let mut settings = lock_recover(&state.settings);
        if let Some(a) = settings.accounts.iter_mut().find(|a| a.id == account_id) {
            a.sync_months = months;
        }
        settings
            .save_atomic(&state.config_files.settings)
            .map_err(|e| e.to_string())?;
    }
    let _ = app.emit("accounts-updated", &account_id);
    let what = if months == 0 { "the whole mailbox".to_string() } else { format!("the last {months} month(s)") };
    let trimmed = if removed > 0 { format!("; {removed} older message(s) removed from this computer") } else { String::new() };
    Ok(format!("'{}' now keeps {what} on this computer{trimmed}. The next Send/Receive downloads the rest.", account.email))
}

#[tauri::command]
fn reorder_accounts(
    account_ids: Vec<String>,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<Vec<AccountConfig>, String> {
    let mut settings = lock_recover(&state.settings);
    let mut reordered = Vec::with_capacity(settings.accounts.len());
    for id in &account_ids {
        if let Some(a) = settings.accounts.iter().find(|a| &a.id == id) {
            if !reordered.iter().any(|x: &AccountConfig| x.id == a.id) {
                reordered.push(a.clone());
            }
        }
    }
    for a in &settings.accounts {
        if !reordered.iter().any(|x| x.id == a.id) {
            reordered.push(a.clone());
        }
    }
    settings.accounts = reordered.clone();
    settings
        .save_atomic(&state.config_files.settings)
        .map_err(|e| e.to_string())?;
    drop(settings);
    let _ = app.emit("accounts-updated", "reorder");
    Ok(reordered)
}

#[tauri::command]
fn create_new_pst(
    dest_path: String,
    display_name: Option<String>,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<StoreSummary, String> {
    let mut pb = PathBuf::from(dest_path.trim());
    if pb.extension().is_none() {
        pb.set_extension("pst");
    }
    if pb.exists() {
        return Err(format!(
            "Refused: '{}' already exists. Choose a new filename or use Add… to open it.",
            pb.display()
        ));
    }
    if let Some(parent) = pb.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed creating parent directory: {e}"))?;
        }
    }
    let name = display_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            pb.file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Archive".to_string())
        });

    let mut pst = Pst::create(&pb, &name).map_err(|e| format!("Failed creating PST: {e}"))?;
    let ipm = pst.ipm_root();
    for folder in ["Inbox", "Sent Items", "Drafts", "Deleted Items", "Archive"] {
        if pst.folder_find(ipm, folder).is_err() {
            let _ = pst.folder_create(ipm, folder, Some("IPF.Note"));
        }
    }

    let sid = pst_store_id(&pb);
    let summary = StoreSummary {
        store_id: sid.clone(),
        path: pb.display().to_string(),
        display_name: name.clone(),
        writable: true,
        is_sample: false,
        account_id: None,
        journal_pending: pst.journal_pending(),
        ipm_root: ipm,
    };

    lock_recover(&state.stores).insert_or_replace(
        MountedStore {
            store_id: sid,
            display_name: name,
            path: pb.display().to_string(),
            kind: "pst".into(),
            store: OpenStore::RawPst {
                pst: Box::new(pst),
                is_sample: false,
                allow_editing: true,
                _cleanup: SamplePstCleanup(None),
            },
        },
        true,
    );

    {
        let mut settings = lock_recover(&state.settings);
        if !settings.pinned_pst_paths.contains(&pb) {
            settings.pinned_pst_paths.push(pb.clone());
        }
        settings.set_pst_editable(&pb, true);
        let _ = settings.save_atomic(&state.config_files.settings);
    }

    let _ = app.emit("store-updated", 0u32);
    Ok(summary)
}

#[tauri::command]
fn open_pst_by_path(path: String, state: State<'_, AppState>) -> Result<StoreSummary, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("Please enter a path to a .pst or .ost file.".into());
    }
    let pb = PathBuf::from(trimmed);
    if !pb.exists() {
        return Err(format!("File not found: {}", pb.display()));
    }
    let ext_ok = pb
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("pst") || e.eq_ignore_ascii_case("ost"));
    if !ext_ok {
        return Err("Only .pst and .ost Outlook Data Files can be added.".into());
    }
    open_pst_readonly(trimmed.to_string(), state)
}

#[tauri::command]
fn set_pst_editable_mode(
    store_id: String,
    allow_editing: bool,
    create_backup: Option<bool>,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<String, String> {
    let mut reg = lock_recover(&state.stores);
    let Some(entry) = reg.mounted.remove(&store_id) else {
        return Err(format!("Store '{store_id}' is not mounted."));
    };
    if entry.kind != "pst" {
        reg.mounted.insert(store_id, entry);
        return Err("Allow Editing toggle only applies to user .pst data files.".into());
    }
    let pb = PathBuf::from(&entry.path);
    let is_ost = pb
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("ost"));
    if is_ost && allow_editing {
        reg.mounted.insert(store_id, entry);
        return Err(
            "Refused: Outlook .ost cache files are always strictly Read-Only.".into(),
        );
    }

    let display_name = entry.display_name.clone();
    let path_str = entry.path.clone();
    // Explicitly drop old handle before re-opening (and before optional .bak copy)
    drop(entry);

    let mut backup_note = String::new();
    if allow_editing && create_backup.unwrap_or(true) {
        let mut bak_os = pb.as_os_str().to_os_string();
        bak_os.push(".bak");
        let bak_path = PathBuf::from(bak_os);
        if !bak_path.exists() {
            match std::fs::copy(&pb, &bak_path) {
                Ok(_) => {
                    backup_note = format!(" Backup saved to {}.", bak_path.display());
                }
                Err(e) => {
                    // Restore read-only handle cleanly before returning error
                    if let Ok(ro) = Pst::open(&pb, false) {
                        reg.mounted.insert(
                            store_id,
                            MountedStore {
                                store_id: pst_store_id(&pb),
                                display_name,
                                path: path_str,
                                kind: "pst".into(),
                                store: OpenStore::RawPst {
                                    pst: Box::new(ro),
                                    is_sample: false,
                                    allow_editing: false,
                                    _cleanup: SamplePstCleanup(None),
                                },
                            },
                        );
                    }
                    return Err(format!("Backup copy failed (file left read-only): {e}"));
                }
            }
        }
    }

    let reopen_res = Pst::open(&pb, allow_editing);
    match reopen_res {
        Ok(pst) => {
            reg.mounted.insert(
                store_id.clone(),
                MountedStore {
                    store_id,
                    display_name: display_name.clone(),
                    path: path_str,
                    kind: "pst".into(),
                    store: OpenStore::RawPst {
                        pst: Box::new(pst),
                        is_sample: false,
                        allow_editing,
                        _cleanup: SamplePstCleanup(None),
                    },
                },
            );
            drop(reg);
            {
                let mut settings = lock_recover(&state.settings);
                settings.set_pst_editable(&pb, allow_editing);
                let _ = settings.save_atomic(&state.config_files.settings);
            }
            let _ = app.emit("store-updated", 0u32);
            if allow_editing {
                Ok(format!(
                    "Enabled editing for '{display_name}'.{backup_note}"
                ))
            } else {
                Ok(format!("Switched '{display_name}' back to Read-Only mode."))
            }
        }
        Err(err) => {
            // Fall back cleanly to read-only handle
            if let Ok(ro) = Pst::open(&pb, false) {
                reg.mounted.insert(
                    store_id.clone(),
                    MountedStore {
                        store_id,
                        display_name,
                        path: path_str,
                        kind: "pst".into(),
                        store: OpenStore::RawPst {
                            pst: Box::new(ro),
                            is_sample: false,
                            allow_editing: false,
                            _cleanup: SamplePstCleanup(None),
                        },
                    },
                );
            }
            Err(format!(
                "Could not open PST for editing (kept Read-Only — only Unicode-512 PSTs are writable): {err}"
            ))
        }
    }
}

#[tauri::command]
fn open_file_location(path: String, app: AppHandle) -> Result<String, String> {
    let pb = PathBuf::from(path.trim());
    let dir = if pb.is_dir() {
        pb
    } else {
        pb.parent()
            .map(PathBuf::from)
            .ok_or_else(|| "File has no parent folder.".to_string())?
    };
    if !dir.exists() {
        return Err(format!("Folder does not exist: {}", dir.display()));
    }
    app.opener()
        .open_path(dir.to_string_lossy().as_ref(), None::<&str>)
        .map_err(|e| format!("Failed opening folder: {e}"))?;
    Ok(format!("Opened folder {}", dir.display()))
}

#[tauri::command]
async fn repair_pst_store(
    store_id: Option<String>,
    apply: bool,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<PstRepairReport, String> {
    // Pause background sync while scanning/repairing
    let _sync_guard = state.sync_lock.lock().await;
    let stores_arc = Arc::clone(&state.stores);
    let report = tauri::async_runtime::spawn_blocking(move || -> Result<PstRepairReport, String> {
        let mut reg = lock_recover(&stores_arc);
        let sid = reg.resolve_id(store_id.as_deref())?;
        let store_name = reg
            .mounted
            .get(&sid)
            .map(|m| m.display_name.clone())
            .unwrap_or_default();
        let store = reg.get_mut(Some(&sid))?;
        let fix = if apply {
            let pst_mut = match store {
                OpenStore::AccountMirror { mirror, .. } => mirror.pst_mut(),
                OpenStore::RawPst {
                    pst,
                    is_sample,
                    allow_editing,
                    ..
                } if (*is_sample || *allow_editing) && pst.is_writable() => pst,
                _ => {
                    return Err(
                        "Store is Read-Only. Enable 'Allow Editing' in Data Files → Settings… before repairing."
                            .into(),
                    );
                }
            };
            Some(pst_mut.fix(true).map_err(|e| e.to_string())?)
        } else {
            None
        };
        let (check, check_text) = store.pst().check().map_err(|e| e.to_string())?;
        let verify = store.pst().verify().map_err(|e| e.to_string())?;
        let verify_text = verify.text.clone();
        Ok(PstRepairReport {
            store_name,
            applied: apply,
            check,
            verify,
            fix,
            check_text,
            verify_text,
        })
    })
    .await
    .map_err(|e| format!("Repair worker failed: {e}"))??;

    if apply {
        let _ = app.emit("store-updated", 0u32);
    }
    Ok(report)
}

fn build_folder_tree(
    pst: &Pst,
    parent: u32,
    depth: usize,
    mapped_mirror_names: Option<&HashMap<u32, String>>,
) -> Result<Vec<FolderNode>, openpst_rs::Error> {
    if depth > 16 {
        return Ok(Vec::new());
    }
    let children = pst.folder_children(parent)?;
    let mut nodes = Vec::with_capacity(children.len());
    for mut info in children {
        let sub = if info.has_subfolders {
            build_folder_tree(pst, info.nid, depth + 1, mapped_mirror_names)?
        } else {
            Vec::new()
        };
        if let Some(mapped) = mapped_mirror_names {
            if let Some(clean_name) = mapped.get(&info.nid) {
                info.name = clean_name.clone();
            } else if info.content_count == 0 && sub.is_empty() {
                // Hide stale empty unmapped folders (e.g. pre-created Outlook defaults inside a Gmail mirror)
                continue;
            }
        }
        nodes.push(FolderNode {
            info,
            children: sub,
        });
    }
    Ok(nodes)
}

#[tauri::command]
fn get_folders(
    store_id: Option<String>,
    state: State<'_, AppState>,
) -> Result<Vec<FolderNode>, String> {
    let reg = lock_recover(&state.stores);
    let sid = reg.resolve_id(store_id.as_deref())?;
    let entry = reg
        .mounted
        .get(&sid)
        .ok_or_else(|| "No mailbox or PST store is open".to_string())?;
    Ok(build_mounted_store_tree(entry).folders)
}

#[tauri::command]
fn get_messages(
    store_id: Option<String>,
    folder_nid: u32,
    state: State<'_, AppState>,
) -> Result<Vec<MsgRow>, String> {
    let reg = lock_recover(&state.stores);
    let store = reg.get(store_id.as_deref())?;
    let mut rows = store.pst().messages(folder_nid).map_err(|e| e.to_string())?;
    rows.sort_by(|a, b| b.received.cmp(&a.received).then_with(|| a.nid.cmp(&b.nid)));
    Ok(rows)
}

#[tauri::command]
async fn search_messages(
    query: String,
    store_id: Option<String>,
    folder_nid: Option<u32>,
    search_body: Option<bool>,
    skip_deleted: Option<bool>,
    state: State<'_, AppState>,
) -> Result<Vec<MultiStoreSearchHit>, String> {
    let trimmed = query.trim().to_string();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let search_body = search_body.unwrap_or(false);
    let skip_deleted = skip_deleted.unwrap_or(false);
    let stores_arc = Arc::clone(&state.stores);
    tauri::async_runtime::spawn_blocking(move || -> Result<Vec<MultiStoreSearchHit>, String> {
        let reg = lock_recover(&stores_arc);
        let target_ids: Vec<String> = match store_id.as_deref().filter(|s| !s.trim().is_empty()) {
            Some(sid) => vec![reg.resolve_id(Some(sid))?],
            None => reg.order.clone(),
        };
        let folder_slice = folder_nid.map(|nid| vec![nid]);
        let mut all_hits = Vec::new();
        for sid in target_ids {
            let Some(entry) = reg.mounted.get(&sid) else {
                continue;
            };
            let opts = SearchOptions {
                search_body,
                skip_deleted,
                limit: 300,
                folders: folder_slice.as_deref(),
                cancel: None,
            };
            if let Ok(hits) = entry.store.pst().search(&trimmed, &opts) {
                for hit in hits {
                    all_hits.push(MultiStoreSearchHit {
                        store_id: entry.store_id.clone(),
                        store_name: entry.display_name.clone(),
                        hit,
                    });
                }
            }
        }
        all_hits.sort_by(|a, b| {
            b.hit
                .received
                .cmp(&a.hit.received)
                .then_with(|| a.hit.nid.cmp(&b.hit.nid))
        });
        Ok(all_hits)
    })
    .await
    .map_err(|e| format!("Search worker failed: {e}"))?
}

#[tauri::command]
async fn check_pst_health(
    store_id: Option<String>,
    state: State<'_, AppState>,
) -> Result<PstHealthReport, String> {
    let stores_arc = Arc::clone(&state.stores);
    tauri::async_runtime::spawn_blocking(move || -> Result<PstHealthReport, String> {
        let reg = lock_recover(&stores_arc);
        let store = reg.get(store_id.as_deref())?;
        let (check, check_text) = store.pst().check().map_err(|e| e.to_string())?;
        let verify = store.pst().verify().map_err(|e| e.to_string())?;
        let verify_text = verify.text.clone();
        Ok(PstHealthReport {
            check,
            verify,
            check_text,
            verify_text,
        })
    })
    .await
    .map_err(|e| format!("PST health check failed: {e}"))?
}

#[tauri::command]
async fn scan_folder_junk(
    store_id: Option<String>,
    folder_nid: u32,
    move_flagged: Option<bool>,
    state: State<'_, AppState>,
) -> Result<FolderJunkScanResult, String> {
    let engine = state.junk_engine();
    let cleaner_cfg = lock_recover(&state.junk_cleaner).clone();
    let contacts = state.contact_email_set();
    let stores_arc = Arc::clone(&state.stores);
    let move_to_junk = move_flagged.unwrap_or(false);

    tauri::async_runtime::spawn_blocking(move || -> Result<FolderJunkScanResult, String> {
        let mut reg = lock_recover(&stores_arc);
        let sid = reg.resolve_id(store_id.as_deref())?;
        let own_email_owned = reg
            .mounted
            .get(&sid)
            .and_then(store_own_email)
            .map(str::to_string);
        let store = reg.get_mut(Some(&sid))?;
        let rows = store.pst().messages(folder_nid).map_err(|e| e.to_string())?;
        let scanned = rows.len();

        let can_move = move_to_junk && store.is_writable_store();
        let junk_folder_nid = if can_move {
            find_folder_by_names(store.pst(), &["Junk Email", "Spam"])
        } else {
            None
        };

        let mut hits = Vec::new();
        let mut nids_to_move = Vec::new();

        for row in rows {
            let Ok(msg) = store.pst().open_message(row.nid) else {
                continue;
            };
            let sender_name = msg.sender_name();
            let sender_email = msg.sender_email();
            let subject = msg.subject();
            let verdict = evaluate_pst_message(
                &engine,
                &msg,
                row.flag_status,
                own_email_owned.as_deref(),
                &cleaner_cfg.junk_rules,
                true,
                &cleaner_cfg.custom_brands,
                &contacts,
            );
            drop(msg);

            if verdict.action == JunkAction::MarkJunk {
                let will_move = junk_folder_nid.is_some() && junk_folder_nid != Some(folder_nid);
                if will_move {
                    nids_to_move.push(row.nid);
                }
                hits.push(FolderJunkHit {
                    nid: row.nid,
                    subject,
                    sender: if sender_email.is_empty() {
                        sender_name
                    } else {
                        sender_email
                    },
                    verdict,
                    moved_to_junk: will_move,
                });
            }
        }

        let mut moved = 0usize;
        if let Some(dest) = junk_folder_nid {
            if !nids_to_move.is_empty() {
                match store {
                    OpenStore::RawPst { pst, .. } => {
                        pst.move_messages(&nids_to_move, dest)
                            .map_err(|e| e.to_string())?;
                        moved = nids_to_move.len();
                    }
                    OpenStore::AccountMirror { mirror, .. } => {
                        if let Some(junk_remote) = mirror
                            .sync_db()
                            .list_folders()
                            .ok()
                            .and_then(|fs| fs.into_iter().find(|f| f.pst_nid == dest))
                        {
                            mirror
                                .local_move_messages(&nids_to_move, &junk_remote.remote_id)
                                .map_err(|e| e.to_string())?;
                            moved = nids_to_move.len();
                        }
                    }
                }
            }
        }

        Ok(FolderJunkScanResult {
            scanned,
            flagged: hits.len(),
            moved,
            hits,
        })
    })
    .await
    .map_err(|e| format!("Junk scan failed: {e}"))?
}

struct ReadMessagePayload {
    subject: String,
    sender_name: String,
    sender_email: String,
    representing_name: Option<String>,
    representing_email: Option<String>,
    to: String,
    cc: String,
    bcc: Option<String>,
    importance: i32,
    is_flagged: bool,
    own_address: Option<String>,
    sent_iso: Option<String>,
    received_iso: Option<String>,
    attachments: Vec<AttachmentInfo>,
    html_opt: Option<String>,
    text_opt: Option<String>,
    headers_opt: Option<String>,
    cid_map: HashMap<String, Vec<u8>>,
}

#[tauri::command]
async fn read_message(
    store_id: Option<String>,
    msg_nid: u32,
    load_external: bool,
    state: State<'_, AppState>,
) -> Result<RenderedMessage, String> {
    let stores_arc = Arc::clone(&state.stores);
    let payload = tauri::async_runtime::spawn_blocking(move || -> Result<ReadMessagePayload, String> {
        let reg = lock_recover(&stores_arc);
        let sid = reg.resolve_id(store_id.as_deref())?;
        let entry = reg
            .mounted
            .get(&sid)
            .ok_or_else(|| "Store not found".to_string())?;
        let own_address = store_own_email(entry).map(str::to_string);
        let msg = entry.store.pst().open_message(msg_nid).map_err(|e| e.to_string())?;
        let attachments = msg.attachments().map_err(|e| e.to_string())?;
        let mut cid_map = HashMap::new();
        for att in &attachments {
            let cid = att.cid.trim().trim_matches(|c| c == '<' || c == '>');
            if !cid.is_empty() && att.method == 1 {
                if let Ok(bytes) = msg.attachment_data(att.index) {
                    cid_map.insert(cid.to_ascii_lowercase(), bytes);
                }
            }
        }
        Ok(ReadMessagePayload {
            subject: msg.subject(),
            sender_name: msg.sender_name(),
            sender_email: msg.sender_email(),
            representing_name: msg.str_prop(0x0042),
            representing_email: msg.str_prop(0x0065),
            to: msg.to(),
            cc: msg.cc(),
            bcc: msg.str_prop(0x0E02),
            importance: msg.i64_prop(0x0017, 1) as i32,
            is_flagged: msg.i64_prop(0x1090, 0) == 2,
            own_address,
            sent_iso: openpst_rs::filetime_to_iso(msg.sent()),
            received_iso: openpst_rs::filetime_to_iso(msg.received()),
            attachments,
            html_opt: msg.html_body(),
            text_opt: msg.text_body(),
            headers_opt: msg.transport_headers(),
            cid_map,
        })
    })
    .await
    .map_err(|e| format!("PST reader task failed: {e}"))??;

    let preview: Option<String> = payload
        .text_opt
        .as_deref()
        .map(|t| t.chars().take(1024).collect());
    let cleaner_cfg = lock_recover(&state.junk_cleaner).clone();
    let contacts = state.contact_email_set();
    let junk_verdict = state.junk_engine().evaluate_with_rules(
        &MessageInspectInput {
            sender_name: &payload.sender_name,
            sender_email: &payload.sender_email,
            representing_name: payload.representing_name.as_deref(),
            representing_email: payload.representing_email.as_deref(),
            to: &payload.to,
            cc: if payload.cc.trim().is_empty() {
                None
            } else {
                Some(payload.cc.as_str())
            },
            bcc: payload.bcc.as_deref(),
            subject: &payload.subject,
            transport_headers: payload.headers_opt.as_deref(),
            body_preview: preview.as_deref(),
            importance: Some(payload.importance),
            is_flagged: Some(payload.is_flagged),
            own_address: payload.own_address.as_deref(),
        },
        &cleaner_cfg.junk_rules,
        true,
        if cleaner_cfg.custom_brands.is_empty() {
            None
        } else {
            Some(cleaner_cfg.custom_brands.as_slice())
        },
        Some(&contacts),
    );

    let sender_trusted = {
        let settings = lock_recover(&state.settings);
        let tc = &settings.trust_center;
        let safe_sender_allowed = tc.permit_safe_senders_download && {
            let lists = lock_recover(&state.junk_lists);
            lists.is_safe(&payload.sender_email) || lists.is_safe_recipient(&payload.to)
        };
        !tc.block_external_images
            || tc.is_sender_trusted(&payload.sender_email)
            || safe_sender_allowed
    };
    let should_load_external = load_external || sender_trusted;

    let origin = image_scheme_origin();
    let token = generate_random_token();
    let prefix = format!("{origin}/msg/{token}/");

    let Some(raw_html) = payload.html_opt else {
        let plain_text = payload
            .text_opt
            .unwrap_or_else(|| "(empty message)".to_string());
        let safe_html = plain_text_to_safe_html(&plain_text);
        return Ok(RenderedMessage {
            nid: msg_nid,
            subject: payload.subject,
            sender_name: payload.sender_name,
            sender_email: payload.sender_email,
            to: payload.to,
            cc: payload.cc,
            sent_iso: payload.sent_iso,
            received_iso: payload.received_iso,
            attachments: payload.attachments,
            safe_html,
            plain_text,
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
            sender_trusted,
            remote_errors: Vec::new(),
            junk_verdict,
        });
    };

    let empty_remotes = HashMap::new();
    let first_pass =
        sanitize_email_html(&raw_html, &payload.cid_map, &empty_remotes, &prefix, origin)
            .map_err(|e| e.to_string())?;

    let mut remote_errors = Vec::new();
    let final_doc = if should_load_external && !first_pass.external_sources.is_empty() {
        let urls: Vec<String> = first_pass
            .external_sources
            .iter()
            .map(|s| s.value.clone())
            .collect();
        let (fetched, errs) = remote_img::fetch_many_safe(&urls).await;
        remote_errors = errs;
        sanitize_email_html(&raw_html, &payload.cid_map, &fetched, &prefix, origin)
            .map_err(|e| e.to_string())?
    } else {
        first_pass
    };

    let plain_text = payload
        .text_opt
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| openpst_rs::html_to_text(raw_html.as_bytes()).unwrap_or_default());

    lock_recover(&state.image_cache).insert(token, final_doc.served_images);

    Ok(RenderedMessage {
        nid: msg_nid,
        subject: payload.subject,
        sender_name: payload.sender_name,
        sender_email: payload.sender_email,
        to: payload.to,
        cc: payload.cc,
        sent_iso: payload.sent_iso,
        received_iso: payload.received_iso,
        attachments: payload.attachments,
        safe_html: final_doc.html,
        plain_text,
        external_sources: final_doc.external_sources,
        stats: final_doc.stats,
        remote_loaded: should_load_external,
        sender_trusted,
        remote_errors,
        junk_verdict,
    })
}

#[tauri::command]
fn set_message_state(
    store_id: Option<String>,
    msg_nids: Vec<u32>,
    read: Option<bool>,
    flag: Option<i32>,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<ActionResult, String> {
    let (resolved_sid, res) = {
        let mut reg = lock_recover(&state.stores);
        let sid = reg.resolve_id(store_id.as_deref())?;
        let store = reg.get_mut(Some(&sid))?;
        let res = match store {
            OpenStore::AccountMirror { mirror, .. } => {
                mirror
                    .local_set_state(&msg_nids, read, flag.map(FlagStatus::from_mapi))
                    .map_err(|e| e.to_string())?;
                ActionResult {
                    ok: true,
                    simulated: false,
                    message: format!(
                        "Updated {} message(s) in local mirror & queued remote sync.",
                        msg_nids.len()
                    ),
                }
            }
            OpenStore::RawPst {
                pst,
                is_sample,
                allow_editing,
                ..
            } if (*is_sample || *allow_editing) && pst.is_writable() => {
                pst.set_message_state(&msg_nids, read, flag)
                    .map_err(|e| e.to_string())?;
                ActionResult {
                    ok: true,
                    simulated: false,
                    message: format!(
                        "Updated {} message(s) (read={read:?}, flag={flag:?}).",
                        msg_nids.len()
                    ),
                }
            }
            _ => ActionResult {
                ok: false,
                simulated: true,
                message: "Read-only safety mode: state change skipped (real PST untouched).".into(),
            },
        };
        (sid, res)
    };
    if res.ok && read.is_some() {
        if read == Some(true) {
            lock_recover(&state.tray_indicator).mark_seen(&resolved_sid, &msg_nids);
        }
        reconcile_tray_indicator(&app, &state);
    }
    Ok(res)
}

#[tauri::command]
fn delete_message(
    store_id: Option<String>,
    msg_nid: u32,
    permanent: bool,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<ActionResult, String> {
    let (resolved_sid, res) = {
        let mut reg = lock_recover(&state.stores);
        let sid = reg.resolve_id(store_id.as_deref())?;
        let store = reg.get_mut(Some(&sid))?;
        let res = match store {
            OpenStore::AccountMirror { mirror, .. } => {
                mirror
                    .local_delete_messages(&[msg_nid], permanent)
                    .map_err(|e| e.to_string())?;
                ActionResult {
                    ok: true,
                    simulated: false,
                    message: format!(
                        "Deleted NID 0x{msg_nid:X} in local mirror (tombstoned & queued for remote sync)."
                    ),
                }
            }
            OpenStore::RawPst {
                pst,
                is_sample,
                allow_editing,
                ..
            } if (*is_sample || *allow_editing) && pst.is_writable() => {
                if permanent {
                    pst.purge_messages(&[msg_nid])
                        .map_err(|e| e.to_string())?;
                    ActionResult {
                        ok: true,
                        simulated: false,
                        message: format!("Permanently purged message NID 0x{msg_nid:X}."),
                    }
                } else {
                    let res = pst
                        .delete_messages(&[msg_nid])
                        .map_err(|e| e.to_string())?;
                    let verb = if res.purged > 0 {
                        "Permanently purged (was in Deleted Items)"
                    } else {
                        "Moved to Deleted Items"
                    };
                    ActionResult {
                        ok: true,
                        simulated: false,
                        message: format!("{verb}: NID 0x{msg_nid:X}."),
                    }
                }
            }
            _ => ActionResult {
                ok: false,
                simulated: true,
                message: "Read-only safety mode: delete skipped (real PST untouched).".into(),
            },
        };
        (sid, res)
    };
    if res.ok {
        lock_recover(&state.tray_indicator).mark_seen(&resolved_sid, &[msg_nid]);
        reconcile_tray_indicator(&app, &state);
    }
    Ok(res)
}

#[tauri::command]
fn move_message(
    store_id: Option<String>,
    msg_nid: u32,
    dest_folder_nid: u32,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<ActionResult, String> {
    let res = {
        let mut reg = lock_recover(&state.stores);
        let store = reg.get_mut(store_id.as_deref())?;

        match store {
            OpenStore::AccountMirror { mirror, .. } => {
                let dest_folder = mirror
                    .sync_db()
                    .list_folders()
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .find(|f| f.pst_nid == dest_folder_nid)
                    .ok_or_else(|| {
                        "Destination folder is not mapped in sync database".to_string()
                    })?;
                mirror
                    .local_move_messages(&[msg_nid], &dest_folder.remote_id)
                    .map_err(|e| e.to_string())?;
                ActionResult {
                    ok: true,
                    simulated: false,
                    message: format!(
                        "Moved message NID 0x{msg_nid:X} to '{}' & queued remote move.",
                        dest_folder.display_name
                    ),
                }
            }
            OpenStore::RawPst {
                pst,
                is_sample,
                allow_editing,
                ..
            } if (*is_sample || *allow_editing) && pst.is_writable() => {
                pst.move_messages(&[msg_nid], dest_folder_nid)
                    .map_err(|e| e.to_string())?;
                ActionResult {
                    ok: true,
                    simulated: false,
                    message: format!(
                        "Moved message NID 0x{msg_nid:X} to folder 0x{dest_folder_nid:X}."
                    ),
                }
            }
            _ => ActionResult {
                ok: false,
                simulated: true,
                message: format!(
                    "Read-only safety mode: simulated drop of message NID 0x{msg_nid:X} onto folder 0x{dest_folder_nid:X} (real PST untouched)."
                ),
            },
        }
    };
    if res.ok {
        reconcile_tray_indicator(&app, &state);
    }
    Ok(res)
}

#[tauri::command]
fn delete_messages(
    store_id: Option<String>,
    msg_nids: Vec<u32>,
    permanent: bool,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<ActionResult, String> {
    if msg_nids.is_empty() {
        return Ok(ActionResult {
            ok: false,
            simulated: false,
            message: "No messages selected.".into(),
        });
    }
    let (resolved_sid, res) = {
        let mut reg = lock_recover(&state.stores);
        let sid = reg.resolve_id(store_id.as_deref())?;
        let store = reg.get_mut(Some(&sid))?;
        let res = match store {
            OpenStore::AccountMirror { mirror, .. } => {
                mirror
                    .local_delete_messages(&msg_nids, permanent)
                    .map_err(|e| e.to_string())?;
                ActionResult {
                    ok: true,
                    simulated: false,
                    message: format!("Deleted {} message(s) in local mirror.", msg_nids.len()),
                }
            }
            OpenStore::RawPst {
                pst,
                is_sample,
                allow_editing,
                ..
            } if (*is_sample || *allow_editing) && pst.is_writable() => {
                if permanent {
                    pst.purge_messages(&msg_nids).map_err(|e| e.to_string())?;
                } else {
                    pst.delete_messages(&msg_nids).map_err(|e| e.to_string())?;
                }
                ActionResult {
                    ok: true,
                    simulated: false,
                    message: format!("Deleted {} message(s).", msg_nids.len()),
                }
            }
            _ => ActionResult {
                ok: false,
                simulated: true,
                message: "Read-only safety mode: delete skipped (real PST untouched).".into(),
            },
        };
        (sid, res)
    };
    if res.ok {
        lock_recover(&state.tray_indicator).mark_seen(&resolved_sid, &msg_nids);
        reconcile_tray_indicator(&app, &state);
    }
    Ok(res)
}

#[tauri::command]
fn move_messages(
    store_id: Option<String>,
    dest_store_id: Option<String>,
    msg_nids: Vec<u32>,
    dest_folder_nid: u32,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<ActionResult, String> {
    if msg_nids.is_empty() {
        return Ok(ActionResult {
            ok: false,
            simulated: false,
            message: "No messages selected.".into(),
        });
    }
    let res = {
        let mut reg = lock_recover(&state.stores);
        let src_id = reg.resolve_id(store_id.as_deref())?;
        let dst_id = reg.resolve_id(dest_store_id.as_deref().or(Some(src_id.as_str())))?;

        // Cross-store drag/drop: copy messages from source store into destination writable PST/mirror
        if src_id != dst_id {
            let mut dst_entry = reg
                .mounted
                .remove(&dst_id)
                .ok_or_else(|| "Destination store is not open.".to_string())?;
            let copy_res = (|| -> Result<ActionResult, String> {
                let src_entry = reg
                    .mounted
                    .get(&src_id)
                    .ok_or_else(|| "Source store is not open.".to_string())?;
                let dst_pst = match &mut dst_entry.store {
                    OpenStore::AccountMirror { mirror, .. } => mirror.pst_mut(),
                    OpenStore::RawPst {
                        pst,
                        is_sample,
                        allow_editing,
                        ..
                    } if (*is_sample || *allow_editing) && pst.is_writable() => pst,
                    _ => {
                        return Ok(ActionResult {
                            ok: false,
                            simulated: true,
                            message: "Destination PST is read-only; cannot copy messages into it."
                                .into(),
                        });
                    }
                };
                let copied = src_entry
                    .store
                    .pst()
                    .copy_messages_to(&msg_nids, dst_pst, dest_folder_nid)
                    .map_err(|e| e.to_string())?;
                Ok(ActionResult {
                    ok: true,
                    simulated: false,
                    message: format!(
                        "Copied {} message(s) from '{}' to '{}'.",
                        copied.len(),
                        src_entry.display_name,
                        dst_entry.display_name
                    ),
                })
            })();
            reg.mounted.insert(dst_id, dst_entry);
            return copy_res;
        }

        let store = reg.get_mut(Some(&src_id))?;
        match store {
            OpenStore::AccountMirror { mirror, .. } => {
                let dest_folder = mirror
                    .sync_db()
                    .list_folders()
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .find(|f| f.pst_nid == dest_folder_nid)
                    .ok_or_else(|| {
                        "Destination folder is not mapped in sync database".to_string()
                    })?;
                mirror
                    .local_move_messages(&msg_nids, &dest_folder.remote_id)
                    .map_err(|e| e.to_string())?;
                ActionResult {
                    ok: true,
                    simulated: false,
                    message: format!(
                        "Moved {} message(s) to '{}' in local mirror.",
                        msg_nids.len(),
                        dest_folder.display_name
                    ),
                }
            }
            OpenStore::RawPst {
                pst,
                is_sample,
                allow_editing,
                ..
            } if (*is_sample || *allow_editing) && pst.is_writable() => {
                pst.move_messages(&msg_nids, dest_folder_nid)
                    .map_err(|e| e.to_string())?;
                ActionResult {
                    ok: true,
                    simulated: false,
                    message: format!("Moved {} message(s).", msg_nids.len()),
                }
            }
            _ => ActionResult {
                ok: false,
                simulated: true,
                message: "Read-only safety mode: move skipped (real PST untouched).".into(),
            },
        }
    };
    if res.ok {
        reconcile_tray_indicator(&app, &state);
    }
    Ok(res)
}

#[derive(Debug, Serialize)]
struct CreateFolderResult {
    ok: bool,
    simulated: bool,
    nid: Option<u32>,
    name: String,
    message: String,
}

#[derive(Debug, Serialize)]
struct TransferResultDto {
    ok: bool,
    transferred: usize,
    removed: usize,
    failed: usize,
    message: String,
}

#[tauri::command]
fn get_folder_orders(state: State<'_, AppState>) -> HashMap<String, Vec<String>> {
    lock_recover(&state.folder_orders).orders.clone()
}

#[tauri::command]
fn reorder_child_folders(
    parent_key: String,
    child_keys: Vec<String>,
    state: State<'_, AppState>,
) -> Result<HashMap<String, Vec<String>>, String> {
    let mut orders = lock_recover(&state.folder_orders);
    orders.set_order(parent_key, child_keys);
    orders
        .save_atomic(&state.config_files.folder_order)
        .map_err(|e| e.to_string())?;
    Ok(orders.orders.clone())
}

fn build_eml_bytes_from_pst_message(msg: &openpst_rs::Message<'_>) -> Result<Vec<u8>, String> {
    let from_addr = if msg.sender_email().trim().is_empty() {
        "unknown@openoutlook.local".to_string()
    } else if msg.sender_name().trim().is_empty()
        || msg.sender_name().eq_ignore_ascii_case(&msg.sender_email())
    {
        msg.sender_email()
    } else {
        format!(
            "\"{}\" <{}>",
            msg.sender_name().replace(['"', '\r', '\n'], ""),
            msg.sender_email().trim()
        )
    };
    let mut to_list = split_email_list(&msg.to());
    if to_list.is_empty() {
        to_list.push("undisclosed-recipients@openoutlook.local".to_string());
    }
    let cc_list = split_email_list(&msg.cc());
    let atts_info = msg.attachments().unwrap_or_default();
    let mut mime_atts = Vec::new();
    for att in &atts_info {
        if att.method != 1 {
            continue;
        }
        if let Ok(data) = msg.attachment_data(att.index) {
            let cid = att.cid.trim().trim_matches(|c| c == '<' || c == '>');
            mime_atts.push(MimeAttachment {
                filename: sanitize_attachment_filename(&att.filename),
                mime_type: if att.mime.trim().is_empty() {
                    guess_mime_from_filename(&att.filename)
                } else {
                    att.mime.clone()
                },
                content_id: if cid.is_empty() {
                    None
                } else {
                    Some(cid.to_string())
                },
                data,
            });
        }
    }
    build_rfc2822_mime(&OutgoingMimeMessage {
        from: from_addr,
        to: to_list,
        cc: cc_list,
        bcc: Vec::new(),
        subject: msg.subject(),
        in_reply_to: None,
        references: None,
        body_text: msg.text_body(),
        body_html: msg.html_body(),
        attachments: mime_atts,
    })
    .map_err(|e| format!("Failed building RFC 2822 MIME: {e}"))
}

fn copy_single_message_within_pst(
    pst: &mut Pst,
    src_nid: u32,
    dest_folder_nid: u32,
) -> Result<u32, String> {
    let (
        subject,
        sender_name,
        sender_email,
        body_text,
        body_html,
        transport_headers,
        internet_mid,
        sent,
        received,
        importance,
        is_read,
        recips_owned,
        atts_owned,
    ) = {
        let msg = pst.open_message(src_nid).map_err(|e| e.to_string())?;
        let recips_owned: Vec<(String, String, i32)> = msg
            .recipients()
            .unwrap_or_default()
            .into_iter()
            .map(|r| (r.name, r.email, r.kind))
            .collect();
        let mut atts_owned: Vec<(String, String, String, Vec<u8>, bool)> = Vec::new();
        for att in msg.attachments().unwrap_or_default() {
            if att.method != 1 {
                continue;
            }
            if let Ok(bytes) = msg.attachment_data(att.index) {
                atts_owned.push((att.filename, att.mime, att.cid, bytes, att.hidden));
            }
        }
        (
            msg.subject(),
            msg.sender_name(),
            msg.sender_email(),
            msg.text_body(),
            msg.html_body(),
            msg.str_prop(0x007D),
            msg.str_prop(0x1035),
            msg.sent(),
            msg.received(),
            msg.i64_prop(0x0017, 1) as i32,
            (msg.i64_prop(0x0E07, 1) & 1) != 0,
            recips_owned,
            atts_owned,
        )
    };

    let recips: Vec<ImportRecipient<'_>> = recips_owned
        .iter()
        .map(|(n, e, k)| ImportRecipient {
            name: n.as_str(),
            email: e.as_str(),
            kind: *k,
        })
        .collect();
    let atts: Vec<ImportAttachment<'_>> = atts_owned
        .iter()
        .map(|(fname, mime, cid, bytes, hidden)| ImportAttachment {
            filename: fname.as_str(),
            mime: if mime.is_empty() {
                None
            } else {
                Some(mime.as_str())
            },
            content_id: if cid.is_empty() {
                None
            } else {
                Some(cid.as_str())
            },
            data: bytes.as_slice(),
            hidden: *hidden,
            modified: 0,
        })
        .collect();

    pst.import_message(
        dest_folder_nid,
        &ImportMessage {
            message_class: Some("IPM.Note"),
            subject: &subject,
            sender_name: &sender_name,
            sender_email: &sender_email,
            body_text: body_text.as_deref(),
            body_html: body_html.as_deref(),
            transport_headers: transport_headers.as_deref(),
            message_id: internet_mid.as_deref(),
            sent,
            received,
            importance,
            read: is_read,
            recipients: recips,
            attachments: atts,
        },
    )
    .map_err(|e| e.to_string())
}

struct PreparedTransferMsg {
    src_nid: u32,
    src_remote_id: Option<String>,
    subject: String,
    is_read: bool,
    received_unix: i64,
    internet_mid: Option<String>,
    fallback_mime: Vec<u8>,
}

/// Full Phase D Cross-Store & Same-Store Move / Copy engine (`MailTransfer`).
///
/// Safety invariant for moves: copies are committed in the destination FIRST; originals are
/// removed from the source ONLY for messages whose destination commit succeeded (and cloud
/// removals move to Deleted Items / Trash — never permanent delete).
#[tauri::command]
async fn transfer_messages(
    src_store_id: Option<String>,
    dest_store_id: Option<String>,
    msg_nids: Vec<u32>,
    dest_folder_nid: u32,
    is_copy: bool,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<TransferResultDto, String> {
    if msg_nids.is_empty() {
        return Ok(TransferResultDto {
            ok: false,
            transferred: 0,
            removed: 0,
            failed: 0,
            message: "No messages selected.".into(),
        });
    }

    let (src_id, dst_id, src_acct_id, dst_acct_id, src_writable, dst_writable, src_name, dst_name) = {
        let reg = lock_recover(&state.stores);
        let src_id = reg.resolve_id(src_store_id.as_deref())?;
        let dst_id = reg.resolve_id(dest_store_id.as_deref().or(Some(src_id.as_str())))?;
        let src_m = reg
            .mounted
            .get(&src_id)
            .ok_or_else(|| "Source store is not mounted.".to_string())?;
        let dst_m = reg
            .mounted
            .get(&dst_id)
            .ok_or_else(|| "Destination store is not mounted.".to_string())?;
        (
            src_id,
            dst_id,
            src_m.store.active_account_id().map(str::to_string),
            dst_m.store.active_account_id().map(str::to_string),
            src_m.store.is_writable_store(),
            dst_m.store.is_writable_store(),
            src_m.display_name.clone(),
            dst_m.display_name.clone(),
        )
    };

    if !dst_writable {
        return Ok(TransferResultDto {
            ok: false,
            transferred: 0,
            removed: 0,
            failed: msg_nids.len(),
            message: format!(
                "Destination '{dst_name}' is read-only. Enable editing in Account Settings → Data Files → Settings first."
            ),
        });
    }
    if !is_copy && !src_writable {
        return Ok(TransferResultDto {
            ok: false,
            transferred: 0,
            removed: 0,
            failed: msg_nids.len(),
            message: format!(
                "Source '{src_name}' is read-only; use Copy instead of Move, or enable editing in Account Settings → Data Files."
            ),
        });
    }

    // 1. SAME-STORE MOVE (fast native path)
    if src_id == dst_id && !is_copy {
        let mut reg = lock_recover(&state.stores);
        let store = reg.get_mut(Some(&src_id))?;
        let msg = match store {
            OpenStore::AccountMirror { mirror, .. } => {
                let dest_folder = mirror
                    .sync_db()
                    .list_folders()
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .find(|f| f.pst_nid == dest_folder_nid)
                    .ok_or_else(|| "Destination folder is not mapped in sync database.".to_string())?;
                mirror
                    .local_move_messages(&msg_nids, &dest_folder.remote_id)
                    .map_err(|e| e.to_string())?;
                format!(
                    "Moved {} message(s) to '{}' in '{}'.",
                    msg_nids.len(),
                    dest_folder.display_name,
                    dst_name
                )
            }
            OpenStore::RawPst { pst, .. } => {
                pst.move_messages(&msg_nids, dest_folder_nid)
                    .map_err(|e| e.to_string())?;
                format!("Moved {} message(s) in '{}'.", msg_nids.len(), dst_name)
            }
        };
        drop(reg);
        let _ = app.emit("store-updated", dest_folder_nid);
        return Ok(TransferResultDto {
            ok: true,
            transferred: msg_nids.len(),
            removed: msg_nids.len(),
            failed: 0,
            message: msg,
        });
    }

    // 2. SAME-STORE COPY
    if src_id == dst_id && is_copy {
        if let Some(ref acct_id) = dst_acct_id {
            // Same cloud mailbox copy via Graph /copy or Gmail modify_labels
            let account = lock_recover(&state.settings)
                .accounts
                .iter()
                .find(|a| a.id == *acct_id)
                .cloned()
                .ok_or_else(|| format!("Account '{acct_id}' not found."))?;
            let provider_cfg = lock_recover(&state.oauth_config).provider_config(account.provider)?;
            let (dest_remote_id, dest_folder_name, mapped_pairs) = {
                let reg = lock_recover(&state.stores);
                let OpenStore::AccountMirror { mirror, .. } = reg.get(Some(&src_id))? else {
                    return Err("Unexpected store state".into());
                };
                let folder = mirror
                    .sync_db()
                    .list_folders()
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .find(|f| f.pst_nid == dest_folder_nid)
                    .ok_or_else(|| "Destination folder is not mapped in sync database.".to_string())?;
                let pairs: Vec<(u32, Option<String>)> = msg_nids
                    .iter()
                    .map(|&nid| {
                        let rid = mirror
                            .sync_db()
                            .get_message_by_pst_nid(nid)
                            .ok()
                            .flatten()
                            .map(|m| m.remote_id);
                        (nid, rid)
                    })
                    .collect();
                (folder.remote_id, folder.display_name, pairs)
            };

            let token = state
                .token_mgr
                .get_valid_access_token(&account.id, &provider_cfg)
                .await
                .map_err(|e| format!("Token refresh failed: {e}"))?;

            let mut copied_remote: Vec<(u32, String)> = Vec::new();
            let mut failed = 0usize;
            for (nid, rid_opt) in mapped_pairs {
                let Some(rid) = rid_opt else {
                    failed += 1;
                    continue;
                };
                let res = match account.provider {
                    AccountProvider::Microsoft => {
                        let graph = GraphClient::new().map_err(|e| e.to_string())?;
                        graph
                            .copy_message(&token, &rid, &dest_remote_id)
                            .await
                            .map_err(|e| e.to_string())
                    }
                    AccountProvider::Google => {
                        // a Gmail "copy" adds the label; the mirror keeps one copy per label (`id|label`)
                        let gmail = GmailClient::new().map_err(|e| e.to_string())?;
                        let gid = oo_mirror::base_remote_id(&rid);
                        gmail
                            .modify_labels(&token, gid, &[dest_remote_id.as_str()], &[])
                            .await
                            .map(|()| oo_mirror::label_copy_id(gid, &dest_remote_id))
                            .map_err(|e| e.to_string())
                    }
                    AccountProvider::LocalPst => Err("Not a cloud account".into()),
                };
                match res {
                    Ok(new_rid) => copied_remote.push((nid, new_rid)),
                    Err(_) => failed += 1,
                }
            }

            // Mirror copied items locally right away
            let mut copied_count = 0usize;
            {
                let mut reg = lock_recover(&state.stores);
                if let Ok(OpenStore::AccountMirror { mirror, .. }) = reg.get_mut(Some(&src_id)) {
                    let now = now_unix_secs();
                    let mut mapped_rows = Vec::new();
                    for (src_nid, new_rid) in copied_remote {
                        if account.provider == AccountProvider::Google
                            && mirror.sync_db().get_message_by_remote_id(&new_rid).ok().flatten().is_some()
                        {
                            continue; // already carried that label: its copy is here
                        }
                        if let Ok(new_nid) =
                            copy_single_message_within_pst(mirror.pst_mut(), src_nid, dest_folder_nid)
                        {
                            copied_count += 1;
                            if !new_rid.is_empty() {
                                mapped_rows.push(MappedMessage {
                                    remote_id: new_rid,
                                    pst_nid: new_nid,
                                    folder_remote_id: dest_remote_id.clone(),
                                    internet_message_id: None,
                                    received_unix: now,
                                    size_bytes: 0,
                                    is_read: true,
                                    flag_status: FlagStatus::None,
                                    etag: None,
                                    updated_unix: now,
                                });
                            }
                        }
                    }
                    if !mapped_rows.is_empty() {
                        let _ = mirror.sync_db_mut().upsert_messages_batch(&mapped_rows);
                    }
                }
            }
            let _ = app.emit("store-updated", dest_folder_nid);
            return Ok(TransferResultDto {
                ok: copied_count > 0,
                transferred: copied_count,
                removed: 0,
                failed,
                message: format!(
                    "Copied {copied_count} message(s) to '{dest_folder_name}' in '{dst_name}'{}.",
                    if failed > 0 {
                        format!(" ({failed} failed)")
                    } else {
                        String::new()
                    }
                ),
            });
        }

        // Same-store copy inside a writable RawPst
        let mut copied = 0usize;
        let mut failed = 0usize;
        {
            let mut reg = lock_recover(&state.stores);
            let store = reg.get_mut(Some(&src_id))?;
            if let OpenStore::RawPst { pst, .. } = store {
                for &nid in &msg_nids {
                    match copy_single_message_within_pst(pst, nid, dest_folder_nid) {
                        Ok(_) => copied += 1,
                        Err(_) => failed += 1,
                    }
                }
            }
        }
        let _ = app.emit("store-updated", dest_folder_nid);
        return Ok(TransferResultDto {
            ok: copied > 0,
            transferred: copied,
            removed: 0,
            failed,
            message: format!("Copied {copied} message(s) within '{dst_name}'."),
        });
    }

    // 3. CROSS-STORE FAST PATH: ANY SOURCE -> LOCAL WRITABLE PST (RawPst) via openpst_rs::copy_messages_to
    if dst_acct_id.is_none() {
        let copied_nids: Vec<u32> = {
            let mut reg = lock_recover(&state.stores);
            let mut dst_entry = reg
                .mounted
                .remove(&dst_id)
                .ok_or_else(|| "Destination PST is not mounted.".to_string())?;
            let copy_res = (|| -> Result<Vec<u32>, String> {
                let src_entry = reg
                    .mounted
                    .get(&src_id)
                    .ok_or_else(|| "Source store is not mounted.".to_string())?;
                let dst_pst = dst_entry
                    .store
                    .pst_mut()
                    .ok_or_else(|| "Destination PST is read-only.".to_string())?;
                src_entry
                    .store
                    .pst()
                    .copy_messages_to(&msg_nids, dst_pst, dest_folder_nid)
                    .map_err(|e| e.to_string())
            })();
            reg.mounted.insert(dst_id.clone(), dst_entry);
            copy_res?
        };

        let transferred = copied_nids.len();
        let mut removed = 0usize;
        let mut remove_note = String::new();

        // Destination committed! Only now remove originals if Move was requested.
        if !is_copy && transferred > 0 {
            let mut reg = lock_recover(&state.stores);
            if let Ok(src_store) = reg.get_mut(Some(&src_id)) {
                let rem_res = match src_store {
                    OpenStore::AccountMirror { mirror, .. } => mirror
                        .local_delete_messages(&msg_nids, false)
                        .map_err(|e| e.to_string()),
                    OpenStore::RawPst { pst, .. } => {
                        pst.purge_messages(&msg_nids).map_err(|e| e.to_string())
                    }
                };
                match rem_res {
                    Ok(()) => removed = msg_nids.len(),
                    Err(e) => {
                        remove_note = format!(
                            " (copies saved in destination, but could not remove originals: {e})"
                        );
                    }
                }
            }
        }

        let _ = app.emit("store-updated", dest_folder_nid);
        let verb = if is_copy { "Copied" } else { "Moved" };
        return Ok(TransferResultDto {
            ok: transferred > 0,
            transferred,
            removed,
            failed: msg_nids.len().saturating_sub(transferred),
            message: format!(
                "{verb} {transferred} message(s) from '{src_name}' to '{dst_name}'{remove_note}."
            ),
        });
    }

    // 4. CROSS-STORE CLOUD PATH: ANY SOURCE -> CLOUD ACCOUNT MIRROR (Microsoft Graph or Gmail) via RFC 2822 MIME
    let dst_account_id = dst_acct_id.unwrap();
    let dst_account = lock_recover(&state.settings)
        .accounts
        .iter()
        .find(|a| a.id == dst_account_id)
        .cloned()
        .ok_or_else(|| format!("Destination account '{dst_account_id}' not found."))?;
    let dst_provider_cfg =
        lock_recover(&state.oauth_config).provider_config(dst_account.provider)?;

    let src_account_opt = src_acct_id.as_ref().and_then(|aid| {
        lock_recover(&state.settings)
            .accounts
            .iter()
            .find(|a| a.id == *aid)
            .cloned()
    });
    let src_provider_cfg_opt = src_account_opt.as_ref().and_then(|a| {
        lock_recover(&state.oauth_config)
            .provider_config(a.provider)
            .ok()
    });

    // Resolve destination remote folder ID & gather source messages before async HTTP I/O
    let (dest_remote_folder_id, dest_folder_name, prepared) = {
        let reg = lock_recover(&state.stores);
        let OpenStore::AccountMirror {
            mirror: dst_mirror, ..
        } = reg.get(Some(&dst_id))?
        else {
            return Err("Destination store is not an account mirror.".into());
        };
        let dest_folder = dst_mirror
            .sync_db()
            .list_folders()
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|f| f.pst_nid == dest_folder_nid)
            .ok_or_else(|| "Destination folder is not mapped in sync database.".to_string())?;

        let src_store = reg.get(Some(&src_id))?;
        let mut prepared = Vec::with_capacity(msg_nids.len());
        for &nid in &msg_nids {
            let msg = src_store
                .pst()
                .open_message(nid)
                .map_err(|e| format!("Failed opening source message 0x{nid:X}: {e}"))?;
            let src_remote_id = match src_store {
                OpenStore::AccountMirror { mirror, .. } => mirror
                    .sync_db()
                    .get_message_by_pst_nid(nid)
                    .ok()
                    .flatten()
                    .map(|m| m.remote_id),
                _ => None,
            };
            let fallback_mime = build_eml_bytes_from_pst_message(&msg)?;
            let received_unix =
                openpst_rs::filetime_to_unix(if msg.received() > 0 { msg.received() } else { msg.sent() });
            prepared.push(PreparedTransferMsg {
                src_nid: nid,
                src_remote_id,
                subject: msg.subject(),
                is_read: (msg.i64_prop(0x0E07, 1) & 1) != 0,
                received_unix,
                internet_mid: msg.str_prop(0x1035),
                fallback_mime,
            });
        }
        (dest_folder.remote_id, dest_folder.display_name, prepared)
    };

    let dst_token = state
        .token_mgr
        .get_valid_access_token(&dst_account.id, &dst_provider_cfg)
        .await
        .map_err(|e| format!("Destination token refresh failed: {e}"))?;

    let src_token_opt = match (&src_account_opt, &src_provider_cfg_opt) {
        (Some(sa), Some(scfg)) => state
            .token_mgr
            .get_valid_access_token(&sa.id, scfg)
            .await
            .ok(),
        _ => None,
    };

    let graph = GraphClient::new().map_err(|e| e.to_string())?;
    let gmail = GmailClient::new().map_err(|e| e.to_string())?;

    let mut succeeded: Vec<(PreparedTransferMsg, String)> = Vec::new();
    let mut failures: Vec<String> = Vec::new();

    for item in prepared {
        // Prefer exact original MIME from source cloud server when available; fall back to local PST MIME
        let raw_mime = if let (Some(sa), Some(stok), Some(rid)) = (
            src_account_opt.as_ref(),
            src_token_opt.as_deref(),
            item.src_remote_id.as_deref(),
        ) {
            let downloaded = match sa.provider {
                AccountProvider::Microsoft => graph.download_mime(stok, rid).await.ok(),
                AccountProvider::Google => gmail.get_message_raw(stok, oo_mirror::base_remote_id(rid)).await.ok(),
                AccountProvider::LocalPst => None,
            };
            downloaded.unwrap_or_else(|| item.fallback_mime.clone())
        } else {
            item.fallback_mime.clone()
        };

        let import_res = match dst_account.provider {
            AccountProvider::Microsoft => graph
                .import_mime_message(&dst_token, &dest_remote_folder_id, &raw_mime, item.is_read)
                .await
                .map_err(|e| e.to_string()),
            AccountProvider::Google => gmail
                .import_mime_message(
                    &dst_token,
                    &raw_mime,
                    &[dest_remote_folder_id.as_str()],
                    item.is_read,
                )
                .await
                // the mirror keeps Gmail messages once per label (`id|label`)
                .map(|stub| oo_mirror::label_copy_id(&stub.id, &dest_remote_folder_id))
                .map_err(|e| e.to_string()),
            AccountProvider::LocalPst => Err("Destination is not a cloud account".into()),
        };

        match import_res {
            Ok(new_remote_id) => succeeded.push((item, new_remote_id)),
            Err(e) => failures.push(format!("{}: {e}", item.subject)),
        }
    }

    let transferred = succeeded.len();
    let succeeded_nids: Vec<u32> = succeeded.iter().map(|(it, _)| it.src_nid).collect();

    // Immediately reflect committed transfers in destination local mirror PST + sync_db
    if !succeeded.is_empty() {
        let mut reg = lock_recover(&state.stores);
        if let Some(mut dst_entry) = reg.mounted.remove(&dst_id) {
            if let (
                Some(src_entry),
                OpenStore::AccountMirror {
                    mirror: dst_mirror, ..
                },
            ) = (reg.mounted.get(&src_id), &mut dst_entry.store)
            {
                let now = now_unix_secs();
                let mut mapped_rows = Vec::new();
                for (it, new_rid) in &succeeded {
                    if let Ok(new_nids) = src_entry.store.pst().copy_messages_to(
                        &[it.src_nid],
                        dst_mirror.pst_mut(),
                        dest_folder_nid,
                    ) {
                        if let Some(&new_nid) = new_nids.first() {
                            mapped_rows.push(MappedMessage {
                                remote_id: new_rid.clone(),
                                pst_nid: new_nid,
                                folder_remote_id: dest_remote_folder_id.clone(),
                                internet_message_id: it.internet_mid.clone(),
                                received_unix: it.received_unix,
                                size_bytes: it.fallback_mime.len() as i64,
                                is_read: it.is_read,
                                flag_status: FlagStatus::None,
                                etag: None,
                                updated_unix: now,
                            });
                        }
                    }
                }
                if !mapped_rows.is_empty() {
                    let _ = dst_mirror.sync_db_mut().upsert_messages_batch(&mapped_rows);
                }
            }
            reg.mounted.insert(dst_id.clone(), dst_entry);
        }
    }

    // ONLY remove from source after destination commit succeeded!
    let mut removed = 0usize;
    let mut remove_note = String::new();
    if !is_copy && !succeeded_nids.is_empty() {
        let mut reg = lock_recover(&state.stores);
        if let Ok(src_store) = reg.get_mut(Some(&src_id)) {
            let rem_res = match src_store {
                OpenStore::AccountMirror { mirror, .. } => mirror
                    .local_delete_messages(&succeeded_nids, false)
                    .map_err(|e| e.to_string()),
                OpenStore::RawPst { pst, .. } => pst
                    .purge_messages(&succeeded_nids)
                    .map_err(|e| e.to_string()),
            };
            match rem_res {
                Ok(()) => removed = succeeded_nids.len(),
                Err(e) => {
                    remove_note = format!(
                        " (copies exist in destination, but originals could not be removed: {e})"
                    );
                }
            }
        }
    }

    let _ = app.emit("store-updated", dest_folder_nid);
    let verb = if is_copy { "Copied" } else { "Moved" };
    // Failed messages (e.g. over the destination's size limit) stay in the source, even on a move.
    let fail_note = match failures.len() {
        0 => String::new(),
        1 => format!(" (1 not transferred and left in place: {})", failures[0]),
        n => format!(" ({n} not transferred and left in place; first: {})", failures[0]),
    };
    Ok(TransferResultDto {
        ok: transferred > 0,
        transferred,
        removed,
        failed: failures.len(),
        message: format!(
            "{verb} {transferred} message(s) to '{dest_folder_name}' in '{dst_name}'{fail_note}{remove_note}."
        ),
    })
}

#[tauri::command]
async fn create_folder(
    store_id: Option<String>,
    parent_nid: Option<u32>,
    name: String,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<CreateFolderResult, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("Folder name cannot be empty.".into());
    }

    // Check if target is a cloud AccountMirror so we can create it on Microsoft Graph / Gmail too
    let cloud_info: Option<(String, String, Option<String>, Option<String>)> = {
        let reg = lock_recover(&state.stores);
        let resolved_sid = reg.resolve_id(store_id.as_deref())?;
        let store = reg.get(Some(&resolved_sid))?;
        match store {
            OpenStore::AccountMirror { account_id, mirror } => {
                let parent_mapped = parent_nid.and_then(|pnid| {
                    mirror
                        .sync_db()
                        .list_folders()
                        .ok()?
                        .into_iter()
                        .find(|f| f.pst_nid == pnid)
                });
                Some((
                    resolved_sid,
                    account_id.clone(),
                    parent_mapped.as_ref().map(|f| f.remote_id.clone()),
                    parent_mapped.map(|f| f.display_name),
                ))
            }
            _ => None,
        }
    };

    if let Some((sid, account_id, parent_remote_id, parent_name)) = cloud_info {
        let account = lock_recover(&state.settings)
            .accounts
            .iter()
            .find(|a| a.id == account_id)
            .cloned()
            .ok_or_else(|| format!("Account '{account_id}' not found."))?;
        let provider_cfg = lock_recover(&state.oauth_config).provider_config(account.provider)?;
        let token = state
            .token_mgr
            .get_valid_access_token(&account.id, &provider_cfg)
            .await
            .map_err(|e| format!("Token refresh failed: {e}"))?;

        let (remote_id, display_name) = match account.provider {
            AccountProvider::Microsoft => {
                let graph = GraphClient::new().map_err(|e| e.to_string())?;
                let created = graph
                    .create_folder(&token, parent_remote_id.as_deref(), trimmed)
                    .await
                    .map_err(|e| format!("Failed creating Microsoft folder: {e}"))?;
                (created.id, created.display_name)
            }
            AccountProvider::Google => {
                let gmail = GmailClient::new().map_err(|e| e.to_string())?;
                let full_label = match parent_name.as_deref().filter(|s| {
                    !matches!(
                        s.to_ascii_lowercase().as_str(),
                        "inbox" | "sent" | "drafts" | "spam" | "trash" | "starred" | "important"
                    )
                }) {
                    Some(p) => format!("{p}/{trimmed}"),
                    None => trimmed.to_string(),
                };
                let created = gmail
                    .create_label(&token, &full_label)
                    .await
                    .map_err(|e| format!("Failed creating Gmail label: {e}"))?;
                (created.id, created.name)
            }
            AccountProvider::LocalPst => return Err("Unexpected local PST".into()),
        };

        let nid = {
            let mut reg = lock_recover(&state.stores);
            let OpenStore::AccountMirror { mirror, .. } = reg.get_mut(Some(&sid))? else {
                return Err("Account mirror no longer mounted.".into());
            };
            mirror
                .ensure_folder_mapping(
                    &remote_id,
                    &display_name,
                    parent_remote_id.as_deref(),
                    FolderRole::Custom,
                )
                .map_err(|e| e.to_string())?
        };
        let _ = app.emit("store-updated", nid);
        return Ok(CreateFolderResult {
            ok: true,
            simulated: false,
            nid: Some(nid),
            name: display_name.clone(),
            message: format!("Created folder '{display_name}' (NID 0x{nid:X})."),
        });
    }

    // Local writable PST
    let nid = {
        let mut reg = lock_recover(&state.stores);
        let store = reg.get_mut(store_id.as_deref())?;
        let pst = match store {
            OpenStore::RawPst {
                pst,
                is_sample,
                allow_editing,
                ..
            } if (*is_sample || *allow_editing) && pst.is_writable() => pst,
            _ => {
                return Ok(CreateFolderResult {
                    ok: false,
                    simulated: true,
                    nid: None,
                    name: trimmed.to_string(),
                    message: "Read-only safety mode: cannot create folders in a read-only PST."
                        .into(),
                });
            }
        };
        let parent = parent_nid.unwrap_or_else(|| pst.ipm_root());
        pst.folder_create(parent, trimmed, Some("IPF.Note"))
            .map_err(|e| e.to_string())?
    };
    let _ = app.emit("store-updated", nid);
    Ok(CreateFolderResult {
        ok: true,
        simulated: false,
        nid: Some(nid),
        name: trimmed.to_string(),
        message: format!("Created folder '{trimmed}' (NID 0x{nid:X})."),
    })
}

fn now_unix_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn guess_mime_from_filename(name: &str) -> String {
    let ext = name
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "txt" | "log" | "md" => "text/plain",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        "json" => "application/json",
        "xml" => "application/xml",
        "zip" => "application/zip",
        "gz" | "tgz" => "application/gzip",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "eml" => "message/rfc822",
        "ics" => "text/calendar",
        "mp3" => "audio/mpeg",
        "mp4" => "video/mp4",
        _ => "application/octet-stream",
    }
    .to_string()
}

fn strip_html_to_plain_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    let mut tag_buf = String::new();
    for ch in html.chars() {
        if ch == '<' {
            in_tag = true;
            tag_buf.clear();
            continue;
        }
        if ch == '>' && in_tag {
            in_tag = false;
            let t = tag_buf.trim().to_ascii_lowercase();
            let name = t.split_whitespace().next().unwrap_or("");
            if matches!(
                name,
                "br" | "br/" | "/p" | "/div" | "/li" | "/tr" | "/h1" | "/h2" | "/h3" | "/h4" | "/h5" | "/h6" | "hr"
            ) {
                out.push('\n');
            }
            continue;
        }
        if in_tag {
            if tag_buf.len() < 32 {
                tag_buf.push(ch);
            }
        } else {
            out.push(ch);
        }
    }
    out.replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .trim()
        .to_string()
}

fn seed_recent_recipients_from_pst(
    pst: &Pst,
    account_key: &str,
    own_email: Option<&str>,
    store: &mut RecentRecipientsStore,
) -> bool {
    let Some(sent_nid) = find_folder_by_names(pst, &["Sent Items", "Sent", "Sent Mail"]) else {
        return false;
    };
    let Ok(mut rows) = pst.messages(sent_nid) else {
        return false;
    };
    rows.sort_by_key(|r| std::cmp::Reverse(if r.sent > 0 { r.sent } else { r.received }));
    let own_lower = own_email.map(|s| s.trim().to_ascii_lowercase());
    let mut items: Vec<(String, String, i64)> = Vec::new();
    for row in rows.into_iter().take(250) {
        let Ok(msg) = pst.open_message(row.nid) else {
            continue;
        };
        let ts = openpst_rs::filetime_to_unix(if row.sent > 0 { row.sent } else { row.received });
        let when = if ts > 0 { ts } else { 1 };
        let mut got_recips = false;
        if let Ok(recips) = msg.recipients() {
            for r in recips {
                let (_, addr) = parse_display_address(&r.email);
                if is_valid_email(&addr) {
                    if own_lower
                        .as_deref()
                        .is_some_and(|o| o.eq_ignore_ascii_case(&addr))
                    {
                        continue;
                    }
                    items.push((r.name, addr, when));
                    got_recips = true;
                }
            }
        }
        if !got_recips {
            for field in [msg.to(), msg.cc(), msg.bcc()] {
                for tok in split_recipient_tokens(&field) {
                    let (name, addr) = parse_display_address(&tok);
                    if is_valid_email(&addr) {
                        if own_lower
                            .as_deref()
                            .is_some_and(|o| o.eq_ignore_ascii_case(&addr))
                        {
                            continue;
                        }
                        items.push((name, addr, when));
                    }
                }
            }
        }
    }
    if items.is_empty() {
        return false;
    }
    store.record_many(account_key, items, false)
}

fn seed_recent_recipients_from_account(state: &AppState, account_id: &str, email: &str) {
    let sid = account_store_id(account_id);
    let reg = lock_recover(&state.stores);
    let Some(entry) = reg.mounted.get(&sid) else {
        return;
    };
    let mut recents = lock_recover(&state.recent_recipients);
    if seed_recent_recipients_from_pst(entry.store.pst(), email, Some(email), &mut recents) {
        let _ = recents.save_atomic(&state.config_files.recent_recipients);
    }
}

fn resolve_account_key_for_compose(
    state: &AppState,
    account_id: Option<&str>,
) -> (Option<AccountConfig>, String, String) {
    let settings = lock_recover(&state.settings);
    let acct = account_id
        .filter(|s| !s.trim().is_empty())
        .and_then(|id| settings.accounts.iter().find(|a| a.id == id).cloned())
        .or_else(|| {
            let active_id = lock_recover(&state.stores).active_account_id();
            active_id.and_then(|id| settings.accounts.iter().find(|a| a.id == id).cloned())
        })
        .or_else(|| settings.accounts.first().cloned());

    match acct {
        Some(a) => {
            let key = a.email.clone();
            let label = a.email.clone();
            (Some(a), key, label)
        }
        None => (None, "__default__".to_string(), "Local Mailbox".to_string()),
    }
}

fn build_recipient_directory_for_account(
    state: &AppState,
    account_id: Option<&str>,
) -> RecipientDirectoryDto {
    let (acct_opt, acct_key, acct_label) = resolve_account_key_for_compose(state, account_id);

    // Seed from Sent Items if this account has no recent entries yet
    {
        let need_seed = lock_recover(&state.recent_recipients)
            .entries_for(Some(&acct_key))
            .is_empty();
        if need_seed {
            let reg = lock_recover(&state.stores);
            let mut recents = lock_recover(&state.recent_recipients);
            let mut changed = false;
            if let Some(ref acct) = acct_opt {
                let sid = account_store_id(&acct.id);
                if let Some(entry) = reg.mounted.get(&sid) {
                    if seed_recent_recipients_from_pst(
                        entry.store.pst(),
                        &acct_key,
                        Some(&acct.email),
                        &mut recents,
                    ) {
                        changed = true;
                    }
                }
            } else {
                for entry in reg.mounted.values() {
                    if seed_recent_recipients_from_pst(
                        entry.store.pst(),
                        &acct_key,
                        None,
                        &mut recents,
                    ) {
                        changed = true;
                    }
                }
            }
            if changed {
                let _ = recents.save_atomic(&state.config_files.recent_recipients);
            }
        }
    }

    let contacts_raw = lock_recover(&state.contacts).clone();
    let mut contacts: Vec<RecipientEntry> = Vec::new();
    for c in &contacts_raw {
        if let Some(ref acct) = acct_opt {
            if !c.account_id.is_empty() && c.account_id != acct.id {
                continue;
            }
        }
        for em in &c.emails {
            let addr = em.trim();
            if is_valid_email(addr) {
                contacts.push(RecipientEntry {
                    name: c.display_name.clone(),
                    address: addr.to_string(),
                    source: RecipientSource::Contact,
                    last_used_unix: 0,
                    uses: 0,
                });
            }
        }
    }
    // If scoped account had 0 contacts (e.g. Gmail without Graph contacts), fall back to all loaded contacts
    if contacts.is_empty() && !contacts_raw.is_empty() {
        for c in &contacts_raw {
            for em in &c.emails {
                let addr = em.trim();
                if is_valid_email(addr) {
                    contacts.push(RecipientEntry {
                        name: c.display_name.clone(),
                        address: addr.to_string(),
                        source: RecipientSource::Contact,
                        last_used_unix: 0,
                        uses: 0,
                    });
                }
            }
        }
    }
    contacts.sort_by_key(|a| a.shown().to_lowercase());

    let recent = {
        let store = lock_recover(&state.recent_recipients);
        let acct_recent = store.entries_for(Some(&acct_key));
        if acct_recent.is_empty() {
            store.entries_for(None)
        } else {
            acct_recent
        }
    };
    let merged = merge_recipients(&contacts, &recent);

    RecipientDirectoryDto {
        account_label: acct_label,
        contacts,
        recent,
        merged,
    }
}

#[tauri::command]
fn get_recipient_directory(
    account_id: Option<String>,
    state: State<'_, AppState>,
) -> RecipientDirectoryDto {
    build_recipient_directory_for_account(&state, account_id.as_deref())
}

#[tauri::command]
fn check_recipient_names(
    account_id: Option<String>,
    to: String,
    cc: String,
    bcc: String,
    state: State<'_, AppState>,
) -> CheckAllNamesDto {
    let dir = build_recipient_directory_for_account(&state, account_id.as_deref());
    let to_res = resolve_recipient_names(&to, &dir.merged);
    let cc_res = resolve_recipient_names(&cc, &dir.merged);
    let bcc_res = resolve_recipient_names(&bcc, &dir.merged);
    let total_resolved = to_res.resolved_count + cc_res.resolved_count + bcc_res.resolved_count;
    let total_unresolved =
        to_res.unresolved.len() + cc_res.unresolved.len() + bcc_res.unresolved.len();
    CheckAllNamesDto {
        to: to_res,
        cc: cc_res,
        bcc: bcc_res,
        total_resolved,
        total_unresolved,
    }
}

#[tauri::command]
fn remove_recent_recipient(
    account_id: Option<String>,
    address: String,
    state: State<'_, AppState>,
) -> bool {
    let (_acct, acct_key, _) = resolve_account_key_for_compose(&state, account_id.as_deref());
    let mut recents = lock_recover(&state.recent_recipients);
    let removed = recents.remove_address(Some(&acct_key), &address)
        || recents.remove_address(None, &address);
    if removed {
        let _ = recents.save_atomic(&state.config_files.recent_recipients);
    }
    removed
}

#[tauri::command]
fn inspect_attach_file(path: String) -> Result<ComposeAttachmentDto, String> {
    let pb = PathBuf::from(path.trim());
    let meta = std::fs::metadata(&pb)
        .map_err(|e| format!("Could not read attachment '{}': {e}", pb.display()))?;
    if !meta.is_file() {
        return Err(format!("'{}' is not a regular file.", pb.display()));
    }
    let size_bytes = meta.len();
    if size_bytes as usize > GRAPH_MAX_ATTACHMENT_BYTES {
        return Err(format!(
            "File '{}' ({:.1} MB) exceeds the {:.0} MB attachment limit.",
            pb.display(),
            size_bytes as f64 / (1024.0 * 1024.0),
            GRAPH_MAX_ATTACHMENT_BYTES as f64 / (1024.0 * 1024.0),
        ));
    }
    let filename = pb
        .file_name()
        .and_then(|s| s.to_str())
        .map(sanitize_attachment_filename)
        .unwrap_or_else(|| "attachment.bin".to_string());
    let mime_type = guess_mime_from_filename(&filename);
    Ok(ComposeAttachmentDto {
        id: format!("disk-{}", generate_random_token()),
        filename,
        mime_type,
        size_bytes,
        path: Some(pb.display().to_string()),
        base64_data: None,
        source_store_id: None,
        source_msg_nid: None,
        source_att_index: None,
    })
}

fn extract_regular_attachments_for_compose(
    store_id: &str,
    msg_nid: u32,
    msg: &openpst_rs::Message<'_>,
) -> Vec<ComposeAttachmentDto> {
    let mut out = Vec::new();
    let Ok(atts) = msg.attachments() else {
        return out;
    };
    for att in atts {
        // Skip inline CID images & hidden OLE parts; keep user file attachments (method == 1)
        if att.method != 1 || att.hidden || !att.cid.trim().is_empty() {
            continue;
        }
        let fname = sanitize_attachment_filename(&att.filename);
        let mime = if att.mime.trim().is_empty() {
            guess_mime_from_filename(&fname)
        } else {
            att.mime.trim().to_string()
        };
        out.push(ComposeAttachmentDto {
            id: format!("pst-{msg_nid}-{}", att.index),
            filename: fname,
            mime_type: mime,
            size_bytes: att.size.max(0) as u64,
            path: None,
            base64_data: None,
            source_store_id: Some(store_id.to_string()),
            source_msg_nid: Some(msg_nid),
            source_att_index: Some(att.index),
        });
    }
    out
}

fn resolve_compose_file_attachments(
    reg: &StoreRegistry,
    items: &[ComposeAttachmentDto],
) -> Result<Vec<OutgoingComposeFile>, String> {
    const MAX_FILES: usize = 32;
    if items.len() > MAX_FILES {
        return Err(format!("Too many attachments (maximum {MAX_FILES} files)."));
    }
    let mut total_bytes: usize = 0;
    let mut out = Vec::with_capacity(items.len());

    for item in items {
        let filename = sanitize_attachment_filename(&item.filename);
        let mime_type = if item.mime_type.trim().is_empty() {
            guess_mime_from_filename(&filename)
        } else {
            item.mime_type.trim().to_string()
        };
        let data = if let Some(p) = item.path.as_deref().filter(|s| !s.trim().is_empty()) {
            std::fs::read(p)
                .map_err(|e| format!("Failed reading attachment '{filename}' from '{p}': {e}"))?
        } else if let Some(b64) = item
            .base64_data
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            base64::engine::general_purpose::STANDARD
                .decode(b64.trim())
                .map_err(|e| format!("Invalid base64 for attachment '{filename}': {e}"))?
        } else if let (Some(nid), Some(att_idx)) = (item.source_msg_nid, item.source_att_index) {
            let store = reg.get(item.source_store_id.as_deref())?;
            let msg = store
                .pst()
                .open_message(nid)
                .map_err(|e| format!("Failed reading forwarded attachment '{filename}': {e}"))?;
            msg.attachment_data(att_idx)
                .map_err(|e| format!("Failed reading attachment bytes for '{filename}': {e}"))?
        } else {
            return Err(format!(
                "Attachment '{filename}' has no readable file path, bytes, or source message."
            ));
        };

        if data.len() > GRAPH_MAX_ATTACHMENT_BYTES {
            return Err(format!(
                "Attachment '{filename}' ({:.1} MB) exceeds the {:.0} MB limit.",
                data.len() as f64 / (1024.0 * 1024.0),
                GRAPH_MAX_ATTACHMENT_BYTES as f64 / (1024.0 * 1024.0),
            ));
        }
        total_bytes = total_bytes.saturating_add(data.len());
        if total_bytes > GRAPH_MAX_ATTACHMENT_BYTES * 2 {
            return Err("Combined attachment size exceeds the 70 MB safety cap.".into());
        }
        out.push(OutgoingComposeFile {
            filename,
            mime_type,
            data,
        });
    }
    Ok(out)
}

// MUST be `async fn`: on Windows WebView2, calling WebviewWindowBuilder::build() from a
// synchronous #[tauri::command] deadlocks the main thread's STA message loop.
#[tauri::command]
async fn open_compose_window(
    store_id: Option<String>,
    draft_nid: Option<u32>,
    mode: Option<String>,
    source_nid: Option<u32>,
    to_email: Option<String>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let id = state.next_compose_id.fetch_add(1, Ordering::Relaxed);
    let label = format!("compose-{id}");
    let store_q = store_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(|s| {
            let enc: String = url::form_urlencoded::byte_serialize(s.as_bytes()).collect();
            format!("store={enc}")
        });
    let to_q = to_email
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(|s| {
            let enc: String = url::form_urlencoded::byte_serialize(s.trim().as_bytes()).collect();
            format!("to={enc}")
        });
    let (url, title) = if let Some(nid) = draft_nid {
        let qs = match store_q {
            Some(ref s) => format!("compose.html?draft={nid}&{s}"),
            None => format!("compose.html?draft={nid}"),
        };
        (qs, "Edit Draft — OpenOutlook".to_string())
    } else if let (Some(m), Some(snid)) = (mode.as_deref(), source_nid) {
        let label_mode = match m {
            "reply" => "Reply",
            "reply_all" => "Reply All",
            "forward" => "Forward",
            _ => "Message",
        };
        let qs = match store_q {
            Some(ref s) => format!("compose.html?mode={m}&source={snid}&{s}"),
            None => format!("compose.html?mode={m}&source={snid}"),
        };
        (qs, format!("{label_mode} — OpenOutlook"))
    } else {
        let mut parts: Vec<String> = Vec::new();
        if let Some(s) = store_q {
            parts.push(s);
        }
        if let Some(t) = to_q {
            parts.push(t);
        }
        let qs = if parts.is_empty() {
            "compose.html".to_string()
        } else {
            format!("compose.html?{}", parts.join("&"))
        };
        (qs, "New Message — OpenOutlook".to_string())
    };

    WebviewWindowBuilder::new(&app, &label, WebviewUrl::App(url.into()))
        .title(title)
        .inner_size(940.0, 760.0)
        .min_inner_size(600.0, 480.0)
        .resizable(true)
        .build()
        .map_err(|e| format!("Failed opening compose window: {e}"))?;
    Ok(label)
}

#[tauri::command]
fn load_draft_for_compose(
    store_id: Option<String>,
    msg_nid: u32,
    state: State<'_, AppState>,
) -> Result<DraftComposeData, String> {
    let reg = lock_recover(&state.stores);
    let resolved_sid = reg.resolve_id(store_id.as_deref())?;
    let store = reg.get(Some(&resolved_sid))?;
    let pst = store.pst();

    let ipm = pst.ipm_root();
    let drafts_nid = pst
        .folder_find(ipm, "Drafts")
        .map_err(|_| "Drafts folder not found in open PST".to_string())?;
    let draft_rows = pst.messages(drafts_nid).map_err(|e| e.to_string())?;
    if !draft_rows.iter().any(|r| r.nid == msg_nid) {
        return Err(format!(
            "Refused: message NID 0x{msg_nid:X} is not in the Drafts folder"
        ));
    }

    let server_draft_id = match store {
        OpenStore::AccountMirror { mirror, .. } => mirror
            .sync_db()
            .get_message_by_pst_nid(msg_nid)
            .ok()
            .flatten()
            .map(|m| m.remote_id),
        _ => None,
    };

    let msg = pst.open_message(msg_nid).map_err(|e| e.to_string())?;
    let to = msg.to();
    let cc = msg.cc();
    let bcc = msg.bcc();
    let subject = msg.subject();
    let (raw_html, cid_map) = extract_sanitizable_body(&msg);
    let safe_fragment = sanitize_compose_html(&raw_html, &cid_map, ComposeSanitizeMode::ForEditor)
        .map_err(|e| e.to_string())?;
    let attachments = extract_regular_attachments_for_compose(&resolved_sid, msg_nid, &msg);

    Ok(DraftComposeData {
        nid: Some(msg_nid),
        to,
        cc,
        bcc,
        subject,
        html: safe_fragment,
        in_reply_to: None,
        references: None,
        server_draft_id,
        attachments,
    })
}

#[tauri::command]
fn load_reply_forward_data(
    store_id: Option<String>,
    msg_nid: u32,
    mode: String,
    state: State<'_, AppState>,
) -> Result<DraftComposeData, String> {
    let reg = lock_recover(&state.stores);
    let resolved_sid = reg.resolve_id(store_id.as_deref())?;
    let store = reg.get(Some(&resolved_sid))?;
    let own_email = reg
        .mounted
        .get(&resolved_sid)
        .and_then(store_own_email)
        .map(|s| s.to_ascii_lowercase());
    let msg = store.pst().open_message(msg_nid).map_err(|e| e.to_string())?;

    let orig_subj = msg.subject();
    let sender_email = msg.sender_email();
    let sender_name = msg.sender_name();
    let orig_to = msg.to();
    let orig_cc = msg.cc();
    let orig_mid = msg
        .str_prop(0x1035)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let date_str = openpst_rs::filetime_to_iso(msg.received())
        .or_else(|| openpst_rs::filetime_to_iso(msg.sent()))
        .unwrap_or_default();

    let (to, cc, subject) = match mode.as_str() {
        "reply" => (
            sender_email.clone(),
            String::new(),
            prefix_subject(&orig_subj, "Re:"),
        ),
        "reply_all" => {
            // Merge original To + Cc excluding own account email and the primary sender
            let mut cc_seen: BTreeSet<String> = BTreeSet::new();
            let mut cc_list: Vec<String> = Vec::new();
            let sender_low = sender_email.trim().to_ascii_lowercase();
            for raw_field in [&orig_to, &orig_cc] {
                for tok in split_recipient_tokens(raw_field) {
                    let (_, addr) = parse_display_address(&tok);
                    let low = addr.trim().to_ascii_lowercase();
                    if low.is_empty() || low == sender_low {
                        continue;
                    }
                    if own_email.as_deref() == Some(low.as_str()) {
                        continue;
                    }
                    if cc_seen.insert(low) {
                        cc_list.push(if is_valid_email(&addr) { addr } else { tok });
                    }
                }
            }
            (
                sender_email.clone(),
                cc_list.join("; "),
                prefix_subject(&orig_subj, "Re:"),
            )
        }
        "forward" => (
            String::new(),
            String::new(),
            prefix_subject(&orig_subj, "Fwd:"),
        ),
        _ => (String::new(), String::new(), orig_subj.clone()),
    };

    // Preserve all non-inline file attachments when forwarding
    let attachments = if mode == "forward" {
        extract_regular_attachments_for_compose(&resolved_sid, msg_nid, &msg)
    } else {
        Vec::new()
    };

    let (raw_html, cid_map) = extract_sanitizable_body(&msg);
    let quoted_body = sanitize_compose_html(&raw_html, &cid_map, ComposeSanitizeMode::ForEditor)
        .map_err(|e| e.to_string())?;

    let from_disp = escape_html(&if sender_email.is_empty() {
        sender_name
    } else {
        format!("{sender_name} <{sender_email}>")
    });
    let to_disp = escape_html(&orig_to);
    let subj_disp = escape_html(&orig_subj);
    let date_disp = escape_html(&date_str);

    let html = format!(
        "<p><br></p><hr style=\"border:none;border-top:1px solid #d2d0ce;margin:14px 0;\">\
         <div style=\"font-size:12px;color:#605e5c;margin-bottom:8px;\">\
         <strong>From:</strong> {from_disp}<br>\
         <strong>Date:</strong> {date_disp}<br>\
         <strong>To:</strong> {to_disp}<br>\
         <strong>Subject:</strong> {subj_disp}\
         </div>\
         <blockquote style=\"margin:0;padding-left:12px;border-left:3px solid #c7e0f4;\">{quoted_body}</blockquote>"
    );

    let (in_reply_to, references) = if mode == "reply" || mode == "reply_all" {
        (orig_mid.clone(), orig_mid)
    } else {
        (None, None)
    };

    Ok(DraftComposeData {
        nid: None,
        to,
        cc,
        bcc: String::new(),
        subject,
        html,
        in_reply_to,
        references,
        server_draft_id: None,
        attachments,
    })
}

fn extract_sanitizable_body(msg: &openpst_rs::Message<'_>) -> (String, HashMap<String, Vec<u8>>) {
    let raw_html = msg
        .html_body()
        .or_else(|| {
            msg.text_body()
                .map(|t| format!("<pre>{}</pre>", escape_html(&t)))
        })
        .unwrap_or_default();
    let mut cid_map = HashMap::new();
    if let Ok(atts) = msg.attachments() {
        for att in atts {
            let cid = att.cid.trim().trim_matches(|c| c == '<' || c == '>');
            if cid.is_empty() || att.method != 1 {
                continue;
            }
            if let Ok(bytes) = msg.attachment_data(att.index) {
                if validate_image(&bytes).is_ok() {
                    cid_map.insert(cid.to_ascii_lowercase(), bytes);
                }
            }
        }
    }
    (raw_html, cid_map)
}

fn prefix_subject(subject: &str, prefix: &str) -> String {
    let trimmed = subject.trim();
    if trimmed
        .to_ascii_lowercase()
        .starts_with(&prefix.to_ascii_lowercase())
    {
        trimmed.to_string()
    } else {
        format!("{prefix} {trimmed}")
    }
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

type DecodedInlineImage = (String, &'static str, String, Vec<u8>);
type DecodedComposeImages = (Vec<DecodedInlineImage>, HashMap<String, Vec<u8>>);

fn validate_and_decode_compose_images(
    inline_images: &[ComposeInlineImage],
) -> Result<DecodedComposeImages, String> {
    if inline_images.len() > MAXIMUM_IMAGE_SOURCES {
        return Err(format!(
            "Draft exceeds maximum of {MAXIMUM_IMAGE_SOURCES} inline images"
        ));
    }
    let mut decoded_imgs = Vec::with_capacity(inline_images.len());
    let mut cid_map = HashMap::with_capacity(inline_images.len());
    let mut total_bytes = 0usize;

    for img in inline_images {
        let trimmed_b64 = img.base64_data.trim();
        if trimmed_b64.len() > (MAXIMUM_IMAGE_BYTES / 3 + 2) * 4 {
            return Err(format!(
                "Inline image '{}' exceeds {MAXIMUM_IMAGE_BYTES}-byte limit",
                img.filename
            ));
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(trimmed_b64)
            .map_err(|e| format!("Invalid inline image base64: {e}"))?;
        let info = validate_image(&bytes)
            .map_err(|e| format!("Inline image '{}' rejected: {e}", img.filename))?;
        total_bytes = total_bytes.saturating_add(bytes.len());
        if total_bytes > MAX_COMPOSE_INLINE_TOTAL_BYTES {
            return Err(format!(
                "Total inline images exceed {MAX_COMPOSE_INLINE_TOTAL_BYTES}-byte cap"
            ));
        }
        let cid_clean = img.cid.trim().trim_matches(|c| c == '<' || c == '>');
        if cid_clean.is_empty() || cid_clean.len() > 255 {
            return Err("Invalid inline image Content-ID".into());
        }
        cid_map.insert(cid_clean.to_ascii_lowercase(), bytes.clone());
        decoded_imgs.push((
            img.filename.clone(),
            info.mime_type,
            cid_clean.to_string(),
            bytes,
        ));
    }
    Ok((decoded_imgs, cid_map))
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn save_compose_draft(
    account_id: Option<String>,
    store_id: Option<String>,
    to: String,
    cc: Option<String>,
    bcc: Option<String>,
    subject: String,
    html: String,
    plain_text: Option<String>,
    is_html: Option<bool>,
    importance: Option<String>,
    inline_images: Vec<ComposeInlineImage>,
    attachments: Option<Vec<ComposeAttachmentDto>>,
    replace_draft_nid: Option<u32>,
    server_draft_id: Option<String>,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<SaveDraftResult, String> {
    if html.len() > MAXIMUM_HTML_LENGTH {
        return Err(format!(
            "Draft HTML exceeds {MAXIMUM_HTML_LENGTH}-byte limit"
        ));
    }
    let cc_str = cc.unwrap_or_default();
    let bcc_str = bcc.unwrap_or_default();
    let is_html_mode = is_html.unwrap_or(true);
    let importance_str = importance.unwrap_or_else(|| "normal".to_string());
    let (decoded_imgs, cid_map) = validate_and_decode_compose_images(&inline_images)?;
    let full_html = if is_html_mode {
        sanitize_compose_html(&html, &cid_map, ComposeSanitizeMode::ForStorage)
            .map_err(|e| e.to_string())?
    } else {
        String::new()
    };
    let text_body = plain_text.unwrap_or_else(|| strip_html_to_plain_text(&full_html));
    let file_atts = {
        let reg = lock_recover(&state.stores);
        resolve_compose_file_attachments(&reg, attachments.as_deref().unwrap_or(&[]))?
    };

    // 1. If a live cloud account is selected, save server-side draft on Microsoft Graph or Gmail first!
    let chosen_account = {
        let settings = lock_recover(&state.settings);
        let active_id = account_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string);
        active_id.and_then(|id| settings.accounts.iter().find(|a| a.id == id).cloned())
    };
    let mut next_server_draft_id = server_draft_id.clone();
    let mut server_note = String::new();
    if let Some(ref account) = chosen_account {
        let provider_cfg_res =
            lock_recover(&state.oauth_config).provider_config(account.provider);
        if let Ok(provider_cfg) = provider_cfg_res {
            let payload = OutgoingComposePayload {
                to: extract_clean_emails(&to),
                cc: extract_clean_emails(&cc_str),
                bcc: extract_clean_emails(&bcc_str),
                subject: subject.trim().to_string(),
                is_html: is_html_mode,
                safe_html: full_html.clone(),
                plain_text: text_body.clone(),
                importance: importance_str.clone(),
                in_reply_to: None,
                references: None,
                inline_images: decoded_imgs.clone(),
                file_attachments: file_atts.clone(),
                server_draft_id: server_draft_id.clone(),
            };
            match sync_engine::save_draft_via_provider(
                account,
                &state.token_mgr,
                &provider_cfg,
                payload,
            )
            .await
            {
                Ok(did) => {
                    next_server_draft_id = Some(did);
                    server_note = format!(
                        " Synced server draft to {} ({}).",
                        match account.provider {
                            AccountProvider::Microsoft => "Microsoft 365",
                            AccountProvider::Google => "Gmail",
                            AccountProvider::LocalPst => "Local PST",
                        },
                        account.email
                    );
                }
                Err(e) => {
                    server_note = format!(" (Local draft saved; server sync note: {e})");
                }
            }
        }
    }

    // 2. Save/update local Drafts copy in the account's mirror or editable PST
    let target_store_id = chosen_account
        .as_ref()
        .map(|a| account_store_id(&a.id))
        .or(store_id);
    let mut reg = lock_recover(&state.stores);
    let Ok(store) = reg.get_mut(target_store_id.as_deref()) else {
        if next_server_draft_id.is_some() {
            return Ok(SaveDraftResult {
                saved: true,
                nid: None,
                server_draft_id: next_server_draft_id,
                message: format!("Saved server draft.{server_note}"),
            });
        }
        return Ok(SaveDraftResult {
            saved: false,
            nid: None,
            server_draft_id: None,
            message: "No mailbox is open. Sign in to an account or open the Sample PST first."
                .into(),
        });
    };

    let pst = match store {
        OpenStore::AccountMirror { mirror, .. } => mirror.pst_mut(),
        OpenStore::RawPst {
            pst,
            is_sample,
            allow_editing,
            ..
        } if (*is_sample || *allow_editing) && pst.is_writable() => pst,
        _ => {
            return Ok(SaveDraftResult {
                saved: next_server_draft_id.is_some(),
                nid: None,
                server_draft_id: next_server_draft_id,
                message: if server_note.is_empty() {
                    "Selected PST is read-only; switch to an account or an editable PST to save drafts.".into()
                } else {
                    server_note.trim().to_string()
                },
            });
        }
    };

    let ipm = pst.ipm_root();
    let drafts_nid = match pst.folder_find(ipm, "Drafts") {
        Ok(nid) => nid,
        Err(_) => pst
            .folder_create(ipm, "Drafts", Some("IPF.Note"))
            .map_err(|e| e.to_string())?,
    };

    let mut atts: Vec<ImportAttachment<'_>> = decoded_imgs
        .iter()
        .map(|(fname, mime, cid, bytes)| ImportAttachment {
            filename: fname.as_str(),
            mime: Some(mime),
            content_id: Some(cid.as_str()),
            data: bytes.as_slice(),
            hidden: true,
            modified: 0,
        })
        .collect();
    for f in &file_atts {
        atts.push(ImportAttachment {
            filename: f.filename.as_str(),
            mime: Some(f.mime_type.as_str()),
            content_id: None,
            data: f.data.as_slice(),
            hidden: false,
            modified: 0,
        });
    }

    let mut recips = parse_import_recipients(&to, 1);
    recips.extend(parse_import_recipients(&cc_str, 2));
    recips.extend(parse_import_recipients(&bcc_str, 3));
    let subject_str = if subject.trim().is_empty() {
        "(No subject)"
    } else {
        subject.trim()
    };
    let sender_name_owned = chosen_account
        .as_ref()
        .map(|a| a.display_name.clone())
        .unwrap_or_else(|| "OpenOutlookRust Composer".to_string());
    let sender_email_owned = chosen_account
        .as_ref()
        .map(|a| a.email.clone())
        .unwrap_or_else(|| "draft@example.com".to_string());
    let imp_num = match importance_str.to_ascii_lowercase().as_str() {
        "low" => 0,
        "high" => 2,
        _ => 1,
    };

    let msg = ImportMessage {
        message_class: Some("IPM.Note"),
        subject: subject_str,
        sender_name: &sender_name_owned,
        sender_email: &sender_email_owned,
        body_text: Some(&text_body),
        body_html: if is_html_mode {
            Some(&full_html)
        } else {
            None
        },
        importance: imp_num,
        read: true,
        recipients: recips,
        attachments: atts,
        ..Default::default()
    };

    let nid = pst
        .import_message(drafts_nid, &msg)
        .map_err(|e| e.to_string())?;

    let mut replaced_note = "";
    if let Some(old_nid) = replace_draft_nid {
        if old_nid != nid {
            if let Ok(rows) = pst.messages(drafts_nid) {
                if rows.iter().any(|r| r.nid == old_nid) {
                    let _ = pst.purge_messages(&[old_nid]);
                    replaced_note = " (replaced previous draft)";
                }
            }
        }
    }

    let _ = app.emit("store-updated", drafts_nid);
    Ok(SaveDraftResult {
        saved: true,
        nid: Some(nid),
        server_draft_id: next_server_draft_id,
        message: format!(
            "Saved draft (NID 0x{nid:X}) with {} attachment(s) & {} inline image(s){replaced_note}.{server_note}",
            file_atts.len(),
            decoded_imgs.len(),
        ),
    })
}

#[tauri::command]
fn close_compose_window(window: tauri::WebviewWindow) {
    let _ = window.close();
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn send_compose_message(
    account_id: Option<String>,
    to: String,
    cc: String,
    bcc: Option<String>,
    subject: String,
    html: String,
    plain_text: Option<String>,
    is_html: Option<bool>,
    importance: Option<String>,
    in_reply_to: Option<String>,
    references: Option<String>,
    inline_images: Vec<ComposeInlineImage>,
    attachments: Option<Vec<ComposeAttachmentDto>>,
    replace_draft_nid: Option<u32>,
    server_draft_id: Option<String>,
    state: State<'_, AppState>,
    app: AppHandle,
    window: tauri::WebviewWindow,
) -> Result<ActionResult, String> {
    if html.len() > MAXIMUM_HTML_LENGTH {
        return Err(format!("Message HTML exceeds {MAXIMUM_HTML_LENGTH}-byte limit"));
    }
    let bcc_str = bcc.unwrap_or_default();
    let to_list = extract_clean_emails(&to);
    let cc_list = extract_clean_emails(&cc);
    let bcc_list = extract_clean_emails(&bcc_str);
    if to_list.is_empty() && cc_list.is_empty() && bcc_list.is_empty() {
        return Err("Enter at least one valid email recipient in To, Cc, or Bcc before sending.".into());
    }

    let is_html_mode = is_html.unwrap_or(true);
    let importance_str = importance.unwrap_or_else(|| "normal".to_string());
    let (decoded_imgs, cid_map) = validate_and_decode_compose_images(&inline_images)?;
    let full_html = if is_html_mode {
        sanitize_compose_html(&html, &cid_map, ComposeSanitizeMode::ForStorage)
            .map_err(|e| e.to_string())?
    } else {
        String::new()
    };
    let text_body = plain_text.unwrap_or_else(|| strip_html_to_plain_text(&full_html));
    let file_atts = {
        let reg = lock_recover(&state.stores);
        resolve_compose_file_attachments(&reg, attachments.as_deref().unwrap_or(&[]))?
    };

    // If a live cloud account is selected (or active), send through Microsoft Graph or Gmail
    let chosen_account = {
        let settings = lock_recover(&state.settings);
        let active_id = account_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .or_else(|| lock_recover(&state.stores).active_account_id());
        active_id.and_then(|id| settings.accounts.iter().find(|a| a.id == id).cloned())
    };

    if let Some(account) = chosen_account {
        let provider_cfg = lock_recover(&state.oauth_config).provider_config(account.provider)?;
        let payload = OutgoingComposePayload {
            to: to_list.clone(),
            cc: cc_list.clone(),
            bcc: bcc_list.clone(),
            subject: subject.clone(),
            is_html: is_html_mode,
            safe_html: full_html.clone(),
            plain_text: text_body.clone(),
            importance: importance_str.clone(),
            in_reply_to,
            references,
            inline_images: decoded_imgs,
            file_attachments: file_atts,
            server_draft_id,
        };
        let msg = sync_engine::send_via_provider(
            &account,
            &state.token_mgr,
            &provider_cfg,
            payload,
        )
        .await?;

        // Record sent recipients in openoutlook-rust-recent-recipients.json
        {
            let now = now_unix_secs();
            let mut items = Vec::new();
            for field in [&to, &cc, &bcc_str] {
                for tok in split_recipient_tokens(field) {
                    let (name, addr) = parse_display_address(&tok);
                    if is_valid_email(&addr) {
                        items.push((name, addr, now));
                    }
                }
            }
            if !items.is_empty() {
                let mut recents = lock_recover(&state.recent_recipients);
                if recents.record_many(&account.email, items, true) {
                    let _ = recents.save_atomic(&state.config_files.recent_recipients);
                }
            }
        }

        // Auto-add emailed recipients to Safe Senders if enabled in Junk E-mail Options
        {
            let mut lists = lock_recover(&state.junk_lists);
            if lists.auto_add_emailed_to_safe {
                let mut added_any = false;
                for addr in to_list.iter().chain(&cc_list).chain(&bcc_list) {
                    let clean = addr.trim().trim_matches(['<', '>']).to_ascii_lowercase();
                    if clean.contains('@') && !lists.safe_senders.contains(&clean) {
                        lists.add_safe_sender(&clean);
                        added_any = true;
                    }
                }
                if added_any {
                    let _ = lists.save_atomic(&state.config_files.junk_lists);
                }
            }
        }

        // Remove local mirror draft if we sent a saved draft
        if let Some(draft_nid) = replace_draft_nid {
            let sid = account_store_id(&account.id);
            let mut reg = lock_recover(&state.stores);
            if let Ok(OpenStore::AccountMirror { mirror, .. }) = reg.get_mut(Some(&sid)) {
                let ipm = mirror.pst().ipm_root();
                if let Ok(drafts_nid) = mirror.pst().folder_find(ipm, "Drafts") {
                    if let Ok(rows) = mirror.pst().messages(drafts_nid) {
                        if rows.iter().any(|r| r.nid == draft_nid) {
                            let _ = mirror.pst_mut().purge_messages(&[draft_nid]);
                        }
                    }
                }
            }
        }

        let _ = app.emit("compose-sent", &msg);
        let _ = window.close();

        // Spawn immediate targeted Sent Items refresh + targeted Inbox check on any matching local recipient account!
        let matching_recipient_accounts: Vec<(AccountConfig, oo_auth::OAuthProviderConfig)> = {
            let recip_set: BTreeSet<String> = to_list
                .iter()
                .chain(&cc_list)
                .chain(&bcc_list)
                .map(|a| a.trim().to_ascii_lowercase())
                .collect();
            let settings = lock_recover(&state.settings);
            let oauth_cfg = lock_recover(&state.oauth_config);
            settings
                .accounts
                .iter()
                .filter(|a| recip_set.contains(&a.email.trim().to_ascii_lowercase()))
                .filter_map(|a| {
                    oauth_cfg
                        .provider_config(a.provider)
                        .ok()
                        .map(|cfg| (a.clone(), cfg))
                })
                .collect()
        };

        let app_bg = app.clone();
        let acct_bg = account.clone();
        let cfg_bg = provider_cfg.clone();
        tauri::async_runtime::spawn(async move {
            // Brief delay so Exchange/Gmail finishes indexing the sent copy on the server
            tokio::time::sleep(Duration::from_millis(1200)).await;
            let Some(st) = app_bg.try_state::<AppState>() else {
                return;
            };
            {
                let _guard = st.sync_lock.lock().await;
                let sid = account_store_id(&acct_bg.id);
                if lock_recover(&st.stores).mounted.contains_key(&sid) {
                    let host = RegistryMirrorHost {
                        stores: &st.stores,
                        store_id: sid,
                    };
                    let imported = sync_engine::refresh_sent_items_remote(
                        &acct_bg,
                        &host,
                        &st.token_mgr,
                        &cfg_bg,
                    )
                    .await
                    .unwrap_or(0);
                    if imported > 0 {
                        let _ = app_bg.emit("store-updated", 0u32);
                    }
                }
            }

            // If we sent to another connected account (e.g. Hotmail -> Gmail), poll its Inbox at +4s and +10s!
            if !matching_recipient_accounts.is_empty() {
                for delay_secs in [4u64, 8u64] {
                    tokio::time::sleep(Duration::from_secs(delay_secs)).await;
                    let mut any_arrived = false;
                    let _guard = st.sync_lock.lock().await;
                    for (rec_acct, rec_cfg) in &matching_recipient_accounts {
                        let rsid = account_store_id(&rec_acct.id);
                        if !lock_recover(&st.stores).mounted.contains_key(&rsid) {
                            continue;
                        }
                        let host = RegistryMirrorHost {
                            stores: &st.stores,
                            store_id: rsid.clone(),
                        };
                        let refresh_out = sync_engine::refresh_inbox_remote(
                            rec_acct,
                            &host,
                            &st.token_mgr,
                            rec_cfg,
                        )
                        .await
                        .unwrap_or_default();
                        if !refresh_out.new_unread_nids.is_empty() {
                            record_new_inbox_mail(
                                &app_bg,
                                &st,
                                &rsid,
                                &refresh_out.new_unread_nids,
                            );
                        }
                        if refresh_out.imported > 0 {
                            any_arrived = true;
                        }
                    }
                    if any_arrived {
                        let _ = app_bg.emit("store-updated", 0u32);
                        break;
                    }
                }
            }
        });

        return Ok(ActionResult {
            ok: true,
            simulated: false,
            message: msg,
        });
    }

    // Offline / Sample PST fallback: file message into `Sent Items` so Send is testable offline
    let mut reg = lock_recover(&state.stores);
    let Ok(store) = reg.get_mut(None) else {
        return Err("No cloud account signed in and no writable Sample PST open.".into());
    };
    let Some(pst) = store.pst_mut() else {
        return Err(
            "Sign in to a Microsoft/Google account in Accounts, or open the writable Sample PST to test sending."
                .into(),
        );
    };
    let ipm = pst.ipm_root();
    let sent_nid = match pst.folder_find(ipm, "Sent Items") {
        Ok(nid) => nid,
        Err(_) => pst
            .folder_create(ipm, "Sent Items", Some("IPF.Note"))
            .map_err(|e| e.to_string())?,
    };
    let mut atts: Vec<ImportAttachment<'_>> = decoded_imgs
        .iter()
        .map(|(fname, mime, cid, bytes)| ImportAttachment {
            filename: fname.as_str(),
            mime: Some(mime),
            content_id: Some(cid.as_str()),
            data: bytes.as_slice(),
            hidden: true,
            modified: 0,
        })
        .collect();
    for f in &file_atts {
        atts.push(ImportAttachment {
            filename: f.filename.as_str(),
            mime: Some(f.mime_type.as_str()),
            content_id: None,
            data: f.data.as_slice(),
            hidden: false,
            modified: 0,
        });
    }
    let mut recips = parse_import_recipients(&to, 1);
    recips.extend(parse_import_recipients(&cc, 2));
    recips.extend(parse_import_recipients(&bcc_str, 3));
    let imp_num = match importance_str.to_ascii_lowercase().as_str() {
        "low" => 0,
        "high" => 2,
        _ => 1,
    };
    let nid = pst
        .import_message(
            sent_nid,
            &ImportMessage {
                message_class: Some("IPM.Note"),
                subject: if subject.trim().is_empty() {
                    "(No subject)"
                } else {
                    subject.trim()
                },
                sender_name: "OpenOutlookRust User",
                sender_email: "me@example.com",
                body_text: Some(&text_body),
                body_html: if is_html_mode {
                    Some(&full_html)
                } else {
                    None
                },
                importance: imp_num,
                read: true,
                recipients: recips,
                attachments: atts,
                ..Default::default()
            },
        )
        .map_err(|e| e.to_string())?;
    if let Some(draft_nid) = replace_draft_nid {
        if let Ok(drafts_nid) = pst.folder_find(ipm, "Drafts") {
            if let Ok(rows) = pst.messages(drafts_nid) {
                if rows.iter().any(|r| r.nid == draft_nid) {
                    let _ = pst.purge_messages(&[draft_nid]);
                }
            }
        }
    }
    drop(reg);

    // Record offline sent recipients too
    {
        let now = now_unix_secs();
        let mut items = Vec::new();
        for field in [&to, &cc, &bcc_str] {
            for tok in split_recipient_tokens(field) {
                let (name, addr) = parse_display_address(&tok);
                if is_valid_email(&addr) {
                    items.push((name, addr, now));
                }
            }
        }
        if !items.is_empty() {
            let mut recents = lock_recover(&state.recent_recipients);
            if recents.record_many("__default__", items, true) {
                let _ = recents.save_atomic(&state.config_files.recent_recipients);
            }
        }
    }

    let status_msg = format!(
        "Offline sample mode: saved sent copy (NID 0x{nid:X}) with {} attachment(s) to Sent Items in Sample PST.",
        file_atts.len()
    );
    let _ = app.emit("store-updated", sent_nid);
    let _ = app.emit("compose-sent", &status_msg);
    let _ = window.close();
    Ok(ActionResult {
        ok: true,
        simulated: true,
        message: status_msg,
    })
}

fn split_email_list(raw: &str) -> Vec<String> {
    raw.split([',', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn extract_clean_emails(raw: &str) -> Vec<String> {
    split_recipient_tokens(raw)
        .into_iter()
        .filter_map(|tok| {
            let (_, addr) = parse_display_address(&tok);
            let clean = addr.trim().to_string();
            if is_valid_email(&clean) {
                Some(clean)
            } else {
                None
            }
        })
        .collect()
}

fn parse_import_recipients(raw: &str, kind: i32) -> Vec<ImportRecipient<'_>> {
    raw.split([',', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|addr| ImportRecipient {
            name: addr,
            email: addr,
            kind,
        })
        .collect()
}

#[derive(Debug, Serialize)]
struct MessagePropertiesDto {
    nid: u32,
    store_name: String,
    subject: String,
    sender_name: String,
    sender_email: String,
    to: String,
    cc: String,
    sent_iso: Option<String>,
    received_iso: Option<String>,
    message_class: String,
    internet_message_id: String,
    importance: i32,
    size: i64,
    attachments: Vec<AttachmentInfo>,
    raw_headers: String,
}

#[derive(Debug, Serialize)]
struct FolderPropertiesDto {
    nid: u32,
    store_name: String,
    store_kind: String,
    writable: bool,
    name: String,
    content_count: i32,
    unread_count: i32,
    has_subfolders: bool,
    total_bytes: i64,
}

const RISKY_ATTACHMENT_EXTS: &[&str] = &[
    "exe", "msi", "msp", "bat", "cmd", "com", "pif", "scr", "vbs", "vbe", "js", "jse", "wsf",
    "wsh", "ps1", "psm1", "sh", "bash", "zsh", "csh", "lnk", "jar", "dll", "cpl", "hta", "reg",
    "appimage", "deb", "rpm",
];

fn sanitize_attachment_filename(raw: &str) -> String {
    let base = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("attachment.bin")
        .trim();
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('.').trim();
    if trimmed.is_empty() {
        "attachment.bin".to_string()
    } else {
        trimmed.chars().take(180).collect()
    }
}

fn write_file_safely_no_symlink(dest: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    if let Ok(meta) = std::fs::symlink_metadata(dest) {
        if meta.file_type().is_symlink() {
            return Err("Refused: destination is a symbolic link.".into());
        }
    }
    if let Some(parent) = dest.parent() {
        if let Ok(meta) = std::fs::symlink_metadata(parent) {
            if meta.file_type().is_symlink() {
                return Err("Refused: destination parent directory is a symbolic link.".into());
            }
        }
    }
    std::fs::write(dest, bytes).map_err(|e| format!("Failed writing file: {e}"))
}

#[tauri::command]
fn save_attachment(
    store_id: Option<String>,
    msg_nid: u32,
    att_index: u32,
    dest_path: String,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let dest = PathBuf::from(dest_path.trim());
    let (filename, bytes) = {
        let reg = lock_recover(&state.stores);
        let store = reg.get(store_id.as_deref())?;
        let msg = store.pst().open_message(msg_nid).map_err(|e| e.to_string())?;
        let atts = msg.attachments().map_err(|e| e.to_string())?;
        let att = atts
            .iter()
            .find(|a| a.index == att_index)
            .ok_or_else(|| format!("Attachment index {att_index} not found"))?;
        let data = msg.attachment_data(att_index).map_err(|e| e.to_string())?;
        (att.filename.clone(), data)
    };
    write_file_safely_no_symlink(&dest, &bytes)?;
    Ok(format!(
        "Saved attachment '{}' ({} bytes) to {}",
        filename,
        bytes.len(),
        dest.display()
    ))
}

#[tauri::command]
fn open_attachment(
    store_id: Option<String>,
    msg_nid: u32,
    att_index: u32,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<String, String> {
    let (raw_name, bytes) = {
        let reg = lock_recover(&state.stores);
        let store = reg.get(store_id.as_deref())?;
        let msg = store.pst().open_message(msg_nid).map_err(|e| e.to_string())?;
        let atts = msg.attachments().map_err(|e| e.to_string())?;
        let att = atts
            .iter()
            .find(|a| a.index == att_index)
            .ok_or_else(|| format!("Attachment index {att_index} not found"))?;
        let data = msg.attachment_data(att_index).map_err(|e| e.to_string())?;
        (att.filename.clone(), data)
    };
    let safe_name = sanitize_attachment_filename(&raw_name);
    if let Some(ext) = safe_name.rsplit('.').next() {
        let lower_ext = ext.to_ascii_lowercase();
        if safe_name.contains('.') && RISKY_ATTACHMENT_EXTS.contains(&lower_ext.as_str()) {
            return Err(format!(
                "Refused opening '{safe_name}': .{lower_ext} files are blocked for security. Use Save As instead."
            ));
        }
    }

    let dir = std::env::temp_dir().join(format!("openoutlook-att-{}", generate_random_token()));
    oo_domain::ensure_private_dir(&dir).map_err(|e| format!("Failed creating temp dir: {e}"))?;
    let file_path = dir.join(&safe_name);
    write_file_safely_no_symlink(&file_path, &bytes)?;

    app.opener()
        .open_path(file_path.to_string_lossy().as_ref(), None::<&str>)
        .map_err(|e| format!("Failed opening attachment: {e}"))?;
    Ok(format!("Opened attachment '{safe_name}'."))
}

#[tauri::command]
fn export_message_eml(
    store_id: Option<String>,
    msg_nid: u32,
    dest_path: String,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let dest = PathBuf::from(dest_path.trim());
    let eml_bytes = {
        let reg = lock_recover(&state.stores);
        let store = reg.get(store_id.as_deref())?;
        let msg = store.pst().open_message(msg_nid).map_err(|e| e.to_string())?;
        let from_addr = if msg.sender_email().trim().is_empty() {
            "unknown@openoutlook.local".to_string()
        } else {
            msg.sender_email()
        };
        let mut to_list = split_email_list(&msg.to());
        if to_list.is_empty() {
            to_list.push("undisclosed-recipients@openoutlook.local".to_string());
        }
        let cc_list = split_email_list(&msg.cc());
        let atts_info = msg.attachments().unwrap_or_default();
        let mut mime_atts = Vec::new();
        for att in &atts_info {
            if att.method != 1 {
                continue;
            }
            if let Ok(data) = msg.attachment_data(att.index) {
                let cid = att.cid.trim().trim_matches(|c| c == '<' || c == '>');
                mime_atts.push(MimeAttachment {
                    filename: sanitize_attachment_filename(&att.filename),
                    mime_type: if att.mime.trim().is_empty() {
                        "application/octet-stream".to_string()
                    } else {
                        att.mime.clone()
                    },
                    content_id: if cid.is_empty() {
                        None
                    } else {
                        Some(cid.to_string())
                    },
                    data,
                });
            }
        }
        let from_header = {
            let sname = msg.sender_name();
            if sname.trim().is_empty() || sname.trim().eq_ignore_ascii_case(&from_addr) {
                from_addr
            } else {
                format!("{} <{from_addr}>", sname.trim())
            }
        };
        let outgoing = OutgoingMimeMessage {
            from: from_header,
            to: to_list,
            cc: cc_list,
            bcc: Vec::new(),
            subject: msg.subject(),
            body_text: msg.text_body(),
            body_html: msg.html_body(),
            in_reply_to: None,
            references: None,
            attachments: mime_atts,
        };
        build_rfc2822_mime(&outgoing).map_err(|e| format!("EML build failed: {e}"))?
    };
    write_file_safely_no_symlink(&dest, &eml_bytes)?;
    Ok(format!(
        "Exported EML ({} bytes) to {}",
        eml_bytes.len(),
        dest.display()
    ))
}

#[tauri::command]
fn get_message_properties(
    store_id: Option<String>,
    msg_nid: u32,
    state: State<'_, AppState>,
) -> Result<MessagePropertiesDto, String> {
    let reg = lock_recover(&state.stores);
    let sid = reg.resolve_id(store_id.as_deref())?;
    let entry = reg
        .mounted
        .get(&sid)
        .ok_or_else(|| "Store not found".to_string())?;
    let msg = entry
        .store
        .pst()
        .open_message(msg_nid)
        .map_err(|e| e.to_string())?;
    let attachments = msg.attachments().unwrap_or_default();
    let raw_headers = msg
        .transport_headers()
        .filter(|h| !h.trim().is_empty())
        .unwrap_or_else(|| "(No internet transport headers stored for this message)".to_string());
    Ok(MessagePropertiesDto {
        nid: msg_nid,
        store_name: entry.display_name.clone(),
        subject: msg.subject(),
        sender_name: msg.sender_name(),
        sender_email: msg.sender_email(),
        to: msg.to(),
        cc: msg.cc(),
        sent_iso: openpst_rs::filetime_to_iso(msg.sent()),
        received_iso: openpst_rs::filetime_to_iso(msg.received()),
        message_class: msg.message_class(),
        internet_message_id: msg.str_prop(0x1035).unwrap_or_default(),
        importance: msg.i64_prop(0x0017, 1) as i32,
        size: msg.i64_prop(0x0E08, 0),
        attachments,
        raw_headers,
    })
}

#[tauri::command]
fn get_folder_properties(
    store_id: Option<String>,
    folder_nid: u32,
    state: State<'_, AppState>,
) -> Result<FolderPropertiesDto, String> {
    let reg = lock_recover(&state.stores);
    let sid = reg.resolve_id(store_id.as_deref())?;
    let entry = reg
        .mounted
        .get(&sid)
        .ok_or_else(|| "Store not found".to_string())?;
    let pst = entry.store.pst();
    let info = pst.folder_info(folder_nid).map_err(|e| e.to_string())?;
    let rows = pst.messages(folder_nid).unwrap_or_default();
    let total_bytes: i64 = rows.iter().map(|r| r.size.max(0)).sum();
    Ok(FolderPropertiesDto {
        nid: info.nid,
        store_name: entry.display_name.clone(),
        store_kind: entry.kind.clone(),
        writable: entry.store.is_writable_store(),
        name: info.name,
        content_count: info.content_count,
        unread_count: info.unread_count,
        has_subfolders: info.has_subfolders,
        total_bytes,
    })
}

#[tauri::command]
fn rename_folder(
    store_id: Option<String>,
    folder_nid: u32,
    new_name: String,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<ActionResult, String> {
    let trimmed = new_name.trim();
    if trimmed.is_empty() {
        return Err("Folder name cannot be empty.".into());
    }
    let mut reg = lock_recover(&state.stores);
    let store = reg.get_mut(store_id.as_deref())?;
    let pst = match store {
        OpenStore::AccountMirror { mirror, .. } => mirror.pst_mut(),
        OpenStore::RawPst {
            pst,
            is_sample,
            allow_editing,
            ..
        } if (*is_sample || *allow_editing) && pst.is_writable() => pst,
        _ => {
            return Ok(ActionResult {
                ok: false,
                simulated: true,
                message: "Read-only safety mode: cannot rename folders in a read-only PST.".into(),
            });
        }
    };
    if pst.folder_is_protected(folder_nid).unwrap_or(false) {
        return Err("Refused: standard system folders cannot be renamed.".into());
    }
    pst.folder_rename(folder_nid, trimmed)
        .map_err(|e| e.to_string())?;
    let _ = app.emit("store-updated", folder_nid);
    Ok(ActionResult {
        ok: true,
        simulated: false,
        message: format!("Renamed folder to '{trimmed}'."),
    })
}

#[tauri::command]
fn delete_folder(
    store_id: Option<String>,
    folder_nid: u32,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<ActionResult, String> {
    let mut reg = lock_recover(&state.stores);
    let store = reg.get_mut(store_id.as_deref())?;
    let pst = match store {
        OpenStore::AccountMirror { mirror, .. } => mirror.pst_mut(),
        OpenStore::RawPst {
            pst,
            is_sample,
            allow_editing,
            ..
        } if (*is_sample || *allow_editing) && pst.is_writable() => pst,
        _ => {
            return Ok(ActionResult {
                ok: false,
                simulated: true,
                message: "Read-only safety mode: cannot delete folders in a read-only PST.".into(),
            });
        }
    };
    if pst.folder_is_protected(folder_nid).unwrap_or(false) {
        return Err("Refused: standard system folders cannot be deleted.".into());
    }
    let res = pst.folder_delete(folder_nid).map_err(|e| e.to_string())?;
    let _ = app.emit("store-updated", 0u32);
    Ok(ActionResult {
        ok: true,
        simulated: false,
        message: if res.permanent {
            "Permanently deleted folder.".into()
        } else {
            "Moved folder to Deleted Items.".into()
        },
    })
}

#[tauri::command]
async fn empty_deleted_items(
    store_id: Option<String>,
    folder_nid: u32,
    confirmed: bool,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<ActionResult, String> {
    if !confirmed {
        return Err("Refused: Empty Deleted Items requires explicit user confirmation.".into());
    }
    let sid = {
        let reg = lock_recover(&state.stores);
        reg.resolve_id(store_id.as_deref())?
    };

    // Account mirror path: empty on server (Graph permanentDelete) + local purge
    if let Some(acct_id) = sid.strip_prefix("acct:") {
        let account = lock_recover(&state.settings)
            .accounts
            .iter()
            .find(|a| a.id == acct_id)
            .cloned()
            .ok_or_else(|| format!("Account '{acct_id}' not found"))?;
        let provider_cfg = lock_recover(&state.oauth_config).provider_config(account.provider)?;
        let token_mgr = Arc::clone(&state.token_mgr);
        let mirrors_dir = state.config_files.mirrors_dir.clone();

        let sid = ensure_account_mounted(&state.stores, &mirrors_dir, &account)?;
        let host = RegistryMirrorHost {
            stores: &state.stores,
            store_id: sid,
        };

        let count = sync_engine::empty_deleted_items_remote(
            &account,
            &host,
            folder_nid,
            &token_mgr,
            &provider_cfg,
        )
        .await?;
        let _ = app.emit("store-updated", folder_nid);
        return Ok(ActionResult {
            ok: true,
            simulated: false,
            message: format!("Permanently emptied {count} item(s) from Deleted Items."),
        });
    }

    // Writable Sample PST path
    let mut reg = lock_recover(&state.stores);
    let store = reg.get_mut(Some(&sid))?;
    let Some(pst) = store.pst_mut() else {
        return Ok(ActionResult {
            ok: false,
            simulated: true,
            message: "Read-only safety mode: cannot empty Deleted Items in a read-only PST.".into(),
        });
    };
    let rows = pst.messages(folder_nid).map_err(|e| e.to_string())?;
    let nids: Vec<u32> = rows.iter().map(|r| r.nid).collect();
    if !nids.is_empty() {
        pst.purge_messages(&nids).map_err(|e| e.to_string())?;
    }
    let _ = app.emit("store-updated", folder_nid);
    Ok(ActionResult {
        ok: true,
        simulated: false,
        message: format!("Permanently emptied {} item(s) from Deleted Items.", nids.len()),
    })
}

#[tauri::command]
async fn load_more_folder_messages(
    store_id: Option<String>,
    folder_nid: u32,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<ActionResult, String> {
    let sid = {
        let reg = lock_recover(&state.stores);
        reg.resolve_id(store_id.as_deref())?
    };
    let Some(acct_id) = sid.strip_prefix("acct:") else {
        return Ok(ActionResult {
            ok: false,
            simulated: false,
            message: "Local PST files already display all stored messages.".into(),
        });
    };
    let account = lock_recover(&state.settings)
        .accounts
        .iter()
        .find(|a| a.id == acct_id)
        .cloned()
        .ok_or_else(|| format!("Account '{acct_id}' not found"))?;
    let provider_cfg = lock_recover(&state.oauth_config).provider_config(account.provider)?;
    let token_mgr = Arc::clone(&state.token_mgr);
    let mirrors_dir = state.config_files.mirrors_dir.clone();

    let sid = ensure_account_mounted(&state.stores, &mirrors_dir, &account)?;
    let host = RegistryMirrorHost {
        stores: &state.stores,
        store_id: sid,
    };

    let imported = sync_engine::load_more_folder_messages_remote(
        &account,
        &host,
        folder_nid,
        &token_mgr,
        &provider_cfg,
    )
    .await?;
    let _ = app.emit("store-updated", folder_nid);
    Ok(ActionResult {
        ok: true,
        simulated: false,
        message: if imported == 0 {
            "No older messages found on the server for this folder.".into()
        } else {
            format!("Loaded {imported} older message(s) from the server.")
        },
    })
}

// MUST be `async fn`: on Windows WebView2, creating a window from a synchronous command deadlocks STA.
#[tauri::command]
async fn open_message_window(
    store_id: Option<String>,
    msg_nid: u32,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let sid = {
        let reg = lock_recover(&state.stores);
        reg.resolve_id(store_id.as_deref())?
    };
    let subject = {
        let reg = lock_recover(&state.stores);
        reg.get(Some(&sid))
            .ok()
            .and_then(|s| s.pst().open_message(msg_nid).ok())
            .map(|m| m.subject())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "Message".to_string())
    };
    let id = state.next_reader_id.fetch_add(1, Ordering::Relaxed);
    let label = format!("reader-{id}");
    let enc_sid: String = url::form_urlencoded::byte_serialize(sid.as_bytes()).collect();
    let url = format!("reader.html?store={enc_sid}&nid={msg_nid}");

    WebviewWindowBuilder::new(&app, &label, WebviewUrl::App(url.into()))
        .title(format!("{subject} — OpenOutlook"))
        .inner_size(940.0, 740.0)
        .min_inner_size(580.0, 440.0)
        .resizable(true)
        .build()
        .map_err(|e| format!("Failed opening message window: {e}"))?;
    Ok(label)
}

/// Spawns the background Tokio outbox-push (every 4s, silent & non-blocking) and periodic mailbox
/// sync (every 3 minutes) unless `OPENOUTLOOK_NO_MIRROR=1` is set.
fn spawn_background_sync_scheduler(app: AppHandle) {
    if std::env::var("OPENOUTLOOK_NO_MIRROR").as_deref() == Ok("1") {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let mut ticks: u64 = 0;
        let mut ticks_since_full_sync: u64 = 0;
        loop {
            tokio::time::sleep(Duration::from_secs(4)).await;
            ticks = ticks.saturating_add(1);
            ticks_since_full_sync = ticks_since_full_sync.saturating_add(1);

            let Some(state) = app.try_state::<AppState>() else {
                continue;
            };
            let sync_lock = Arc::clone(&state.sync_lock);
            let Ok(_sync_guard) = sync_lock.try_lock() else {
                continue;
            };

            let (accounts, auto_sync_enabled, auto_sync_mins) = {
                let s = lock_recover(&state.settings);
                (
                    s.accounts.clone(),
                    s.options.new_mail_check_enabled,
                    s.options.new_mail_check_minutes.clamp(1, 60) as u64,
                )
            };
            // Local deletes/moves/read/flag push silently every 4s WITHOUT running a full sync!
            // Periodic mailbox sync follows File -> Options -> Advanced -> Send and receive (15 ticks = 1 min).
            let period_ticks = auto_sync_mins.saturating_mul(15).max(15);
            let full_sync_due = auto_sync_enabled && ticks_since_full_sync >= period_ticks;
            // Lightweight Inbox-only check every 32 seconds (8 * 4s) between full syncs so new mail arrives promptly!
            let fast_inbox_due =
                auto_sync_enabled && !full_sync_due && ticks > 0 && ticks.is_multiple_of(8);
            if full_sync_due {
                ticks_since_full_sync = 0;
            }

            for account in accounts {
                let sid = account_store_id(&account.id);
                let Ok(provider_cfg) =
                    lock_recover(&state.oauth_config).provider_config(account.provider)
                else {
                    continue;
                };
                let token_mgr = Arc::clone(&state.token_mgr);

                if !full_sync_due {
                    // Fast, silent outbox-only push: snapshot pending ops in <1ms WITHOUT
                    // unmounting the mirror during HTTP I/O, and do NOT emit store-updated
                    // (the local mirror already reflected the user's action optimistically).
                    let pending = {
                        let reg = lock_recover(&state.stores);
                        reg.mounted
                            .get(&sid)
                            .and_then(|e| match &e.store {
                                OpenStore::AccountMirror { mirror, .. } => {
                                    mirror.pending_ops(60).ok()
                                }
                                _ => None,
                            })
                            .unwrap_or_default()
                    };
                    if !pending.is_empty() {
                        if let Ok(outcomes) = sync_engine::push_pending_ops_detached(
                            &account,
                            &pending,
                            &token_mgr,
                            &provider_cfg,
                        )
                        .await
                        {
                            let mut reg = lock_recover(&state.stores);
                            if let Some(entry) = reg.mounted.get_mut(&sid) {
                                if let OpenStore::AccountMirror { mirror, .. } = &mut entry.store {
                                    for (op_id, old_remote_id, r) in outcomes {
                                        match r {
                                            Ok(new_remote_id) => {
                                                if let (Some(old_id), Some(new_id)) =
                                                    (old_remote_id.as_deref(), new_remote_id.as_deref())
                                                {
                                                    if old_id != new_id {
                                                        let _ = mirror
                                                            .sync_db()
                                                            .update_message_remote_id(old_id, new_id);
                                                    }
                                                }
                                                let _ = mirror.mark_op_done(op_id);
                                            }
                                            Err(err) => {
                                                let _ = mirror.mark_op_failed(op_id, &err);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    // Lightweight 32-second Inbox check (silent unless new messages arrive;
                    // keeps the mirror mounted and interactive throughout network I/O!)
                    if fast_inbox_due && lock_recover(&state.stores).mounted.contains_key(&sid) {
                        let host = RegistryMirrorHost {
                            stores: &state.stores,
                            store_id: sid.clone(),
                        };
                        let refresh_out = sync_engine::refresh_inbox_remote(
                            &account,
                            &host,
                            &token_mgr,
                            &provider_cfg,
                        )
                        .await
                        .unwrap_or_default();
                        if !refresh_out.new_unread_nids.is_empty() {
                            record_new_inbox_mail(
                                &app,
                                &state,
                                &sid,
                                &refresh_out.new_unread_nids,
                            );
                        }
                        if refresh_out.imported > 0 {
                            let _ = app.emit("store-updated", 0u32);
                        }
                    }
                    continue;
                }

                // Periodic full sync (keeps the mirror mounted & visible throughout network I/O!)
                if !lock_recover(&state.stores).mounted.contains_key(&sid) {
                    continue;
                }
                let host = RegistryMirrorHost {
                    stores: &state.stores,
                    store_id: sid.clone(),
                };

                let mut changed = false;
                let mut new_unread_inbox_nids: Vec<u32> = Vec::new();
                let _ = app.emit(
                    "sync-status",
                    format!("⟳ Syncing {}…", account.email),
                );
                let res = match account.provider {
                    AccountProvider::Microsoft => {
                        sync_engine::sync_microsoft_account(
                            &account,
                            &host,
                            &token_mgr,
                            &provider_cfg,
                        )
                        .await
                    }
                    AccountProvider::Google => {
                        sync_engine::sync_google_account(
                            &account,
                            &host,
                            &token_mgr,
                            &provider_cfg,
                        )
                        .await
                    }
                    AccountProvider::LocalPst => Err("local".into()),
                };
                if let Ok(output) = res {
                    if output.summary.imported > 0 || output.summary.updated > 0 {
                        changed = true;
                    }
                    new_unread_inbox_nids = output.new_unread_inbox_nids;
                    if !output.calendar_events.is_empty() {
                        let mut cal = lock_recover(&state.calendar_events);
                        cal.retain(|e| e.account_id != account.id);
                        cal.extend(output.calendar_events);
                        cal.sort_by(|a, b| a.start_iso.cmp(&b.start_iso));
                    }
                    if !output.contacts.is_empty() {
                        let mut people = lock_recover(&state.contacts);
                        people.retain(|c| c.account_id != account.id);
                        people.extend(output.contacts);
                        people.sort_by_key(|a| a.display_name.to_ascii_lowercase());
                    }
                }

                record_new_inbox_mail(&app, &state, &sid, &new_unread_inbox_nids);

                if changed {
                    let _ = app.emit("store-updated", 0u32);
                }
            }

            if full_sync_due {
                let _ = app.emit("sync-status", "✓ Up to date");
            }

            // Periodic Calendar Reminders poller (first check at ~12s, then every reminder_check_minutes)
            {
                let (show_rem, rem_interval_ticks) = {
                    let opts = &lock_recover(&state.settings).options;
                    (
                        opts.show_reminders,
                        u64::from(opts.reminder_check_minutes.max(1)) * 15,
                    )
                };
                if show_rem && (ticks == 3 || (ticks > 3 && ticks.is_multiple_of(rem_interval_ticks))) {
                    let _ = poll_reminders_inner(&app, &state, true).await;
                }
            }

            // 5-minute background Safe/Blocked Senders enforcement (75 * 4s = 300s)
            if ticks > 0 && ticks.is_multiple_of(75) {
                let cleaner_cfg = lock_recover(&state.junk_cleaner).clone();
                if cleaner_cfg.enabled && cleaner_cfg.auto_enforce_lists_enabled {
                    let lists = lock_recover(&state.junk_lists).clone();
                    let contacts = state.contact_email_set();
                    let mut total_moved = 0usize;
                    let mut reg = lock_recover(&state.stores);
                    let store_ids: Vec<String> = reg.order.clone();
                    for sid in store_ids {
                        let Some(acct_id) = sid.strip_prefix("acct:") else {
                            continue;
                        };
                        if !cleaner_cfg.is_account_enabled(acct_id) {
                            continue;
                        }
                        let Some(entry) = reg.mounted.get_mut(&sid) else {
                            continue;
                        };
                        let name = entry.display_name.clone();
                        let inbox_nid = find_folder_by_names(entry.store.pst(), &["Inbox"]);
                        let junk_nid =
                            find_folder_by_names(entry.store.pst(), &["Junk Email", "Spam"]);

                        // 1) Rescue Safe Senders / Safe Recipients / Contacts out of Junk Email -> Inbox
                        if let Some(jnid) = junk_nid {
                            if let Ok(rows) = entry.store.pst().messages(jnid) {
                                let mut rescue = Vec::new();
                                for r in rows.iter().take(200) {
                                    if let Ok(m) = entry.store.pst().open_message(r.nid) {
                                        let em = m.sender_email().trim().to_ascii_lowercase();
                                        let to = m.to();
                                        let is_trusted = lists.is_safe(&em)
                                            || lists.is_safe_recipient(&to)
                                            || (lists.trust_contacts && contacts.contains(&em));
                                        if is_trusted {
                                            rescue.push(r.nid);
                                        }
                                    }
                                }
                                if !rescue.is_empty() {
                                    if let Ok((n, _)) = move_nids_to_named_folder(
                                        &mut entry.store,
                                        &rescue,
                                        &["Inbox"],
                                    ) {
                                        total_moved += n;
                                        append_cleaner_log(
                                            &state.config_files.junk_cleaner_log,
                                            &format!("Junk Lists Enforcement ({name}): rescued {n} safe message(s) from Junk to Inbox."),
                                        );
                                    }
                                }
                            }
                        }

                        // 2) Move Blocked Senders / Blocked TLDs out of Inbox -> Junk Email
                        if let Some(inid) = inbox_nid {
                            if let Ok(rows) = entry.store.pst().messages(inid) {
                                let mut block_nids = Vec::new();
                                for r in rows.iter().take(200) {
                                    if let Ok(m) = entry.store.pst().open_message(r.nid) {
                                        let em = m.sender_email().trim().to_ascii_lowercase();
                                        let to = m.to();
                                        let is_trusted = lists.is_safe(&em)
                                            || lists.is_safe_recipient(&to)
                                            || (lists.trust_contacts && contacts.contains(&em));
                                        if !is_trusted
                                            && (lists.is_blocked(&em) || lists.is_blocked_tld(&em))
                                        {
                                            block_nids.push(r.nid);
                                        }
                                    }
                                }
                                if !block_nids.is_empty() {
                                    if let Ok((n, dest)) = move_nids_to_named_folder(
                                        &mut entry.store,
                                        &block_nids,
                                        &["Junk Email", "Spam"],
                                    ) {
                                        total_moved += n;
                                        append_cleaner_log(
                                            &state.config_files.junk_cleaner_log,
                                            &format!("Junk Lists Enforcement ({name}): moved {n} blocked message(s) from Inbox to {dest}."),
                                        );
                                    }
                                }
                            }
                        }
                    }
                    drop(reg);
                    if total_moved > 0 {
                        reconcile_tray_indicator(&app, &state);
                        let _ = app.emit("store-updated", 0u32);
                    }
                }
            }

            // Periodic silent Auto-Clean Junk Email -> Deleted Items (when opted in)
            {
                let cleaner_cfg = lock_recover(&state.junk_cleaner).clone();
                let interval_ticks = u64::from(cleaner_cfg.auto_clean_interval_mins.max(1)) * 15;
                if cleaner_cfg.enabled
                    && cleaner_cfg.auto_clean_junk_enabled
                    && ticks > 0
                    && ticks.is_multiple_of(interval_ticks)
                {
                    let engine = state.junk_engine();
                    let contacts = state.contact_email_set();
                    let exceptions = lock_recover(&state.spam_check_state).clone();
                    let mut total_cleaned = 0usize;
                    let mut reg = lock_recover(&state.stores);
                    let store_ids: Vec<String> = reg.order.clone();
                    for sid in store_ids {
                        let Some(acct_id) = sid.strip_prefix("acct:") else {
                            continue;
                        };
                        if !cleaner_cfg.is_account_enabled(acct_id) {
                            continue;
                        }
                        let Some(entry) = reg.mounted.get_mut(&sid) else {
                            continue;
                        };
                        let name = entry.display_name.clone();
                        let own_email_owned = store_own_email(entry).map(str::to_string);
                        let Some(jnid) =
                            find_folder_by_names(entry.store.pst(), &["Junk Email", "Spam"])
                        else {
                            continue;
                        };
                        let Ok(rows) = entry.store.pst().messages(jnid) else {
                            continue;
                        };
                        let mut to_move = Vec::new();
                        for r in rows {
                            if to_move.len() >= cleaner_cfg.auto_clean_max_moves {
                                break;
                            }
                            let Ok(m) = entry.store.pst().open_message(r.nid) else {
                                continue;
                            };
                            let imid = m.str_prop(0x1035).unwrap_or_default();
                            if exceptions.is_keep_in_junk(&spam_exception_key(&sid, r.nid, &imid)) {
                                continue;
                            }
                            let verdict = evaluate_pst_message(
                                &engine,
                                &m,
                                r.flag_status,
                                own_email_owned.as_deref(),
                                &cleaner_cfg.junk_rules,
                                true,
                                &cleaner_cfg.custom_brands,
                                &contacts,
                            );
                            drop(m);
                            if verdict.action == JunkAction::MarkJunk {
                                to_move.push(r.nid);
                            }
                        }
                        if !to_move.is_empty() {
                            if let Ok((n, dest)) = move_nids_to_named_folder(
                                &mut entry.store,
                                &to_move,
                                &["Deleted Items", "Trash"],
                            ) {
                                total_cleaned += n;
                                append_cleaner_log(
                                    &state.config_files.junk_cleaner_log,
                                    &format!("Auto-Clean Junk ({name}): moved {n} message(s) to {dest}."),
                                );
                            }
                        }
                    }
                    drop(reg);
                    if total_cleaned > 0 {
                        let _ = app.emit("store-updated", 0u32);
                    }
                }
            }
        }
    });
}

#[tauri::command]
fn get_gpu_info(state: State<'_, AppState>) -> gpu_select::GpuInventory {
    gpu_select::get_gpu_inventory(&state.config_files.settings)
}

#[tauri::command]
fn exit_app(state: State<'_, AppState>, app: AppHandle) {
    lock_recover(&state.tray_indicator).clear_dock_badge(&app);
    app.exit(0);
}

#[tauri::command]
async fn probe_secret_store() -> secret_probe::SecretProbeResult {
    secret_probe::run_secret_store_probe().await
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

fn main() {
    // Load saved GPU preference before GTK/WebKit or worker threads start so WebKitGTK
    // binds to the chosen GPU (or default display GPU) and avoids headless LLM GPUs.
    let early_cfg = RustConfigFiles::resolve();
    let early_opts = AppSettings::load_or_default(&early_cfg.settings)
        .unwrap_or_default()
        .options;
    gpu_select::configure_webkit_render_device(
        &early_opts.webkit_gpu_preference,
        early_opts.webkit_disable_dmabuf_on_nvidia_wayland,
    );

    let app_state = AppState::new();
    let cache_for_protocol = Arc::clone(&app_state.image_cache);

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
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.show();
                let _ = win.unminimize();
                let _ = win.set_focus();
            }
            if let Some(st) = app.try_state::<AppState>() {
                lock_recover(&st.tray_indicator).start_dock_badge_publisher();
            }
            if let Err(err) = tray::setup_tray(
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
                eprintln!("[openoutlook] tray icon unavailable: {err}");
            }
            spawn_background_sync_scheduler(app.handle().clone());
            Ok(())
        })
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .register_uri_scheme_protocol("oo-img", move |_ctx, request| {
            let path = request.uri().path().trim_start_matches('/');
            let parts: Vec<&str> = path.split('/').collect();
            if parts.len() != 3 || parts[0] != "msg" {
                return build_error_response(404, "Not found");
            }
            let token = parts[1];
            if token.len() != 32 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
                return build_error_response(400, "Invalid token");
            }
            let Ok(idx) = parts[2].parse::<usize>() else {
                return build_error_response(400, "Invalid index");
            };

            let mut guard = lock_recover(&cache_for_protocol);
            match guard.get_and_touch(token, idx) {
                Some((mime_type, bytes)) => tauri::http::Response::builder()
                    .status(200)
                    .header("Content-Type", mime_type)
                    .header("X-Content-Type-Options", "nosniff")
                    .header("Cache-Control", "no-store")
                    .body(bytes)
                    .unwrap_or_else(|_| build_error_response(500, "Response build error")),
                None => build_error_response(404, "Image expired or not found"),
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_env_info,
            arrange_message_list,
            get_settings,
            save_outlook_options,
            import_original_openoutlook_options,
            list_accounts,
            get_oauth_config_status,
            save_oauth_config,
            start_oauth_signin,
            mount_all_stores,
            list_mounted_stores,
            list_data_files,
            set_default_account,
            set_account_sync_window,
            reorder_accounts,
            create_new_pst,
            open_pst_by_path,
            set_pst_editable_mode,
            open_file_location,
            repair_pst_store,
            set_active_store,
            reorder_stores,
            detach_store,
            open_account_mirror,
            remove_account,
            sync_account,
            get_calendar_events,
            get_contacts,
            list_calendars,
            fetch_calendar_events,
            save_calendar_event,
            delete_calendar_event,
            get_reminders,
            poll_reminders_now,
            open_reminders_window,
            focus_calendar_date,
            dismiss_reminders,
            snooze_reminders,
            list_contact_folders,
            fetch_contacts,
            save_contact,
            delete_contact,
            get_contact_photo,
            get_junk_summary,
            get_junk_options,
            save_junk_options,
            save_junk_cleaner_config,
            save_junk_keywords,
            import_junk_list_txt,
            export_junk_list_txt,
            import_legacy_cleaner_config,
            import_original_openoutlook_junk,
            open_junk_keywords_file,
            get_junk_cleaner_log,
            run_inbox_spam_check,
            record_spam_check_exception,
            preview_clean_junk,
            execute_clean_junk,
            junk_action_message,
            import_ost_junk_lists,
            trust_sender,
            trust_domain,
            remove_trusted_sender,
            remove_trusted_domain,
            mark_sender_safe,
            mark_sender_blocked,
            open_external_url,
            create_sample_pst,
            open_pst_readonly,
            get_folders,
            get_messages,
            search_messages,
            check_pst_health,
            scan_folder_junk,
            read_message,
            set_message_state,
            delete_message,
            delete_messages,
            move_message,
            move_messages,
            transfer_messages,
            get_folder_orders,
            reorder_child_folders,
            create_folder,
            rename_folder,
            delete_folder,
            empty_deleted_items,
            load_more_folder_messages,
            save_attachment,
            open_attachment,
            export_message_eml,
            get_message_properties,
            get_folder_properties,
            open_message_window,
            open_compose_window,
            get_recipient_directory,
            check_recipient_names,
            remove_recent_recipient,
            inspect_attach_file,
            load_draft_for_compose,
            load_reply_forward_data,
            save_compose_draft,
            send_compose_message,
            close_compose_window,
            get_gpu_info,
            exit_app,
            probe_secret_store,
        ])
        .build(tauri::generate_context!())
        .expect("error while building OpenOutlookRust")
        .run(|app_handle, event| {
            if let tauri::RunEvent::Exit = event {
                if let Some(state) = app_handle.try_state::<AppState>() {
                    lock_recover(&state.tray_indicator).clear_dock_badge(app_handle);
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
}
