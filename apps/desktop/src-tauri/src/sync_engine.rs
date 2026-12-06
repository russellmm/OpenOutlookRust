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
use serde::{Deserialize, Serialize};

/// Non-secret summary of configured OAuth client IDs shown in the Accounts UI.
#[derive(Debug, Clone, Serialize)]
pub struct OAuthConfigStatus {
    pub microsoft_client_id: String,
    pub microsoft_tenant: String,
    pub google_client_id: String,
    pub google_has_secret: bool,
    pub config_path: String,
}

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

#[derive(Debug, Clone, Serialize)]
pub struct SyncSummary {
    pub account_id: String,
    pub email: String,
    pub folders_mapped: usize,
    pub imported: usize,
    pub updated: usize,
    pub pushed_ops: usize,
    pub calendar_count: usize,
    pub contacts_count: usize,
    pub detail: String,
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
    /// PST NIDs of brand-new unread Inbox messages imported during this refresh.
    pub new_unread_nids: Vec<u32>,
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

    // 1. Push optimistic local outbox operations via $batch of 20
    let mut pushed_ops = 0usize;
    let ops = host.with_mirror(|m| m.pending_ops(60).map_err(|e| e.to_string()))??;
    if !ops.is_empty() {
        let old_ids: std::collections::HashMap<i64, String> = ops
            .iter()
            .filter_map(|op| op.message_remote_id.clone().map(|rid| (op.id, rid)))
            .collect();
        let results = graph
            .push_pending_ops(&token, &ops, PermanentDeleteGuard::Confirmed)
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
        .list_folders(&token)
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
    let mut new_unread_inbox_nids: Vec<u32> = Vec::new();
    let mut folder_errors: Vec<String> = Vec::new();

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

        let max_pages: usize = if folder.display_name.eq_ignore_ascii_case("inbox") {
            3
        } else {
            1
        };
        let mut next: Option<String> = None;
        let mut pages_pulled = 0usize;

        while pages_pulled < max_pages {
            let page = match graph
                .list_folder_messages_page(&token, &folder.id, next.as_deref(), 50)
                .await
            {
                Ok(p) => p,
                Err(e) => {
                    folder_errors.push(format!("{}: {e}", folder.display_name));
                    break;
                }
            };
            pages_pulled += 1;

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
                                        .get_message_by_internet_message_id(imid)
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
                } else if let Ok(full) = graph.get_message(&token, &stub.id).await {
                    let mut m = full.to_mirror_message();
                    if full.has_attachments.unwrap_or(false) {
                        if let Ok(atts) = graph.list_attachments(&token, &stub.id).await {
                            for att in atts {
                                if att.size > MAX_MIRROR_ATTACHMENT_BYTES {
                                    continue;
                                }
                                if let Some(b64) = att.content_bytes {
                                    if let Ok(data) =
                                        base64::engine::general_purpose::STANDARD.decode(b64.trim())
                                    {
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
                        }
                    }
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
                        if stats.skipped_outside_window > 0 && stats.imported == 0 {
                            break;
                        }
                    }
                    Err(e) => {
                        folder_errors.push(format!("{}: {e}", folder.display_name));
                        break;
                    }
                }
            }

            if page.next_link.is_some() {
                next = page.next_link;
            } else {
                break;
            }
        }
    }
    // 2b. Remove local messages the server no longer has in their folder (moved or deleted in another client, e.g.
    //     Outlook on the web). Done after all folders are pulled, so a moved message is first matched in its new folder.
    //     Only within the sync window, and only for folders whose listing worked; only the local copy is removed.
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let mut removed = 0usize;
    let cutoff = host.with_mirror(|m| oo_mirror::sync_window_cutoff_unix(now_secs, m.sync_months()))?;
    // the server is asked from one day earlier, so a message at the edge of the window is never missed
    let since_iso = (cutoff > 0).then(|| unix_to_iso_utc(cutoff - 86_400));
    for folder in &folders {
        if folder_errors.iter().any(|e| e.starts_with(&format!("{}: ", folder.display_name))) {
            continue;
        }
        let has_local = host.with_mirror(|m| {
            m.sync_db()
                .list_message_ids_in_folder(&folder.id, cutoff)
                .map(|v| !v.is_empty())
                .unwrap_or(false)
        })?;
        if !has_local {
            continue;
        }
        match graph.list_folder_message_ids(&token, &folder.id, since_iso.as_deref()).await {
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

    let warn_note = if folder_errors.is_empty() {
        String::new()
    } else {
        format!(" ({} folder warning(s))", folder_errors.len())
    };

    // 3. Pull Calendar events (past 7 days -> next 60 days) & Contacts
    let start_iso = unix_to_iso_utc(now_secs - 7 * 86_400);
    let end_iso = unix_to_iso_utc(now_secs + 60 * 86_400);
    let calendar_events = graph
        .list_calendar_events(&token, &account.id, &start_iso, &end_iso)
        .await
        .unwrap_or_default();
    let contacts = graph
        .list_contacts(&token, &account.id)
        .await
        .unwrap_or_default();

    let summary = SyncSummary {
        account_id: account.id.clone(),
        email: account.email.clone(),
        folders_mapped: folders.len(),
        imported,
        updated,
        pushed_ops,
        calendar_count: calendar_events.len(),
        contacts_count: contacts.len(),
        detail: format!(
            "Microsoft Graph synced {} folder(s): +{imported} new, {updated} updated, {removed} removed, {pushed_ops} pushed, {} event(s), {} contact(s){warn_note}.",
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

/// Performs a sync pass for a Google / Gmail account into its local `AccountMirror`
/// without ever unmounting the mirror during network I/O.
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

    // 0. Push any queued local optimistic mutations (read/unread, star/flag, move, trash) to Gmail first
    let pushed_ops = push_pending_ops_gmail(&gmail, &token, host).await;

    // Clean up any stale unmapped empty Outlook-default folders (e.g. Sent Items / Junk Email / Drafts)
    // before mapping/renaming Gmail's real labels so there are zero rename collisions.
    host.with_mirror(|mirror| {
        let _ = mirror.cleanup_unmapped_empty_folders();
    })?;

    let labels = gmail
        .list_labels(&token)
        .await
        .map_err(|e| format!("Failed listing Gmail labels: {e}"))?;

    let (mapped_labels, had_initial_sync) = host.with_mirror(|mirror| {
        let mut mapped: Vec<(String, String, bool)> = Vec::new();
        for label in &labels {
            if let Some((display_name, role)) = label.display_name_and_role() {
                if mirror
                    .ensure_folder_mapping(&label.id, &display_name, None, role)
                    .is_ok()
                {
                    let is_user = label.label_type.eq_ignore_ascii_case("user");
                    mapped.push((label.id.clone(), display_name, is_user));
                }
            }
        }
        let _ = mirror.cleanup_unmapped_empty_folders();
        let had_init = mirror_has_initial_sync(mirror);
        (mapped, had_init)
    })?;

    let mapped_count = mapped_labels.len();
    let mut imported = 0usize;
    let mut updated = 0usize;
    let mut new_unread_inbox_nids: Vec<u32> = Vec::new();

    // 1. Sync INBOX (recent 100 + explicit is:unread pass so unread items are never missed or stale)
    let mut inbox_ids: Vec<String> = Vec::new();
    let mut inbox_seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    if let Ok(page) = gmail.list_messages(&token, Some("INBOX"), None, None, 100).await {
        for stub in page.messages {
            if inbox_seen.insert(stub.id.clone()) {
                inbox_ids.push(stub.id);
            }
        }
    }
    if let Ok(unread_page) = gmail
        .list_messages(&token, Some("INBOX"), Some("is:unread"), None, 50)
        .await
    {
        for stub in unread_page.messages {
            if inbox_seen.insert(stub.id.clone()) {
                inbox_ids.push(stub.id);
            }
        }
    }

    let mut inbox_fetched = Vec::new();
    for id in &inbox_ids {
        // Refresh full message for new items AND for recently listed INBOX items so read/unread stays exact
        if let Ok(full) = gmail.get_message_full(&token, id).await {
            inbox_fetched.push(full.to_mirror_message());
        }
    }
    if !inbox_fetched.is_empty() {
        let stats = host.with_mirror(|mirror| {
            mirror
                .apply_remote_messages("INBOX", &inbox_fetched, true)
                .map_err(|e| e.to_string())
        })??;
        imported += stats.imported;
        updated += stats.updated_existing + stats.moved_existing;
        if had_initial_sync {
            new_unread_inbox_nids.extend(stats.imported_unread_nids);
        }
    }

    // 2. Sync other primary Gmail labels (Sent, Drafts, Spam, Trash) and user labels
    for (label_id, _display_name, is_user) in &mapped_labels {
        if label_id == "INBOX" || label_id == "STARRED" || label_id == "IMPORTANT" {
            continue;
        }
        let max_per_label = if *is_user { 20 } else { 40 };
        let Ok(page) = gmail
            .list_messages(&token, Some(label_id), None, None, max_per_label)
            .await
        else {
            continue;
        };

        let missing_ids: Vec<String> = host.with_mirror(|mirror| {
            page.messages
                .iter()
                .filter(|stub| {
                    mirror
                        .sync_db()
                        .get_message_by_remote_id(&stub.id)
                        .ok()
                        .flatten()
                        .is_none()
                })
                .map(|stub| stub.id.clone())
                .collect()
        })?;

        let mut fetched = Vec::new();
        for id in &missing_ids {
            if let Ok(full) = gmail.get_message_full(&token, id).await {
                fetched.push(full.to_mirror_message());
            }
        }
        if !fetched.is_empty() {
            if let Ok(stats) =
                host.with_mirror(|mirror| mirror.apply_remote_messages(label_id, &fetched, true))?
            {
                imported += stats.imported;
                updated += stats.updated_existing + stats.moved_existing;
            }
        }
    }

    let summary = SyncSummary {
        account_id: account.id.clone(),
        email: account.email.clone(),
        folders_mapped: mapped_count,
        imported,
        updated,
        pushed_ops,
        calendar_count: 0,
        contacts_count: 0,
        detail: format!(
            "Gmail synced {mapped_count} label(s): +{imported} new, {updated} updated, {pushed_ops} pushed."
        ),
    };

    let _ = host.with_mirror(|mirror| {
        let _ = mirror.sync_db().set_meta("initial_sync_done", "1");
    });

    Ok(SyncOutput {
        summary,
        calendar_events: Vec::new(),
        contacts: Vec::new(),
        new_unread_inbox_nids,
    })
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
        let Some(ref remote_id) = op.message_remote_id else {
            let _ = host.with_mirror(|mirror| {
                let _ = mirror.mark_op_done(op.id);
            });
            continue;
        };
        let res = match op.payload {
            PendingOpPayload::SetState { read, flag } => {
                let mut add: Vec<&str> = Vec::new();
                let mut remove: Vec<&str> = Vec::new();
                if let Some(is_read) = read {
                    if is_read {
                        remove.push("UNREAD");
                    } else {
                        add.push("UNREAD");
                    }
                }
                if let Some(f) = flag {
                    if f == FlagStatus::Flagged {
                        add.push("STARRED");
                    } else {
                        remove.push("STARRED");
                    }
                }
                if add.is_empty() && remove.is_empty() {
                    Ok(())
                } else {
                    gmail
                        .modify_labels(token, remote_id, &add, &remove)
                        .await
                        .map_err(|e| e.to_string())
                }
            }
            PendingOpPayload::MoveMessage {
                ref dest_folder_remote_id,
            } => {
                if dest_folder_remote_id == "TRASH" {
                    gmail
                        .trash_message(token, remote_id)
                        .await
                        .map_err(|e| e.to_string())
                } else {
                    gmail
                        .modify_labels(token, remote_id, &[dest_folder_remote_id.as_str()], &["INBOX"])
                        .await
                        .map_err(|e| e.to_string())
                }
            }
            PendingOpPayload::DeleteMessage { .. } => gmail
                .trash_message(token, remote_id)
                .await
                .map_err(|e| e.to_string()),
            _ => Ok(()),
        };
        match res {
            Ok(()) => {
                let _ = host.with_mirror(|mirror| {
                    let _ = mirror.mark_op_done(op.id);
                });
                pushed += 1;
            }
            Err(err) => {
                let _ = host.with_mirror(|mirror| {
                    let _ = mirror.mark_op_failed(op.id, &err);
                });
            }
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

    match account.provider {
        AccountProvider::Microsoft => {
            let graph = GraphClient::new().map_err(|e| e.to_string())?;
            let old_ids: std::collections::HashMap<i64, String> = pending
                .iter()
                .filter_map(|op| op.message_remote_id.clone().map(|rid| (op.id, rid)))
                .collect();
            let outcomes = graph
                .push_pending_ops(&token, pending, PermanentDeleteGuard::NotConfirmed)
                .await
                .map_err(|e| e.to_string())?;
            Ok(outcomes
                .into_iter()
                .map(|(op_id, res)| (op_id, old_ids.get(&op_id).cloned(), res))
                .collect())
        }
        AccountProvider::Google => {
            let gmail = GmailClient::new().map_err(|e| e.to_string())?;
            let mut outcomes = Vec::with_capacity(pending.len());
            for op in pending {
                let Some(ref remote_id) = op.message_remote_id else {
                    outcomes.push((op.id, None, Ok(None)));
                    continue;
                };
                let res = match op.payload {
                    PendingOpPayload::SetState { read, flag } => {
                        let mut add: Vec<&str> = Vec::new();
                        let mut remove: Vec<&str> = Vec::new();
                        if let Some(is_read) = read {
                            if is_read {
                                remove.push("UNREAD");
                            } else {
                                add.push("UNREAD");
                            }
                        }
                        if let Some(f) = flag {
                            if f == FlagStatus::Flagged {
                                add.push("STARRED");
                            } else {
                                remove.push("STARRED");
                            }
                        }
                        if add.is_empty() && remove.is_empty() {
                            Ok(())
                        } else {
                            gmail
                                .modify_labels(&token, remote_id, &add, &remove)
                                .await
                                .map_err(|e| e.to_string())
                        }
                    }
                    PendingOpPayload::MoveMessage {
                        ref dest_folder_remote_id,
                    } => {
                        if dest_folder_remote_id == "TRASH" {
                            gmail
                                .trash_message(&token, remote_id)
                                .await
                                .map_err(|e| e.to_string())
                        } else {
                            gmail
                                .modify_labels(
                                    &token,
                                    remote_id,
                                    &[dest_folder_remote_id.as_str()],
                                    &["INBOX"],
                                )
                                .await
                                .map_err(|e| e.to_string())
                        }
                    }
                    PendingOpPayload::DeleteMessage { .. } => gmail
                        .trash_message(&token, remote_id)
                        .await
                        .map_err(|e| e.to_string()),
                    _ => Ok(()),
                };
                outcomes.push((op.id, Some(remote_id.clone()), res.map(|()| None)));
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
                if let Ok(full) = graph.get_message(&token, &stub.id).await {
                    full_msgs.push(full.to_mirror_message());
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
            let missing_ids: Vec<String> = host.with_mirror(|mirror| {
                page.messages
                    .iter()
                    .filter(|stub| {
                        mirror
                            .sync_db()
                            .get_message_by_remote_id(&stub.id)
                            .ok()
                            .flatten()
                            .is_none()
                    })
                    .map(|stub| stub.id.clone())
                    .collect()
            })?;
            let mut fetched = Vec::new();
            for id in &missing_ids {
                if let Ok(full) = gmail.get_message_full(&token, id).await {
                    fetched.push(full.to_mirror_message());
                }
            }
            if fetched.is_empty() {
                return Ok(0);
            }
            let stats = host.with_mirror(|mirror| {
                mirror
                    .apply_remote_messages(&folder.remote_id, &fetched, false)
                    .map_err(|e| e.to_string())
            })??;
            Ok(stats.imported)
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
                if let Ok(full) = graph.get_message(&token, &stub.id).await {
                    let mut m = full.to_mirror_message();
                    if full.has_attachments.unwrap_or(false) {
                        if let Ok(atts) = graph.list_attachments(&token, &stub.id).await {
                            for att in atts {
                                if att.size > MAX_MIRROR_ATTACHMENT_BYTES {
                                    continue;
                                }
                                if let Some(b64) = att.content_bytes {
                                    if let Ok(data) =
                                        base64::engine::general_purpose::STANDARD.decode(b64.trim())
                                    {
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
                        }
                    }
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
            let missing_ids: Vec<String> = host.with_mirror(|mirror| {
                page.messages
                    .iter()
                    .filter(|stub| {
                        mirror
                            .sync_db()
                            .get_message_by_remote_id(&stub.id)
                            .ok()
                            .flatten()
                            .is_none()
                    })
                    .map(|stub| stub.id.clone())
                    .collect()
            })?;
            let mut fetched = Vec::new();
            for id in &missing_ids {
                if let Ok(full) = gmail.get_message_full(&token, id).await {
                    fetched.push(full.to_mirror_message());
                }
            }
            if fetched.is_empty() {
                return Ok(0);
            }
            let stats = host.with_mirror(|mirror| {
                mirror
                    .apply_remote_messages("SENT", &fetched, false)
                    .map_err(|e| e.to_string())
            })??;
            Ok(stats.imported)
        }
        AccountProvider::LocalPst => Ok(0),
    }
}

/// Fast targeted check of just the `Inbox` folder (top 20 newest items, downloading full bodies
/// ONLY for brand-new IDs not yet in `sync_db`) without unmounting the mirror during network I/O.
pub async fn refresh_inbox_remote(
    account: &AccountConfig,
    host: &impl MirrorHost,
    token_mgr: &TokenManager,
    provider_cfg: &OAuthProviderConfig,
) -> Result<InboxRefreshOutput, String> {
    let had_initial_sync = host.with_mirror(|m| mirror_has_initial_sync(m))?;
    let token = token_mgr
        .get_valid_access_token(&account.id, provider_cfg)
        .await
        .map_err(|e| format!("Token refresh failed: {e}"))?;

    match account.provider {
        AccountProvider::Microsoft => {
            let graph = GraphClient::new().map_err(|e| e.to_string())?;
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
            let page = graph
                .list_folder_messages_page(&token, &folder.remote_id, None, 20)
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
                                        .get_message_by_internet_message_id(imid)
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
                if let Ok(full) = graph.get_message(&token, &stub.id).await {
                    let mut m = full.to_mirror_message();
                    if full.has_attachments.unwrap_or(false) {
                        if let Ok(atts) = graph.list_attachments(&token, &stub.id).await {
                            for att in atts {
                                if att.size > MAX_MIRROR_ATTACHMENT_BYTES {
                                    continue;
                                }
                                if let Some(b64) = att.content_bytes {
                                    if let Ok(data) =
                                        base64::engine::general_purpose::STANDARD.decode(b64.trim())
                                    {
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
                        }
                    }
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
                new_unread_nids: if had_initial_sync {
                    stats.imported_unread_nids
                } else {
                    Vec::new()
                },
            })
        }
        AccountProvider::Google => {
            let gmail = GmailClient::new().map_err(|e| e.to_string())?;
            let page = gmail
                .list_messages(&token, Some("INBOX"), None, None, 20)
                .await
                .map_err(|e| e.to_string())?;
            let missing_ids: Vec<String> = host.with_mirror(|mirror| {
                page.messages
                    .iter()
                    .filter(|stub| {
                        mirror
                            .sync_db()
                            .get_message_by_remote_id(&stub.id)
                            .ok()
                            .flatten()
                            .is_none()
                    })
                    .map(|stub| stub.id.clone())
                    .collect()
            })?;
            let mut fetched = Vec::new();
            for id in &missing_ids {
                if let Ok(full) = gmail.get_message_full(&token, id).await {
                    fetched.push(full.to_mirror_message());
                }
            }
            if fetched.is_empty() {
                return Ok(InboxRefreshOutput::default());
            }
            let stats = host.with_mirror(|mirror| {
                mirror
                    .apply_remote_messages("INBOX", &fetched, true)
                    .map_err(|e| e.to_string())
            })??;
            Ok(InboxRefreshOutput {
                imported: stats.imported,
                new_unread_nids: if had_initial_sync {
                    stats.imported_unread_nids
                } else {
                    Vec::new()
                },
            })
        }
        AccountProvider::LocalPst => Ok(InboxRefreshOutput::default()),
    }
}

pub(crate) fn unix_to_iso_utc(unix_secs: i64) -> String {
    let ft = oo_mirror::unix_to_filetime(unix_secs.max(0));
    openpst_rs::filetime_to_iso(ft).unwrap_or_else(|| "2026-01-01T00:00:00Z".into())
}
