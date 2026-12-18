use crate::*;

#[tauri::command]
pub fn list_accounts(state: State<'_, AppState>) -> Vec<AccountConfig> {
    lock_recover(&state.settings).accounts.clone()
}

#[tauri::command]
pub fn get_account_auth_states(state: State<'_, AppState>) -> Vec<AccountAuthState> {
    lock_recover(&state.auth_tracker).snapshot()
}

#[tauri::command]
pub fn get_oauth_config_status(state: State<'_, AppState>) -> OAuthConfigStatus {
    lock_recover(&state.oauth_config).to_status(&state.config_files.oauth_rust)
}

#[tauri::command]
pub fn save_oauth_config(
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

pub fn non_empty_opt(s: &str) -> Option<String> {
    let t = s.trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

#[tauri::command]
pub async fn start_oauth_signin(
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

    clear_account_auth_expired(&app, &state, &account.id);
    let _ = app.emit("accounts-updated", &account.id);
    log_app_event(
        &app,
        &state,
        "ok",
        "auth",
        format!("Signed in to {} ({:?}).", account.email, account.provider),
    );
    Ok(account)
}

#[tauri::command]
pub fn mount_all_stores(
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
                log_app_event(
                    &app,
                    &state,
                    "err",
                    "store",
                    format!("Failed to mount account mirror '{}': {err}", account.email),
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
    if !state
        .startup_inbox_refresh_started
        .swap(true, Ordering::AcqRel)
    {
        commands::scheduler::spawn_startup_inbox_refresh(app.clone());
    }
    Ok(trees)
}

#[tauri::command]
pub fn list_mounted_stores(state: State<'_, AppState>) -> Vec<MountedStoreTree> {
    let mut trees = lock_recover(&state.stores).build_tree_list();
    sort_store_trees(&mut trees, &state);
    trees
}

/// Puts each store's folders in folder-pane order (saved drag order, well-known folders, name) so the frontend
/// only has to walk the tree.
pub fn sort_store_trees(trees: &mut [MountedStoreTree], state: &AppState) {
    let orders = lock_recover(&state.folder_orders);
    for tree in trees.iter_mut() {
        sort_folder_nodes(&mut tree.folders, &tree.store_id, tree.ipm_root, true, &orders);
    }
}

pub fn sort_folder_nodes(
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

#[tauri::command]
pub fn set_active_store(store_id: String, state: State<'_, AppState>) -> Result<(), String> {
    let mut reg = lock_recover(&state.stores);
    if !reg.mounted.contains_key(&store_id) {
        return Err(format!("Store '{store_id}' is not mounted."));
    }
    reg.active_store_id = Some(store_id);
    Ok(())
}

#[tauri::command]
pub fn reorder_stores(store_ids: Vec<String>, state: State<'_, AppState>) -> Result<Vec<MountedStoreTree>, String> {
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
pub fn detach_store(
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
        let same_path = |p: &PathBuf| {
            #[cfg(target_os = "windows")]
            {
                p.to_string_lossy().eq_ignore_ascii_case(&pb.to_string_lossy())
            }
            #[cfg(not(target_os = "windows"))]
            {
                p == &pb
            }
        };
        settings.pinned_pst_paths.retain(|p| !same_path(p));
        settings.editable_pst_paths.retain(|p| !same_path(p));
        settings.store_order.retain(|id| id != &store_id);
        let _ = settings.save_atomic(&state.config_files.settings);
    }
    lock_recover(&state.tray_indicator).remove_store(&store_id);
    state.bump_render_epoch();
    reconcile_tray_indicator(&app, &state);
    let _ = app.emit("store-updated", 0u32);
    Ok(format!("Closed '{}' (file kept on disk).", entry.display_name))
}

#[tauri::command]
pub fn open_account_mirror(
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
pub async fn remove_account(
    account_id: String,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<String, String> {
    let sid = account_store_id(&account_id);
    {
        let mut reg = lock_recover(&state.stores);
        if reg.remove(&sid).is_some() {
            lock_recover(&state.image_cache).clear();
            state.remote_img_cache.clear();
            state.bump_render_epoch();
        }
    }

    let _ = state.token_mgr.delete_tokens(&account_id).await;
    clear_account_auth_expired(&app, &state, &account_id);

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
pub async fn sync_account(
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

    let started = std::time::Instant::now();
    let sync_res = match account.provider {
        AccountProvider::Microsoft => {
            sync_engine::sync_microsoft_account(&account, &host, &token_mgr, &provider_cfg).await
        }
        AccountProvider::Google => {
            sync_engine::sync_google_account(&account, &host, &token_mgr, &provider_cfg).await
        }
        AccountProvider::LocalPst => Err("Local PST accounts do not sync remotely".into()),
    };

    let elapsed_ms = started.elapsed().as_millis();
    let output = match sync_res {
        Ok(out) => {
            clear_account_auth_expired(&app, &state, &account.id);
            let detail = if out.summary.detail.is_empty() {
                format!("Synced {}.", account.email)
            } else {
                out.summary.detail.clone()
            };
            log_app_event(
                &app,
                &state,
                "ok",
                "sync",
                format!("{detail} ({elapsed_ms}ms)"),
            );
            out
        }
        Err(err) => {
            let is_auth = app_log::is_auth_expired_error(&err);
            if is_auth {
                mark_account_auth_expired(&app, &state, &account.id, &err);
            }
            let hint = if is_auth {
                " — sign-in expired; re-sign in via File → Account Information"
            } else {
                ""
            };
            log_app_event(
                &app,
                &state,
                "err",
                "sync",
                format!(
                    "Manual sync failed for {} ({elapsed_ms}ms): {err}{hint}",
                    account.email
                ),
            );
            return Err(err);
        }
    };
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
pub fn create_sample_pst(state: State<'_, AppState>) -> Result<StoreSummary, String> {
    let (path, pst) = sample_pst::create_sample_pst_file().map_err(|e| e.to_string())?;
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
pub fn open_pst_readonly(path: String, state: State<'_, AppState>) -> Result<StoreSummary, String> {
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
pub struct PstRepairReport {
    store_name: String,
    applied: bool,
    check: CheckReport,
    verify: VerifyReport,
    fix: Option<FixReport>,
    check_text: String,
    verify_text: String,
}

#[tauri::command]
pub fn list_data_files(state: State<'_, AppState>) -> Vec<DataFileRow> {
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
pub fn set_default_account(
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
pub fn set_account_sync_window(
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
pub fn reorder_accounts(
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
pub fn create_new_pst(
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
pub fn open_pst_by_path(path: String, state: State<'_, AppState>) -> Result<StoreSummary, String> {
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
pub async fn set_pst_editable_mode(
    store_id: String,
    allow_editing: bool,
    create_backup: Option<bool>,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<String, String> {
    let (pb, display_name, path_str) = {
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
        // Drop old handle before releasing `state.stores` so the OS file handle is closed
        // before any `.bak` copy or writable reopen, while keeping other stores unblocked!
        drop(entry);
        (pb, display_name, path_str)
    };

    enum ReopenOutcome {
        Ok(Box<Pst>, String),
        Err(String, Option<Box<Pst>>),
    }

    let want_backup = allow_editing && create_backup.unwrap_or(true);
    let pb_work = pb.clone();
    let io_res = tauri::async_runtime::spawn_blocking(move || -> ReopenOutcome {
        let mut backup_note = String::new();
        if want_backup {
            let mut bak_os = pb_work.as_os_str().to_os_string();
            bak_os.push(".bak");
            let bak_path = PathBuf::from(bak_os);
            if !bak_path.exists() {
                if let Err(e) = std::fs::copy(&pb_work, &bak_path) {
                    let ro = Pst::open(&pb_work, false).ok().map(Box::new);
                    return ReopenOutcome::Err(
                        format!("Backup copy failed (file left read-only): {e}"),
                        ro,
                    );
                }
                backup_note = format!(" Backup saved to {}.", bak_path.display());
            }
        }
        match Pst::open(&pb_work, allow_editing) {
            Ok(pst) => ReopenOutcome::Ok(Box::new(pst), backup_note),
            Err(err) => {
                let ro = Pst::open(&pb_work, false).ok().map(Box::new);
                ReopenOutcome::Err(
                    format!(
                        "Could not open PST for editing (kept Read-Only — only Unicode-512 PSTs are writable): {err}"
                    ),
                    ro,
                )
            }
        }
    })
    .await
    .map_err(|e| format!("PST edit-mode worker failed: {e}"))?;

    match io_res {
        ReopenOutcome::Ok(pst, backup_note) => {
            {
                let mut reg = lock_recover(&state.stores);
                reg.mounted.insert(
                    store_id.clone(),
                    MountedStore {
                        store_id,
                        display_name: display_name.clone(),
                        path: path_str,
                        kind: "pst".into(),
                        store: OpenStore::RawPst {
                            pst,
                            is_sample: false,
                            allow_editing,
                            _cleanup: SamplePstCleanup(None),
                        },
                    },
                );
            }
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
        ReopenOutcome::Err(err_msg, fallback_ro) => {
            if let Some(ro) = fallback_ro {
                let mut reg = lock_recover(&state.stores);
                reg.mounted.insert(
                    store_id.clone(),
                    MountedStore {
                        store_id,
                        display_name,
                        path: path_str,
                        kind: "pst".into(),
                        store: OpenStore::RawPst {
                            pst: ro,
                            is_sample: false,
                            allow_editing: false,
                            _cleanup: SamplePstCleanup(None),
                        },
                    },
                );
            }
            Err(err_msg)
        }
    }
}

#[tauri::command]
pub fn open_file_location(path: String, app: AppHandle) -> Result<String, String> {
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
pub async fn repair_pst_store(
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
