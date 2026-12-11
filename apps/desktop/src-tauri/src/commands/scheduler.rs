use crate::*;

/// Runs a single fast, non-blocking Inbox refresh across all mounted cloud accounts right after
/// startup store mounting finishes, so newly arrived emails appear immediately instead of waiting
/// for the first periodic scheduler tick.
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

        let mut ok_count: usize = 0;
        let mut err_count: usize = 0;
        let mut any_imported = false;

        for account in cloud_accounts {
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
            match sync_engine::refresh_inbox_remote(&account, &host, &token_mgr, &provider_cfg)
                .await
            {
                Ok(refresh_out) => {
                    ok_count += 1;
                    if !refresh_out.new_unread_nids.is_empty() {
                        record_new_inbox_mail(
                            &app,
                            &state,
                            &sid,
                            &refresh_out.new_unread_nids,
                        );
                    }
                    if refresh_out.imported > 0 {
                        any_imported = true;
                    }
                }
                Err(err) => {
                    err_count += 1;
                    eprintln!(
                        "[openoutlook] startup inbox refresh for {} skipped/failed: {err}",
                        account.email
                    );
                }
            }
        }

        if any_imported {
            let _ = app.emit("store-updated", 0u32);
        }
        let status_msg = if err_count > 0 && ok_count == 0 {
            "⚠ Offline — unable to reach mail server"
        } else if err_count > 0 {
            "⚠ Synced with errors (some accounts offline)"
        } else {
            "✓ Up to date"
        };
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
                match res {
                    Ok(output) => {
                        full_sync_ok += 1;
                        if output.summary.imported > 0 || output.summary.updated > 0 {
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
                    }
                    Err(err) => {
                        full_sync_err += 1;
                        eprintln!("[openoutlook] background sync for {} skipped/failed: {err}", account.email);
                    }
                }

                if changed {
                    let _ = app.emit("store-updated", 0u32);
                }
            }

            if full_sync_due {
                let status_msg = if full_sync_err > 0 && full_sync_ok == 0 {
                    "⚠ Offline — unable to reach mail server"
                } else if full_sync_err > 0 {
                    "⚠ Synced with errors (some accounts offline)"
                } else {
                    "✓ Up to date"
                };
                let _ = app.emit("sync-status", status_msg);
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
