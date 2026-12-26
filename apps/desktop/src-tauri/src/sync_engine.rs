use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine;
use oo_auth::{
    LoopbackServer, OAuthAppConfigFile, OAuthClient, OAuthProviderConfig, PkcePair, TokenManager,
    random_oauth_state,
};
use oo_domain::{AccountConfig, AccountProvider, CalendarEvent, ContactItem, FlagStatus, ensure_private_dir};
use oo_gmail::{GmailClient, MimeAttachment, OutgoingMimeMessage};
use oo_graph::{
    GraphClient, GraphOutgoingAttachment, GraphOutgoingMail, PermanentDeleteGuard,
};
use oo_mirror::{
    AccountMirror, MAX_MIRROR_ATTACHMENT_BYTES, PendingOp, PendingOpPayload,
    RemoteMirrorAttachment,
};
use oo_ipc::{OAuthConfigStatus, SyncSummary};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StoredOAuthConfig {
    #[serde(default)]
    pub microsoft_client_id: Option<String>,
    #[serde(default)]
    pub microsoft_tenant: Option<String>,
    #[serde(default)]
    pub google_client_id: Option<String>,
    #[serde(default)]
    pub google_client_secret: Option<String>,
}

impl StoredOAuthConfig {
    /// Loads OAuth client credentials with precedence (highest wins):
    /// 1. `<config_dir>/openoutlook-rust-oauth.json` (user override)
    /// 2. `<config_dir>/openoutlook-oauth.json` (legacy Avalonia config, read-only)
    /// 3. `<exe_dir>/openoutlook-oauth.json` (portable side-by-side JSON next to the executable)
    /// 4. Compile-time embedded `openoutlook-oauth.json` from the repo root (gitignored)
    pub fn load_with_embedded(
        rust_oauth_path: &Path,
        legacy_oauth_path: &Path,
        embedded_json: &str,
    ) -> Self {
        let mut out = OAuthAppConfigFile::from_json_str(embedded_json)
            .map(Self::from_app_cfg)
            .unwrap_or_default();
        if let Ok(exe_path) = std::env::current_exe() {
            if let Some(exe_dir) = exe_path.parent() {
                let portable_oauth = exe_dir.join("openoutlook-oauth.json");
                if let Ok(cfg) = OAuthAppConfigFile::load(&portable_oauth) {
                    out.overlay(Self::from_app_cfg(cfg));
                }
            }
        }
        if let Ok(cfg) = OAuthAppConfigFile::load(legacy_oauth_path) {
            out.overlay(Self::from_app_cfg(cfg));
        }
        if let Ok(cfg) = OAuthAppConfigFile::load(rust_oauth_path) {
            out.overlay(Self::from_app_cfg(cfg));
        }
        out
    }

    fn overlay(&mut self, other: Self) {
        if other.microsoft_client_id.as_deref().is_some_and(|s| !s.trim().is_empty()) {
            self.microsoft_client_id = other.microsoft_client_id;
        }
        if other.microsoft_tenant.as_deref().is_some_and(|s| !s.trim().is_empty()) {
            self.microsoft_tenant = other.microsoft_tenant;
        }
        if other.google_client_id.as_deref().is_some_and(|s| !s.trim().is_empty()) {
            self.google_client_id = other.google_client_id;
        }
        if other.google_client_secret.as_deref().is_some_and(|s| !s.trim().is_empty()) {
            self.google_client_secret = other.google_client_secret;
        }
    }

    fn from_app_cfg(cfg: OAuthAppConfigFile) -> Self {
        Self {
            microsoft_client_id: cfg.microsoft_client_id,
            microsoft_tenant: cfg.microsoft_tenant,
            google_client_id: cfg.google_client_id,
            google_client_secret: cfg.google_client_secret,
        }
    }

