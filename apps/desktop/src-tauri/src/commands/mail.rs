use crate::*;

pub fn build_folder_tree(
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
pub fn get_folders(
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
pub fn get_messages(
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
pub async fn search_messages(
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
pub async fn check_pst_health(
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
pub async fn scan_folder_junk(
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

pub struct ReadMessagePayload {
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
pub async fn read_message(
    store_id: Option<String>,
    msg_nid: u32,
    load_external: bool,
    state: State<'_, AppState>,
) -> Result<RenderedMessage, String> {
    let resolved_sid = {
        let reg = lock_recover(&state.stores);
        reg.resolve_id(store_id.as_deref())?
    };
    let epoch = state.render_epoch.load(Ordering::Relaxed);
    let cache_key = RenderedCacheKey {
        store_id: resolved_sid.clone(),
        msg_nid,
        should_load_external: load_external,
        epoch,
    };
    if let Some((token_opt, cached_msg)) = lock_recover(&state.rendered_cache).get(&cache_key) {
        let token_valid = match token_opt.as_deref() {
            Some(tok) => lock_recover(&state.image_cache).contains_token(tok),
            None => true,
        };
        if token_valid {
            return Ok(cached_msg);
        }
    }

    let stores_arc = Arc::clone(&state.stores);
    let image_cache_arc = Arc::clone(&state.image_cache);
    let remote_cache_arc = Arc::clone(&state.remote_img_cache);
    let cleaner_cfg = lock_recover(&state.junk_cleaner).clone();
    let contacts = state.contact_email_set();
    let engine = state.junk_engine();
    let tc = lock_recover(&state.settings).trust_center.clone();
    let junk_lists = lock_recover(&state.junk_lists).clone();
    let sid_for_task = resolved_sid.clone();

    let (token_opt, rendered) = tauri::async_runtime::spawn_blocking(
        move || -> Result<(Option<String>, RenderedMessage), String> {
            // Hold `stores_arc` ONLY long enough to read raw message bytes from the local PST.
            let payload = {
                let reg = lock_recover(&stores_arc);
                let entry = reg
                    .mounted
                    .get(&sid_for_task)
                    .ok_or_else(|| "Store not found".to_string())?;
                let own_address = store_own_email(entry).map(str::to_string);
                let msg = entry
                    .store
                    .pst()
                    .open_message(msg_nid)
                    .map_err(|e| e.to_string())?;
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
                // Read raw text body directly so `html_to_text` never runs while holding `stores_arc`.
                let raw_text_opt = msg
                    .raw_body(openpst_rs::BodyKind::Text)
                    .and_then(|b| (!b.is_empty()).then(|| String::from_utf8_lossy(&b).into_owned()));
                ReadMessagePayload {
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
                    text_opt: raw_text_opt,
                    headers_opt: msg.transport_headers(),
                    cid_map,
                }
            };

            let plain_text_opt = payload
                .text_opt
                .filter(|t| !t.trim().is_empty())
                .or_else(|| {
                    payload
                        .html_opt
                        .as_deref()
                        .and_then(|h| openpst_rs::html_to_text(h.as_bytes()).ok())
                });

            let preview: Option<String> = plain_text_opt
                .as_deref()
                .map(|t| t.chars().take(1024).collect());
            let junk_verdict = engine.evaluate_with_rules(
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

            let safe_sender_allowed = tc.permit_safe_senders_download
                && (junk_lists.is_safe(&payload.sender_email)
                    || junk_lists.is_safe_recipient(&payload.to));
            let sender_trusted = !tc.block_external_images
                || tc.is_sender_trusted(&payload.sender_email)
                || safe_sender_allowed;
            let should_load_external = load_external || sender_trusted;

            let from_display = format_from_display(&payload.sender_name, &payload.sender_email);
            let av_initials = avatar_initials(&payload.sender_name, &payload.sender_email);
            let av_seed = if !payload.sender_email.trim().is_empty() {
                payload.sender_email.as_str()
            } else {
                payload.sender_name.as_str()
            };
            let av_color = avatar_color(av_seed).to_string();
            let formatted_date = format_reader_date_local(
                payload
                    .received_iso
                    .as_deref()
                    .or(payload.sent_iso.as_deref()),
            );
            let attachment_size_texts: Vec<String> = payload
                .attachments
                .iter()
                .map(|a| format_bytes(a.size.max(0) as u64))
                .collect();

            let Some(raw_html) = payload.html_opt else {
                let plain_text = plain_text_opt.unwrap_or_else(|| "(empty message)".to_string());
                let safe_html = plain_text_to_safe_html(&plain_text);
                return Ok((
                    None,
                    RenderedMessage {
                        nid: msg_nid,
                        subject: payload.subject,
                        sender_name: payload.sender_name,
                        sender_email: payload.sender_email,
                        from_display,
                        avatar_initials: av_initials,
                        avatar_color: av_color,
                        formatted_date,
                        to: payload.to,
                        cc: payload.cc,
                        sent_iso: payload.sent_iso,
                        received_iso: payload.received_iso,
                        attachments: payload.attachments,
                        attachment_size_texts,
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
                    },
                ));
            };

            let origin = image_scheme_origin();
            let token = generate_random_token();
            let prefix = format!("{origin}/msg/{token}/");

            // Single-pass progressive sanitization: never blocks on remote image downloads!
            let final_doc = sanitize_email_html_progressive(
                &raw_html,
                &payload.cid_map,
                should_load_external,
                &prefix,
                origin,
            )
            .map_err(|e| e.to_string())?;

            let mut slots = Vec::with_capacity(final_doc.slots.len());
            for slot in final_doc.slots {
                match slot {
                    ServedImageSlot::Ready(img) => slots.push(CachedSlot::Ready {
                        mime_type: img.mime_type,
                        bytes: Arc::new(img.bytes),
                    }),
                    ServedImageSlot::PendingRemote { url, .. } => {
                        if let Some(Ok(cached_img)) = remote_cache_arc.get_cached(&url) {
                            if final_doc
                                .remaining_pixel_budget
                                .try_reserve(cached_img.preview_pixels())
                            {
                                slots.push(CachedSlot::Ready {
                                    mime_type: cached_img.mime_type,
                                    bytes: cached_img.bytes,
                                });
                                continue;
                            }
                        }
                        slots.push(CachedSlot::PendingRemote { url });
                    }
                }
            }

            let plain_text = plain_text_opt.unwrap_or_default();
            lock_recover(&image_cache_arc).insert_slots(
                token.clone(),
                slots,
                final_doc.remaining_pixel_budget,
            );

            Ok((
                Some(token),
                RenderedMessage {
                    nid: msg_nid,
                    subject: payload.subject,
                    sender_name: payload.sender_name,
                    sender_email: payload.sender_email,
                    from_display,
                    avatar_initials: av_initials,
                    avatar_color: av_color,
                    formatted_date,
                    to: payload.to,
                    cc: payload.cc,
                    sent_iso: payload.sent_iso,
                    received_iso: payload.received_iso,
                    attachments: payload.attachments,
                    attachment_size_texts,
                    safe_html: final_doc.html,
                    plain_text,
                    external_sources: final_doc.external_sources,
                    stats: final_doc.stats,
                    remote_loaded: should_load_external,
                    sender_trusted,
                    remote_errors: Vec::new(),
                    junk_verdict,
                },
            ))
        },
    )
    .await
    .map_err(|e| format!("PST reader task failed: {e}"))??;

    // Cache under the current epoch if nothing invalidated it while we were reading.
    if state.render_epoch.load(Ordering::Relaxed) == epoch {
        lock_recover(&state.rendered_cache).insert(cache_key, token_opt, rendered.clone());
    }
    Ok(rendered)
}

#[tauri::command]
pub async fn set_message_state(
    store_id: Option<String>,
    msg_nids: Vec<u32>,
    read: Option<bool>,
    flag: Option<i32>,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<ActionResult, String> {
    let stores_arc = Arc::clone(&state.stores);
    let nids_for_task = msg_nids.clone();
    let (resolved_sid, res) =
        tauri::async_runtime::spawn_blocking(move || -> Result<(String, ActionResult), String> {
            let mut reg = lock_recover(&stores_arc);
            let sid = reg.resolve_id(store_id.as_deref())?;
            let store = reg.get_mut(Some(&sid))?;
            let res = match store {
                OpenStore::AccountMirror { mirror, .. } => {
                    mirror
                        .local_set_state(&nids_for_task, read, flag.map(FlagStatus::from_mapi))
                        .map_err(|e| e.to_string())?;
                    ActionResult {
                        ok: true,
                        simulated: false,
                        message: format!(
                            "Updated {} message(s) in local mirror & queued remote sync.",
                            nids_for_task.len()
                        ),
                    }
                }
                OpenStore::RawPst {
                    pst,
                    is_sample,
                    allow_editing,
                    ..
                } if (*is_sample || *allow_editing) && pst.is_writable() => {
                    pst.set_message_state(&nids_for_task, read, flag)
                        .map_err(|e| e.to_string())?;
                    ActionResult {
                        ok: true,
                        simulated: false,
                        message: format!(
                            "Updated {} message(s) (read={read:?}, flag={flag:?}).",
                            nids_for_task.len()
                        ),
                    }
                }
                _ => ActionResult {
                    ok: false,
                    simulated: true,
                    message: "Read-only safety mode: state change skipped (real PST untouched)."
                        .into(),
                },
            };
            Ok((sid, res))
        })
        .await
        .map_err(|e| format!("State update worker failed: {e}"))??;

    if res.ok && read.is_some() {
        if read == Some(true) {
            lock_recover(&state.tray_indicator).mark_seen(&resolved_sid, &msg_nids);
        }
        let app_clone = app.clone();
        tauri::async_runtime::spawn_blocking(move || {
            if let Some(st) = app_clone.try_state::<AppState>() {
                reconcile_tray_indicator(&app_clone, &st);
            }
        });
    }
    Ok(res)
}

#[tauri::command]
pub fn delete_message(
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
        state.bump_render_epoch();
        lock_recover(&state.tray_indicator).mark_seen(&resolved_sid, &[msg_nid]);
        reconcile_tray_indicator(&app, &state);
    }
    Ok(res)
}

#[tauri::command]
pub fn move_message(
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
        state.bump_render_epoch();
        reconcile_tray_indicator(&app, &state);
    }
    Ok(res)
}

#[tauri::command]
pub fn delete_messages(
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
        state.bump_render_epoch();
        lock_recover(&state.tray_indicator).mark_seen(&resolved_sid, &msg_nids);
        reconcile_tray_indicator(&app, &state);
    }
    Ok(res)
}

#[tauri::command]
pub fn move_messages(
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
        state.bump_render_epoch();
        reconcile_tray_indicator(&app, &state);
    }
    Ok(res)
}

#[derive(Debug, Serialize)]
pub struct CreateFolderResult {
    ok: bool,
    simulated: bool,
    nid: Option<u32>,
    name: String,
    message: String,
}

#[derive(Debug, Serialize)]
pub struct TransferResultDto {
    ok: bool,
    transferred: usize,
    removed: usize,
    failed: usize,
    message: String,
}

#[tauri::command]
pub fn get_folder_orders(state: State<'_, AppState>) -> HashMap<String, Vec<String>> {
    lock_recover(&state.folder_orders).orders.clone()
}

#[tauri::command]
pub fn reorder_child_folders(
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

pub fn build_eml_bytes_from_pst_message(msg: &openpst_rs::Message<'_>) -> Result<Vec<u8>, String> {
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

pub fn copy_single_message_within_pst(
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

pub struct PreparedTransferMsg {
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
pub async fn transfer_messages(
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
pub async fn create_folder(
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

#[derive(Debug, Serialize)]
pub struct MessagePropertiesDto {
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
pub struct FolderPropertiesDto {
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

pub fn sanitize_attachment_filename(raw: &str) -> String {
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

pub fn write_file_safely_no_symlink(dest: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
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
pub fn save_attachment(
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
pub fn open_attachment(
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
pub fn export_message_eml(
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
pub fn get_message_properties(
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
pub fn get_folder_properties(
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
pub fn rename_folder(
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
pub fn delete_folder(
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
pub async fn empty_deleted_items(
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
pub async fn load_more_folder_messages(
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
pub async fn open_message_window(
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
