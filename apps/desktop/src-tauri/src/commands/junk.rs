use crate::*;

#[tauri::command]
pub fn get_junk_summary(state: State<'_, AppState>) -> JunkListsSummary {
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
pub async fn import_ost_junk_lists(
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
    state.bump_render_epoch();
    Ok(format!(
        "Read-only import from '{}' merged {added} new Safe/Blocked sender/domain entry(ies) (total safe={}, blocked={}).",
        path,
        lists.safe_senders.len() + lists.safe_domains.len(),
        lists.blocked_senders.len() + lists.blocked_domains.len()
    ))
}

#[tauri::command]
pub fn trust_sender(email: String, state: State<'_, AppState>) -> Result<AppSettings, String> {
    let mut settings = lock_recover(&state.settings);
    settings.trust_center.add_trusted_sender(&email);
    settings
        .save_atomic(&state.config_files.settings)
        .map_err(|e| e.to_string())?;
    state.bump_render_epoch();
    Ok(settings.clone())
}

#[tauri::command]
pub fn trust_domain(domain: String, state: State<'_, AppState>) -> Result<AppSettings, String> {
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
    state.bump_render_epoch();
    Ok(settings.clone())
}

#[tauri::command]
pub fn remove_trusted_sender(email: String, state: State<'_, AppState>) -> Result<AppSettings, String> {
    let mut settings = lock_recover(&state.settings);
    settings.trust_center.remove_trusted_sender(&email);
    settings
        .save_atomic(&state.config_files.settings)
        .map_err(|e| e.to_string())?;
    state.bump_render_epoch();
    Ok(settings.clone())
}

#[tauri::command]
pub fn remove_trusted_domain(domain: String, state: State<'_, AppState>) -> Result<AppSettings, String> {
    let mut settings = lock_recover(&state.settings);
    settings.trust_center.remove_trusted_domain(&domain);
    settings
        .save_atomic(&state.config_files.settings)
        .map_err(|e| e.to_string())?;
    state.bump_render_epoch();
    Ok(settings.clone())
}

#[tauri::command]
pub fn mark_sender_safe(email: String, state: State<'_, AppState>) -> Result<String, String> {
    let mut lists = lock_recover(&state.junk_lists);
    lists.add_safe_sender(&email);
    lists
        .save_atomic(&state.config_files.junk_lists)
        .map_err(|e| e.to_string())?;
    state.bump_render_epoch();
    Ok(format!("Added '{email}' to Safe Senders"))
}

#[tauri::command]
pub fn mark_sender_blocked(email: String, state: State<'_, AppState>) -> Result<String, String> {
    let mut lists = lock_recover(&state.junk_lists);
    lists.add_blocked_sender(&email);
    lists
        .save_atomic(&state.config_files.junk_lists)
        .map_err(|e| e.to_string())?;
    state.bump_render_epoch();
    Ok(format!("Added '{email}' to Blocked Senders"))
}

#[derive(Debug, Serialize)]
pub struct JunkOptionsBundle {
    lists: JunkLists,
    keywords: JunkKeywords,
    cleaner: JunkCleanerConfig,
    rule_catalog: &'static [RuleMeta],
    keywords_path: String,
    log_path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SpamCheckHit {
    nid: u32,
    sender: String,
    subject: String,
    score: u32,
    threshold: u32,
    reason: String,
    rules: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SpamCheckResult {
    enabled: bool,
    scanned: usize,
    hits: Vec<SpamCheckHit>,
}

pub(crate) struct CachedSpamCheck {
    pub at: std::time::Instant,
    pub result: SpamCheckResult,
}

#[derive(Debug, Serialize)]
pub struct CleanJunkPreviewItem {
    nid: u32,
    sender: String,
    subject: String,
    received_iso: Option<String>,
    score: u32,
    reason: String,
}

#[derive(Debug, Serialize)]
pub struct CleanJunkPreviewResult {
    store_id: String,
    store_name: String,
    scanned: usize,
    items: Vec<CleanJunkPreviewItem>,
}

pub fn find_folder_by_names(pst: &Pst, names: &[&str]) -> Option<u32> {
    let ipm = pst.ipm_root();
    for name in names {
        if let Ok(nid) = pst.folder_find(ipm, name) {
            return Some(nid);
        }
    }
    None
}

pub fn move_nids_to_named_folder(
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

pub fn spam_exception_key(store_id: &str, msg_nid: u32, internet_id: &str) -> String {
    let clean_id = internet_id.trim();
    if !clean_id.is_empty() {
        format!("{store_id}:imid:{clean_id}")
    } else {
        format!("{store_id}:nid:{msg_nid}")
    }
}

#[tauri::command]
pub fn get_junk_options(state: State<'_, AppState>) -> JunkOptionsBundle {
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
pub fn save_junk_options(lists: JunkLists, state: State<'_, AppState>) -> Result<String, String> {
    lists
        .save_atomic(&state.config_files.junk_lists)
        .map_err(|e| e.to_string())?;
    *lock_recover(&state.junk_lists) = lists;
    state.bump_render_epoch();
    Ok("Saved Junk E-mail Options.".into())
}

#[tauri::command]
pub fn save_junk_cleaner_config(
    mut config: JunkCleanerConfig,
    state: State<'_, AppState>,
) -> Result<JunkCleanerConfig, String> {
    config.clamp();
    config
        .save_atomic(&state.config_files.junk_cleaner)
        .map_err(|e| e.to_string())?;
    *lock_recover(&state.junk_cleaner) = config.clone();
    state.bump_render_epoch();
    Ok(config)
}

#[tauri::command]
pub fn save_junk_keywords(
    keywords: JunkKeywords,
    state: State<'_, AppState>,
) -> Result<String, String> {
    keywords
        .save_atomic(&state.config_files.junk_keywords)
        .map_err(|e| e.to_string())?;
    *lock_recover(&state.junk_keywords) = keywords;
    state.bump_render_epoch();
    Ok("Saved junk keywords & score threshold.".into())
}

#[derive(Debug, Clone, Serialize)]
pub struct AddJunkKeywordsResult {
    pub added: usize,
    pub total: usize,
    pub message: String,
}

/// Message list right-click → "Add Junk Keyword…": append sender phrases to the shared
/// From-line keyword list (duplicates are skipped) and save it.
#[tauri::command]
pub fn add_junk_keywords(
    phrases: Vec<String>,
    state: State<'_, AppState>,
) -> Result<AddJunkKeywordsResult, String> {
    let (added, total) = {
        let mut kw = lock_recover(&state.junk_keywords);
        let mut next = kw.clone();
        let added = next.add_new_phrases(&phrases);
        if added > 0 {
            next.save_atomic(&state.config_files.junk_keywords)
                .map_err(|e| e.to_string())?;
            *kw = next;
        }
        (added, kw.keywords.len())
    };
    if added > 0 {
        lock_recover(&state.spam_check_cache).clear();
        state.bump_render_epoch();
    }
    let message = match added {
        0 => "Those junk keywords are already on the list.".to_string(),
        1 => "Added 1 junk keyword.".to_string(),
        n => format!("Added {n} junk keywords."),
    };
    Ok(AddJunkKeywordsResult { added, total, message })
}

#[tauri::command]
pub fn import_junk_list_txt(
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
    state.bump_render_epoch();
    Ok(format!("Imported {added} new entry(ies) into {list_kind}."))
}

#[tauri::command]
pub fn export_junk_list_txt(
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

pub fn store_own_email(entry: &MountedStore) -> Option<&str> {
    if entry.kind == "account" && entry.display_name.contains('@') {
        Some(entry.display_name.as_str())
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
pub fn evaluate_pst_message(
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
pub fn import_legacy_cleaner_config(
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
pub fn import_original_openoutlook_junk(state: State<'_, AppState>) -> Result<String, String> {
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
pub fn open_junk_keywords_file(state: State<'_, AppState>, app: AppHandle) -> Result<String, String> {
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
pub fn get_junk_cleaner_log(state: State<'_, AppState>) -> Vec<String> {
    read_cleaner_log(&state.config_files.junk_cleaner_log, 200)
}

#[tauri::command]
pub async fn run_inbox_spam_check(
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
    let role_lower = folder_role.to_ascii_lowercase();
    let cache_key = format!("{sid}:{folder_nid}:{role_lower}");
    if !is_force {
        let cache = lock_recover(&state.spam_check_cache);
        if let Some(entry) = cache.get(&cache_key) {
            if entry.at.elapsed() < Duration::from_secs(30) {
                return Ok(entry.result.clone());
            }
        }
    }

    let engine = state.junk_engine();
    let contacts = state.contact_email_set();
    let exceptions = lock_recover(&state.spam_check_state).clone();
    let stores_arc = Arc::clone(&state.stores);
    let sid_bg = sid.clone();

    let result = tauri::async_runtime::spawn_blocking(move || -> Result<SpamCheckResult, String> {
        // Phase 1: briefly lock `stores_arc` only to grab the folder's top 200 NIDs & own address.
        let (own_email_owned, mut rows) = {
            let reg = lock_recover(&stores_arc);
            let entry = reg
                .mounted
                .get(&sid_bg)
                .ok_or_else(|| "Store not found".to_string())?;
            let own = store_own_email(entry).map(str::to_string);
            let rows = entry
                .store
                .pst()
                .messages(folder_nid)
                .map_err(|e| e.to_string())?;
            (own, rows)
        };
        // Evaluate newest 200 messages first (matching OpenOutlook spec)
        rows.sort_by_key(|a| std::cmp::Reverse(a.received.max(a.sent)));
        rows.truncate(200);
        let scanned = rows.len();

        let (rules, use_keywords) = if role_lower == "junk" {
            (&cleaner_cfg.junk_rules, true)
        } else {
            (&cleaner_cfg.inbox_rules, cleaner_cfg.inbox_use_keywords)
        };

        struct SpamSnapshot {
            nid: u32,
            flag_status: i32,
            sender_name: String,
            sender_email: String,
            representing_name: Option<String>,
            representing_email: Option<String>,
            to: String,
            cc: String,
            bcc: Option<String>,
            subject: String,
            headers: Option<String>,
            raw_text: Option<String>,
            raw_html_head: Option<Vec<u8>>,
            importance: i32,
            is_flagged: bool,
        }

        // Phase 2: read in tiny 10-message chunks, releasing `stores_arc` BEFORE running
        // `html_to_text` and the junk rule engine so reading-pane clicks never stall!
        let mut hits = Vec::new();
        for chunk in rows.chunks(10) {
            let mut batch = Vec::with_capacity(chunk.len());
            {
                let reg = lock_recover(&stores_arc);
                let Some(entry) = reg.mounted.get(&sid_bg) else {
                    break;
                };
                let pst = entry.store.pst();
                for row in chunk {
                    let Ok(msg) = pst.open_message(row.nid) else {
                        continue;
                    };
                    let internet_id = msg.str_prop(0x1035).unwrap_or_default();
                    let exc_key = spam_exception_key(&sid_bg, row.nid, &internet_id);
                    if role_lower == "junk" {
                        if exceptions.is_keep_in_junk(&exc_key) {
                            continue;
                        }
                    } else if exceptions.is_not_spam(&exc_key) {
                        continue;
                    }
                    let raw_text = msg
                        .raw_body(openpst_rs::BodyKind::Text)
                        .and_then(|b| (!b.is_empty()).then(|| String::from_utf8_lossy(&b).chars().take(1024).collect()));
                    let raw_html_head = if raw_text.is_none() {
                        msg.raw_body(openpst_rs::BodyKind::Html).map(|mut b| {
                            b.truncate(16 * 1024);
                            b
                        })
                    } else {
                        None
                    };
                    batch.push(SpamSnapshot {
                        nid: row.nid,
                        flag_status: row.flag_status,
                        sender_name: msg.sender_name(),
                        sender_email: msg.sender_email(),
                        representing_name: msg.str_prop(0x0042),
                        representing_email: msg.str_prop(0x0065),
                        to: msg.to(),
                        cc: msg.cc(),
                        bcc: msg.str_prop(0x0E02),
                        subject: msg.subject(),
                        headers: msg.transport_headers(),
                        raw_text,
                        raw_html_head,
                        importance: msg.i64_prop(0x0017, 1) as i32,
                        is_flagged: row.flag_status == 2 || msg.i64_prop(0x1090, 0) == 2,
                    });
                }
            }

            // Evaluate outside `stores_arc` lock!
            for snap in batch {
                let preview: Option<String> = snap.raw_text.or_else(|| {
                    snap.raw_html_head.as_deref().and_then(|h| {
                        openpst_rs::html_to_text(h)
                            .ok()
                            .map(|t| t.chars().take(1024).collect())
                    })
                });
                let verdict = engine.evaluate_with_rules(
                    &MessageInspectInput {
                        sender_name: &snap.sender_name,
                        sender_email: &snap.sender_email,
                        representing_name: snap.representing_name.as_deref(),
                        representing_email: snap.representing_email.as_deref(),
                        to: &snap.to,
                        cc: if snap.cc.trim().is_empty() {
                            None
                        } else {
                            Some(snap.cc.as_str())
                        },
                        bcc: snap.bcc.as_deref(),
                        subject: &snap.subject,
                        transport_headers: snap.headers.as_deref(),
                        body_preview: preview.as_deref(),
                        importance: Some(snap.importance),
                        is_flagged: Some(snap.is_flagged || snap.flag_status == 2),
                        own_address: own_email_owned.as_deref(),
                    },
                    rules,
                    use_keywords,
                    if cleaner_cfg.custom_brands.is_empty() {
                        None
                    } else {
                        Some(cleaner_cfg.custom_brands.as_slice())
                    },
                    Some(&contacts),
                );
                if verdict.action == JunkAction::MarkJunk {
                    hits.push(SpamCheckHit {
                        nid: snap.nid,
                        sender: if snap.sender_email.is_empty() {
                            snap.sender_name
                        } else {
                            snap.sender_email
                        },
                        subject: snap.subject,
                        score: verdict.score,
                        threshold: verdict.threshold,
                        reason: verdict.summary,
                        rules: verdict.matched_rules.into_iter().map(|r| r.id).collect(),
                    });
                }
            }
            std::thread::yield_now();
        }
        Ok(SpamCheckResult {
            enabled: true,
            scanned,
            hits,
        })
    })
    .await
    .map_err(|e| format!("Inbox spam check failed: {e}"))??;

    lock_recover(&state.spam_check_cache).insert(
        cache_key,
        CachedSpamCheck {
            at: std::time::Instant::now(),
            result: result.clone(),
        },
    );
    Ok(result)
}

#[tauri::command]
pub fn record_spam_check_exception(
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
    let res = sc
        .save_atomic(&state.config_files.inbox_spam_check)
        .map_err(|e| e.to_string());
    drop(sc);
    lock_recover(&state.spam_check_cache).clear();
    res
}

#[tauri::command]
pub async fn preview_clean_junk(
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
pub fn execute_clean_junk(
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
pub fn junk_action_message(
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
    state.bump_render_epoch();
    reconcile_tray_indicator(&app, &state);
    append_cleaner_log(&state.config_files.junk_cleaner_log, &message);
    let _ = app.emit("store-updated", 0u32);
    Ok(ActionResult {
        ok: true,
        simulated: false,
        message,
    })
}