    pub fn save_atomic(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            ensure_private_dir(parent).map_err(|e| e.to_string())?;
        }
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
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
            return Err(format!("Failed saving OAuth config: {e}"));
        }
        Ok(())
    }

    pub fn to_status(&self, path: &Path) -> OAuthConfigStatus {
        OAuthConfigStatus {
            microsoft_client_id: self.microsoft_client_id.clone().unwrap_or_default(),
            microsoft_tenant: self
                .microsoft_tenant
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "consumers".to_string()),
            google_client_id: self.google_client_id.clone().unwrap_or_default(),
            google_has_secret: self
                .google_client_secret
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty()),
            config_path: path.display().to_string(),
        }
    }

    pub fn provider_config(&self, provider: AccountProvider) -> Result<OAuthProviderConfig, String> {
        match provider {
            AccountProvider::Microsoft => {
                let cid = self
                    .microsoft_client_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        "Microsoft OAuth Client ID is not configured yet. Enter it in the Accounts panel first.".to_string()
                    })?;
                Ok(OAuthProviderConfig::microsoft_default(
                    cid,
                    self.microsoft_tenant.as_deref().filter(|s| !s.trim().is_empty()),
                ))
            }
            AccountProvider::Google => {
                let cid = self
                    .google_client_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        "Google OAuth Client ID is not configured yet. Enter it in the Accounts panel first.".to_string()
                    })?;
                Ok(OAuthProviderConfig::google_default(
                    cid,
                    self.google_client_secret.clone(),
                ))
            }
            AccountProvider::LocalPst => Err("Local PST accounts do not use OAuth".into()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct SyncOutput {
    pub summary: SyncSummary,
    pub calendar_events: Vec<CalendarEvent>,
    pub contacts: Vec<ContactItem>,
    /// PST NIDs of brand-new unread Inbox messages imported during an incremental sync.
    pub new_unread_inbox_nids: Vec<u32>,
}

#[derive(Debug, Clone, Default)]
pub struct InboxRefreshOutput {
    pub imported: usize,
    pub updated: usize,
    pub removed: usize,
    /// PST NIDs of brand-new unread Inbox messages imported during this refresh.
    pub new_unread_nids: Vec<u32>,
}

impl InboxRefreshOutput {
    pub fn any_changes(&self) -> bool {
        self.imported > 0 || self.updated > 0 || self.removed > 0
    }
}

/// Provides short-lived, synchronous mutable access to a mounted [`AccountMirror`]
/// without ever unmounting it or holding the store mutex across async network I/O.
pub trait MirrorHost: Sync {
    fn with_mirror<T>(&self, f: impl FnOnce(&mut AccountMirror) -> T) -> Result<T, String>;
}

fn mirror_has_initial_sync(mirror: &AccountMirror) -> bool {
    mirror
        .sync_db()
        .get_meta("initial_sync_done")
        .ok()
        .flatten()
        .is_some()
        || mirror.sync_db().message_count().unwrap_or(0) > 0
}

/// Runs an interactive desktop OAuth 2.0 PKCE + localhost loopback sign-in flow and stores
/// the resulting token set exclusively in the OS credential store via `token_mgr`.
pub async fn run_oauth_signin<F>(
    provider: AccountProvider,
    email_hint: Option<&str>,
    provider_cfg: &OAuthProviderConfig,
    token_mgr: &TokenManager,
    mirrors_dir: &Path,
    open_browser: F,
) -> Result<AccountConfig, String>
where
    F: FnOnce(&str) -> Result<(), String>,
{
    let server = match provider {
        AccountProvider::Microsoft => LoopbackServer::bind_localhost("/callback")
            .await
            .map_err(|e| format!("Failed binding OAuth localhost server: {e}"))?,
        AccountProvider::Google => LoopbackServer::bind("/callback")
            .await
            .map_err(|e| format!("Failed binding OAuth loopback server: {e}"))?,
        AccountProvider::LocalPst => return Err("Local PST accounts do not use OAuth".into()),
    };
    let redirect_uri = server.redirect_uri();
    let pkce = PkcePair::generate().map_err(|e| e.to_string())?;
    let state = random_oauth_state().map_err(|e| e.to_string())?;

    let auth_url = provider_cfg
        .build_authorize_url(&redirect_uri, &pkce, &state, email_hint)
        .map_err(|e| e.to_string())?;

    open_browser(&auth_url)?;

    let code = server
        .wait_for_code(&state, Duration::from_secs(180))
        .await
        .map_err(|e| e.to_string())?;

    let oauth_client = OAuthClient::new().map_err(|e| e.to_string())?;
    let tokens = oauth_client
        .exchange_code(provider_cfg, &code, &redirect_uri, &pkce.verifier)
        .await
        .map_err(|e| e.to_string())?;

    let (email, display_name) = fetch_account_identity(
        provider,
        &tokens.access_token,
        email_hint.unwrap_or("").trim(),
    )
    .await;

    let clean_email = if email.is_empty() {
        format!(
            "{}-account@local",
            match provider {
                AccountProvider::Microsoft => "microsoft",
                AccountProvider::Google => "google",
                AccountProvider::LocalPst => "local",
            }
        )
    } else {
        email
    };

    let account_id = format!(
        "{}:{}",
        match provider {
            AccountProvider::Microsoft => "ms",
            AccountProvider::Google => "google",
            AccountProvider::LocalPst => "pst",
        },
        clean_email.to_ascii_lowercase()
    );

    token_mgr
        .store_tokens(&account_id, &tokens)
        .await
        .map_err(|e| format!("Failed storing OAuth tokens in OS keyring: {e}"))?;

    let stem = oo_mirror::sanitize_mirror_stem(&clean_email).map_err(|e| e.to_string())?;
    let pst_path = mirrors_dir.join(format!("{stem}.pst"));

    Ok(AccountConfig {
        id: account_id,
        display_name: if display_name.is_empty() {
            clean_email.clone()
        } else {
            display_name
        },
        email: clean_email,
        provider,
        pst_path: Some(pst_path),
        read_only: false,
        enabled: true,
        sync_months: oo_mirror::DEFAULT_SYNC_WINDOW_MONTHS,
        auto_check_minutes: 5,
    })
}

async fn fetch_account_identity(
    provider: AccountProvider,
    access_token: &str,
    fallback_email: &str,
) -> (String, String) {
    let Ok(http) = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
    else {
        return (fallback_email.to_string(), fallback_email.to_string());
    };

    match provider {
        AccountProvider::Microsoft => {
            if let Ok(resp) = http
                .get("https://graph.microsoft.com/v1.0/me?$select=displayName,mail,userPrincipalName")
                .bearer_auth(access_token)
                .send()
                .await
            {
                if let Ok(v) = resp.json::<serde_json::Value>().await {
                    let email = v["mail"]
                        .as_str()
                        .filter(|s| !s.trim().is_empty())
                        .or_else(|| v["userPrincipalName"].as_str())
                        .unwrap_or(fallback_email)
                        .trim()
                        .to_string();
                    let name = v["displayName"]
                        .as_str()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(&email)
                        .trim()
                        .to_string();
                    return (email, name);
                }
            }
        }
        AccountProvider::Google => {
            if let Ok(resp) = http
                .get("https://gmail.googleapis.com/gmail/v1/users/me/profile")
                .bearer_auth(access_token)
                .send()
                .await
            {
                if let Ok(v) = resp.json::<serde_json::Value>().await {
                    let email = v["emailAddress"]
                        .as_str()
                        .unwrap_or(fallback_email)
                        .trim()
                        .to_string();
                    return (email.clone(), email);
                }
            }
        }
        AccountProvider::LocalPst => {}
    }

    (fallback_email.to_string(), fallback_email.to_string())
}

/// Performs a full push+pull sync pass for a Microsoft Graph account into its local `AccountMirror`
/// without ever unmounting the mirror during network I/O.
/// Stored per-folder Graph delta state: a round in progress (`next:` + nextLink) or finished (`delta:` + deltaLink).
const DELTA_NEXT: &str = "next:";
const DELTA_DONE: &str = "delta:";
/// Delta pages (50 messages each) per folder per sync; a larger first download continues on the next sync.
const MAX_DELTA_PAGES_PER_SYNC: usize = 20;

/// Downloads a full Graph message with every attachment for the local mirror. Attachments Graph doesn't return inline
/// (large files, attached messages) are downloaded raw, so the mirror keeps attachments of any size. `None` if the
/// message itself can't be read.
async fn graph_full_message(graph: &GraphClient, token: &str, id: &str) -> Option<oo_mirror::RemoteMirrorMessage> {
    let full = graph.get_message(token, id).await.ok()?;
    let mut m = full.to_mirror_message();
    if full.has_attachments.unwrap_or(false) {
        if let Ok(atts) = graph.list_attachments(token, id).await {
            for att in atts {
                if att.size > MAX_MIRROR_ATTACHMENT_BYTES {
                    continue;
                }
                let inline = att
                    .content_bytes
                    .as_deref()
                    .and_then(|b64| base64::engine::general_purpose::STANDARD.decode(b64.trim()).ok());
                let data = match inline {
                    Some(d) => d,
                    None => match graph.download_attachment(token, id, &att.id).await {
                        Ok(d) => d,
                        Err(_) => continue,
                    },
                };
                m.attachments.push(RemoteMirrorAttachment {
                    filename: att.name,
                    mime: att.content_type,
                    content_id: att.content_id,
                    data,
                    hidden: att.is_inline,
                });
            }
        }
    }
    Some(m)
}

pub async fn sync_microsoft_account(
    account: &AccountConfig,
    host: &impl MirrorHost,
    token_mgr: &TokenManager,
    provider_cfg: &OAuthProviderConfig,
) -> Result<SyncOutput, String> {
    let token = token_mgr
        .get_valid_access_token(&account.id, provider_cfg)
        .await
        .map_err(|e| format!("Token refresh failed: {e}"))?;
    let graph = GraphClient::new().map_err(|e| e.to_string())?;
    sync_microsoft_account_with_client(account, host, &token, &graph).await
}

pub(crate) async fn sync_microsoft_account_with_client(
    account: &AccountConfig,
    host: &impl MirrorHost,
    token: &str,
    graph: &GraphClient,
) -> Result<SyncOutput, String> {
    // 1. Push optimistic local outbox operations via $batch of 20
    let mut pushed_ops = 0usize;
    let ops = host.with_mirror(|m| m.pending_ops(60).map_err(|e| e.to_string()))??;
    if !ops.is_empty() {
        let old_ids: std::collections::HashMap<i64, String> = ops
            .iter()
            .filter_map(|op| op.message_remote_id.clone().map(|rid| (op.id, rid)))
            .collect();
        let results = graph
            .push_pending_ops(token, &ops, PermanentDeleteGuard::Confirmed)
            .await
            .map_err(|e| e.to_string())?;
        pushed_ops = host.with_mirror(|mirror| {
            let mut pushed = 0usize;
            for (op_id, res) in results {
                match res {
                    Ok(new_remote_id) => {
                        if let (Some(old_id), Some(new_id)) = (old_ids.get(&op_id), new_remote_id) {
                            if old_id != &new_id {
                                let _ = mirror.sync_db().update_message_remote_id(old_id, &new_id);
                            }
                        }
                        let _ = mirror.mark_op_done(op_id);
                        pushed += 1;
                    }
                    Err(err) => {
                        let _ = mirror.mark_op_failed(op_id, &err);
                    }
                }
            }
            pushed
        })?;
    }

    // 2. Sync mail folder list & newest-first message pages (Inbox first; resilient per folder)
    let mut folders = graph
        .list_folders(token)
        .await
        .map_err(|e| format!("Failed listing Graph mailFolders: {e}"))?;
    folders.sort_by_key(|f| {
        if f.display_name.eq_ignore_ascii_case("inbox") {
            0
        } else {
            1
        }
    });

    let had_initial_sync = host.with_mirror(|m| mirror_has_initial_sync(m))?;
    let mut imported = 0usize;
    let mut updated = 0usize;
    let mut removed = 0usize;
    let mut catching_up = 0usize;
    let mut new_unread_inbox_nids: Vec<u32> = Vec::new();
    let mut folder_errors: Vec<String> = Vec::new();

    // The mirror replicates every folder within the account's sync window (all mail when the window is 0): one Graph
    // delta round per folder, then only the changes. The stored link is saved after every page, so a large first
    // download continues on the next sync; the server is asked from one day before the window's edge.
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let cutoff = host.with_mirror(|m| oo_mirror::sync_window_cutoff_unix(now_secs, m.sync_months()))?;
    let since_iso = (cutoff > 0).then(|| unix_to_iso_utc(cutoff - 86_400));

    for folder in &folders {
        let role = folder.inferred_role();
        host.with_mirror(|mirror| {
            let _ = mirror.ensure_folder_mapping(
                &folder.id,
                &folder.display_name,
                folder.parent_folder_id.as_deref(),
                role,
            );
        })?;

        let stored = host.with_mirror(|m| {
            m.sync_db()
                .get_folder(&folder.id)
                .ok()
                .flatten()
                .and_then(|f| f.delta_token)
        })?;
        let (mut link, first_round) = match stored.as_deref() {
            Some(t) if t.starts_with(DELTA_DONE) => (Some(t[DELTA_DONE.len()..].to_string()), false),
            Some(t) if t.starts_with(DELTA_NEXT) => (Some(t[DELTA_NEXT.len()..].to_string()), true),
            _ => (None, true),
        };
        let mut pages = 0usize;
        let mut complete = false;
        let mut failed = false;

        while pages < MAX_DELTA_PAGES_PER_SYNC {
            let page = match graph
                .sync_folder_delta_page(token, &folder.id, link.as_deref(), since_iso.as_deref())
                .await
            {
                Ok(p) => p,
                Err(e) => {
                    // An expired or rejected link: start a new round on the next sync.
                    if link.is_some() {
                        host.with_mirror(|m| {
                            let _ = m.sync_db().set_folder_delta_token(&folder.id, None);
                        })?;
                    }
                    folder_errors.push(format!("{}: {e}", folder.display_name));
                    failed = true;
                    break;
                }
            };
            pages += 1;

            if !page.removed_ids.is_empty() {
                match host.with_mirror(|m| m.apply_server_removals(&page.removed_ids))? {
                    Ok(n) => removed += n,
                    Err(e) => folder_errors.push(format!("{}: {e}", folder.display_name)),
                }
            }

            // Check which stubs already exist in sync_db under a single brief lock
            let existing_flags: Vec<bool> = host.with_mirror(|mirror| {
                page.messages
                    .iter()
                    .map(|stub| {
                        mirror
                            .sync_db()
                            .get_message_by_remote_id(&stub.id)
                            .ok()
                            .flatten()
                            .is_some()
                            || stub
                                .internet_message_id
                                .as_deref()
                                .and_then(|imid| {
                                    mirror
                                        .sync_db()
                                        .find_movable_by_internet_message_id(imid, &folder.id)
                                        .ok()
                                        .flatten()
                                })
                                .is_some()
                    })
                    .collect()
            })?;

            let mut full_msgs = Vec::new();
            for (stub, is_existing) in page.messages.iter().zip(existing_flags) {
                // Only fetch full body/attachments if brand new; existing rows update metadata directly
                if is_existing {
                    full_msgs.push(stub.to_mirror_message());
                } else if let Some(m) = graph_full_message(graph, token, &stub.id).await {
                    full_msgs.push(m);
                } else {
                    full_msgs.push(stub.to_mirror_message());
                }
            }

            if !full_msgs.is_empty() {
                match host.with_mirror(|mirror| {
                    mirror.apply_remote_messages(&folder.id, &full_msgs, true)
                })? {
                    Ok(stats) => {
                        imported += stats.imported;
                        updated += stats.updated_existing + stats.moved_existing;
                        if had_initial_sync && folder.display_name.eq_ignore_ascii_case("inbox") {
                            new_unread_inbox_nids.extend(stats.imported_unread_nids);
                        }
                    }
                    Err(e) => {
                        // the link is not advanced, so this page is fetched again next time
                        folder_errors.push(format!("{}: {e}", folder.display_name));
                        failed = true;
                        break;
                    }
                }
            }

            let saved = match (&page.next_link, &page.delta_link) {
                (Some(next), _) => Some(format!("{DELTA_NEXT}{next}")),
                (None, Some(done)) => Some(format!("{DELTA_DONE}{done}")),
                (None, None) => None,
            };
            host.with_mirror(|m| {
                let _ = m.sync_db().set_folder_delta_token(&folder.id, saved.as_deref());
            })?;
            match (page.next_link, page.delta_link) {
                (Some(next), _) => link = Some(next),
                (None, _) => {
                    complete = true;
                    break;
                }
            }
        }

        if !complete && !failed {
            catching_up += 1;
        }
        // A finished first round has seen every message the folder holds: clear out local leftovers from before
        // (messages moved or deleted elsewhere while the mirror didn't track changes). Later rounds report removals.
        if complete && first_round {
            match graph.list_folder_message_ids(token, &folder.id, since_iso.as_deref()).await {
                Ok(ids) => {
                    let server: std::collections::HashSet<String> = ids.into_iter().collect();
                    match host.with_mirror(|m| m.reconcile_folder(&folder.id, &server, cutoff))? {
                        Ok(n) => removed += n,
                        Err(e) => folder_errors.push(format!("{}: {e}", folder.display_name)),
                    }
                }
                Err(e) => folder_errors.push(format!("{}: {e}", folder.display_name)),
            }
        }
    }
    let catch_note = if catching_up == 0 {
        String::new()
    } else {
        format!(" (first download continues in {catching_up} folder(s))")
    };

    let warn_note = if folder_errors.is_empty() {
        String::new()
    } else {
        format!(" ({} folder warning(s))", folder_errors.len())
    };

    // 3. Pull Calendar events (past 7 days -> next 60 days) & Contacts
    let start_iso = unix_to_iso_utc(now_secs - 7 * 86_400);
    let end_iso = unix_to_iso_utc(now_secs + 60 * 86_400);
    let calendar_events = graph
        .list_calendar_events(token, &account.id, &start_iso, &end_iso)
        .await
        .unwrap_or_default();
    let contacts = graph
        .list_contacts(token, &account.id)
        .await
        .unwrap_or_default();

    let summary = SyncSummary {
        account_id: account.id.clone(),
        email: account.email.clone(),
        folders_mapped: folders.len(),
        imported,
        updated,
        removed,
        pushed_ops,
        calendar_count: calendar_events.len(),
        contacts_count: contacts.len(),
        detail: format!(
            "Microsoft Graph synced {} folder(s): +{imported} new, {updated} updated, {removed} removed, {pushed_ops} pushed, {} event(s), {} contact(s){catch_note}{warn_note}.",
            folders.len(),
            calendar_events.len(),
            contacts.len(),
        ),
    };

    let _ = host.with_mirror(|mirror| {
        let _ = mirror.sync_db().set_meta("initial_sync_done", "1");
    });

    Ok(SyncOutput {
        summary,
        calendar_events,
        contacts,
        new_unread_inbox_nids,
    })
}

/// Full Gmail messages downloaded per sync; a larger first download (or a big backlog) continues on the next sync.
const GMAIL_FETCH_BUDGET: usize = 500;
/// Messages handled per mirror lock while applying label copies.
const GMAIL_APPLY_CHUNK: usize = 200;

/// Folders a Gmail message is mirrored in: one per mapped label it carries, like Outlook shows Gmail. A message in
/// Trash or Spam shows only there (Gmail hides it from its other labels).
fn gmail_copy_folders(label_ids: &[String], mapped: &std::collections::HashSet<String>) -> Vec<String> {
    for only in ["TRASH", "SPAM"] {
        if label_ids.iter().any(|l| l == only) {
            return if mapped.contains(only) { vec![only.to_string()] } else { Vec::new() };
        }
    }
    label_ids.iter().filter(|l| mapped.contains(l.as_str())).cloned().collect()
}

/// Downloads a full Gmail message with every attachment and inline picture for the local mirror.
/// Also returns the message's label IDs.
async fn gmail_full_message(
    gmail: &GmailClient,
    token: &str,
    id: &str,
) -> Option<(oo_mirror::RemoteMirrorMessage, Vec<String>)> {
    let full = gmail.get_message_full(token, id).await.ok()?;
    let mut m = full.to_mirror_message();
    for part in full.attachment_parts() {
        let data = match (part.data, part.attachment_id) {
            (Some(d), _) => d,
            (None, Some(aid)) => match gmail.get_attachment(token, id, &aid).await {
                Ok(d) => d,
                Err(_) => continue,
            },
            (None, None) => continue,
        };
        if data.len() > MAX_MIRROR_ATTACHMENT_BYTES {
            continue;
        }
        m.attachments.push(RemoteMirrorAttachment {
            filename: part.filename,
            mime: part.mime,
            content_id: part.content_id,
            data,
            hidden: part.inline,
        });
    }
    Some((m, full.label_ids))
}

/// Downloads the listed Gmail messages the mirror doesn't hold yet into a copy per label (quick refreshes and "load
/// older"); messages already here are left to the full sync.
async fn gmail_pull_new(
    gmail: &GmailClient,
    token: &str,
    host: &impl MirrorHost,
    ids: &[String],
    notify_new: bool,
) -> Result<GmailApplyStats, String> {
    let (missing, mapped) = host.with_mirror(|m| {
        let missing: Vec<String> = ids
            .iter()
            .filter(|id| m.sync_db().list_messages_with_base_id(id).map(|r| r.is_empty()).unwrap_or(false))
            .cloned()
            .collect();
        let mapped: std::collections::HashSet<String> =
            m.sync_db().list_folders().unwrap_or_default().into_iter().map(|f| f.remote_id).collect();
        (missing, mapped)
    })?;
    let mut st = GmailApplyStats::default();
    for id in missing {
        let Some((content, labels)) = gmail_full_message(gmail, token, &id).await else {
            continue;
        };
        let w = GmailWanted {
            folders: gmail_copy_folders(&labels, &mapped),
            is_read: content.is_read,
            flag: content.flag_status,
            id,
        };
        match host.with_mirror(|m| m.set_label_copies(&w.id, &w.folders, w.is_read, w.flag, Some(&content)))? {
            Ok(oo_mirror::CopiesOutcome::Done(s)) => {
                st.added += s.added_nids.len();
                if notify_new && !w.is_read {
                    st.new_unread_inbox_nids
                        .extend(s.added_nids.iter().filter(|(f, _)| f == "INBOX").map(|(_, n)| *n));
                }
            }
            Ok(oo_mirror::CopiesOutcome::NeedsContent) => {}
            Err(e) => st.errors.push(e.to_string()),
        }
    }
    Ok(st)
}

/// One message's wanted state in the mirror.
struct GmailWanted {
    id: String,
    folders: Vec<String>,
    is_read: bool,
    flag: FlagStatus,
}

#[derive(Default)]
struct GmailApplyStats {
    added: usize,
    removed: usize,
    updated: usize,
    new_unread_inbox_nids: Vec<u32>,
    errors: Vec<String>,
    /// Messages left for the next sync (download budget used up, or a download failed).
    deferred: usize,
}

/// Brings the label copies of `wanted` messages in line, downloading the ones the mirror doesn't hold yet (within
/// `budget`).
async fn gmail_apply_wanted(
    gmail: &GmailClient,
    token: &str,
    host: &impl MirrorHost,
    wanted: &[GmailWanted],
    notify_new: bool,
    budget: &mut usize,
    st: &mut GmailApplyStats,
) -> Result<(), String> {
    fn take(st: &mut GmailApplyStats, w: &GmailWanted, s: oo_mirror::CopyStats, notify_new: bool) {
        if s.added_nids.is_empty() && s.removed == 0 && s.state_changed > 0 {
            st.updated += 1;
        }
        st.added += s.added_nids.len();
        st.removed += s.removed;
        if notify_new && !w.is_read {
            st.new_unread_inbox_nids
                .extend(s.added_nids.iter().filter(|(f, _)| f == "INBOX").map(|(_, n)| *n));
        }
    }
    for chunk in wanted.chunks(GMAIL_APPLY_CHUNK) {
        let mut needs: Vec<&GmailWanted> = Vec::new();
        host.with_mirror(|m| {
            for w in chunk {
                match m.set_label_copies(&w.id, &w.folders, w.is_read, w.flag, None) {
                    Ok(oo_mirror::CopiesOutcome::Done(s)) => take(st, w, s, notify_new),
                    Ok(oo_mirror::CopiesOutcome::NeedsContent) => needs.push(w),
                    Err(e) => st.errors.push(format!("{}: {e}", w.id)),
                }
            }
        })?;
        for w in needs {
            if *budget == 0 {
                st.deferred += 1;
                continue;
            }
            *budget -= 1;
            let Some((content, _)) = gmail_full_message(gmail, token, &w.id).await else {
                st.deferred += 1;
                continue;
            };
            match host.with_mirror(|m| m.set_label_copies(&w.id, &w.folders, w.is_read, w.flag, Some(&content)))? {
                Ok(oo_mirror::CopiesOutcome::Done(s)) => take(st, w, s, notify_new),
                Ok(oo_mirror::CopiesOutcome::NeedsContent) => st.deferred += 1,
                Err(e) => st.errors.push(format!("{}: {e}", w.id)),
            }
        }
    }
    Ok(())
}

/// Every message ID carrying `label_id` (newest first), optionally limited by a search query.
async fn gmail_list_all_ids(
    gmail: &GmailClient,
    token: &str,
    label_id: &str,
    query: Option<&str>,
) -> Result<Vec<String>, String> {
    let mut ids = Vec::new();
    let mut page_token: Option<String> = None;
    loop {
        let page = gmail
            .list_messages(token, Some(label_id), query, page_token.as_deref(), 500)
            .await
            .map_err(|e| format!("{label_id}: {e}"))?;
        ids.extend(page.messages.into_iter().map(|s| s.id));
        match page.next_page_token {
            Some(t) if !t.is_empty() => page_token = Some(t),
            _ => break,
        }
    }
    Ok(ids)
}

/// Gmail `after:` date (a day before the window starts, so time zones never cut a message off).
fn gmail_after_query(cutoff: i64) -> Option<String> {
    (cutoff > 0).then(|| format!("after:{}", unix_to_iso_utc(cutoff - 86_400)[..10].replace('-', "/")))
}

/// Performs a sync pass for a Google / Gmail account into its local `AccountMirror`
/// without ever unmounting the mirror during network I/O.
///
/// The mirror is a replica of the mailbox within the account's window (12 months by default, or all of it): every
/// message is kept once per label folder it carries, like Outlook shows a Gmail account. The first pass (and any pass
/// after the window changes or Gmail's change history expires) lists each label and reconciles; later passes apply
/// Gmail's change history from where the last one finished.
pub async fn sync_google_account(
    account: &AccountConfig,
    host: &impl MirrorHost,
    token_mgr: &TokenManager,
    provider_cfg: &OAuthProviderConfig,
) -> Result<SyncOutput, String> {
    let token = token_mgr
        .get_valid_access_token(&account.id, provider_cfg)
        .await
        .map_err(|e| format!("Token refresh failed: {e}"))?;
    let gmail = GmailClient::new().map_err(|e| e.to_string())?;
    sync_google_account_with_client(account, host, &token, &gmail).await
}

pub(crate) async fn sync_google_account_with_client(
    account: &AccountConfig,
    host: &impl MirrorHost,
    token: &str,
    gmail: &GmailClient,
) -> Result<SyncOutput, String> {
    // 0. Push any queued local optimistic mutations (read/unread, star/flag, move, trash) to Gmail first
    let pushed_ops = push_pending_ops_gmail(gmail, token, host).await;

    // Clean up any stale unmapped empty Outlook-default folders (e.g. Sent Items / Junk Email / Drafts)
    // before mapping/renaming Gmail's real labels so there are zero rename collisions.
    host.with_mirror(|mirror| {
        let _ = mirror.cleanup_unmapped_empty_folders();
    })?;

    let labels = gmail
        .list_labels(token)
        .await
        .map_err(|e| format!("Failed listing Gmail labels: {e}"))?;

    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (mapped_labels, had_initial_sync, cutoff, history_id) = host.with_mirror(|mirror| {
        let mut mapped: Vec<String> = Vec::new();
        for label in &labels {
            if let Some((display_name, role)) = label.display_name_and_role() {
                if mirror
                    .ensure_folder_mapping(&label.id, &display_name, None, role)
                    .is_ok()
                {
                    mapped.push(label.id.clone());
                }
            }
        }
        let _ = mirror.cleanup_unmapped_empty_folders();
        let had_init = mirror_has_initial_sync(mirror);
        let cutoff = oo_mirror::sync_window_cutoff_unix(now_secs, mirror.sync_months());
        let hist = mirror.sync_db().get_meta(oo_mirror::GMAIL_HISTORY_META).ok().flatten().unwrap_or_default();
        (mapped, had_init, cutoff, hist)
    })?;
    let mapped: std::collections::HashSet<String> = mapped_labels.iter().cloned().collect();

    let mut st = GmailApplyStats::default();
    let mut budget = GMAIL_FETCH_BUDGET;
    let mut full_pass = history_id.is_empty();
    let mut mode = "changes";

    // 1. Changes since the last finished pass
    if !full_pass {
        match gmail_sync_history(gmail, token, host, &history_id, &mapped, cutoff, had_initial_sync, &mut budget, &mut st)
            .await?
        {
            Some(next) => {
                if st.errors.is_empty() && st.deferred == 0 {
                    host.with_mirror(|m| m.sync_db().set_meta(oo_mirror::GMAIL_HISTORY_META, &next))?
                        .map_err(|e| e.to_string())?;
                }
            }
            None => full_pass = true, // history expired: list everything again
        }
    }

    // 2. Full listing pass: every label within the window, then local leftovers removed
    if full_pass {
        mode = "full";
        let start_hist = gmail.get_profile_history_id(token).await.map_err(|e| e.to_string())?;
        let query = gmail_after_query(cutoff);
        let mut order: Vec<String> = Vec::new();
        let mut labels_of: std::collections::HashMap<String, Vec<String>> = std::collections::HashMap::new();
        let mut list_errors = 0usize;
        // INBOX first, so a first download starts with what the user sees first
        let mut list_order: Vec<&String> = mapped_labels.iter().filter(|l| *l == "INBOX").collect();
        list_order.extend(mapped_labels.iter().filter(|l| *l != "INBOX"));
        for label in list_order {
            match gmail_list_all_ids(gmail, token, label, query.as_deref()).await {
                Ok(ids) => {
                    for id in ids {
                        let e = labels_of.entry(id.clone()).or_default();
                        if e.is_empty() {
                            order.push(id);
                        }
                        e.push(label.clone());
                    }
                }
                Err(e) => {
                    list_errors += 1;
                    st.errors.push(e);
                }
            }
        }
        let unread: std::collections::HashSet<String> =
            match gmail_list_all_ids(gmail, token, "UNREAD", query.as_deref()).await {
                Ok(ids) => ids.into_iter().collect(),
                Err(e) => {
                    list_errors += 1;
                    st.errors.push(e);
                    std::collections::HashSet::new()
                }
            };
        let starred: std::collections::HashSet<&String> = labels_of
            .iter()
            .filter(|(_, l)| l.iter().any(|x| x == "STARRED"))
            .map(|(id, _)| id)
            .collect();
        let wanted: Vec<GmailWanted> = order
            .iter()
            .map(|id| GmailWanted {
                id: id.clone(),
                folders: gmail_copy_folders(&labels_of[id], &mapped),
                is_read: !unread.contains(id),
                flag: if starred.contains(id) { FlagStatus::Flagged } else { FlagStatus::None },
            })
            .collect();
        if list_errors == 0 {
            gmail_apply_wanted(gmail, token, host, &wanted, had_initial_sync, &mut budget, &mut st).await?;

            // local messages within the window that no label lists any more
            let stale: Vec<GmailWanted> = host.with_mirror(|m| {
                let mut seen = std::collections::HashSet::new();
                let mut out = Vec::new();
                for folder in &mapped_labels {
                    for rid in m.sync_db().list_message_ids_in_folder(folder, cutoff).unwrap_or_default() {
                        let base = oo_mirror::base_remote_id(&rid).to_string();
                        if !labels_of.contains_key(&base) && seen.insert(base.clone()) {
                            out.push(GmailWanted { id: base, folders: Vec::new(), is_read: true, flag: FlagStatus::None });
                        }
                    }
                }
                out
            })?;
            gmail_apply_wanted(gmail, token, host, &stale, false, &mut budget, &mut st).await?;

            if st.errors.is_empty() && st.deferred == 0 {
                host.with_mirror(|m| m.sync_db().set_meta(oo_mirror::GMAIL_HISTORY_META, &start_hist))?
                    .map_err(|e| e.to_string())?;
            }
        }
    }

    let catch_note = if st.deferred == 0 {
        String::new()
    } else {
        format!(" (download continues next sync: {} message(s) left)", st.deferred)
    };
    let warn_note = if st.errors.is_empty() {
        String::new()
    } else {
        format!(" ({} warning(s): {})", st.errors.len(), st.errors[0])
    };
    let summary = SyncSummary {
        account_id: account.id.clone(),
        email: account.email.clone(),
        folders_mapped: mapped_labels.len(),
        imported: st.added,
        updated: st.updated,
        removed: st.removed,
        pushed_ops,
        calendar_count: 0,
        contacts_count: 0,
        detail: format!(
            "Gmail synced {} label(s) ({mode}): +{} new, {} updated, {} removed, {pushed_ops} pushed{catch_note}{warn_note}.",
            mapped_labels.len(),
            st.added,
            st.updated,
            st.removed,
        ),
    };

    let _ = host.with_mirror(|mirror| {
        let _ = mirror.sync_db().set_meta("initial_sync_done", "1");
    });

    Ok(SyncOutput {
        summary,
        calendar_events: Vec::new(),
        contacts: Vec::new(),
        new_unread_inbox_nids: st.new_unread_inbox_nids,
    })
}

/// Applies Gmail's change history since `start`. Returns the history ID it reached, or `None` when Gmail no longer
/// has history that old (a full listing pass is needed).
#[allow(clippy::too_many_arguments)]
async fn gmail_sync_history(
    gmail: &GmailClient,
    token: &str,
    host: &impl MirrorHost,
    start: &str,
    mapped: &std::collections::HashSet<String>,
    cutoff: i64,
    notify_new: bool,
    budget: &mut usize,
    st: &mut GmailApplyStats,
) -> Result<Option<String>, String> {
    let mut ids: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut latest = start.to_string();
    let mut page_token: Option<String> = None;
    loop {
        let page = match gmail.list_history(token, start, page_token.as_deref()).await {
            Ok(p) => p,
            Err(oo_gmail::GmailError::Api { status: 404, .. }) => return Ok(None),
            Err(e) => return Err(format!("Gmail history: {e}")),
        };
        for rec in &page.history {
            for id in rec.message_ids() {
                if seen.insert(id.to_string()) {
                    ids.push(id.to_string());
                }
            }
        }
        if let Some(h) = page.history_id {
            latest = h;
        }
        match page.next_page_token {
            Some(t) if !t.is_empty() => page_token = Some(t),
            _ => break,
        }
    }

    let mut wanted = Vec::new();
    for id in ids {
        match gmail.get_message_minimal(token, &id).await {
            Ok(msg) => {
                let old = msg.internal_unix().is_some_and(|t| cutoff > 0 && t < cutoff);
                if old && host.with_mirror(|m| m.sync_db().list_messages_with_base_id(&id).map(|r| r.is_empty()))?.unwrap_or(true) {
                    continue; // outside the window and not kept here
                }
                wanted.push(GmailWanted {
                    folders: gmail_copy_folders(&msg.label_ids, mapped),
                    is_read: msg.is_read(),
                    flag: msg.flag_status(),
                    id,
                });
            }
            // deleted for good on the server
            Err(oo_gmail::GmailError::Api { status: 404, .. }) => {
                wanted.push(GmailWanted { id, folders: Vec::new(), is_read: true, flag: FlagStatus::None })
            }
            Err(e) => st.errors.push(format!("{id}: {e}")),
        }
    }
    gmail_apply_wanted(gmail, token, host, &wanted, notify_new, budget, st).await?;
    Ok(Some(latest))
}

/// Sends one queued local change to Gmail. Messages are stored once per label (`id|label`), so the Gmail ID is the
/// part before `|` and a move swaps the source label for the destination. Returns the moved copy's new stored ID.
async fn gmail_push_op(gmail: &GmailClient, token: &str, op: &PendingOp) -> Result<Option<String>, String> {
    let Some(ref stored_id) = op.message_remote_id else {
        return Ok(None);
    };
    let gid = oo_mirror::base_remote_id(stored_id);
    let source_label = stored_id.split_once('|').map(|(_, l)| l);
    match op.payload {
        PendingOpPayload::SetState { read, flag } => {
            let mut add: Vec<&str> = Vec::new();
            let mut remove: Vec<&str> = Vec::new();
            match read {
                Some(true) => remove.push("UNREAD"),
                Some(false) => add.push("UNREAD"),
                None => {}
            }
            match flag {
                Some(FlagStatus::Flagged) => add.push("STARRED"),
                Some(_) => remove.push("STARRED"),
                None => {}
            }
            if !add.is_empty() || !remove.is_empty() {
                gmail.modify_labels(token, gid, &add, &remove).await.map_err(|e| e.to_string())?;
            }
            Ok(None)
        }
        PendingOpPayload::MoveMessage { ref dest_folder_remote_id } => {
            let dest = dest_folder_remote_id.as_str();
            if dest == "TRASH" {
                gmail.trash_message(token, gid).await.map_err(|e| e.to_string())?;
            } else {
                let source = source_label.unwrap_or("INBOX");
                let remove: Vec<&str> = if source == dest { Vec::new() } else { vec![source] };
                gmail.modify_labels(token, gid, &[dest], &remove).await.map_err(|e| e.to_string())?;
            }
            Ok(Some(oo_mirror::label_copy_id(gid, dest)))
        }
        PendingOpPayload::DeleteMessage { .. } => {
            gmail.trash_message(token, gid).await.map_err(|e| e.to_string())?;
            Ok(None)
        }
        _ => Ok(None),
    }
}

/// Pushes queued local mutations (`PendingOp`) for a Gmail account to the Gmail REST API
/// without holding the mirror lock across HTTP calls.
pub async fn push_pending_ops_gmail(
    gmail: &GmailClient,
    token: &str,
    host: &impl MirrorHost,
) -> usize {
    let pending = host
        .with_mirror(|mirror| mirror.pending_ops(60).unwrap_or_default())
        .unwrap_or_default();
    let mut pushed = 0usize;
    for op in pending {
        let res = gmail_push_op(gmail, token, &op).await;
        let _ = host.with_mirror(|mirror| match &res {
            Ok(new_id) => {
                if let (Some(old), Some(new)) = (op.message_remote_id.as_deref(), new_id.as_deref()) {
                    if old != new {
                        let _ = mirror.sync_db().update_message_remote_id(old, new);
                    }
                }
                let _ = mirror.mark_op_done(op.id);
            }
            Err(err) => {
                let _ = mirror.mark_op_failed(op.id, err);
            }
        });
        if res.is_ok() {
            pushed += 1;
        }
    }
    pushed
}

/// Fast outbox-only push for a single account without holding the mirror lock during HTTP I/O.
/// Returns per-op `(op_id, old_remote_id, Result<Option<new_remote_id>, String>)` outcomes so
/// the caller can mark ops done/failed and rebind Graph message IDs after `/move` operations.
pub async fn push_pending_ops_detached(
    account: &AccountConfig,
    pending: &[PendingOp],
    token_mgr: &TokenManager,
    provider_cfg: &OAuthProviderConfig,
) -> Result<Vec<(i64, Option<String>, Result<Option<String>, String>)>, String> {
    if pending.is_empty() {
        return Ok(Vec::new());
    }
    let token = token_mgr
        .get_valid_access_token(&account.id, provider_cfg)
        .await
        .map_err(|e| format!("Token refresh failed: {e}"))?;
    push_pending_ops_detached_with_base_urls(account, pending, &token, None, None).await
}

pub(crate) async fn push_pending_ops_detached_with_base_urls(
    account: &AccountConfig,
    pending: &[PendingOp],
    token: &str,
    graph_base_url: Option<&str>,
    gmail_base_url: Option<&str>,
) -> Result<Vec<(i64, Option<String>, Result<Option<String>, String>)>, String> {
    if pending.is_empty() {
        return Ok(Vec::new());
    }

    match account.provider {
        AccountProvider::Microsoft => {
            let graph = match graph_base_url {
                Some(u) => GraphClient::with_base_url(u),
                None => GraphClient::new(),
            }
            .map_err(|e| e.to_string())?;
            let old_ids: std::collections::HashMap<i64, String> = pending
                .iter()
                .filter_map(|op| op.message_remote_id.clone().map(|rid| (op.id, rid)))
                .collect();
            let outcomes = graph
                .push_pending_ops(token, pending, PermanentDeleteGuard::NotConfirmed)
                .await
                .map_err(|e| e.to_string())?;
            Ok(outcomes
                .into_iter()
                .map(|(op_id, res)| (op_id, old_ids.get(&op_id).cloned(), res))
                .collect())
        }
        AccountProvider::Google => {
            let gmail = match gmail_base_url {
                Some(u) => GmailClient::with_base_url(u),
                None => GmailClient::new(),
            }
            .map_err(|e| e.to_string())?;
            let mut outcomes = Vec::with_capacity(pending.len());
            for op in pending {
                let res = gmail_push_op(&gmail, token, op).await;
                outcomes.push((op.id, op.message_remote_id.clone(), res));
            }
            Ok(outcomes)
        }
        AccountProvider::LocalPst => Ok(Vec::new()),
    }
}

/// Fetches the next batch (up to 100) of older messages from the server for `folder_nid`
/// strictly older than the oldest message currently stored in that folder.
pub async fn load_more_folder_messages_remote(
    account: &AccountConfig,
    host: &impl MirrorHost,
    folder_nid: u32,
    token_mgr: &TokenManager,
    provider_cfg: &OAuthProviderConfig,
) -> Result<usize, String> {
    let (folder, oldest_unix) = host.with_mirror(|mirror| -> Result<_, String> {
        let folder = mirror
            .sync_db()
            .list_folders()
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|f| f.pst_nid == folder_nid)
            .ok_or_else(|| "Folder is not mapped to a remote folder.".to_string())?;

        let rows = mirror.pst().messages(folder_nid).map_err(|e| e.to_string())?;
        let oldest_unix = rows
            .iter()
            .filter_map(|r| {
                let ft = if r.received > 0 { r.received } else { r.sent };
                let u = openpst_rs::filetime_to_unix(ft);
                if u > 0 { Some(u) } else { None }
            })
            .min()
            .unwrap_or_else(|| {
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs() as i64
            });
        Ok((folder, oldest_unix))
    })??;

    let token = token_mgr
        .get_valid_access_token(&account.id, provider_cfg)
        .await
        .map_err(|e| format!("Token refresh failed: {e}"))?;

    match account.provider {
        AccountProvider::Microsoft => {
            let graph = GraphClient::new().map_err(|e| e.to_string())?;
            let before_iso = unix_to_iso_utc(oldest_unix);
            let page = graph
                .list_folder_messages_before(&token, &folder.remote_id, &before_iso, 100)
                .await
                .map_err(|e| format!("Failed loading older messages: {e}"))?;
            let existing_flags: Vec<bool> = host.with_mirror(|mirror| {
                page.messages
                    .iter()
                    .map(|stub| {
                        mirror
                            .sync_db()
                            .get_message_by_remote_id(&stub.id)
                            .ok()
                            .flatten()
                            .is_some()
                    })
                    .collect()
            })?;
            let mut full_msgs = Vec::new();
            for (stub, is_existing) in page.messages.iter().zip(existing_flags) {
                if is_existing {
                    continue;
                }
                if let Some(m) = graph_full_message(&graph, &token, &stub.id).await {
                    full_msgs.push(m);
                } else {
                    full_msgs.push(stub.to_mirror_message());
                }
            }
            if full_msgs.is_empty() {
                return Ok(0);
            }
            // enforce_sync_window = false because user explicitly asked for older messages!
            let stats = host.with_mirror(|mirror| {
                mirror
                    .apply_remote_messages(&folder.remote_id, &full_msgs, false)
                    .map_err(|e| e.to_string())
            })??;
            Ok(stats.imported)
        }
        AccountProvider::Google => {
            let gmail = GmailClient::new().map_err(|e| e.to_string())?;
            let q = format!("before:{oldest_unix}");
            let page = gmail
                .list_messages(&token, Some(&folder.remote_id), Some(&q), None, 100)
                .await
                .map_err(|e| format!("Failed loading older Gmail messages: {e}"))?;
            let ids: Vec<String> = page.messages.into_iter().map(|s| s.id).collect();
            let stats = gmail_pull_new(&gmail, &token, host, &ids, false).await?;
            Ok(stats.added)
        }
        AccountProvider::LocalPst => Ok(0),
    }
}

