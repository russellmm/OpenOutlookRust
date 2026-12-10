//! Tauri command bridge for UI logic migrated from the JavaScript frontend into
//! `oo-domain`, `oo-html`, and `oo-junk`.

use std::collections::HashMap;
use std::sync::Arc;

use base64::Engine;
use oo_domain::message_view::{
    ArrangeOptions, ArrangedList, ListRow, arrange_messages_local, compute_neighbor_after_removal,
    junk_folder_role,
};
use oo_domain::{
    AccountProvider, CalendarEvent, CalendarEventEditorFields, CalendarFormInput,
    CalendarViewMode, CalendarViewModel, ContactItem, ContactsView, ContactsViewOptions,
    RecipientDisplayEntry, ReminderItem, UiState, UiStatePatch, accept_recipient_token,
    append_recipient_addresses, arrange_contacts, build_calendar_view_local,
    filter_recipients_for_book, format_bytes_exact, format_event_for_editor_local,
    format_reminder_due_in_now, format_reminder_range_local, iso_to_local_date_key,
    normalize_calendar_form_local, replace_recipient_token, shift_month_key, step_calendar_keys,
    suggest_for_field_input,
};
use oo_graph::{GraphCalendarEventUpsert, GraphClient};
use oo_html::{
    build_signature_html, build_table_html, html_to_plain_text, mentions_missing_attachment,
    plain_text_to_compose_html, validate_image,
};
use oo_junk::JunkLists;
use openpst_rs::{MsgRow, SearchOptions};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};

use crate::{
    AppState, MultiStoreSearchHit, build_recipient_directory_for_account,
    get_microsoft_account_and_token, lock_recover,
};

// ==================== ACTIVE MESSAGE LIST CACHE ====================

#[derive(Debug, Clone, Serialize)]
pub(crate) struct CachedMessageRow {
    pub store_id: String,
    pub store_name: String,
    pub nid: u32,
    pub subject: String,
    pub sender: String,
    pub received: i64,
    pub sent: i64,
    pub size: u64,
    pub flags: u32,
    pub is_read: bool,
    pub has_attachments: bool,
    pub flag_status: i64,
    pub folder_nid: Option<u32>,
    pub folder_path: String,
    /// Field Chooser columns (empty / 1 for search hits, which carry only `to`).
    pub to: String,
    pub cc: String,
    pub importance: i32,
    pub topic: String,
    pub message_class: String,
}

impl CachedMessageRow {
    pub(crate) fn from_msg_row(store_id: &str, store_name: &str, folder_nid: u32, r: MsgRow) -> Self {
        Self {
            store_id: store_id.to_string(),
            store_name: store_name.to_string(),
            nid: r.nid,
            subject: r.subject,
            sender: r.sender,
            received: r.received,
            sent: r.sent,
            size: r.size.max(0) as u64,
            flags: r.flags,
            is_read: r.is_read,
            has_attachments: r.has_attachments,
            flag_status: i64::from(r.flag_status),
            folder_nid: Some(folder_nid),
            folder_path: String::new(),
            to: r.to,
            cc: r.cc,
            importance: r.importance,
            topic: r.topic,
            message_class: r.message_class,
        }
    }

    fn from_search_hit(h: MultiStoreSearchHit) -> Self {
        Self {
            store_id: h.store_id,
            store_name: h.store_name,
            nid: h.hit.nid,
            subject: h.hit.subject,
            sender: h.hit.sender,
            received: h.hit.received,
            sent: h.hit.sent,
            size: h.hit.size.max(0) as u64,
            flags: h.hit.flags,
            is_read: h.hit.is_read,
            has_attachments: h.hit.has_attachments,
            flag_status: 0,
            folder_nid: Some(h.hit.folder),
            folder_path: h.hit.folder_path,
            to: h.hit.to,
            cc: String::new(),
            importance: 1,
            topic: String::new(),
            message_class: String::new(),
        }
    }

    fn to_list_row(&self, i: u32) -> ListRow {
        ListRow {
            i,
            received: self.received as f64,
            sent: self.sent as f64,
            sender: self.sender.clone(),
            subject: self.subject.clone(),
            size: self.size as f64,
            is_read: Some(self.is_read),
            flags: self.flags,
            flag_status: self.flag_status,
            store_name: self.store_name.clone(),
            folder_path: self.folder_path.clone(),
            to: self.to.clone(),
            cc: self.cc.clone(),
            importance: self.importance,
            topic: self.topic.clone(),
            message_class: self.message_class.clone(),
        }
    }
}

