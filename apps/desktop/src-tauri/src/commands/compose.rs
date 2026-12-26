use crate::*;

pub fn now_unix_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

pub fn guess_mime_from_filename(name: &str) -> String {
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

pub fn strip_html_to_plain_text(html: &str) -> String {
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

pub fn seed_recent_recipients_from_pst(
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

pub fn seed_recent_recipients_from_account(state: &AppState, account_id: &str, email: &str) {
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

pub fn resolve_account_key_for_compose(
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

pub fn build_recipient_directory_for_account(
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
pub fn get_recipient_directory(
    account_id: Option<String>,
    state: State<'_, AppState>,
) -> RecipientDirectoryDto {
    build_recipient_directory_for_account(&state, account_id.as_deref())
}

#[tauri::command]
pub fn check_recipient_names(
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
pub fn remove_recent_recipient(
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
pub fn inspect_attach_file(path: String) -> Result<ComposeAttachmentDto, String> {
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

pub fn extract_regular_attachments_for_compose(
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

pub fn resolve_compose_file_attachments(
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
pub async fn open_compose_window(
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
pub async fn load_draft_for_compose(
    store_id: Option<String>,
    msg_nid: u32,
    state: State<'_, AppState>,
) -> Result<DraftComposeData, String> {
    let stores_arc = Arc::clone(&state.stores);
    let (to, cc, bcc, subject, raw_html, cid_map, server_draft_id, attachments) =
        tauri::async_runtime::spawn_blocking(move || {
            let reg = lock_recover(&stores_arc);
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
            let attachments = extract_regular_attachments_for_compose(&resolved_sid, msg_nid, &msg);
            Ok::<_, String>((to, cc, bcc, subject, raw_html, cid_map, server_draft_id, attachments))
        })
        .await
        .map_err(|e| format!("Load draft worker failed: {e}"))??;

    // Sanitize outside `state.stores` lock
    let safe_fragment = sanitize_for_compose_editor(&raw_html, &cid_map, &state)?;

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
pub async fn load_reply_forward_data(
    store_id: Option<String>,
    msg_nid: u32,
    mode: String,
    state: State<'_, AppState>,
) -> Result<DraftComposeData, String> {
    let stores_arc = Arc::clone(&state.stores);
    let mode_work = mode.clone();
    let (
        orig_subj,
        sender_email,
        sender_name,
        orig_to,
        orig_cc,
        orig_mid,
        date_str,
        own_email,
        raw_html,
        cid_map,
        attachments,
    ) = tauri::async_runtime::spawn_blocking(move || {
        let reg = lock_recover(&stores_arc);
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
        let attachments = if mode_work == "forward" {
            extract_regular_attachments_for_compose(&resolved_sid, msg_nid, &msg)
        } else {
            Vec::new()
        };
        let (raw_html, cid_map) = extract_sanitizable_body(&msg);
        Ok::<_, String>((
            orig_subj,
            sender_email,
            sender_name,
            orig_to,
            orig_cc,
            orig_mid,
            date_str,
            own_email,
            raw_html,
            cid_map,
            attachments,
        ))
    })
    .await
    .map_err(|e| format!("Load reply/forward worker failed: {e}"))??;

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

    // Sanitize outside `state.stores` lock
    let quoted_body = sanitize_for_compose_editor(&raw_html, &cid_map, &state)?;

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

fn sanitize_for_compose_editor(
    raw_html: &str,
    cid_map: &HashMap<String, Vec<u8>>,
    state: &AppState,
) -> Result<String, String> {
    let token = generate_random_token();
    let prefix = format!("{}/msg/{token}/", image_scheme_origin());
    let sanitized = sanitize_compose_html_for_editor(raw_html, cid_map, &prefix)
        .map_err(|e| e.to_string())?;
    if !sanitized.remote_urls.is_empty() {
        let pixel_budget = oo_html::DecodedPixelBudget::new(oo_html::MAXIMUM_MESSAGE_PIXELS);
        let mut slots = Vec::with_capacity(sanitized.remote_urls.len());
        for url in sanitized.remote_urls {
            if let Some(Ok(cached)) = state.remote_img_cache.get_cached(&url) {
                if pixel_budget.try_reserve(cached.preview_pixels()) {
                    slots.push(CachedSlot::Ready {
                        mime_type: cached.mime_type,
                        bytes: cached.bytes,
                    });
                    continue;
                }
            }
            slots.push(CachedSlot::PendingRemote { url });
        }
        lock_recover(&state.image_cache).insert_slots(token, slots, pixel_budget);
    }
    Ok(sanitized.html)
}

pub fn extract_sanitizable_body(msg: &openpst_rs::Message<'_>) -> (String, HashMap<String, Vec<u8>>) {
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

pub fn prefix_subject(subject: &str, prefix: &str) -> String {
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

pub fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

type DecodedInlineImage = (String, &'static str, String, Vec<u8>);
type DecodedComposeImages = (Vec<DecodedInlineImage>, HashMap<String, Vec<u8>>);

pub fn validate_and_decode_compose_images(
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
pub async fn save_compose_draft(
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
    let cc_str = cc.unwrap_or_default();
    let bcc_str = bcc.unwrap_or_default();
    let is_html_mode = is_html.unwrap_or(true);
    let importance_str = importance.unwrap_or_else(|| "normal".to_string());
    let (prepared_html, prepared_plain, prepared_inline) =
        if is_html_mode && inline_images.is_empty() {
            let seed_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            let prep = prepare_outgoing_compose_html(&html, seed_ms);
            let extracted: Vec<ComposeInlineImage> = prep
                .inline_images
                .into_iter()
                .map(|img| ComposeInlineImage {
                    filename: img.filename,
                    cid: img.cid,
                    base64_data: img.base64_data,
                })
                .collect();
            (prep.html, Some(prep.plain_text), extracted)
        } else {
            (html, plain_text, inline_images)
        };
    if prepared_html.len() > MAXIMUM_HTML_LENGTH {
        return Err(format!(
            "Draft HTML exceeds {MAXIMUM_HTML_LENGTH}-byte limit"
        ));
    }
    let (decoded_imgs, cid_map) = validate_and_decode_compose_images(&prepared_inline)?;
    let full_html = if is_html_mode {
        sanitize_compose_html(&prepared_html, &cid_map, ComposeSanitizeMode::ForStorage)
            .map_err(|e| e.to_string())?
    } else {
        String::new()
    };
    let text_body = prepared_plain.unwrap_or_else(|| strip_html_to_plain_text(&full_html));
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

    state.bump_render_epoch();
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
pub fn close_compose_window(window: tauri::WebviewWindow) {
    let _ = window.close();
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn send_compose_message(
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
    let bcc_str = bcc.unwrap_or_default();
    let to_list = extract_clean_emails(&to);
    let cc_list = extract_clean_emails(&cc);
    let bcc_list = extract_clean_emails(&bcc_str);
    if to_list.is_empty() && cc_list.is_empty() && bcc_list.is_empty() {
        return Err("Enter at least one valid email recipient in To, Cc, or Bcc before sending.".into());
    }

    let is_html_mode = is_html.unwrap_or(true);
    let importance_str = importance.unwrap_or_else(|| "normal".to_string());
    let (prepared_html, prepared_plain, prepared_inline) =
        if is_html_mode && inline_images.is_empty() {
            let seed_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            let prep = prepare_outgoing_compose_html(&html, seed_ms);
            let extracted: Vec<ComposeInlineImage> = prep
                .inline_images
                .into_iter()
                .map(|img| ComposeInlineImage {
                    filename: img.filename,
                    cid: img.cid,
                    base64_data: img.base64_data,
                })
                .collect();
            (prep.html, Some(prep.plain_text), extracted)
        } else {
            (html, plain_text, inline_images)
        };
    if prepared_html.len() > MAXIMUM_HTML_LENGTH {
        return Err(format!("Message HTML exceeds {MAXIMUM_HTML_LENGTH}-byte limit"));
    }
    let (decoded_imgs, cid_map) = validate_and_decode_compose_images(&prepared_inline)?;
    let full_html = if is_html_mode {
        sanitize_compose_html(&prepared_html, &cid_map, ComposeSanitizeMode::ForStorage)
            .map_err(|e| e.to_string())?
    } else {
        String::new()
    };
    let text_body = prepared_plain.unwrap_or_else(|| strip_html_to_plain_text(&full_html));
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
                        if refresh_out.any_changes() {
                            let _ = app_bg.emit("store-updated", 0u32);
                        }
                        if refresh_out.imported > 0 {
                            any_arrived = true;
                        }
                    }
                    if any_arrived {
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

/// Runs offline spell checking on extracted Compose text segments off the UI thread,
/// honoring the user's current `OutlookOptions` proofing flags and custom dictionary.
#[tauri::command]
pub async fn check_compose_spelling(
    segments: Vec<oo_ipc::SpellTextSegment>,
    state: State<'_, AppState>,
) -> Result<oo_ipc::SpellCheckResult, String> {
    let opts = oo_spell::SpellCheckOptions::from(&lock_recover(&state.settings).options);
    let custom_dict = lock_recover(&state.custom_dict).clone();
    tokio::task::spawn_blocking(move || {
        oo_spell::check_segments_system(&segments, &opts, &custom_dict)
    })
    .await
    .map_err(|e| format!("Spell check worker failed: {e}"))
}

/// Adds a word to the persistent `openoutlook-rust-custom-dict.txt` user dictionary.
#[tauri::command]
pub async fn add_word_to_custom_dictionary(
    word: String,
    state: State<'_, AppState>,
) -> Result<bool, String> {
    let trimmed = word.trim();
    if trimmed.is_empty() {
        return Err("Cannot add an empty word to the custom dictionary.".into());
    }
    let (added, snapshot, path) = {
        let mut dict = lock_recover(&state.custom_dict);
        let added = dict.insert(trimmed);
        (added, dict.clone(), state.config_files.custom_dict.clone())
    };
    if added {
        tokio::task::spawn_blocking(move || snapshot.save_atomic(&path))
            .await
            .map_err(|e| format!("Custom dictionary worker failed: {e}"))?
            .map_err(|e| format!("Failed to save custom dictionary: {e}"))?;
    }
    Ok(added)
}

pub fn split_email_list(raw: &str) -> Vec<String> {
    raw.split([',', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

pub fn extract_clean_emails(raw: &str) -> Vec<String> {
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

pub fn parse_import_recipients(raw: &str, kind: i32) -> Vec<ImportRecipient<'_>> {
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
