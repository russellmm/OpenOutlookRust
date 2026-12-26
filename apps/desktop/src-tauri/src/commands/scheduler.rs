use crate::*;

/// Runs a two-phase startup sync across all mounted cloud accounts right after store mounting:
/// 1. Fast targeted Inbox sync (incremental Graph delta / Gmail history) so newly arrived emails
///    AND server-side deletions/moves/read changes appear in ~1-3 seconds.
/// 2. Immediate full sync across all remaining folders (plus Calendar, Contacts, and any expired
///    delta/history full reconciliation) so stale local emails in every folder disappear right away
///    instead of waiting 3-5 minutes for the first periodic scheduler tick.
pub fn spawn_startup_inbox_refresh(app: AppHandle) {
    if std::env::var("OPENOUTLOOK_NO_MIRROR").as_deref() == Ok("1") {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let Some(state) = app.try_state::<AppState>() else {
            return;
        };
        let sync_lock = Arc::clone(&state.sync_lock);
        let _sync_guard = sync_lock.lock().await;

        let (accounts, auto_sync_enabled) = {
            let s = lock_recover(&state.settings);
            (s.accounts.clone(), s.options.new_mail_check_enabled)
        };
        if !auto_sync_enabled || accounts.is_empty() {
            return;
        }

        let cloud_accounts: Vec<AccountConfig> = accounts
            .into_iter()
            .filter(|a| matches!(a.provider, AccountProvider::Microsoft | AccountProvider::Google))
            .collect();
        if cloud_accounts.is_empty() {
            return;
        }

        let _ = app.emit("sync-status", "⟳ Checking for new mail…");
        log_app_event(
            &app,
            &state,
            "info",
            "startup",
            format!(
                "Startup Inbox refresh started ({} account(s)).",
                cloud_accounts.len()
            ),
        );

        let mut ok_count: usize = 0;
        let mut err_count: usize = 0;
        let mut auth_expired_emails: Vec<String> = Vec::new();

        // Phase 1: fast Inbox delta/history sync per account (updates UI immediately per account).
        for account in &cloud_accounts {
            let sid = account_store_id(&account.id);
            if !lock_recover(&state.stores).mounted.contains_key(&sid) {
                continue;
            }
            let Ok(provider_cfg) =
                lock_recover(&state.oauth_config).provider_config(account.provider)
            else {
                continue;
            };
            let token_mgr = Arc::clone(&state.token_mgr);
            let host = RegistryMirrorHost {
                stores: &state.stores,
                store_id: sid.clone(),
            };
            let started = std::time::Instant::now();
            match sync_engine::refresh_inbox_remote(account, &host, &token_mgr, &provider_cfg)
                .await
            {
                Ok(refresh_out) => {
                    let ms = started.elapsed().as_millis();
                    ok_count += 1;
                    clear_account_auth_expired(&app, &state, &account.id);
                    if !refresh_out.new_unread_nids.is_empty() {
                        record_new_inbox_mail(
                            &app,
                            &state,
                            &sid,
                            &refresh_out.new_unread_nids,
                        );
                    }
                    if refresh_out.any_changes() {
                        let _ = app.emit("store-updated", 0u32);
                        log_app_event(
                            &app,
                            &state,
                            "ok",
                            "startup",
                            format!(
                                "Startup Inbox refresh for {}: +{} new, {} updated, {} removed ({ms}ms).",
                                account.email,
                                refresh_out.imported,
                                refresh_out.updated,
                                refresh_out.removed,
                            ),
                        );
                    } else {
                        log_app_event(
                            &app,
                            &state,
                            "info",
                            "startup",
                            format!(
                                "Startup Inbox refresh for {}: up to date ({ms}ms).",
                                account.email
                            ),
                        );
                    }
                }
                Err(err) => {
                    let ms = started.elapsed().as_millis();
                    err_count += 1;
                    let is_auth = app_log::is_auth_expired_error(&err);
                    if is_auth {
                        mark_account_auth_expired(&app, &state, &account.id, &err);
                        auth_expired_emails.push(account.email.clone());
                    }
                    let hint = if is_auth {
                        " — sign-in expired; re-sign in via File → Account Information"
                    } else {
                        ""
                    };
                    eprintln!(
                        "[openoutlook] startup inbox refresh for {} skipped/failed: {err}",
                        account.email
                    );
                    log_app_event(
                        &app,
                        &state,
                        "err",
                        "startup",
                        format!(
                            "Startup Inbox refresh failed for {} ({ms}ms): {err}{hint}",
                            account.email
                        ),
                    );
                }
            }
        }

        // Phase 2: immediate startup full sync across all remaining folders, Calendar, and Contacts
        // (skip accounts that already failed with expired auth in Phase 1).
        let mut full_ok: usize = 0;
        let mut full_err: usize = 0;
        let mut full_auth_expired: Vec<String> = Vec::new();
        for account in &cloud_accounts {
            if auth_expired_emails.iter().any(|e| e == &account.email) {
                full_err += 1;
                full_auth_expired.push(account.email.clone());
                continue;
            }
            let sid = account_store_id(&account.id);
            if !lock_recover(&state.stores).mounted.contains_key(&sid) {
                continue;
            }
            let Ok(provider_cfg) =
                lock_recover(&state.oauth_config).provider_config(account.provider)
            else {
                continue;
            };
            let token_mgr = Arc::clone(&state.token_mgr);
            let host = RegistryMirrorHost {
                stores: &state.stores,
                store_id: sid.clone(),
            };
            let _ = app.emit("sync-status", format!("⟳ Syncing {}…", account.email));
            let started = std::time::Instant::now();
            let res = match account.provider {
                AccountProvider::Microsoft => {
                    sync_engine::sync_microsoft_account(account, &host, &token_mgr, &provider_cfg)
                        .await
                }
                AccountProvider::Google => {
                    sync_engine::sync_google_account(account, &host, &token_mgr, &provider_cfg)
                        .await
                }
                AccountProvider::LocalPst => Err("local".into()),
            };
            let ms = started.elapsed().as_millis();
            match res {
                Ok(output) => {
                    full_ok += 1;
                    clear_account_auth_expired(&app, &state, &account.id);
                    let changed = output.summary.imported > 0
                        || output.summary.updated > 0
                        || output.summary.removed > 0;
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
                    record_new_inbox_mail(&app, &state, &sid, &output.new_unread_inbox_nids);
                    let lvl = if changed || output.summary.pushed_ops > 0 {
                        "ok"
                    } else {
                        "info"
                    };
                    log_app_event(
                        &app,
                        &state,
                        lvl,
                        "startup",
                        format!("{} ({ms}ms)", output.summary.detail),
                    );
                    if changed {
                        let _ = app.emit("store-updated", 0u32);
                    }
                }
                Err(err) => {
                    full_err += 1;
                    let is_auth = app_log::is_auth_expired_error(&err);
                    if is_auth {
                        mark_account_auth_expired(&app, &state, &account.id, &err);
                        full_auth_expired.push(account.email.clone());
                    }
                    let hint = if is_auth {
                        " — sign-in expired; re-sign in via File → Account Information"
                    } else {
                        ""
                    };
                    eprintln!(
                        "[openoutlook] startup full sync for {} skipped/failed: {err}",
                        account.email
                    );
                    log_app_event(
                        &app,
                        &state,
                        "err",
                        "startup",
                        format!(
                            "Startup full sync failed for {} ({ms}ms): {err}{hint}",
                            account.email
                        ),
                    );
                }
            }
        }

        let (final_ok, final_err, final_auth) = if full_ok + full_err > 0 {
            (full_ok, full_err, &full_auth_expired)
        } else {
            (ok_count, err_count, &auth_expired_emails)
        };
        let status_msg = app_log::summarize_sync_status(final_ok, final_err, final_auth);
        let _ = app.emit("sync-status", status_msg);
    });
}