#[derive(Default)]
pub(crate) struct ActiveMessageCache {
    pub rows: Vec<CachedMessageRow>,
    pub last_arranged_order: Vec<(String, u32)>,
}

impl ActiveMessageCache {
    pub(crate) fn arrange(&mut self, opts: &ArrangeOptions) -> ArrangedList {
        let list_rows: Vec<ListRow> = self
            .rows
            .iter()
            .enumerate()
            .map(|(i, r)| r.to_list_row(i as u32))
            .collect();
        let arranged = arrange_messages_local(&list_rows, opts);
        self.last_arranged_order = arranged
            .items
            .iter()
            .filter_map(|it| self.rows.get(it.i as usize))
            .map(|r| (r.store_id.clone(), r.nid))
            .collect();
        arranged
    }
}

#[derive(Debug, Serialize)]
pub struct ArrangedMessagesResponse {
    rows: Vec<CachedMessageRow>,
    arranged: ArrangedList,
    junk_role: Option<&'static str>,
}

#[tauri::command]
pub async fn get_arranged_messages(
    store_id: Option<String>,
    folder_nid: u32,
    folder_name: Option<String>,
    opts: ArrangeOptions,
    state: State<'_, AppState>,
) -> Result<ArrangedMessagesResponse, String> {
    let stores_arc = Arc::clone(&state.stores);
    let cached = tauri::async_runtime::spawn_blocking(move || -> Result<Vec<CachedMessageRow>, String> {
        let (resolved_sid, store_name, mut raw_rows) = {
            let reg = lock_recover(&stores_arc);
            let sid = reg.resolve_id(store_id.as_deref())?;
            let entry = reg
                .mounted
                .get(&sid)
                .ok_or_else(|| "Store not found".to_string())?;
            let rows = entry
                .store
                .pst()
                .messages(folder_nid)
                .map_err(|e| e.to_string())?;
            (sid, entry.display_name.clone(), rows)
        };
        raw_rows.sort_by(|a, b| b.received.cmp(&a.received).then_with(|| a.nid.cmp(&b.nid)));
        Ok(raw_rows
            .into_iter()
            .map(|r| CachedMessageRow::from_msg_row(&resolved_sid, &store_name, folder_nid, r))
            .collect())
    })
    .await
    .map_err(|e| format!("Folder load worker failed: {e}"))??;

    let arranged = {
        let mut cache = lock_recover(&state.active_messages);
        cache.rows = cached.clone();
        cache.arrange(&opts)
    };
    let junk_role = folder_name.as_deref().and_then(junk_folder_role);
    Ok(ArrangedMessagesResponse {
        rows: cached,
        arranged,
        junk_role,
    })
}

