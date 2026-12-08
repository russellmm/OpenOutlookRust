use crate::*;

#[tauri::command]
pub fn get_calendar_events(state: State<'_, AppState>) -> Vec<CalendarEvent> {
    lock_recover(&state.calendar_events).clone()
}


pub async fn get_microsoft_account_and_token(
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
pub struct CalendarEventInputDto {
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

pub fn default_true_dto() -> bool {
    true
}

pub fn default_15_dto() -> u32 {
    15
}

#[derive(Debug, Deserialize)]
pub struct ReminderTargetDto {
    account_id: String,
    event_id: String,
    event_start_unix: i64,
}


#[tauri::command]
pub async fn list_calendars(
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
pub async fn fetch_calendar_events(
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
pub async fn save_calendar_event(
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
pub async fn delete_calendar_event(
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
            {
                let mut shown = lock_recover(&state.popup_shown_reminder_keys);
                let prefix = format!("{}|{}|", account.id, event_id);
                shown.retain(|k| !k.starts_with(&prefix));
            }
            let _ = app.emit("reminders-updated", &snap);
            if snap.is_empty() {
                close_reminders_window_if_open(&app);
            }
        }
    }
    let _ = app.emit("calendar-updated", &account.id);
    Ok(true)
}

pub fn close_reminders_window_if_open(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("reminders") {
        let _ = win.close();
    }
}

pub fn open_or_focus_reminders_window_sync(app: &AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("reminders") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
        return Ok(());
    }
    let win = WebviewWindowBuilder::new(app, "reminders", WebviewUrl::App("reminders.html".into()))
        .title("Reminders — OpenOutlook")
        .inner_size(540.0, 430.0)
        .min_inner_size(440.0, 340.0)
        .resizable(true)
        .always_on_top(true)
        .build()
        .map_err(|e| format!("Failed opening Reminders window: {e}"))?;
    let _ = win.show();
    let _ = win.set_focus();
    Ok(())
}

pub async fn poll_reminders_inner(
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

    {
        let mut active = lock_recover(&state.active_reminders);
        *active = due.clone();
    }

    let due_keys: BTreeSet<String> = due.iter().map(ReminderItem::key).collect();
    let should_popup = {
        let mut shown = lock_recover(&state.popup_shown_reminder_keys);
        // Prune keys no longer due so snoozed reminders pop up again when their snooze expires.
        shown.retain(|k| due_keys.contains(k));
        let has_unpopped = due_keys.iter().any(|k| !shown.contains(k));
        if auto_popup_on_new && show_reminders && has_unpopped && !due.is_empty() {
            shown.extend(due_keys.iter().cloned());
            true
        } else {
            false
        }
    };

    let _ = app.emit("reminders-updated", &due);

    if should_popup {
        let _ = open_or_focus_reminders_window_sync(app);
    }

    due
}

#[tauri::command]
pub fn get_reminders(state: State<'_, AppState>) -> Vec<ReminderItem> {
    lock_recover(&state.active_reminders).clone()
}

#[tauri::command]
pub async fn poll_reminders_now(
    open_if_due: Option<bool>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Vec<ReminderItem>, String> {
    Ok(poll_reminders_inner(&app, &state, open_if_due.unwrap_or(false)).await)
}

#[tauri::command]
pub async fn open_reminders_window(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    {
        let active = lock_recover(&state.active_reminders);
        let mut shown = lock_recover(&state.popup_shown_reminder_keys);
        for r in active.iter() {
            shown.insert(r.key());
        }
    }
    open_or_focus_reminders_window_sync(&app)
}

#[tauri::command]
pub fn focus_calendar_date(date_iso: String, app: AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
    let _ = app.emit("open-calendar-date", date_iso);
    Ok(())
}

#[tauri::command]
pub async fn dismiss_reminders(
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
    {
        let mut shown = lock_recover(&state.popup_shown_reminder_keys);
        for k in &keys {
            shown.remove(k);
        }
    }
    let _ = app.emit("reminders-updated", &remaining);
    if remaining.is_empty() {
        close_reminders_window_if_open(&app);
    }
    Ok(remaining)
}

#[tauri::command]
pub async fn snooze_reminders(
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
    {
        let mut shown = lock_recover(&state.popup_shown_reminder_keys);
        for k in &keys {
            shown.remove(k);
        }
    }
    let _ = app.emit("reminders-updated", &remaining);
    if remaining.is_empty() {
        close_reminders_window_if_open(&app);
    }
    Ok(remaining)
}