/// Permanently empties Deleted Items for a Microsoft account (chunked permanent deletes after
/// explicit user confirmation) and purges the local mirror folder without unmounting it.
pub async fn empty_deleted_items_remote(
    account: &AccountConfig,
    host: &impl MirrorHost,
    folder_nid: u32,
    token_mgr: &TokenManager,
    provider_cfg: &OAuthProviderConfig,
) -> Result<usize, String> {
    let (nids, remote_ids) = host.with_mirror(|mirror| -> Result<_, String> {
        let rows = mirror.pst().messages(folder_nid).map_err(|e| e.to_string())?;
        let nids: Vec<u32> = rows.iter().map(|r| r.nid).collect();
        let mut remote_ids = Vec::new();
        if account.provider == AccountProvider::Microsoft {
            for nid in &nids {
                if let Ok(Some(mapped)) = mirror.sync_db().get_message_by_pst_nid(*nid) {
                    remote_ids.push(mapped.remote_id);
                }
            }
        }
        Ok((nids, remote_ids))
    })??;
    if nids.is_empty() {
        return Ok(0);
    }
    let count = nids.len();

    if account.provider == AccountProvider::Microsoft && !remote_ids.is_empty() {
        let token = token_mgr
            .get_valid_access_token(&account.id, provider_cfg)
            .await
            .map_err(|e| format!("Token refresh failed: {e}"))?;
        let graph = GraphClient::new().map_err(|e| e.to_string())?;
        for remote_id in &remote_ids {
            let _ = graph
                .delete_message_permanent(&token, remote_id, PermanentDeleteGuard::Confirmed)
                .await;
        }
    }

    host.with_mirror(|mirror| {
        mirror
            .local_delete_messages(&nids, true)
            .map_err(|e| e.to_string())
    })??;
    Ok(count)
}