/// Spawns the background Tokio outbox-push (every 4s, silent & non-blocking) and periodic mailbox
/// sync (every 3 minutes) unless `OPENOUTLOOK_NO_MIRROR=1` is set.
pub fn spawn_background_sync_scheduler(app: AppHandle) {
    if std::env::var("OPENOUTLOOK_NO_MIRROR").as_deref() == Ok("1") {
        return;
    }
    let rem_app = app.clone();
    tauri::async_runtime::spawn(async move {
        // Dedicated Calendar Reminders poller independent of mailbox sync_lock so due reminders
        // always pop up promptly (first check at ~8s, then every reminder_check_minutes).
        tokio::time::sleep(Duration::from_secs(8)).await;
        let mut last_poll: Option<std::time::Instant> = None;
        loop {
            if let Some(state) = rem_app.try_state::<AppState>() {
                let (show_rem, interval_secs) = {
                    let opts = &lock_recover(&state.settings).options;
                    (
                        opts.show_reminders,
                        u64::from(opts.reminder_check_minutes.clamp(1, 60)) * 60,
                    )
                };
                let due_now = last_poll
                    .map(|t| t.elapsed() >= Duration::from_secs(interval_secs))
                    .unwrap_or(true);
                if show_rem && due_now {
                    last_poll = Some(std::time::Instant::now());
                    let _ = poll_reminders_inner(&rem_app, &state, true).await;
                }
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    });

    tauri::async_runtime::spawn(async move {
        let mut ticks: u64 = 0;
        let mut ticks_since_full_sync: u64 = 0;
        let mut err_cooldown = app_log::ErrorCooldown::new(Duration::from_secs(300));
        let mut last_sync_had_error = false;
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

            let mut full_sync_ok: usize = 0;
            let mut full_sync_err: usize = 0;
            let mut full_auth_expired: Vec<String> = Vec::new();
            let mut fast_ok: usize = 0;
            let mut fast_err: usize = 0;
            let mut fast_auth_expired: Vec<String> = Vec::new();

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
                        let outbox_key = format!("outbox:{}", account.id);
                        match sync_engine::push_pending_ops_detached(
                            &account,
                            &pending,
                            &token_mgr,
                            &provider_cfg,
                        )
                        .await
                        {
                            Ok(outcomes) => {
                                clear_account_auth_expired(&app, &state, &account.id);
                                let mut done_count = 0usize;
                                let mut first_op_err: Option<String> = None;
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
                                                    done_count += 1;
                                                }
                                                Err(err) => {
                                                    if first_op_err.is_none() {
                                                        first_op_err = Some(err.clone());
                                                    }
                                                    let _ = mirror.mark_op_failed(op_id, &err);
                                                }
                                            }
                                        }
                                    }
                                }
                                drop(reg);
                                if let Some(err) = first_op_err {
                                    if err_cooldown.should_log(&outbox_key, &err, std::time::Instant::now()) {
                                        log_app_event(
                                            &app,
                                            &state,
                                            "warn",
                                            "outbox",
                                            format!("Outbox push warning for {}: {err}", account.email),
                                        );
                                    }
                                } else {
                                    let _ = err_cooldown.record_ok(&outbox_key);
                                }
                                if done_count > 0 {
                                    log_app_event(
                                        &app,
                                        &state,
                                        "info",
                                        "outbox",
                                        format!(
                                            "Pushed {done_count} local change(s) for {}.",
                                            account.email
                                        ),
                                    );
                                }
                            }
                            Err(err) => {
                                let is_auth = app_log::is_auth_expired_error(&err);
                                if is_auth {
                                    mark_account_auth_expired(&app, &state, &account.id, &err);
                                }
                                if err_cooldown.should_log(&outbox_key, &err, std::time::Instant::now()) {
                                    let hint = if is_auth {
                                        " — sign-in expired; re-sign in via File → Account Information"
                                    } else {
                                        ""
                                    };
                                    log_app_event(
                                        &app,
                                        &state,
                                        "err",
                                        "outbox",
                                        format!(
                                            "Outbox push failed for {}: {err}{hint}",
                                            account.email
                                        ),
                                    );
                                }
                            }
                        }
                    }

                    // Lightweight 32-second Inbox check (silent unless new messages arrive or an error occurs;
                    // keeps the mirror mounted and interactive throughout network I/O!)
                    if fast_inbox_due && lock_recover(&state.stores).mounted.contains_key(&sid) {
                        let host = RegistryMirrorHost {
                            stores: &state.stores,
                            store_id: sid.clone(),
                        };
                        let inbox_key = format!("inbox:{}", account.id);
                        let started = std::time::Instant::now();
                        match sync_engine::refresh_inbox_remote(
                            &account,
                            &host,
                            &token_mgr,
                            &provider_cfg,
                        )
                        .await
                        {
                            Ok(refresh_out) => {
                                let ms = started.elapsed().as_millis();
                                fast_ok += 1;
                                clear_account_auth_expired(&app, &state, &account.id);
                                if err_cooldown.record_ok(&inbox_key) {
                                    log_app_event(
                                        &app,
                                        &state,
                                        "ok",
                                        "sync",
                                        format!(
                                            "Inbox refresh recovered for {} ({ms}ms).",
                                            account.email
                                        ),
                                    );
                                }
                                if !refresh_out.new_unread_nids.is_empty() {
                                    record_new_inbox_mail(
                                        &app,
                                        &state,
                                        &sid,
                                        &refresh_out.new_unread_nids,
                                    );
                                }
                                if refresh_out.any_changes() {
                                    log_app_event(
                                        &app,
                                        &state,
                                        "ok",
                                        "sync",
                                        format!(
                                            "Inbox check for {}: +{} new, {} updated, {} removed ({ms}ms).",
                                            account.email,
                                            refresh_out.imported,
                                            refresh_out.updated,
                                            refresh_out.removed,
                                        ),
                                    );
                                    let _ = app.emit("store-updated", 0u32);
                                }
                            }
                            Err(err) => {
                                let ms = started.elapsed().as_millis();
                                fast_err += 1;
                                let is_auth = app_log::is_auth_expired_error(&err);
                                if is_auth {
                                    mark_account_auth_expired(&app, &state, &account.id, &err);
                                    fast_auth_expired.push(account.email.clone());
                                }
                                if err_cooldown.should_log(&inbox_key, &err, std::time::Instant::now()) {
                                    let hint = if is_auth {
                                        " — sign-in expired; re-sign in via File → Account Information"
                                    } else {
                                        ""
                                    };
                                    eprintln!(
                                        "[openoutlook] inbox refresh for {} failed: {err}",
                                        account.email
                                    );
                                    log_app_event(
                                        &app,
                                        &state,
                                        "err",
                                        "sync",
                                        format!(
                                            "Inbox refresh failed for {} ({ms}ms): {err}{hint}",
                                            account.email
                                        ),
                                    );
                                }
                            }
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
                let _ = app.emit(
                    "sync-status",
                    format!("⟳ Syncing {}…", account.email),
                );
                let started = std::time::Instant::now();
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
                let ms = started.elapsed().as_millis();
                match res {
                    Ok(output) => {
                        full_sync_ok += 1;
                        clear_account_auth_expired(&app, &state, &account.id);
                        let _ = err_cooldown.record_ok(&format!("inbox:{}", account.id));
                        let _ = err_cooldown.record_ok(&format!("outbox:{}", account.id));
                        if output.summary.imported > 0
                            || output.summary.updated > 0
                            || output.summary.removed > 0
                        {
                            changed = true;
                        }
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
                        record_new_inbox_mail(&app, &state, &sid, &output.new_unread_inbox_nids);
                        let lvl = if changed || output.summary.pushed_ops > 0 {
                            "ok"
                        } else {
                            "info"
                        };
                        log_app_event(
                            &app,
                            &state,
                            lvl,
                            "sync",
                            format!("{} ({ms}ms)", output.summary.detail),
                        );
                    }
                    Err(err) => {
                        full_sync_err += 1;
                        let is_auth = app_log::is_auth_expired_error(&err);
                        if is_auth {
                            mark_account_auth_expired(&app, &state, &account.id, &err);
                            full_auth_expired.push(account.email.clone());
                        }
                        let hint = if is_auth {
                            " — sign-in expired; re-sign in via File → Account Information"
                        } else {
                            ""
                        };
                        eprintln!("[openoutlook] background sync for {} skipped/failed: {err}", account.email);
                        log_app_event(
                            &app,
                            &state,
                            "err",
                            "sync",
                            format!(
                                "Background sync failed for {} ({ms}ms): {err}{hint}",
                                account.email
                            ),
                        );
                    }
                }

                if changed {
                    let _ = app.emit("store-updated", 0u32);
                }
            }

            if full_sync_due {
                last_sync_had_error = full_sync_err > 0;
                let status_msg = app_log::summarize_sync_status(
                    full_sync_ok,
                    full_sync_err,
                    &full_auth_expired,
                );
                let _ = app.emit("sync-status", status_msg);
            } else if fast_inbox_due && fast_err > 0 {
                last_sync_had_error = true;
                let status_msg = app_log::summarize_sync_status(
                    fast_ok,
                    fast_err,
                    &fast_auth_expired,
                );
                let _ = app.emit("sync-status", status_msg);
            } else if fast_inbox_due && fast_ok > 0 && last_sync_had_error {
                last_sync_had_error = false;
                let _ = app.emit("sync-status", "✓ Up to date");
            }

            // (Periodic Calendar Reminders poller runs in its own task above so mailbox sync never blocks popups.)

            // 5-minute background Safe/Blocked Senders enforcement (75 * 4s = 300s)
            if ticks > 0 && ticks.is_multiple_of(75) {
                let cleaner_cfg = lock_recover(&state.junk_cleaner).clone();
                if cleaner_cfg.enabled && cleaner_cfg.auto_enforce_lists_enabled {
                    let lists = lock_recover(&state.junk_lists).clone();
                    let contacts = state.contact_email_set();
                    let stores_arc = Arc::clone(&state.stores);
                    let log_path = state.config_files.junk_cleaner_log.clone();
                    let total_moved = tauri::async_runtime::spawn_blocking(move || -> usize {
                        let mut moved = 0usize;
                        let store_ids: Vec<String> = lock_recover(&stores_arc).order.clone();
                        for sid in store_ids {
                            let Some(acct_id) = sid.strip_prefix("acct:") else {
                                continue;
                            };
                            if !cleaner_cfg.is_account_enabled(acct_id) {
                                continue;
                            }
                            let (name, inbox_nid, junk_nid) = {
                                let reg = lock_recover(&stores_arc);
                                let Some(entry) = reg.mounted.get(&sid) else {
                                    continue;
                                };
                                (
                                    entry.display_name.clone(),
                                    find_folder_by_names(entry.store.pst(), &["Inbox"]),
                                    find_folder_by_names(entry.store.pst(), &["Junk Email", "Spam"]),
                                )
                            };

                            // 1) Rescue Safe Senders / Safe Recipients / Contacts out of Junk Email -> Inbox
                            if let Some(jnid) = junk_nid {
                                let nids: Vec<u32> = {
                                    let reg = lock_recover(&stores_arc);
                                    reg.mounted
                                        .get(&sid)
                                        .and_then(|e| e.store.pst().messages(jnid).ok())
                                        .map(|rows| rows.into_iter().take(200).map(|r| r.nid).collect())
                                        .unwrap_or_default()
                                };
                                let mut rescue = Vec::new();
                                for chunk in nids.chunks(20) {
                                    let reg = lock_recover(&stores_arc);
                                    let Some(entry) = reg.mounted.get(&sid) else {
                                        break;
                                    };
                                    for &nid in chunk {
                                        if let Ok(m) = entry.store.pst().open_message(nid) {
                                            let em = m.sender_email().trim().to_ascii_lowercase();
                                            let to = m.to();
                                            let is_trusted = lists.is_safe(&em)
                                                || lists.is_safe_recipient(&to)
                                                || (lists.trust_contacts && contacts.contains(&em));
                                            if is_trusted {
                                                rescue.push(nid);
                                            }
                                        }
                                    }
                                    drop(reg);
                                    std::thread::yield_now();
                                }
                                if !rescue.is_empty() {
                                    let mut reg = lock_recover(&stores_arc);
                                    if let Some(entry) = reg.mounted.get_mut(&sid) {
                                        if let Ok((n, _)) = move_nids_to_named_folder(
                                            &mut entry.store,
                                            &rescue,
                                            &["Inbox"],
                                        ) {
                                            moved += n;
                                            append_cleaner_log(
                                                &log_path,
                                                &format!("Junk Lists Enforcement ({name}): rescued {n} safe message(s) from Junk to Inbox."),
                                            );
                                        }
                                    }
                                }
                            }

                            // 2) Move Blocked Senders / Blocked TLDs out of Inbox -> Junk Email
                            if let Some(inid) = inbox_nid {
                                let nids: Vec<u32> = {
                                    let reg = lock_recover(&stores_arc);
                                    reg.mounted
                                        .get(&sid)
                                        .and_then(|e| e.store.pst().messages(inid).ok())
                                        .map(|rows| rows.into_iter().take(200).map(|r| r.nid).collect())
                                        .unwrap_or_default()
                                };
                                let mut block_nids = Vec::new();
                                for chunk in nids.chunks(20) {
                                    let reg = lock_recover(&stores_arc);
                                    let Some(entry) = reg.mounted.get(&sid) else {
                                        break;
                                    };
                                    for &nid in chunk {
                                        if let Ok(m) = entry.store.pst().open_message(nid) {
                                            let em = m.sender_email().trim().to_ascii_lowercase();
                                            let to = m.to();
                                            let is_trusted = lists.is_safe(&em)
                                                || lists.is_safe_recipient(&to)
                                                || (lists.trust_contacts && contacts.contains(&em));
                                            if !is_trusted
                                                && (lists.is_blocked(&em)
                                                    || lists.is_blocked_tld(&em))
                                            {
                                                block_nids.push(nid);
                                            }
                                        }
                                    }
                                    drop(reg);
                                    std::thread::yield_now();
                                }
                                if !block_nids.is_empty() {
                                    let mut reg = lock_recover(&stores_arc);
                                    if let Some(entry) = reg.mounted.get_mut(&sid) {
                                        if let Ok((n, dest)) = move_nids_to_named_folder(
                                            &mut entry.store,
                                            &block_nids,
                                            &["Junk Email", "Spam"],
                                        ) {
                                            moved += n;
                                            append_cleaner_log(
                                                &log_path,
                                                &format!("Junk Lists Enforcement ({name}): moved {n} blocked message(s) from Inbox to {dest}."),
                                            );
                                        }
                                    }
                                }
                            }
                        }
                        moved
                    })
                    .await
                    .unwrap_or(0);
                    if total_moved > 0 {
                        state.bump_render_epoch();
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
                    let stores_arc = Arc::clone(&state.stores);
                    let log_path = state.config_files.junk_cleaner_log.clone();
                    let total_cleaned = tauri::async_runtime::spawn_blocking(move || -> usize {
                        let mut cleaned = 0usize;
                        let store_ids: Vec<String> = lock_recover(&stores_arc).order.clone();
                        for sid in store_ids {
                            let Some(acct_id) = sid.strip_prefix("acct:") else {
                                continue;
                            };
                            if !cleaner_cfg.is_account_enabled(acct_id) {
                                continue;
                            }
                            let (name, own_email_owned, rows) = {
                                let reg = lock_recover(&stores_arc);
                                let Some(entry) = reg.mounted.get(&sid) else {
                                    continue;
                                };
                                let Some(jnid) = find_folder_by_names(
                                    entry.store.pst(),
                                    &["Junk Email", "Spam"],
                                ) else {
                                    continue;
                                };
                                let Ok(rows) = entry.store.pst().messages(jnid) else {
                                    continue;
                                };
                                (
                                    entry.display_name.clone(),
                                    store_own_email(entry).map(str::to_string),
                                    rows,
                                )
                            };
                            let mut to_move = Vec::new();
                            for chunk in rows.chunks(10) {
                                if to_move.len() >= cleaner_cfg.auto_clean_max_moves {
                                    break;
                                }
                                let reg = lock_recover(&stores_arc);
                                let Some(entry) = reg.mounted.get(&sid) else {
                                    break;
                                };
                                for r in chunk {
                                    if to_move.len() >= cleaner_cfg.auto_clean_max_moves {
                                        break;
                                    }
                                    let Ok(m) = entry.store.pst().open_message(r.nid) else {
                                        continue;
                                    };
                                    let imid = m.str_prop(0x1035).unwrap_or_default();
                                    if exceptions
                                        .is_keep_in_junk(&spam_exception_key(&sid, r.nid, &imid))
                                    {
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
                                drop(reg);
                                std::thread::yield_now();
                            }
                            if !to_move.is_empty() {
                                let mut reg = lock_recover(&stores_arc);
                                if let Some(entry) = reg.mounted.get_mut(&sid) {
                                    if let Ok((n, dest)) = move_nids_to_named_folder(
                                        &mut entry.store,
                                        &to_move,
                                        &["Deleted Items", "Trash"],
                                    ) {
                                        cleaned += n;
                                        append_cleaner_log(
                                            &log_path,
                                            &format!("Auto-Clean Junk ({name}): moved {n} message(s) to {dest}."),
                                        );
                                    }
                                }
                            }
                        }
                        cleaned
                    })
                    .await
                    .unwrap_or(0);
                    if total_cleaned > 0 {
                        state.bump_render_epoch();
                        let _ = app.emit("store-updated", 0u32);
                    }
                }
            }
        }
    });
}