#[tauri::command]
pub async fn search_arranged_messages(
    query: String,
    store_id: Option<String>,
    folder_nid: Option<u32>,
    search_body: Option<bool>,
    skip_deleted: Option<bool>,
    opts: ArrangeOptions,
    state: State<'_, AppState>,
) -> Result<ArrangedMessagesResponse, String> {
    let trimmed = query.trim().to_string();
    if trimmed.is_empty() {
        let mut cache = lock_recover(&state.active_messages);
        cache.rows.clear();
        cache.last_arranged_order.clear();
        return Ok(ArrangedMessagesResponse {
            rows: Vec::new(),
            arranged: ArrangedList::default(),
            junk_role: None,
        });
    }
    let search_body = search_body.unwrap_or(false);
    let skip_deleted = skip_deleted.unwrap_or(false);
    let stores_arc = Arc::clone(&state.stores);
    let cached = tauri::async_runtime::spawn_blocking(move || -> Result<Vec<CachedMessageRow>, String> {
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
            let s_opts = SearchOptions {
                search_body,
                skip_deleted,
                limit: 300,
                folders: folder_slice.as_deref(),
                cancel: None,
            };
            if let Ok(hits) = entry.store.pst().search(&trimmed, &s_opts) {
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
        Ok(all_hits
            .into_iter()
            .map(CachedMessageRow::from_search_hit)
            .collect())
    })
    .await
    .map_err(|e| format!("Search worker failed: {e}"))??;

    let arranged = {
        let mut cache = lock_recover(&state.active_messages);
        cache.rows = cached.clone();
        cache.arrange(&opts)
    };
    Ok(ArrangedMessagesResponse {
        rows: cached,
        arranged,
        junk_role: None,
    })
}

#[tauri::command]
pub fn rearrange_active_messages(opts: ArrangeOptions, state: State<'_, AppState>) -> ArrangedList {
    lock_recover(&state.active_messages).arrange(&opts)
}

#[tauri::command]
pub fn update_cached_message_state(
    store_id: String,
    msg_nids: Vec<u32>,
    read: Option<bool>,
    flag: Option<i64>,
    state: State<'_, AppState>,
) {
    let mut cache = lock_recover(&state.active_messages);
    for row in &mut cache.rows {
        if row.store_id == store_id && msg_nids.contains(&row.nid) {
            if let Some(r) = read {
                row.is_read = r;
                if r {
                    row.flags |= 0x01;
                } else {
                    row.flags &= !0x01;
                }
            }
            if let Some(f) = flag {
                row.flag_status = f;
            }
        }
    }
}

#[derive(Debug, Serialize)]
pub struct NeighborSelection {
    store_id: String,
    nid: u32,
}

#[tauri::command]
pub fn compute_neighbor_selection(
    active_store_id: Option<String>,
    active_msg_nid: Option<u32>,
    removed_store_id: String,
    removed_nids: Vec<u32>,
    state: State<'_, AppState>,
) -> Option<NeighborSelection> {
    let cache = lock_recover(&state.active_messages);
    let active = active_store_id
        .as_deref()
        .zip(active_msg_nid);
    compute_neighbor_after_removal(
        &cache.last_arranged_order,
        active,
        &removed_store_id,
        &removed_nids,
    )
    .map(|(store_id, nid)| NeighborSelection { store_id, nid })
}

// ==================== UI STATE (REPLACES LOCALSTORAGE) ====================

#[tauri::command]
pub fn get_ui_state(state: State<'_, AppState>) -> UiState {
    lock_recover(&state.ui_state).clone()
}

#[tauri::command]
pub fn update_ui_state(
    patch: UiStatePatch,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<UiState, String> {
    let updated = {
        let mut ui = lock_recover(&state.ui_state);
        ui.apply_patch(patch);
        ui.save_atomic(&state.config_files.ui_state)
            .map_err(|e| format!("Failed saving UI state: {e}"))?;
        ui.clone()
    };
    let _ = app.emit("ui-state-updated", &updated);
    Ok(updated)
}

// ==================== REMINDERS VIEW ====================

#[derive(Debug, Serialize)]
pub struct ReminderViewItem {
    #[serde(flatten)]
    pub item: ReminderItem,
    pub key: String,
    pub due_in_text: String,
    pub is_overdue: bool,
    pub date_range_text: String,
}

pub(crate) fn to_reminder_view_list(items: &[ReminderItem]) -> Vec<ReminderViewItem> {
    items
        .iter()
        .map(|r| {
            let (due_in_text, is_overdue) = format_reminder_due_in_now(r.event_start_unix);
            let date_range_text =
                format_reminder_range_local(&r.event_start_iso, &r.event_end_iso);
            ReminderViewItem {
                key: r.key(),
                due_in_text,
                is_overdue,
                date_range_text,
                item: r.clone(),
            }
        })
        .collect()
}

#[tauri::command]
pub fn get_reminders_view(state: State<'_, AppState>) -> Vec<ReminderViewItem> {
    let list = lock_recover(&state.active_reminders).clone();
    to_reminder_view_list(&list)
}

// ==================== RECIPIENT AUTOCOMPLETE & FIELD EDITING ====================

#[derive(Debug, Serialize)]
pub struct RecipientSuggestResponse {
    token: String,
    items: Vec<RecipientDisplayEntry>,
}

#[tauri::command]
pub fn suggest_recipient_input(
    account_id: Option<String>,
    raw_input: String,
    max: Option<usize>,
    state: State<'_, AppState>,
) -> RecipientSuggestResponse {
    let dir = build_recipient_directory_for_account(&state, account_id.as_deref());
    let (token, items) = suggest_for_field_input(&dir.merged, &raw_input, max.unwrap_or(8));
    RecipientSuggestResponse { token, items }
}

#[tauri::command]
pub fn filter_recipient_book(
    account_id: Option<String>,
    book: String,
    query: String,
    name_only: bool,
    state: State<'_, AppState>,
) -> Vec<RecipientDisplayEntry> {
    let dir = build_recipient_directory_for_account(&state, account_id.as_deref());
    let source = match book.as_str() {
        "contacts" => &dir.contacts,
        "recent" => &dir.recent,
        _ => &dir.merged,
    };
    filter_recipients_for_book(source, &query, name_only)
}

#[tauri::command]
pub fn edit_recipient_field(
    raw: String,
    action: String,
    value: Option<String>,
    values: Option<Vec<String>>,
    old_token: Option<String>,
) -> String {
    match action.as_str() {
        "accept" => accept_recipient_token(&raw, value.as_deref().unwrap_or("")),
        "append" => append_recipient_addresses(&raw, &values.unwrap_or_default()),
        "replace" => replace_recipient_token(
            &raw,
            old_token.as_deref().unwrap_or(""),
            value.as_deref().unwrap_or(""),
        ),
        _ => raw,
    }
}

// ==================== COMPOSE HTML / PLAIN / PREFLIGHT ====================

#[tauri::command]
pub fn convert_compose_body(to_html: bool, content: String) -> String {
    if to_html {
        plain_text_to_compose_html(&content)
    } else {
        html_to_plain_text(&content)
    }
}

#[tauri::command]
pub fn build_compose_signature_html(sig_text: String) -> String {
    build_signature_html(&sig_text)
}

#[tauri::command]
pub fn build_compose_table_html(rows: u32, cols: u32, with_header: bool) -> String {
    build_table_html(rows, cols, with_header)
}

#[derive(Debug, Serialize)]
pub struct ComposePreflightResult {
    missing_attachment_warning: bool,
    size_warning: Option<String>,
}

#[tauri::command]
pub fn preflight_compose_send(
    account_id: Option<String>,
    subject: String,
    body: String,
    is_html: bool,
    attachment_sizes: Vec<u64>,
    state: State<'_, AppState>,
) -> ComposePreflightResult {
    let settings = lock_recover(&state.settings);
    let plain = if is_html {
        html_to_plain_text(&body)
    } else {
        body
    };
    let missing_attachment_warning = settings.options.warn_missing_attachment
        && attachment_sizes.is_empty()
        && mentions_missing_attachment(&subject, &plain);

    let total_bytes: u64 = attachment_sizes.iter().sum();
    let is_google = account_id
        .as_deref()
        .and_then(|id| settings.accounts.iter().find(|a| a.id == id))
        .is_some_and(|a| a.provider == AccountProvider::Google);

    let size_warning = if is_google && (total_bytes as f64) > 18.5 * 1024.0 * 1024.0 {
        Some(format!(
            "Warning: Gmail enforces a 25 MB encoded MIME limit (attachments are {} before base64).",
            format_bytes_exact(total_bytes)
        ))
    } else {
        None
    };

    ComposePreflightResult {
        missing_attachment_warning,
        size_warning,
    }
}

// ==================== CALENDAR VIEW ENGINE ====================

#[tauri::command]
pub fn compute_calendar_view(
    events: Vec<CalendarEvent>,
    mode: String,
    anchor_date: Option<String>,
    mini_base_month: Option<String>,
    state: State<'_, AppState>,
) -> CalendarViewModel {
    let (work_start, work_end) = {
        let settings = lock_recover(&state.settings);
        (
            settings.options.calendar_work_start.clone(),
            settings.options.calendar_work_end.clone(),
        )
    };
    build_calendar_view_local(
        &events,
        CalendarViewMode::parse_str(&mode),
        anchor_date.as_deref(),
        mini_base_month.as_deref(),
        Some(work_start.as_str()),
        Some(work_end.as_str()),
    )
}

#[derive(Debug, Serialize)]
pub struct CalendarSteppedDates {
    anchor_date: String,
    mini_base_month: String,
}

#[tauri::command]
pub fn step_calendar_view_dates(
    mode: String,
    anchor_date: Option<String>,
    mini_base_month: Option<String>,
    dir: i32,
) -> CalendarSteppedDates {
    let (a, m) = step_calendar_keys(
        CalendarViewMode::parse_str(&mode),
        anchor_date.as_deref(),
        mini_base_month.as_deref(),
        dir,
    );
    CalendarSteppedDates {
        anchor_date: a,
        mini_base_month: m,
    }
}

#[tauri::command]
pub fn shift_calendar_mini_month(mini_base_month: Option<String>, delta: i32) -> String {
    shift_month_key(mini_base_month.as_deref(), delta)
}

#[tauri::command]
pub fn iso_to_calendar_date_key(iso: String) -> Option<String> {
    iso_to_local_date_key(&iso)
}

#[tauri::command]
pub fn format_calendar_event_for_editor(event: CalendarEvent) -> CalendarEventEditorFields {
    format_event_for_editor_local(&event)
}

#[tauri::command]
pub async fn save_calendar_event_form(
    account_id: Option<String>,
    calendar_id: Option<String>,
    event_id: Option<String>,
    form: CalendarFormInput,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<CalendarEvent, String> {
    let normalized = normalize_calendar_form_local(&form)?;
    let (account, token) = get_microsoft_account_and_token(&state, account_id.as_deref()).await?;
    let graph = GraphClient::new().map_err(|e| e.to_string())?;
    let upsert = GraphCalendarEventUpsert {
        subject: normalized.subject,
        start_iso: normalized.start_iso,
        end_iso: normalized.end_iso,
        is_all_day: normalized.is_all_day,
        location: normalized.location,
        body_text: normalized.body_text,
        attendees: normalized.attendees,
        show_as: normalized.show_as,
        is_reminder_on: normalized.is_reminder_on,
        reminder_minutes_before_start: normalized.reminder_minutes_before_start,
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

// ==================== PEOPLE VIEW & PHOTO BATCH CACHE ====================

#[tauri::command]
pub fn arrange_contacts_view(
    account_id: Option<String>,
    contacts: Vec<ContactItem>,
    opts: ContactsViewOptions,
) -> ContactsView {
    arrange_contacts(&contacts, account_id.as_deref(), &opts)
}

#[tauri::command]
pub async fn fetch_contact_photos_batch(
    account_id: Option<String>,
    contact_ids: Vec<String>,
    state: State<'_, AppState>,
) -> Result<HashMap<String, Option<String>>, String> {
    if contact_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let (account, token) = get_microsoft_account_and_token(&state, account_id.as_deref()).await?;
    let mut results: HashMap<String, Option<String>> = HashMap::new();
    let mut to_fetch: Vec<String> = Vec::new();
    {
        let cache = lock_recover(&state.contact_photos);
        for cid in contact_ids.into_iter().take(40) {
            if cid.trim().is_empty() {
                continue;
            }
            let key = format!("{}|{cid}", account.id);
            if let Some(cached) = cache.get(&key) {
                results.insert(key, cached.clone());
            } else {
                to_fetch.push(cid);
            }
        }
    }
    if to_fetch.is_empty() {
        return Ok(results);
    }

    let sem = Arc::new(tokio::sync::Semaphore::new(4));
    let graph = Arc::new(GraphClient::new().map_err(|e| e.to_string())?);
    let token = Arc::new(token);
    let acct_id = Arc::new(account.id);
    let mut handles = Vec::with_capacity(to_fetch.len());

    for cid in to_fetch {
        let sem = Arc::clone(&sem);
        let graph = Arc::clone(&graph);
        let token = Arc::clone(&token);
        let acct_id = Arc::clone(&acct_id);
        handles.push(tokio::spawn(async move {
            let _permit = sem.acquire_owned().await.ok();
            let data_url = match graph.get_contact_photo(&token, &cid).await {
                Ok(Some((_ct, bytes))) => validate_image(&bytes).ok().map(|info| {
                    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                    format!("data:{};base64,{b64}", info.mime_type)
                }),
                _ => None,
            };
            (format!("{acct_id}|{cid}"), data_url)
        }));
    }

    let mut fetched = Vec::with_capacity(handles.len());
    for h in handles {
        if let Ok(pair) = h.await {
            fetched.push(pair);
        }
    }
    {
        let mut cache = lock_recover(&state.contact_photos);
        for (k, v) in fetched {
            cache.insert(k.clone(), v.clone());
            results.insert(k, v);
        }
    }
    Ok(results)
}

// ==================== JUNK OPTIONS WORKING LIST MUTATOR ====================

#[derive(Debug, Deserialize)]
pub struct JunkListMutateRequest {
    pub lists: JunkLists,
    pub tab: String,
    pub action: String, // "get" | "add" | "remove"
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub values: Option<Vec<String>>,
}

#[derive(Debug, Serialize)]
pub struct JunkListMutateResponse {
    pub lists: JunkLists,
    pub entries: Vec<String>,
}

#[tauri::command]
pub fn mutate_junk_options_list(req: JunkListMutateRequest) -> JunkListMutateResponse {
    let mut lists = req.lists;
    match req.action.as_str() {
        "add" => {
            if let Some(val) = req.value.as_deref() {
                lists.add_entry_for_tab(&req.tab, val);
            }
        }
        "remove" => {
            if let Some(vals) = req.values.as_deref() {
                lists.remove_entries_for_tab(&req.tab, vals);
            }
        }
        _ => {}
    }
    let entries = lists.entries_for_tab(&req.tab);
    JunkListMutateResponse { lists, entries }
}