#[derive(Debug, Clone)]
pub struct OutgoingComposeFile {
    pub filename: String,
    pub mime_type: String,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct OutgoingComposePayload {
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub subject: String,
    pub is_html: bool,
    pub safe_html: String,
    pub plain_text: String,
    pub importance: String,
    pub in_reply_to: Option<String>,
    pub references: Option<String>,
    pub inline_images: Vec<(String, &'static str, String, Vec<u8>)>,
    pub file_attachments: Vec<OutgoingComposeFile>,
    pub server_draft_id: Option<String>,
}

/// Saves or updates a server-side draft on Microsoft Graph or Gmail and returns the server draft ID.
pub async fn save_draft_via_provider(
    account: &AccountConfig,
    token_mgr: &TokenManager,
    provider_cfg: &OAuthProviderConfig,
    payload: OutgoingComposePayload,
) -> Result<String, String> {
    let token = token_mgr
        .get_valid_access_token(&account.id, provider_cfg)
        .await
        .map_err(|e| format!("Token refresh failed: {e}"))?;

    match account.provider {
        AccountProvider::Microsoft => {
            let graph = GraphClient::new().map_err(|e| e.to_string())?;
            let mut atts: Vec<GraphOutgoingAttachment> = payload
                .inline_images
                .into_iter()
                .map(|(filename, mime, cid, data)| GraphOutgoingAttachment {
                    filename,
                    mime_type: mime.to_string(),
                    content_id: Some(cid),
                    data,
                })
                .collect();
            for f in payload.file_attachments {
                atts.push(GraphOutgoingAttachment {
                    filename: f.filename,
                    mime_type: f.mime_type,
                    content_id: None,
                    data: f.data,
                });
            }
            let mail = GraphOutgoingMail {
                to: payload.to,
                cc: payload.cc,
                bcc: payload.bcc,
                subject: payload.subject,
                body_html: if payload.is_html {
                    payload.safe_html
                } else {
                    payload.plain_text
                },
                body_content_type: if payload.is_html {
                    "HTML".into()
                } else {
                    "Text".into()
                },
                importance: payload.importance,
                attachments: atts,
            };
            graph
                .save_draft_with_attachments(&token, payload.server_draft_id.as_deref(), &mail)
                .await
                .map_err(|e| format!("Microsoft Graph save draft failed: {e}"))
        }
        AccountProvider::Google => {
            let gmail = GmailClient::new().map_err(|e| e.to_string())?;
            let mut atts: Vec<MimeAttachment> = payload
                .inline_images
                .into_iter()
                .map(|(filename, mime, cid, data)| MimeAttachment {
                    filename,
                    mime_type: mime.to_string(),
                    content_id: Some(cid),
                    data,
                })
                .collect();
            for f in payload.file_attachments {
                atts.push(MimeAttachment {
                    filename: f.filename,
                    mime_type: f.mime_type,
                    content_id: None,
                    data: f.data,
                });
            }
            let mime_msg = OutgoingMimeMessage {
                from: account.email.clone(),
                to: payload.to,
                cc: payload.cc,
                bcc: payload.bcc,
                subject: payload.subject,
                in_reply_to: payload.in_reply_to,
                references: payload.references,
                body_text: if payload.plain_text.is_empty() {
                    None
                } else {
                    Some(payload.plain_text)
                },
                body_html: if payload.is_html {
                    Some(payload.safe_html)
                } else {
                    None
                },
                attachments: atts,
            };
            gmail
                .save_draft(&token, payload.server_draft_id.as_deref(), &mime_msg)
                .await
                .map_err(|e| format!("Gmail save draft failed: {e}"))
        }
        AccountProvider::LocalPst => Err("Local PST accounts do not have server drafts".into()),
    }
}

/// Sends a composed email through the account's live provider (Microsoft Graph or Gmail).
pub async fn send_via_provider(
    account: &AccountConfig,
    token_mgr: &TokenManager,
    provider_cfg: &OAuthProviderConfig,
    payload: OutgoingComposePayload,
) -> Result<String, String> {
    let token = token_mgr
        .get_valid_access_token(&account.id, provider_cfg)
        .await
        .map_err(|e| format!("Token refresh failed: {e}"))?;

    match account.provider {
        AccountProvider::Microsoft => {
            let graph = GraphClient::new().map_err(|e| e.to_string())?;
            let mut atts: Vec<GraphOutgoingAttachment> = payload
                .inline_images
                .into_iter()
                .map(|(filename, mime, cid, data)| GraphOutgoingAttachment {
                    filename,
                    mime_type: mime.to_string(),
                    content_id: Some(cid),
                    data,
                })
                .collect();
            for f in payload.file_attachments {
                atts.push(GraphOutgoingAttachment {
                    filename: f.filename,
                    mime_type: f.mime_type,
                    content_id: None,
                    data: f.data,
                });
            }
            let mail = GraphOutgoingMail {
                to: payload.to,
                cc: payload.cc,
                bcc: payload.bcc,
                subject: payload.subject,
                body_html: if payload.is_html {
                    payload.safe_html
                } else {
                    payload.plain_text
                },
                body_content_type: if payload.is_html {
                    "HTML".into()
                } else {
                    "Text".into()
                },
                importance: payload.importance,
                attachments: atts,
            };
            graph
                .send_mail_with_draft(&token, payload.server_draft_id.as_deref(), &mail)
                .await
                .map_err(|e| format!("Microsoft Graph sendMail failed: {e}"))?;
            Ok(format!("Sent message via Microsoft Graph ({}).", account.email))
        }
        AccountProvider::Google => {
            let gmail = GmailClient::new().map_err(|e| e.to_string())?;
            let mut atts: Vec<MimeAttachment> = payload
                .inline_images
                .into_iter()
                .map(|(filename, mime, cid, data)| MimeAttachment {
                    filename,
                    mime_type: mime.to_string(),
                    content_id: Some(cid),
                    data,
                })
                .collect();
            for f in payload.file_attachments {
                atts.push(MimeAttachment {
                    filename: f.filename,
                    mime_type: f.mime_type,
                    content_id: None,
                    data: f.data,
                });
            }
            let mime_msg = OutgoingMimeMessage {
                from: account.email.clone(),
                to: payload.to,
                cc: payload.cc,
                bcc: payload.bcc,
                subject: payload.subject,
                in_reply_to: payload.in_reply_to,
                references: payload.references,
                body_text: if payload.plain_text.is_empty() {
                    None
                } else {
                    Some(payload.plain_text)
                },
                body_html: if payload.is_html {
                    Some(payload.safe_html)
                } else {
                    None
                },
                attachments: atts,
            };
            let stub = if let Some(ref did) = payload.server_draft_id.filter(|s| !s.trim().is_empty()) {
                let updated_id = gmail
                    .save_draft(&token, Some(did), &mime_msg)
                    .await
                    .map_err(|e| format!("Gmail update draft before send failed: {e}"))?;
                gmail
                    .send_draft(&token, &updated_id)
                    .await
                    .map_err(|e| format!("Gmail send draft failed: {e}"))?
            } else {
                gmail
                    .send_message(&token, &mime_msg)
                    .await
                    .map_err(|e| format!("Gmail send failed: {e}"))?
            };
            Ok(format!(
                "Sent message via Gmail ({}; id={}).",
                account.email, stub.id
            ))
        }
        AccountProvider::LocalPst => Err("Cannot send via a read-only local PST".into()),
    }
}

/// Fast targeted refresh of just the `Sent Items` (Microsoft) or `SENT` (Gmail) folder so newly
/// sent messages appear in the Sent folder immediately without running a full mailbox sync
/// or unmounting the mirror during network I/O.
pub async fn refresh_sent_items_remote(
    account: &AccountConfig,
    host: &impl MirrorHost,
    token_mgr: &TokenManager,
    provider_cfg: &OAuthProviderConfig,
) -> Result<usize, String> {
    let token = token_mgr
        .get_valid_access_token(&account.id, provider_cfg)
        .await
        .map_err(|e| format!("Token refresh failed: {e}"))?;

    match account.provider {
        AccountProvider::Microsoft => {
            let graph = GraphClient::new().map_err(|e| e.to_string())?;
            let sent_folder = host.with_mirror(|mirror| {
                mirror
                    .sync_db()
                    .list_folders()
                    .map_err(|e| e.to_string())
                    .map(|folders| {
                        folders.into_iter().find(|f| {
                            f.display_name.eq_ignore_ascii_case("sent items")
                                || f.display_name.eq_ignore_ascii_case("sent")
                                || f.display_name.eq_ignore_ascii_case("sent mail")
                        })
                    })
            })??;
            let Some(folder) = sent_folder else {
                return Ok(0);
            };
            let page = graph
                .list_folder_messages_page(&token, &folder.remote_id, None, 10)
                .await
                .map_err(|e| e.to_string())?;
            let existing_flags: Vec<bool> = host.with_mirror(|mirror| {
                page.messages
                    .iter()
                    .map(|stub| {
                        mirror
                            .sync_db()
                            .get_message_by_remote_id(&stub.id)
                            .ok()
                            .flatten()
                            .is_some()
                    })
                    .collect()
            })?;
            let mut full_msgs = Vec::new();
            for (stub, is_existing) in page.messages.iter().zip(existing_flags) {
                if is_existing {
                    continue;
                }
                if let Some(m) = graph_full_message(&graph, &token, &stub.id).await {
                    full_msgs.push(m);
                } else {
                    full_msgs.push(stub.to_mirror_message());
                }
            }
            if full_msgs.is_empty() {
                return Ok(0);
            }
            let stats = host.with_mirror(|mirror| {
                mirror
                    .apply_remote_messages(&folder.remote_id, &full_msgs, false)
                    .map_err(|e| e.to_string())
            })??;
            Ok(stats.imported)
        }
        AccountProvider::Google => {
            let gmail = GmailClient::new().map_err(|e| e.to_string())?;
            let page = gmail
                .list_messages(&token, Some("SENT"), None, None, 10)
                .await
                .map_err(|e| e.to_string())?;
            let ids: Vec<String> = page.messages.into_iter().map(|s| s.id).collect();
            let stats = gmail_pull_new(&gmail, &token, host, &ids, false).await?;
            Ok(stats.added)
        }
        AccountProvider::LocalPst => Ok(0),
    }
}

/// Fast targeted sync of the `Inbox` (or Gmail change history) without unmounting the mirror during
/// network I/O. When a prior delta token / Gmail history ID is available, applies incremental server
/// additions, read/flag updates, AND removals immediately; otherwise falls back to pulling the top 20
/// newest Inbox messages so brand-new mail still arrives right away.
pub async fn refresh_inbox_remote(
    account: &AccountConfig,
    host: &impl MirrorHost,
    token_mgr: &TokenManager,
    provider_cfg: &OAuthProviderConfig,
) -> Result<InboxRefreshOutput, String> {
    let token = token_mgr
        .get_valid_access_token(&account.id, provider_cfg)
        .await
        .map_err(|e| format!("Token refresh failed: {e}"))?;

    match account.provider {
        AccountProvider::Microsoft => {
            let graph = GraphClient::new().map_err(|e| e.to_string())?;
            refresh_microsoft_inbox_with_client(host, &token, &graph).await
        }
        AccountProvider::Google => {
            let gmail = GmailClient::new().map_err(|e| e.to_string())?;
            refresh_google_inbox_with_client(host, &token, &gmail).await
        }
        AccountProvider::LocalPst => Ok(InboxRefreshOutput::default()),
    }
}

pub(crate) async fn refresh_microsoft_inbox_with_client(
    host: &impl MirrorHost,
    token: &str,
    graph: &GraphClient,
) -> Result<InboxRefreshOutput, String> {
    let had_initial_sync = host.with_mirror(|m| mirror_has_initial_sync(m))?;
    let inbox = host.with_mirror(|mirror| {
        mirror
            .sync_db()
            .list_folders()
            .map_err(|e| e.to_string())
            .map(|folders| {
                folders
                    .into_iter()
                    .find(|f| f.display_name.eq_ignore_ascii_case("inbox"))
            })
    })??;
    let Some(folder) = inbox else {
        return Ok(InboxRefreshOutput::default());
    };

    // Fast path when Inbox already has a completed delta token: run incremental Graph delta on Inbox
    // alone so both brand-new mail AND server-side deletions/moves/read updates apply in ~1-2s.
    if let Some(delta_link) = folder
        .delta_token
        .as_deref()
        .and_then(|t| t.strip_prefix(DELTA_DONE))
        .filter(|t| !t.trim().is_empty())
    {
        let mut link = Some(delta_link.to_string());
        let mut pages = 0usize;
        let mut imported = 0usize;
        let mut updated = 0usize;
        let mut removed = 0usize;
        let mut new_unread_nids = Vec::new();
        let mut delta_expired = false;

        while pages < MAX_DELTA_PAGES_PER_SYNC {
            let page = match graph
                .sync_folder_delta_page(token, &folder.remote_id, link.as_deref(), None)
                .await
            {
                Ok(p) => p,
                Err(_) => {
                    // Delta link expired (e.g. 410 Gone) or rejected: clear it so the next full sync
                    // starts a fresh delta round, and fall back below to top-20 new-mail check.
                    let _ = host.with_mirror(|m| {
                        let _ = m.sync_db().set_folder_delta_token(&folder.remote_id, None);
                    });
                    delta_expired = true;
                    break;
                }
            };
            pages += 1;

            if !page.removed_ids.is_empty() {
                if let Ok(n) = host.with_mirror(|m| m.apply_server_removals(&page.removed_ids))? {
                    removed += n;
                }
            }

            let existing_flags: Vec<bool> = host.with_mirror(|mirror| {
                page.messages
                    .iter()
                    .map(|stub| {
                        mirror
                            .sync_db()
                            .get_message_by_remote_id(&stub.id)
                            .ok()
                            .flatten()
                            .is_some()
                            || stub
                                .internet_message_id
                                .as_deref()
                                .and_then(|imid| {
                                    mirror
                                        .sync_db()
                                        .find_movable_by_internet_message_id(
                                            imid,
                                            &folder.remote_id,
                                        )
                                        .ok()
                                        .flatten()
                                })
                                .is_some()
                    })
                    .collect()
            })?;

            let mut full_msgs = Vec::new();
            for (stub, is_existing) in page.messages.iter().zip(existing_flags) {
                if is_existing {
                    full_msgs.push(stub.to_mirror_message());
                } else if let Some(m) = graph_full_message(graph, token, &stub.id).await {
                    full_msgs.push(m);
                } else {
                    full_msgs.push(stub.to_mirror_message());
                }
            }

            if !full_msgs.is_empty() {
                let stats = host.with_mirror(|mirror| {
                    mirror
                        .apply_remote_messages(&folder.remote_id, &full_msgs, true)
                        .map_err(|e| e.to_string())
                })??;
                imported += stats.imported;
                updated += stats.updated_existing + stats.moved_existing;
                if had_initial_sync {
                    new_unread_nids.extend(stats.imported_unread_nids);
                }
            }

            let saved = match (&page.next_link, &page.delta_link) {
                (Some(next), _) => Some(format!("{DELTA_NEXT}{next}")),
                (None, Some(done)) => Some(format!("{DELTA_DONE}{done}")),
                (None, None) => None,
            };
            host.with_mirror(|m| {
                let _ = m
                    .sync_db()
                    .set_folder_delta_token(&folder.remote_id, saved.as_deref());
            })?;
            match page.next_link {
                Some(next) => link = Some(next),
                None => break,
            }
        }

        if !delta_expired {
            return Ok(InboxRefreshOutput {
                imported,
                updated,
                removed,
                new_unread_nids,
            });
        }
    }

    // Fallback when no delta token exists yet (or it just expired): grab the top 20 newest Inbox items.
    let page = graph
        .list_folder_messages_page(token, &folder.remote_id, None, 20)
        .await
        .map_err(|e| e.to_string())?;
    let existing_flags: Vec<bool> = host.with_mirror(|mirror| {
        page.messages
            .iter()
            .map(|stub| {
                mirror
                    .sync_db()
                    .get_message_by_remote_id(&stub.id)
                    .ok()
                    .flatten()
                    .is_some()
                    || stub
                        .internet_message_id
                        .as_deref()
                        .and_then(|imid| {
                            mirror
                                .sync_db()
                                .find_movable_by_internet_message_id(imid, &folder.remote_id)
                                .ok()
                                .flatten()
                        })
                        .is_some()
            })
            .collect()
    })?;
    let mut new_msgs = Vec::new();
    for (stub, is_existing) in page.messages.iter().zip(existing_flags) {
        if is_existing {
            continue;
        }
        if let Some(m) = graph_full_message(graph, token, &stub.id).await {
            new_msgs.push(m);
        } else {
            new_msgs.push(stub.to_mirror_message());
        }
    }
    if new_msgs.is_empty() {
        return Ok(InboxRefreshOutput::default());
    }
    let stats = host.with_mirror(|mirror| {
        mirror
            .apply_remote_messages(&folder.remote_id, &new_msgs, true)
            .map_err(|e| e.to_string())
    })??;
    Ok(InboxRefreshOutput {
        imported: stats.imported,
        updated: stats.updated_existing + stats.moved_existing,
        removed: 0,
        new_unread_nids: if had_initial_sync {
            stats.imported_unread_nids
        } else {
            Vec::new()
        },
    })
}

pub(crate) async fn refresh_google_inbox_with_client(
    host: &impl MirrorHost,
    token: &str,
    gmail: &GmailClient,
) -> Result<InboxRefreshOutput, String> {
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (had_initial_sync, cutoff, history_id, mapped) = host.with_mirror(|mirror| {
        let had_init = mirror_has_initial_sync(mirror);
        let cutoff = oo_mirror::sync_window_cutoff_unix(now_secs, mirror.sync_months());
        let hist = mirror
            .sync_db()
            .get_meta(oo_mirror::GMAIL_HISTORY_META)
            .ok()
            .flatten()
            .unwrap_or_default();
        let mapped: std::collections::HashSet<String> = mirror
            .sync_db()
            .list_folders()
            .unwrap_or_default()
            .into_iter()
            .map(|f| f.remote_id)
            .collect();
        (had_init, cutoff, hist, mapped)
    })?;

    // Fast path when a Gmail history ID is already stored: apply incremental server history so
    // brand-new mail AND deletions/archives/read updates reflect immediately.
    if !history_id.is_empty() && !mapped.is_empty() {
        let mut st = GmailApplyStats::default();
        let mut budget = GMAIL_FETCH_BUDGET;
        if let Some(next) = gmail_sync_history(
            gmail,
            token,
            host,
            &history_id,
            &mapped,
            cutoff,
            had_initial_sync,
            &mut budget,
            &mut st,
        )
        .await?
        {
            if st.errors.is_empty() && st.deferred == 0 {
                host.with_mirror(|m| m.sync_db().set_meta(oo_mirror::GMAIL_HISTORY_META, &next))?
                    .map_err(|e| e.to_string())?;
            }
            return Ok(InboxRefreshOutput {
                imported: st.added,
                updated: st.updated,
                removed: st.removed,
                new_unread_nids: st.new_unread_inbox_nids,
            });
        }
        // History expired (HTTP 404): clear stale history ID so the full sync runs a full pass,
        // and fall back below to grabbing the top 20 newest Inbox items right away.
        let _ = host.with_mirror(|m| m.sync_db().set_meta(oo_mirror::GMAIL_HISTORY_META, ""));
    }

    let page = gmail
        .list_messages(token, Some("INBOX"), None, None, 20)
        .await
        .map_err(|e| e.to_string())?;
    let ids: Vec<String> = page.messages.into_iter().map(|s| s.id).collect();
    let stats = gmail_pull_new(gmail, token, host, &ids, had_initial_sync).await?;
    Ok(InboxRefreshOutput {
        imported: stats.added,
        updated: stats.updated,
        removed: stats.removed,
        new_unread_nids: stats.new_unread_inbox_nids,
    })
}

pub(crate) fn unix_to_iso_utc(unix_secs: i64) -> String {
    let ft = oo_mirror::unix_to_filetime(unix_secs.max(0));
    openpst_rs::filetime_to_iso(ft).unwrap_or_else(|| "2026-01-01T00:00:00Z".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use serde_json::{Value, json};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    struct TestMirrorHost {
        mirror: Mutex<AccountMirror>,
    }

    impl MirrorHost for TestMirrorHost {
        fn with_mirror<T>(&self, f: impl FnOnce(&mut AccountMirror) -> T) -> Result<T, String> {
            let mut g = self
                .mirror
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            Ok(f(&mut g))
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "oo_sync_engine_l15_{tag}_{}_{}",
            std::process::id(),
            nanos
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    async fn spawn_scripted_http<F>(handler: F) -> String
    where
        F: Fn(&str, &str, &str) -> (u16, String) + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let handler = Arc::new(handler);
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let h = Arc::clone(&handler);
                tokio::spawn(async move {
                    let mut buf = Vec::with_capacity(4096);
                    let mut tmp = [0u8; 4096];
                    let mut header_end = None;
                    let mut content_len = 0usize;
                    loop {
                        let Ok(n) = stream.read(&mut tmp).await else {
                            return;
                        };
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                        if header_end.is_none() {
                            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                                header_end = Some(pos + 4);
                                let hdr_str = String::from_utf8_lossy(&buf[..pos]);
                                for line in hdr_str.lines() {
                                    if let Some((k, v)) = line.split_once(':') {
                                        if k.trim().eq_ignore_ascii_case("content-length") {
                                            content_len = v.trim().parse().unwrap_or(0);
                                        }
                                    }
                                }
                            }
                        }
                        if let Some(he) = header_end {
                            if buf.len() >= he + content_len {
                                break;
                            }
                        }
                    }
                    let Some(he) = header_end else {
                        return;
                    };
                    let head = String::from_utf8_lossy(&buf[..he]).to_string();
                    let body = String::from_utf8_lossy(&buf[he..buf.len().min(he + content_len)])
                        .to_string();
                    let mut first = head.lines().next().unwrap_or("GET / HTTP/1.1").split_whitespace();
                    let method = first.next().unwrap_or("GET");
                    let path = first.next().unwrap_or("/");
                    let (status, resp_body) = h(method, path, &body);
                    let reason = match status {
                        200 => "OK",
                        404 => "Not Found",
                        410 => "Gone",
                        _ => "Error",
                    };
                    let raw = format!(
                        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                        resp_body.len()
                    );
                    let _ = stream.write_all(raw.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        format!("http://{addr}")
    }

    fn recent_iso() -> String {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        unix_to_iso_utc(now - 3600)
    }

    #[tokio::test]
    async fn microsoft_delta_sync_nextlink_removal_410_and_offline() {
        let dir = temp_dir("ms_delta");
        let mirror = AccountMirror::open_or_create(&dir, "acct-ms", "alice@outlook.com", "Alice", 12)
            .expect("open mirror");
        let host = TestMirrorHost {
            mirror: Mutex::new(mirror),
        };
        let account = AccountConfig {
            id: "acct-ms".into(),
            provider: AccountProvider::Microsoft,
            email: "alice@outlook.com".into(),
            display_name: "Alice".into(),
            pst_path: None,
            read_only: false,
            enabled: true,
            sync_months: 12,
            auto_check_minutes: 5,
        };

        let phase = Arc::new(std::sync::atomic::AtomicUsize::new(1));
        let base_holder: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));
        let ph = Arc::clone(&phase);
        let bh = Arc::clone(&base_holder);
        let recv_ts = recent_iso();

        let base_url = spawn_scripted_http(move |method, path, _body| {
            let p = ph.load(std::sync::atomic::Ordering::SeqCst);
            let base = bh.lock().unwrap().clone();
            if method == "GET" && path.starts_with("/me/mailFolders?") {
                return (
                    200,
                    json!({
                        "value": [
                            { "id": "f-inbox", "displayName": "Inbox", "totalItemCount": 2, "unreadItemCount": 1 },
                            { "id": "f-deleted", "displayName": "Deleted Items", "totalItemCount": 0, "unreadItemCount": 0 }
                        ]
                    })
                    .to_string(),
                );
            }
            if path.contains("/mailFolders/f-deleted/messages/delta") {
                return (
                    200,
                    json!({
                        "value": [],
                        "@odata.deltaLink": format!("{base}/delta/deleted-1")
                    })
                    .to_string(),
                );
            }
            if path.contains("/mailFolders/f-inbox/messages/delta") {
                return (
                    200,
                    json!({
                        "value": [{
                            "id": "m-1",
                            "internetMessageId": "<m1@example.com>",
                            "subject": "Page 1 Msg",
                            "from": { "emailAddress": { "name": "Bob", "address": "bob@example.com" } },
                            "toRecipients": [{ "emailAddress": { "name": "Alice", "address": "alice@outlook.com" } }],
                            "receivedDateTime": recv_ts,
                            "sentDateTime": recv_ts,
                            "isRead": true,
                            "hasAttachments": false,
                            "body": { "contentType": "html", "content": "<p>First page</p>" }
                        }],
                        "@odata.nextLink": format!("{base}/delta/inbox-page2")
                    })
                    .to_string(),
                );
            }
            if path == "/delta/inbox-page2" {
                return (
                    200,
                    json!({
                        "value": [{
                            "id": "m-2",
                            "internetMessageId": "<m2@example.com>",
                            "subject": "Page 2 Msg",
                            "from": { "emailAddress": { "name": "Carol", "address": "carol@example.com" } },
                            "toRecipients": [{ "emailAddress": { "name": "Alice", "address": "alice@outlook.com" } }],
                            "receivedDateTime": recv_ts,
                            "sentDateTime": recv_ts,
                            "isRead": false,
                            "hasAttachments": false,
                            "body": { "contentType": "html", "content": "<p>Second page</p>" }
                        }],
                        "@odata.deltaLink": format!("{base}/delta/inbox-final")
                    })
                    .to_string(),
                );
            }
            if path == "/delta/inbox-final" {
                if p == 2 {
                    return (
                        200,
                        json!({
                            "value": [
                                { "id": "m-1", "@removed": { "reason": "deleted" } },
                                {
                                    "id": "m-3",
                                    "internetMessageId": "<m3@example.com>",
                                    "subject": "New Unread Msg",
                                    "from": { "emailAddress": { "name": "Dan", "address": "dan@example.com" } },
                                    "toRecipients": [{ "emailAddress": { "name": "Alice", "address": "alice@outlook.com" } }],
                                    "receivedDateTime": recv_ts,
                                    "sentDateTime": recv_ts,
                                    "isRead": false,
                                    "hasAttachments": false,
                                    "body": { "contentType": "html", "content": "<p>Fresh mail</p>" }
                                }
                            ],
                            "@odata.deltaLink": format!("{base}/delta/inbox-v2")
                        })
                        .to_string(),
                    );
                }
                return (410, json!({ "error": { "code": "SyncStateNotFound" } }).to_string());
            }
            if path == "/delta/inbox-v2" {
                return (410, json!({ "error": { "code": "SyncStateNotFound" } }).to_string());
            }
            if path.contains("/messages?") && path.contains("f-inbox") {
                return (200, json!({ "value": [{ "id": "m-1" }, { "id": "m-2" }] }).to_string());
            }
            if path.contains("/messages?") || path.contains("/calendarView") || path.contains("/contacts") {
                return (200, json!({ "value": [] }).to_string());
            }
            if path == "/delta/deleted-1" {
                return (
                    200,
                    json!({ "value": [], "@odata.deltaLink": format!("{base}/delta/deleted-1") })
                        .to_string(),
                );
            }
            (200, json!({ "value": [] }).to_string())
        })
        .await;
        *base_holder.lock().unwrap() = base_url.clone();

        let graph = GraphClient::with_base_url(&base_url).expect("graph client");

        // Pass 1: nextLink paging imports both m-1 and m-2 and saves delta token
        let out1 = sync_microsoft_account_with_client(&account, &host, "tok", &graph)
            .await
            .expect("pass 1 sync");
        assert_eq!(out1.summary.imported, 2);
        assert!(out1.new_unread_inbox_nids.is_empty(), "initial sync must not ring new-mail badge");
        let saved_tok = host
            .with_mirror(|m| {
                m.sync_db()
                    .list_folders()
                    .unwrap()
                    .into_iter()
                    .find(|f| f.remote_id == "f-inbox")
                    .and_then(|f| f.delta_token)
            })
            .unwrap();
        assert!(
            saved_tok.as_deref().unwrap_or("").starts_with("delta:"),
            "expected saved delta token, got {saved_tok:?}"
        );

        // Pass 2: incremental delta removes m-1 and imports unread m-3 (reported in new_unread_inbox_nids)
        phase.store(2, std::sync::atomic::Ordering::SeqCst);
        let out2 = sync_microsoft_account_with_client(&account, &host, "tok", &graph)
            .await
            .expect("pass 2 sync");
        assert_eq!(out2.summary.imported, 1);
        assert_eq!(out2.new_unread_inbox_nids.len(), 1);
        let mapped_ids: Vec<String> = host
            .with_mirror(|m| {
                let mut ids = m
                    .sync_db()
                    .list_message_ids_in_folder("f-inbox", 0)
                    .unwrap();
                ids.sort();
                ids
            })
            .unwrap();
        assert_eq!(mapped_ids, vec!["m-2", "m-3"]);

        // Pass 3: 410 Gone clears the stale delta token cleanly without losing local mail
        phase.store(3, std::sync::atomic::Ordering::SeqCst);
        let _out3 = sync_microsoft_account_with_client(&account, &host, "tok", &graph)
            .await
            .expect("pass 3 handles 410 per folder cleanly");
        let cleared_tok = host
            .with_mirror(|m| {
                m.sync_db()
                    .list_folders()
                    .unwrap()
                    .into_iter()
                    .find(|f| f.remote_id == "f-inbox")
                    .and_then(|f| f.delta_token)
            })
            .unwrap();
        assert!(cleared_tok.is_none(), "410 must clear stale delta token for next full round");

        // Pass 4: offline (unreachable loopback port) fails fast cleanly without corrupting mirror
        let dead = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_addr = dead.local_addr().unwrap();
        drop(dead);
        let offline_graph = GraphClient::with_base_url(format!("http://{dead_addr}")).unwrap();
        assert!(
            sync_microsoft_account_with_client(&account, &host, "tok", &offline_graph)
                .await
                .is_err()
        );
        let still_there = host
            .with_mirror(|m| m.sync_db().list_message_ids_in_folder("f-inbox", 0).unwrap().len())
            .unwrap();
        assert_eq!(still_there, 2, "offline error must preserve local mirror messages");

        drop(host);
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn microsoft_outbox_detached_push_rebinds_moved_id_and_survives_offline() {
        let dir = temp_dir("ms_outbox");
        let mut mirror =
            AccountMirror::open_or_create(&dir, "acct-ms", "alice@outlook.com", "Alice", 12)
                .expect("mirror");
        mirror
            .ensure_folder_mapping("f-inbox", "Inbox", None, oo_domain::FolderRole::Inbox)
            .unwrap();
        mirror
            .ensure_folder_mapping("f-archive", "Archive", None, oo_domain::FolderRole::Archive)
            .unwrap();
        mirror
            .apply_remote_messages(
                "f-inbox",
                &[oo_mirror::RemoteMirrorMessage {
                    remote_id: "m-orig".into(),
                    internet_message_id: Some("<orig@example.com>".into()),
                    etag: None,
                    subject: "Move Me".into(),
                    sender_name: "Bob".into(),
                    sender_email: "bob@example.com".into(),
                    transport_headers: None,
                    importance: 1,
                    received_unix: 1_765_000_000,
                    sent_unix: 1_765_000_000,
                    is_read: false,
                    flag_status: FlagStatus::None,
                    size_bytes: 128,
                    body_html: Some("<p>hi</p>".into()),
                    body_text: Some("hi".into()),
                    recipients: Vec::new(),
                    attachments: Vec::new(),
                }],
                false,
            )
            .unwrap();
        let nid = mirror
            .sync_db()
            .get_message_by_remote_id("m-orig")
            .unwrap()
            .unwrap()
            .pst_nid;
        mirror.local_move_messages(&[nid], "f-archive").unwrap();
        let pending = mirror.pending_ops(20).unwrap();
        assert_eq!(pending.len(), 1);

        let account = AccountConfig {
            id: "acct-ms".into(),
            provider: AccountProvider::Microsoft,
            email: "alice@outlook.com".into(),
            display_name: "Alice".into(),
            pst_path: None,
            read_only: false,
            enabled: true,
            sync_months: 12,
            auto_check_minutes: 5,
        };

        // 1. Offline: fails cleanly, pending op stays queued
        let dead = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_url = format!("http://{}", dead.local_addr().unwrap());
        drop(dead);
        assert!(
            push_pending_ops_detached_with_base_urls(&account, &pending, "tok", Some(&dead_url), None)
                .await
                .is_err()
        );
        assert_eq!(mirror.pending_ops(20).unwrap().len(), 1);

        // 2. Online: $batch /move returns reassigned Graph ID "m-moved-new"
        let base_url = spawn_scripted_http(|method, path, body| {
            if method == "POST" && path == "/$batch" {
                let req: Value = serde_json::from_str(body).unwrap_or_default();
                let req_id = req["requests"][0]["id"].as_str().unwrap_or("1").to_string();
                return (
                    200,
                    json!({
                        "responses": [{
                            "id": req_id,
                            "status": 201,
                            "body": { "id": "m-moved-new" }
                        }]
                    })
                    .to_string(),
                );
            }
            (404, "{}".into())
        })
        .await;

        let outcomes = push_pending_ops_detached_with_base_urls(
            &account,
            &pending,
            "tok",
            Some(&base_url),
            None,
        )
        .await
        .expect("detached push ok");
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].1.as_deref(), Some("m-orig"));
        assert_eq!(outcomes[0].2.as_ref().unwrap().as_deref(), Some("m-moved-new"));

        drop(mirror);
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn google_sync_full_pass_history_incremental_and_expired_fallback() {
        let dir = temp_dir("gm_sync");
        let mirror =
            AccountMirror::open_or_create(&dir, "acct-gm", "alice@gmail.com", "Alice Gmail", 12)
                .expect("open mirror");
        let host = TestMirrorHost {
            mirror: Mutex::new(mirror),
        };
        let account = AccountConfig {
            id: "acct-gm".into(),
            provider: AccountProvider::Google,
            email: "alice@gmail.com".into(),
            display_name: "Alice Gmail".into(),
            pst_path: None,
            read_only: false,
            enabled: true,
            sync_months: 12,
            auto_check_minutes: 5,
        };

        let phase = Arc::new(std::sync::atomic::AtomicUsize::new(1));
        let ph = Arc::clone(&phase);
        let now_ms = (SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            - 1800)
            * 1000;
        let b64_body = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode("<p>Hello Gmail</p>");

        let base_url = spawn_scripted_http(move |_method, path, _body| {
            let p = ph.load(std::sync::atomic::Ordering::SeqCst);
            if path.ends_with("/users/me/labels") {
                return (
                    200,
                    json!({
                        "labels": [
                            { "id": "INBOX", "name": "INBOX", "type": "system" },
                            { "id": "Label_Work", "name": "Work", "type": "user" }
                        ]
                    })
                    .to_string(),
                );
            }
            if path.ends_with("/users/me/profile") {
                let hid = if p == 1 { "100" } else { "200" };
                return (
                    200,
                    json!({ "emailAddress": "alice@gmail.com", "historyId": hid }).to_string(),
                );
            }
            if path.contains("/users/me/history?") {
                if p == 2 {
                    return (
                        200,
                        json!({
                            "historyId": "105",
                            "history": [{
                                "id": "105",
                                "messagesAdded": [{
                                    "message": { "id": "g-2", "labelIds": ["INBOX", "UNREAD"] }
                                }]
                            }]
                        })
                        .to_string(),
                    );
                }
                // Phase 3: expired historyId -> 404 forces full-pass reconciliation
                return (404, json!({ "error": { "code": 404, "message": "Not Found" } }).to_string());
            }
            if path.contains("/users/me/messages?") {
                if path.contains("labelIds=INBOX") {
                    let list = if p == 1 {
                        json!([{ "id": "g-1" }])
                    } else {
                        json!([{ "id": "g-1" }, { "id": "g-2" }])
                    };
                    return (200, json!({ "messages": list }).to_string());
                }
                if path.contains("labelIds=Label_Work") {
                    return (200, json!({ "messages": [{ "id": "g-1" }] }).to_string());
                }
                return (200, json!({ "messages": [] }).to_string());
            }
            if path.contains("/users/me/messages/g-1") {
                return (
                    200,
                    json!({
                        "id": "g-1",
                        "labelIds": ["INBOX", "Label_Work"],
                        "internalDate": now_ms.to_string(),
                        "payload": {
                            "mimeType": "text/html",
                            "headers": [
                                { "name": "From", "value": "Boss <boss@work.example>" },
                                { "name": "To", "value": "alice@gmail.com" },
                                { "name": "Subject", "value": "Multi-label Project" },
                                { "name": "Message-ID", "value": "<g1@work.example>" }
                            ],
                            "body": { "data": b64_body }
                        }
                    })
                    .to_string(),
                );
            }
            if path.contains("/users/me/messages/g-2") {
                return (
                    200,
                    json!({
                        "id": "g-2",
                        "labelIds": ["INBOX", "UNREAD"],
                        "internalDate": now_ms.to_string(),
                        "payload": {
                            "mimeType": "text/html",
                            "headers": [
                                { "name": "From", "value": "Friend <friend@example.com>" },
                                { "name": "To", "value": "alice@gmail.com" },
                                { "name": "Subject", "value": "History Added Mail" },
                                { "name": "Message-ID", "value": "<g2@example.com>" }
                            ],
                            "body": { "data": b64_body }
                        }
                    })
                    .to_string(),
                );
            }
            (200, json!({}).to_string())
        })
        .await;

        let gmail = GmailClient::with_base_url(&base_url).expect("gmail client");

        // Pass 1: full pass creates 2 label copies of g-1 (INBOX + Work) and saves historyId=100
        let out1 = sync_google_account_with_client(&account, &host, "tok", &gmail)
            .await
            .expect("gmail pass 1");
        assert_eq!(out1.summary.imported, 2);
        let h1 = host
            .with_mirror(|m| m.sync_db().get_meta(oo_mirror::GMAIL_HISTORY_META).unwrap())
            .unwrap();
        assert_eq!(h1.as_deref(), Some("100"));

        // Pass 2: incremental history imports unread g-2 and advances historyId to 105
        phase.store(2, std::sync::atomic::Ordering::SeqCst);
        let out2 = sync_google_account_with_client(&account, &host, "tok", &gmail)
            .await
            .expect("gmail pass 2");
        assert_eq!(out2.summary.imported, 1);
        assert_eq!(out2.new_unread_inbox_nids.len(), 1);
        let h2 = host
            .with_mirror(|m| m.sync_db().get_meta(oo_mirror::GMAIL_HISTORY_META).unwrap())
            .unwrap();
        assert_eq!(h2.as_deref(), Some("105"));

        // Pass 3: expired history (404) falls back to full pass and updates historyId to 200
        phase.store(3, std::sync::atomic::Ordering::SeqCst);
        let _out3 = sync_google_account_with_client(&account, &host, "tok", &gmail)
            .await
            .expect("gmail pass 3 fallback");
        let h3 = host
            .with_mirror(|m| m.sync_db().get_meta(oo_mirror::GMAIL_HISTORY_META).unwrap())
            .unwrap();
        assert_eq!(h3.as_deref(), Some("200"));

        drop(host);
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn microsoft_fast_inbox_refresh_applies_delta_removals_and_new_mail() {
        let dir = temp_dir("ms_fast_inbox_delta");
        let pst = dir.join("fast-ms.pst");
        let mirror =
            AccountMirror::open_or_create(&pst, "acct-fast-ms", "user@hotmail.com", "Hotmail", 12)
                .expect("open mirror");
        let host = TestMirrorHost {
            mirror: Mutex::new(mirror),
        };
        let account = AccountConfig {
            id: "acct-fast-ms".into(),
            provider: AccountProvider::Microsoft,
            email: "user@hotmail.com".into(),
            display_name: "Hotmail".into(),
            pst_path: None,
            read_only: false,
            enabled: true,
            sync_months: 12,
            auto_check_minutes: 5,
        };

        let base_url_slot: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));
        let base_for_srv = Arc::clone(&base_url_slot);
        let base_url = spawn_scripted_http(move |_method, path, _body| {
            let base = base_for_srv.lock().unwrap().clone();
            if path.starts_with("/me/mailFolders?") {
                return (
                    200,
                    json!({ "value": [{ "id": "f-inbox", "displayName": "Inbox" }] }).to_string(),
                );
            }
            if path.contains("/me/mailFolders/f-inbox/messages/delta")
                && !path.contains("tok=d1")
            {
                return (
                    200,
                    json!({
                        "value": [{
                            "id": "m-old",
                            "parentFolderId": "f-inbox",
                            "internetMessageId": "<old@hotmail.com>",
                            "subject": "Old Stale Email",
                            "receivedDateTime": "2026-12-20T10:00:00Z",
                            "isRead": true
                        }],
                        "@odata.deltaLink": format!("{base}/me/mailFolders/f-inbox/messages/delta?tok=d1")
                    })
                    .to_string(),
                );
            }
            if path.contains("tok=d1") {
                return (
                    200,
                    json!({
                        "value": [
                            { "id": "m-old", "@removed": { "reason": "deleted" } },
                            {
                                "id": "m-new",
                                "parentFolderId": "f-inbox",
                                "internetMessageId": "<new@hotmail.com>",
                                "subject": "Brand New Email",
                                "receivedDateTime": "2026-12-26T08:30:00Z",
                                "isRead": false
                            }
                        ],
                        "@odata.deltaLink": format!("{base}/me/mailFolders/f-inbox/messages/delta?tok=d2")
                    })
                    .to_string(),
                );
            }
            if path.contains("/messages?") && path.contains("f-inbox") {
                return (200, json!({ "value": [{ "id": "m-old" }] }).to_string());
            }
            if path.contains("/me/messages/m-old") {
                return (
                    200,
                    json!({
                        "id": "m-old",
                        "parentFolderId": "f-inbox",
                        "internetMessageId": "<old@hotmail.com>",
                        "subject": "Old Stale Email",
                        "receivedDateTime": "2026-12-20T10:00:00Z",
                        "isRead": true,
                        "body": { "contentType": "text", "content": "old body" }
                    })
                    .to_string(),
                );
            }
            if path.contains("/me/messages/m-new") {
                return (
                    200,
                    json!({
                        "id": "m-new",
                        "parentFolderId": "f-inbox",
                        "internetMessageId": "<new@hotmail.com>",
                        "subject": "Brand New Email",
                        "receivedDateTime": "2026-12-26T08:30:00Z",
                        "isRead": false,
                        "body": { "contentType": "text", "content": "new body" }
                    })
                    .to_string(),
                );
            }
            (200, json!({ "value": [] }).to_string())
        })
        .await;
        *base_url_slot.lock().unwrap() = base_url.clone();

        let graph = GraphClient::with_base_url(&base_url).expect("graph client");

        // Initial full sync populates m-old and stores DELTA_DONE token d1
        let init = sync_microsoft_account_with_client(&account, &host, "tok", &graph)
            .await
            .expect("initial ms sync");
        assert_eq!(init.summary.imported, 1);

        // Fast Inbox refresh immediately applies both the removal of m-old AND addition of m-new
        let fast = refresh_microsoft_inbox_with_client(&host, "tok", &graph)
            .await
            .expect("fast ms inbox refresh");
        assert_eq!(fast.imported, 1);
        assert_eq!(fast.removed, 1);
        assert!(fast.any_changes());
        assert_eq!(fast.new_unread_nids.len(), 1);

        let (has_old, has_new) = host
            .with_mirror(|m| {
                (
                    m.sync_db().get_message_by_remote_id("m-old").unwrap().is_some(),
                    m.sync_db().get_message_by_remote_id("m-new").unwrap().is_some(),
                )
            })
            .unwrap();
        assert!(!has_old, "stale m-old should be removed during fast inbox refresh");
        assert!(has_new, "new m-new should be imported during fast inbox refresh");

        drop(host);
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn google_fast_inbox_refresh_applies_history_removals_and_new_mail() {
        let dir = temp_dir("gm_fast_inbox_hist");
        let pst = dir.join("fast-gm.pst");
        let mirror =
            AccountMirror::open_or_create(&pst, "acct-fast-gm", "alice@gmail.com", "Gmail", 12)
                .expect("open mirror");
        let host = TestMirrorHost {
            mirror: Mutex::new(mirror),
        };
        let account = AccountConfig {
            id: "acct-fast-gm".into(),
            provider: AccountProvider::Google,
            email: "alice@gmail.com".into(),
            display_name: "Gmail".into(),
            pst_path: None,
            read_only: false,
            enabled: true,
            sync_months: 12,
            auto_check_minutes: 5,
        };

        let now_ms = (SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            - 1800)
            * 1000;
        let b64_body = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode("<p>Hi</p>");
        let phase = Arc::new(std::sync::atomic::AtomicUsize::new(1));
        let ph = Arc::clone(&phase);

        let base_url = spawn_scripted_http(move |_method, path, _body| {
            let p = ph.load(std::sync::atomic::Ordering::SeqCst);
            if path.ends_with("/users/me/labels") {
                return (
                    200,
                    json!({ "labels": [{ "id": "INBOX", "name": "INBOX", "type": "system" }] })
                        .to_string(),
                );
            }
            if path.ends_with("/users/me/profile") {
                return (
                    200,
                    json!({ "emailAddress": "alice@gmail.com", "historyId": "100" }).to_string(),
                );
            }
            if path.contains("/users/me/history?") {
                return (
                    200,
                    json!({
                        "historyId": "105",
                        "history": [{
                            "id": "105",
                            "messagesDeleted": [{ "message": { "id": "g-old" } }],
                            "messagesAdded": [{ "message": { "id": "g-new", "labelIds": ["INBOX", "UNREAD"] } }]
                        }]
                    })
                    .to_string(),
                );
            }
            if path.contains("/users/me/messages?") {
                if path.contains("labelIds=INBOX") {
                    return (200, json!({ "messages": [{ "id": "g-old" }] }).to_string());
                }
                return (200, json!({ "messages": [] }).to_string());
            }
            if path.contains("/users/me/messages/g-old") {
                if p == 2 {
                    return (
                        404,
                        json!({ "error": { "code": 404, "message": "Not Found" } }).to_string(),
                    );
                }
                return (
                    200,
                    json!({
                        "id": "g-old",
                        "labelIds": ["INBOX"],
                        "internalDate": now_ms.to_string(),
                        "payload": {
                            "mimeType": "text/html",
                            "headers": [
                                { "name": "From", "value": "Old <old@example.com>" },
                                { "name": "To", "value": "alice@gmail.com" },
                                { "name": "Subject", "value": "Old Stale Gmail" },
                                { "name": "Message-ID", "value": "<gold@example.com>" }
                            ],
                            "body": { "data": b64_body }
                        }
                    })
                    .to_string(),
                );
            }
            if path.contains("/users/me/messages/g-new") {
                return (
                    200,
                    json!({
                        "id": "g-new",
                        "labelIds": ["INBOX", "UNREAD"],
                        "internalDate": now_ms.to_string(),
                        "payload": {
                            "mimeType": "text/html",
                            "headers": [
                                { "name": "From", "value": "New <new@example.com>" },
                                { "name": "To", "value": "alice@gmail.com" },
                                { "name": "Subject", "value": "Fresh Gmail" },
                                { "name": "Message-ID", "value": "<gnew@example.com>" }
                            ],
                            "body": { "data": b64_body }
                        }
                    })
                    .to_string(),
                );
            }
            (200, json!({}).to_string())
        })
        .await;

        let gmail = GmailClient::with_base_url(&base_url).expect("gmail client");

        // Initial full sync imports g-old and saves historyId=100
        let init = sync_google_account_with_client(&account, &host, "tok", &gmail)
            .await
            .expect("initial gmail sync");
        assert_eq!(init.summary.imported, 1);

        // Fast Inbox refresh applies Gmail history: removes g-old and imports unread g-new
        phase.store(2, std::sync::atomic::Ordering::SeqCst);
        let fast = refresh_google_inbox_with_client(&host, "tok", &gmail)
            .await
            .expect("fast gmail refresh");
        assert_eq!(fast.imported, 1);
        assert_eq!(fast.removed, 1);
        assert!(fast.any_changes());
        assert_eq!(fast.new_unread_nids.len(), 1);

        let (old_rows, new_rows, hist) = host
            .with_mirror(|m| {
                (
                    m.sync_db().list_messages_with_base_id("g-old").unwrap(),
                    m.sync_db().list_messages_with_base_id("g-new").unwrap(),
                    m.sync_db().get_meta(oo_mirror::GMAIL_HISTORY_META).unwrap(),
                )
            })
            .unwrap();
        assert!(old_rows.is_empty(), "stale g-old should be removed during fast inbox refresh");
        assert_eq!(new_rows.len(), 1, "new g-new should be imported during fast inbox refresh");
        assert_eq!(hist.as_deref(), Some("105"));

        drop(host);
        let _ = fs::remove_dir_all(&dir);
    }
}
