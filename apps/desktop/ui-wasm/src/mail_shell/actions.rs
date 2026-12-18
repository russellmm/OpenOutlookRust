//! Message mutations (transfer, delete, archive, read/unread, flag, junk actions, scan),
//! compose launcher, PST mounting, OAuth sign-in, account sync, Backstage Accounts view,
//! and OS Secret Store probe.

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen_futures::spawn_local;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlButtonElement, MouseEvent};

use crate::main_dialogs::{doc, get_el, input_val, set_input_val, set_text};
use crate::mail_shell::list::{render_message_list, update_spam_info_bar};
use crate::mail_shell::reader::{clear_reading_pane, open_message_async};
use crate::mail_shell::state::{
    apply_runtime_options, close_backstage, find_folder_in_store, flatten_folders, log,
    save_collapsed_stores, set_status, set_sync_status, update_store_metadata, AccountInfo,
    ShellCtx,
};
use crate::mail_shell::tree::{
    maybe_run_auto_spam_check_async, refresh_mounted_stores_async,
    refresh_stores_and_messages_async, select_folder_async,
};
use crate::tauri::{self, ClosureBag, OpenDialogOptions, SaveDialogFilter};

thread_local! {
    static BACKSTAGE_ACCT_CLOSURES: RefCell<ClosureBag> = RefCell::new(ClosureBag::default());
}

#[derive(Default, Clone)]
pub struct OpenComposeOpts {
    pub store_id: Option<String>,
    pub draft_nid: Option<u32>,
    pub mode: Option<String>,
    pub source_nid: Option<u32>,
    pub to_email: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OpenComposeArgs {
    store_id: Option<String>,
    draft_nid: Option<u32>,
    mode: Option<String>,
    source_nid: Option<u32>,
    to_email: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NeighborArgs {
    active_store_id: Option<String>,
    active_msg_nid: Option<u32>,
    removed_store_id: String,
    removed_nids: Vec<u32>,
}

#[derive(Deserialize)]
struct NeighborResp {
    store_id: String,
    nid: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TransferArgs {
    src_store_id: String,
    dest_store_id: String,
    msg_nids: Vec<u32>,
    dest_folder_nid: u32,
    is_copy: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DeleteArgs {
    store_id: String,
    msg_nids: Vec<u32>,
    permanent: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MoveArgs {
    store_id: String,
    dest_store_id: String,
    msg_nids: Vec<u32>,
    dest_folder_nid: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StateArgs {
    store_id: String,
    msg_nids: Vec<u32>,
    read: Option<bool>,
    flag: Option<u32>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct JunkActionArgs {
    store_id: String,
    msg_nids: Vec<u32>,
    action: String,
    also_trust: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ScanJunkArgs {
    store_id: String,
    folder_nid: u32,
    move_flagged: bool,
}

#[derive(Deserialize)]
struct ScanVerdict {
    #[serde(default)]
    summary: String,
}

#[derive(Deserialize)]
struct ScanHit {
    #[serde(default)]
    nid: u32,
    #[serde(default)]
    verdict: Option<ScanVerdict>,
}

#[derive(Deserialize)]
struct ScanJunkResp {
    #[serde(default)]
    scanned: u32,
    #[serde(default)]
    flagged: u32,
    #[serde(default)]
    hits: Vec<ScanHit>,
}

#[derive(Serialize)]
struct EmailArg {
    email: String,
}

#[derive(Serialize)]
struct PathArg {
    path: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AccountIdArg {
    account_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OAuthSignInArgs {
    provider: String,
    email_hint: Option<String>,
}

#[derive(Deserialize)]
struct OpResp {
    #[serde(default)]
    ok: bool,
    #[serde(default)]
    message: String,
}

use oo_ipc::{
    JunkListsSummary as JunkSummaryDto, OAuthConfigStatus as OAuthStatusDto,
    StoreSummary as StoreOpenSummary, SyncSummary as SyncSummaryDto,
};

#[derive(Deserialize)]
struct SecretProbeResp {
    #[serde(default)]
    ok: bool,
    #[serde(default)]
    backend: String,
    #[serde(default)]
    detail: String,
}

async fn compute_neighbor_after_removal(
    ctx: &ShellCtx,
    removed_nids: &[u32],
    store_id: &str,
) -> Option<(String, u32)> {
    let (active_sid, active_nid) = {
        let g = ctx.borrow();
        (
            g.active_msg_store_id
                .clone()
                .or_else(|| g.active_store_id.clone()),
            g.active_msg_nid,
        )
    };
    let res = tauri::invoke::<_, Option<NeighborResp>>(
        "compute_neighbor_selection",
        &NeighborArgs {
            active_store_id: active_sid,
            active_msg_nid: active_nid,
            removed_store_id: store_id.to_string(),
            removed_nids: removed_nids.to_vec(),
        },
    )
    .await
    .ok()
    .flatten()?;
    Some((res.store_id, res.nid))
}

async fn select_neighbor_or_clear(ctx: &ShellCtx, neighbor: Option<(String, u32)>) {
    if let Some((sid, nid)) = neighbor {
        let exists = {
            let g = ctx.borrow();
            let active_s = g.active_store_id.clone().unwrap_or_default();
            g.active_messages.iter().any(|r| {
                r.nid == nid
                    && (if !r.resolved_store_id.is_empty() {
                        r.resolved_store_id.as_str()
                    } else {
                        active_s.as_str()
                    }) == sid.as_str()
            })
        };
        if exists {
            open_message_async(ctx, Some(sid), nid, false).await;
            return;
        }
    }
    clear_reading_pane(ctx);
}

pub fn open_compose(ctx: &ShellCtx, opts: OpenComposeOpts) {
    let store_id = opts
        .store_id
        .or_else(|| ctx.borrow().get_effective_target_store_id());
    spawn_local(async move {
        if let Err(e) = tauri::invoke_unit(
            "open_compose_window",
            &OpenComposeArgs {
                store_id,
                draft_nid: opts.draft_nid,
                mode: opts.mode,
                source_nid: opts.source_nid,
                to_email: opts.to_email,
            },
        )
        .await
        {
            log(&format!("Failed opening compose window: {e}"), "err");
        }
    });
}

pub async fn execute_message_transfer_async(
    ctx: &ShellCtx,
    src_store_id: String,
    dest_store_id: String,
    nids: Vec<u32>,
    dest_folder_nid: u32,
    dest_name: String,
    is_copy: bool,
) {
    if nids.is_empty() || src_store_id.is_empty() || dest_store_id.is_empty() {
        return;
    }
    let (same_src, removed_active) = {
        let g = ctx.borrow();
        let same = !is_copy
            && dest_store_id == src_store_id
            && g.active_folder_nid == Some(dest_folder_nid);
        let rem = !is_copy
            && g.active_msg_nid.map(|n| nids.contains(&n)).unwrap_or(false)
            && g.active_msg_store_id.as_deref() == Some(src_store_id.as_str());
        (same, rem)
    };
    if same_src {
        return;
    }
    let neighbor = if removed_active {
        compute_neighbor_after_removal(ctx, &nids, &src_store_id).await
    } else {
        None
    };
    let verb = if is_copy { "Copying" } else { "Moving" };
    let dn = if dest_name.is_empty() {
        "folder"
    } else {
        &dest_name
    };
    set_status(&format!(
        "{verb} {} message{} to {dn}…",
        nids.len(),
        if nids.len() == 1 { "" } else { "s" }
    ));

    match tauri::invoke::<_, OpResp>(
        "transfer_messages",
        &TransferArgs {
            src_store_id,
            dest_store_id,
            msg_nids: nids,
            dest_folder_nid,
            is_copy,
        },
    )
    .await
    {
        Ok(res) => {
            log(&res.message, if res.ok { "ok" } else { "warn" });
            set_status(&res.message);
            if res.ok {
                if !is_copy {
                    ctx.borrow_mut().checked_nids.clear();
                }
                refresh_stores_and_messages_async(ctx).await;
                if removed_active {
                    select_neighbor_or_clear(ctx, neighbor).await;
                }
            }
        }
        Err(err) => {
            let act = if is_copy { "Copy" } else { "Move" };
            log(&format!("{act} failed: {err}"), "err");
            set_status(&format!("{act} failed: {err}"));
        }
    }
}

pub fn execute_message_transfer(
    ctx: &ShellCtx,
    src_store_id: String,
    dest_store_id: String,
    nids: Vec<u32>,
    dest_folder_nid: u32,
    dest_name: String,
    is_copy: bool,
) {
    let c = Rc::clone(ctx);
    spawn_local(async move {
        execute_message_transfer_async(
            &c,
            src_store_id,
            dest_store_id,
            nids,
            dest_folder_nid,
            dest_name,
            is_copy,
        )
        .await;
    });
}

pub async fn delete_messages_for_async(ctx: &ShellCtx, sid: String, nids: Vec<u32>) {
    delete_messages_with_mode_async(ctx, sid, nids, false).await;
}

/// `permanent = true` purges the messages (Shift+Delete) instead of moving them to Deleted Items.
pub async fn delete_messages_with_mode_async(
    ctx: &ShellCtx,
    sid: String,
    nids: Vec<u32>,
    permanent: bool,
) {
    if nids.is_empty() || sid.is_empty() {
        return;
    }
    let removed_active = {
        let g = ctx.borrow();
        g.active_msg_nid.map(|n| nids.contains(&n)).unwrap_or(false)
            && g.active_msg_store_id.as_deref() == Some(sid.as_str())
    };
    let neighbor = if removed_active {
        compute_neighbor_after_removal(ctx, &nids, &sid).await
    } else {
        None
    };
    match tauri::invoke::<_, OpResp>(
        "delete_messages",
        &DeleteArgs {
            store_id: sid,
            msg_nids: nids.clone(),
            permanent,
        },
    )
    .await
    {
        Ok(res) => {
            log(&res.message, if res.ok { "ok" } else { "warn" });
            if !res.ok {
                set_status(if res.message.is_empty() {
                    "Delete skipped."
                } else {
                    &res.message
                });
                return;
            }
            {
                let mut g = ctx.borrow_mut();
                for nid in &nids {
                    g.checked_nids.remove(nid);
                    g.spam_hit_nids.remove(nid);
                    g.spam_hit_reasons.remove(nid);
                }
            }
            update_spam_info_bar(ctx);
            refresh_stores_and_messages_async(ctx).await;
            if removed_active {
                select_neighbor_or_clear(ctx, neighbor).await;
            }
        }
        Err(e) => {
            log(&format!("Delete failed: {e}"), "err");
            set_status(&format!("Delete failed: {e}"));
        }
    }
}

pub fn delete_messages_for(ctx: &ShellCtx, sid: String, nids: Vec<u32>) {
    let c = Rc::clone(ctx);
    spawn_local(async move {
        delete_messages_for_async(&c, sid, nids).await;
    });
}

pub fn delete_selected_messages(ctx: &ShellCtx) {
    let by_store = ctx.borrow().get_effective_targets_by_store();
    if by_store.is_empty() {
        return;
    }
    let c = Rc::clone(ctx);
    spawn_local(async move {
        for (sid, nids) in by_store {
            delete_messages_for_async(&c, sid, nids).await;
        }
    });
}

/// Shift+Delete: permanently delete the selection after an explicit confirmation.
pub fn delete_selected_messages_permanently(ctx: &ShellCtx) {
    let by_store = ctx.borrow().get_effective_targets_by_store();
    let count: usize = by_store.values().map(|n| n.len()).sum();
    if count == 0 {
        return;
    }
    let prompt = format!(
        "Permanently delete {count} message(s)? They will not go to Deleted Items and cannot be recovered."
    );
    let c = Rc::clone(ctx);
    spawn_local(async move {
        if !tauri::confirm_dialog(&prompt).await {
            set_status("Permanent delete cancelled.");
            return;
        }
        for (sid, nids) in by_store {
            delete_messages_with_mode_async(&c, sid, nids, true).await;
        }
    });
}

pub fn archive_messages_for(ctx: &ShellCtx, sid: String, nids: Vec<u32>) {
    if nids.is_empty() || sid.is_empty() {
        return;
    }
    let archive_nid = {
        let g = ctx.borrow();
        g.get_store_by_id(&sid)
            .and_then(|s| find_folder_in_store(s, "archive"))
            .map(|f| f.nid)
    };
    let Some(dest_folder_nid) = archive_nid else {
        log("No Archive folder found in active mailbox.", "warn");
        return;
    };
    let c = Rc::clone(ctx);
    spawn_local(async move {
        let removed_active = {
            let g = c.borrow();
            g.active_msg_nid.map(|n| nids.contains(&n)).unwrap_or(false)
                && g.active_msg_store_id.as_deref() == Some(sid.as_str())
        };
        let neighbor = if removed_active {
            compute_neighbor_after_removal(&c, &nids, &sid).await
        } else {
            None
        };
        match tauri::invoke::<_, OpResp>(
            "move_messages",
            &MoveArgs {
                store_id: sid.clone(),
                dest_store_id: sid,
                msg_nids: nids,
                dest_folder_nid,
            },
        )
        .await
        {
            Ok(res) => {
                log(&format!("{} → Archive", res.message), if res.ok { "ok" } else { "warn" });
                if res.ok {
                    c.borrow_mut().checked_nids.clear();
                    refresh_stores_and_messages_async(&c).await;
                    if removed_active {
                        select_neighbor_or_clear(&c, neighbor).await;
                    }
                }
            }
            Err(e) => log(&format!("Archive failed: {e}"), "err"),
        }
    });
}

pub fn archive_selected_messages(ctx: &ShellCtx) {
    let (sid, nids) = {
        let g = ctx.borrow();
        (g.get_effective_target_store_id(), g.get_effective_target_nids())
    };
    if let Some(s) = sid {
        archive_messages_for(ctx, s, nids);
    }
}

pub fn set_read_state_for(ctx: &ShellCtx, sid: String, nids: Vec<u32>, mark_read: bool) {
    if nids.is_empty() || sid.is_empty() {
        return;
    }
    let c = Rc::clone(ctx);
    spawn_local(async move {
        match tauri::invoke::<_, OpResp>(
            "set_message_state",
            &StateArgs {
                store_id: sid,
                msg_nids: nids,
                read: Some(mark_read),
                flag: None,
            },
        )
        .await
        {
            Ok(res) => {
                log(&res.message, if res.ok { "ok" } else { "warn" });
                if res.ok {
                    refresh_stores_and_messages_async(&c).await;
                }
            }
            Err(e) => log(&format!("Toggle read state failed: {e}"), "err"),
        }
    });
}

pub fn toggle_unread_selected(ctx: &ShellCtx) {
    let (sid, nids, currently_unread) = {
        let g = ctx.borrow();
        let nids = g.get_effective_target_nids();
        let sid = g.get_effective_target_store_id();
        let unread = nids
            .first()
            .and_then(|nid| g.active_messages.iter().find(|r| r.nid == *nid))
            .map(|r| r.is_unread())
            .unwrap_or(false);
        (sid, nids, unread)
    };
    if let Some(s) = sid {
        set_read_state_for(ctx, s, nids, currently_unread);
    }
}

pub fn set_flag_for(ctx: &ShellCtx, sid: String, nids: Vec<u32>, flag_val: u32) {
    if nids.is_empty() || sid.is_empty() {
        return;
    }
    let c = Rc::clone(ctx);
    spawn_local(async move {
        match tauri::invoke::<_, OpResp>(
            "set_message_state",
            &StateArgs {
                store_id: sid,
                msg_nids: nids,
                read: None,
                flag: Some(flag_val),
            },
        )
        .await
        {
            Ok(res) => {
                log(&res.message, if res.ok { "ok" } else { "warn" });
                if res.ok {
                    refresh_stores_and_messages_async(&c).await;
                }
            }
            Err(e) => log(&format!("Flag update failed: {e}"), "err"),
        }
    });
}

pub fn set_flag_selected(ctx: &ShellCtx, flag_val: u32) {
    let (sid, nids) = {
        let g = ctx.borrow();
        (g.get_effective_target_store_id(), g.get_effective_target_nids())
    };
    if let Some(s) = sid {
        set_flag_for(ctx, s, nids, flag_val);
    }
}

pub fn perform_junk_action(
    ctx: &ShellCtx,
    sid: String,
    nids: Vec<u32>,
    action: &str,
    also_trust: bool,
) {
    if sid.is_empty() || nids.is_empty() {
        log("Select a message first.", "warn");
        return;
    }
    let act = action.to_string();
    let c = Rc::clone(ctx);
    spawn_local(async move {
        let moves_item = act == "block_sender" || act == "not_junk";
        let removed_active = {
            let g = c.borrow();
            moves_item
                && g.active_msg_nid.map(|n| nids.contains(&n)).unwrap_or(false)
                && g.active_msg_store_id.as_deref() == Some(sid.as_str())
        };
        let neighbor = if removed_active {
            compute_neighbor_after_removal(&c, &nids, &sid).await
        } else {
            None
        };
        match tauri::invoke::<_, OpResp>(
            "junk_action_message",
            &JunkActionArgs {
                store_id: sid,
                msg_nids: nids.clone(),
                action: act,
                also_trust,
            },
        )
        .await
        {
            Ok(res) => {
                log(&res.message, if res.ok { "ok" } else { "warn" });
                if res.ok {
                    if moves_item {
                        {
                            // Forget only the moved messages: other flagged
                            // spam stays highlighted for the info bar.
                            let mut g = c.borrow_mut();
                            for nid in &nids {
                                g.checked_nids.remove(nid);
                                g.spam_hit_nids.remove(nid);
                                g.spam_hit_reasons.remove(nid);
                            }
                        }
                        update_spam_info_bar(&c);
                    }
                    refresh_stores_and_messages_async(&c).await;
                    if removed_active {
                        select_neighbor_or_clear(&c, neighbor).await;
                    } else if !moves_item {
                        let (ams, amn, asid, afn, afname) = {
                            let g = c.borrow();
                            (
                                g.active_msg_store_id.clone(),
                                g.active_msg_nid,
                                g.active_store_id.clone(),
                                g.active_folder_nid,
                                g.active_folder_name.clone(),
                            )
                        };
                        if let Some(nid) = amn {
                            open_message_async(&c, ams, nid, false).await;
                        }
                        if let (Some(s), Some(fnid)) = (asid, afn) {
                            maybe_run_auto_spam_check_async(&c, s, fnid, afname, true).await;
                        }
                    }
                }
            }
            Err(e) => log(&format!("Junk action failed: {e}"), "err"),
        }
    });
}

pub fn perform_not_junk_action(ctx: &ShellCtx, sid: String, nids: Vec<u32>) {
    if sid.is_empty() || nids.is_empty() {
        return;
    }
    let c = Rc::clone(ctx);
    spawn_local(async move {
        let also_trust = tauri::confirm_dialog(
            "Move selected message(s) to Inbox?\n\nClick OK to ALSO add the sender to Safe Senders, or Cancel to move without modifying Safe Senders.",
        )
        .await;
        perform_junk_action(&c, sid, nids, "not_junk", also_trust);
    });
}

pub fn run_junk_scan(ctx: &ShellCtx) {
    let (sid, fnid) = {
        let g = ctx.borrow();
        (g.active_store_id.clone(), g.active_folder_nid)
    };
    let (Some(store_id), Some(folder_nid)) = (sid, fnid) else {
        return;
    };
    set_status("Scanning folder with the Hotmail Junk Cleaner rules…");
    let c = Rc::clone(ctx);
    spawn_local(async move {
        match tauri::invoke::<_, ScanJunkResp>(
            "scan_folder_junk",
            &ScanJunkArgs {
                store_id,
                folder_nid,
                move_flagged: false,
            },
        )
        .await
        {
            Ok(res) => {
                {
                    let mut g = c.borrow_mut();
                    let prev: Vec<u32> = g.spam_hit_nids.iter().copied().collect();
                    for nid in prev {
                        g.checked_nids.remove(&nid);
                    }
                    g.spam_hit_nids.clear();
                    g.spam_hit_reasons.clear();
                    for hit in &res.hits {
                        g.spam_hit_nids.insert(hit.nid);
                        let summary = hit
                            .verdict
                            .as_ref()
                            .map(|v| v.summary.clone())
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| "Flagged as junk".to_string());
                        g.spam_hit_reasons.insert(hit.nid, summary);
                        g.checked_nids.insert(hit.nid);
                    }
                }
                update_spam_info_bar(&c);
                render_message_list(&c, None);
                if res.flagged == 0 {
                    log(
                        &format!(
                            "Junk scan complete: 0 spam messages found among {} item(s).",
                            res.scanned
                        ),
                        "ok",
                    );
                } else {
                    log(
                        &format!(
                            "Junk scan flagged {} of {} message(s) and ticked them for review.",
                            res.flagged, res.scanned
                        ),
                        "warn",
                    );
                }
            }
            Err(e) => log(&format!("Junk scan failed: {e}"), "err"),
        }
    });
}

pub fn mark_sender_address(ctx: &ShellCtx, kind: &str, email: Option<String>) {
    let Some(email) = email.filter(|s| !s.is_empty()) else {
        log("Select a message first to mark its sender.", "warn");
        return;
    };
    let cmd = if kind == "safe" {
        "mark_sender_safe"
    } else {
        "mark_sender_blocked"
    };
    let c = Rc::clone(ctx);
    spawn_local(async move {
        match tauri::invoke::<_, String>(cmd, &EmailArg { email }).await {
            Ok(msg) => {
                log(&msg, "ok");
                let (ams, amn, asid, afn, afname) = {
                    let g = c.borrow();
                    (
                        g.active_msg_store_id.clone(),
                        g.active_msg_nid,
                        g.active_store_id.clone(),
                        g.active_folder_nid,
                        g.active_folder_name.clone(),
                    )
                };
                if let Some(nid) = amn {
                    open_message_async(&c, ams, nid, false).await;
                }
                if let (Some(s), Some(fnid)) = (asid, afn) {
                    maybe_run_auto_spam_check_async(&c, s, fnid, afname, true).await;
                }
            }
            Err(e) => log(&format!("Update sender list failed: {e}"), "err"),
        }
    });
}

pub fn mark_current_sender(ctx: &ShellCtx, kind: &str) {
    let email = ctx
        .borrow()
        .active_rendered_msg
        .as_ref()
        .map(|m| m.sender_email.clone());
    mark_sender_address(ctx, kind, email);
}

// ==================== STORES, ACCOUNTS & SYNC ====================

async fn open_store_inbox(ctx: &ShellCtx, store_id: &str) {
    let target = {
        let g = ctx.borrow();
        g.get_store_by_id(store_id).and_then(|s| {
            find_folder_in_store(s, "inbox")
                .or_else(|| {
                    let mut fl = Vec::new();
                    flatten_folders(&s.folders, 0, &mut fl, &s.store_id, s.ipm_root);
                    fl.into_iter().next()
                })
                .map(|f| (f.nid, f.name))
        })
    };
    if let Some((nid, name)) = target {
        select_folder_async(ctx, store_id.to_string(), nid, name).await;
    }
}

pub async fn open_sample_pst_async(ctx: &ShellCtx) {
    match tauri::invoke_no_args::<StoreOpenSummary>("create_sample_pst").await {
        Ok(summary) => {
            ctx.borrow_mut().collapsed_stores.remove(&summary.store_id);
            save_collapsed_stores(ctx);
            refresh_mounted_stores_async(ctx, false).await;
            open_store_inbox(ctx, &summary.store_id).await;
            close_backstage();
            log(&format!("Added sample mailbox: {}", summary.display_name), "ok");
        }
        Err(e) => log(&format!("Failed opening sample PST: {e}"), "err"),
    }
}

pub fn open_sample_pst(ctx: &ShellCtx) {
    let c = Rc::clone(ctx);
    spawn_local(async move {
        open_sample_pst_async(&c).await;
    });
}

pub async fn open_read_only_pst_async(ctx: &ShellCtx) {
    let opts = OpenDialogOptions {
        title: "Add Outlook Data File (.pst / .ost) to Folder Tree — Read-Only",
        multiple: false,
        filters: Some(vec![SaveDialogFilter {
            name: "Outlook Data Files",
            extensions: vec!["pst", "ost"],
        }]),
    };
    match tauri::dialog_open_file(&opts).await {
        Ok(Some(path)) => match tauri::invoke::<_, StoreOpenSummary>("open_pst_readonly", &PathArg { path }).await {
            Ok(summary) => {
                ctx.borrow_mut().collapsed_stores.remove(&summary.store_id);
                save_collapsed_stores(ctx);
                refresh_mounted_stores_async(ctx, false).await;
                open_store_inbox(ctx, &summary.store_id).await;
                close_backstage();
                log(
                    &format!("Mounted PST (Read-Only) in folder tree: {}", summary.display_name),
                    "ok",
                );
            }
            Err(e) => log(&format!("Open PST failed: {e}"), "err"),
        },
        Ok(None) => {}
        Err(e) => log(&format!("Open PST failed: {e}"), "err"),
    }
}

pub fn open_read_only_pst(ctx: &ShellCtx) {
    let c = Rc::clone(ctx);
    spawn_local(async move {
        open_read_only_pst_async(&c).await;
    });
}

pub async fn trigger_account_sync_async(ctx: &ShellCtx, account_id: Option<String>) {
    let targets: Vec<AccountInfo> = {
        let g = ctx.borrow();
        match account_id.as_deref().filter(|s| !s.is_empty()) {
            Some(id) => g
                .connected_accounts
                .iter()
                .filter(|a| a.id == id)
                .cloned()
                .collect(),
            None => g.connected_accounts.clone(),
        }
    };
    if targets.is_empty() {
        log(
            "No cloud account connected yet. Sign in via File → Account Information.",
            "warn",
        );
        return;
    }

    let mut total_new = 0u64;
    let mut total_updated = 0u64;
    let mut had_err = false;
    let mut auth_expired_email: Option<String> = None;
    let total_t = targets.len();

    for (i, acct) in targets.into_iter().enumerate() {
        set_sync_status(&format!("⟳ Syncing {}…", acct.email));
        set_status(&format!("Syncing ({}/{total_t}) {}…", i + 1, acct.email));
        match tauri::invoke::<_, SyncSummaryDto>(
            "sync_account",
            &AccountIdArg {
                account_id: acct.id.clone(),
            },
        )
        .await
        {
            Ok(summary) => {
                total_new += summary.imported as u64;
                total_updated += summary.updated as u64;
                let detail = if summary.detail.is_empty() {
                    format!("Synced {}.", summary.email)
                } else {
                    summary.detail
                };
                set_status(&detail);
            }
            Err(e) => {
                had_err = true;
                let lower = e.to_ascii_lowercase();
                if auth_expired_email.is_none()
                    && (lower.contains("invalid_grant")
                        || lower.contains("expired or revoked")
                        || lower.contains("not signed in")
                        || lower.contains("aadsts")
                        || lower.contains("401"))
                {
                    auth_expired_email = Some(acct.email.clone());
                }
                set_status(&format!("Sync failed for {}: {e}", acct.email));
            }
        }
        refresh_stores_and_messages_async(ctx).await;
    }

    let now_time = js_sys::Date::new_0()
        .to_locale_time_string("en-US")
        .as_string()
        .unwrap_or_default();
    let sync_msg = if let Some(email) = auth_expired_email {
        format!("⚠ Sign-in expired ({email}) — click for log")
    } else if had_err {
        format!("⚠ Sync finished with warning · {now_time}")
    } else {
        format!("✓ Up to date · {now_time}")
    };
    set_sync_status(&sync_msg);
    set_status(&format!(
        "Send/Receive complete ({total_t} account(s): +{total_new} new, {total_updated} updated)."
    ));
}

pub fn trigger_account_sync(ctx: &ShellCtx, account_id: Option<String>) {
    let c = Rc::clone(ctx);
    spawn_local(async move {
        trigger_account_sync_async(&c, account_id).await;
    });
}

pub fn start_oauth_sign_in_with_hint(
    ctx: &ShellCtx,
    provider: String,
    email_hint: Option<String>,
) {
    let clean_hint = email_hint
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    set_status(&format!("Opening browser for {provider} sign-in…"));
    let c = Rc::clone(ctx);
    spawn_local(async move {
        match tauri::invoke::<_, AccountInfo>(
            "start_oauth_signin",
            &OAuthSignInArgs {
                provider: provider.clone(),
                email_hint: clean_hint,
            },
        )
        .await
        {
            Ok(acct) => {
                log(&format!("Signed in as {} ({}).", acct.email, acct.provider), "ok");
                refresh_accounts_view_async(&c).await;
                if let Ok(summary) = tauri::invoke::<_, StoreOpenSummary>(
                    "open_account_mirror",
                    &AccountIdArg {
                        account_id: acct.id.clone(),
                    },
                )
                .await
                {
                    c.borrow_mut().collapsed_stores.remove(&summary.store_id);
                    save_collapsed_stores(&c);
                    refresh_mounted_stores_async(&c, false).await;
                    open_store_inbox(&c, &summary.store_id).await;
                    close_backstage();
                    trigger_account_sync_async(&c, Some(acct.id)).await;
                }
            }
            Err(e) => log(&format!("{provider} sign-in failed: {e}"), "err"),
        }
    });
}

pub fn start_oauth_sign_in(ctx: &ShellCtx, provider: String) {
    let hint_val = input_val("signin-email-hint").trim().to_string();
    let email_hint = if hint_val.is_empty() {
        None
    } else {
        Some(hint_val)
    };
    start_oauth_sign_in_with_hint(ctx, provider, email_hint);
}

pub async fn refresh_accounts_view_async(ctx: &ShellCtx) {
    let r_accts = tauri::invoke_no_args::<Vec<AccountInfo>>("list_accounts").await;
    let r_auth_states =
        tauri::invoke_no_args::<Vec<oo_ipc::AccountAuthState>>("get_account_auth_states").await;
    let r_oauth = tauri::invoke_no_args::<OAuthStatusDto>("get_oauth_config_status").await;
    let r_junk = tauri::invoke_no_args::<JunkSummaryDto>("get_junk_summary").await;
    let r_settings = tauri::invoke_no_args::<Value>("get_settings").await;

    let (Ok(accounts), Ok(oauth_status), Ok(junk_summary), Ok(settings)) =
        (r_accts, r_oauth, r_junk, r_settings)
    else {
        log("Failed loading Account Information.", "err");
        return;
    };

    let mut auth_expired_map = std::collections::HashMap::new();
    if let Ok(states) = r_auth_states {
        for st in states {
            if st.auth_expired {
                auth_expired_map.insert(st.account_id, st.error);
            }
        }
    }

    {
        let mut g = ctx.borrow_mut();
        g.connected_accounts = accounts.clone();
        g.auth_expired = auth_expired_map.clone();
    }
    apply_runtime_options(ctx, settings.clone());
    update_store_metadata(ctx);
    crate::main_dialogs::refresh_backstage_info_header();
    crate::main_dialogs::refresh_office_account_page();

    let ms_ready = !oauth_status.microsoft_client_id.is_empty();
    let gg_ready = !oauth_status.google_client_id.is_empty();
    set_text(
        "oauth-config-status-text",
        &format!(
            "Microsoft OAuth: {} · Google OAuth: {} (Override path: {})",
            if ms_ready { "Configured ✓" } else { "Not set" },
            if gg_ready { "Configured ✓" } else { "Not set" },
            oauth_status.config_path
        ),
    );
    set_input_val("oauth-ms-client", &oauth_status.microsoft_client_id);
    set_input_val(
        "oauth-ms-tenant",
        if oauth_status.microsoft_tenant.is_empty() {
            "consumers"
        } else {
            &oauth_status.microsoft_tenant
        },
    );
    set_input_val("oauth-google-client", &oauth_status.google_client_id);

    if let (Some(list_el), Some(d)) = (get_el::<Element>("accounts-list"), doc()) {
        list_el.set_inner_html("");
        BACKSTAGE_ACCT_CLOSURES.with(|b| b.borrow_mut().clear_deferred());
        if accounts.is_empty() {
            list_el.set_inner_html(
                "<div class=\"empty-state\" style=\"padding:12px;\">No cloud accounts connected yet. Click <strong>Sign In with Microsoft</strong> or <strong>Sign In with Google</strong> above.</div>",
            );
        } else {
            for acct in accounts {
                let Ok(card) = d.create_element("div") else {
                    continue;
                };
                let expired_reason = auth_expired_map.get(&acct.id).cloned();
                let is_expired = expired_reason.is_some();
                card.set_class_name(if is_expired {
                    "account-card account-card-expired"
                } else {
                    "account-card"
                });
                if let Ok(meta) = d.create_element("div") {
                    meta.set_class_name("account-card-meta");
                    if let Ok(title_row) = d.create_element("div") {
                        if let Ok(title) = d.create_element("strong") {
                            let name = if acct.display_name.is_empty() {
                                acct.email.as_str()
                            } else {
                                acct.display_name.as_str()
                            };
                            title.set_text_content(Some(&format!("{name} ({})", acct.provider)));
                            let _ = title_row.append_child(&title);
                        }
                        if let Some(ref reason) = expired_reason {
                            if let Ok(badge) = d.create_element("span") {
                                badge.set_class_name("auth-expired-badge");
                                let _ = badge.set_attribute("title", reason);
                                badge.set_text_content(Some("⚠ Sign-in expired"));
                                let _ = title_row.append_child(&badge);
                            }
                        }
                        let _ = meta.append_child(&title_row);
                    }
                    if let Ok(sub) = d.create_element("span") {
                        let _ = sub.set_attribute(
                            "style",
                            "font-size:12px;color:var(--text-secondary);",
                        );
                        sub.set_text_content(Some(&acct.email));
                        let _ = meta.append_child(&sub);
                    }
                    if is_expired {
                        if let Ok(hint) = d.create_element("span") {
                            hint.set_class_name("account-expired-hint");
                            hint.set_text_content(Some(
                                "Session expired — click Sign In Again to reconnect without losing local mail.",
                            ));
                            let _ = meta.append_child(&hint);
                        }
                    }
                    let _ = card.append_child(&meta);
                }
                if let Ok(acts) = d.create_element("div") {
                    acts.set_class_name("account-card-actions");

                    // Go to Inbox
                    if let Ok(b_el) = d.create_element("button") {
                        if let Ok(btn) = b_el.dyn_into::<HtmlButtonElement>() {
                            btn.set_class_name("btn btn-small");
                            btn.set_text_content(Some("Go to Inbox"));
                            let c = Rc::clone(ctx);
                            let aid = acct.id.clone();
                            let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_| {
                                let c2 = Rc::clone(&c);
                                let aid2 = aid.clone();
                                spawn_local(async move {
                                    if let Ok(summary) = tauri::invoke::<_, StoreOpenSummary>(
                                        "open_account_mirror",
                                        &AccountIdArg { account_id: aid2 },
                                    )
                                    .await
                                    {
                                        c2.borrow_mut().collapsed_stores.remove(&summary.store_id);
                                        save_collapsed_stores(&c2);
                                        refresh_mounted_stores_async(&c2, false).await;
                                        open_store_inbox(&c2, &summary.store_id).await;
                                        close_backstage();
                                    }
                                });
                            });
                            let _ = btn
                                .add_event_listener_with_callback("click", cb.as_ref().unchecked_ref());
                            BACKSTAGE_ACCT_CLOSURES.with(|b| b.borrow_mut().push(cb));
                            let _ = acts.append_child(&btn);
                        }
                    }

                    if is_expired {
                        // One-click Sign In Again (re-authenticates in place with email hint)
                        if let Ok(b_el) = d.create_element("button") {
                            if let Ok(btn) = b_el.dyn_into::<HtmlButtonElement>() {
                                btn.set_class_name("btn btn-danger-solid btn-small");
                                btn.set_text_content(Some("Sign In Again"));
                                let _ = btn.set_attribute("data-reauth-acct", &acct.id);
                                let c = Rc::clone(ctx);
                                let prov = acct.provider.clone();
                                let email = acct.email.clone();
                                let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_| {
                                    start_oauth_sign_in_with_hint(
                                        &c,
                                        prov.clone(),
                                        Some(email.clone()),
                                    );
                                });
                                let _ = btn.add_event_listener_with_callback(
                                    "click",
                                    cb.as_ref().unchecked_ref(),
                                );
                                BACKSTAGE_ACCT_CLOSURES.with(|b| b.borrow_mut().push(cb));
                                let _ = acts.append_child(&btn);
                            }
                        }
                    } else {
                        // Sync Now
                        if let Ok(b_el) = d.create_element("button") {
                            if let Ok(btn) = b_el.dyn_into::<HtmlButtonElement>() {
                                btn.set_class_name("btn btn-primary btn-small");
                                btn.set_text_content(Some("Sync Now"));
                                let c = Rc::clone(ctx);
                                let aid = acct.id.clone();
                                let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_| {
                                    trigger_account_sync(&c, Some(aid.clone()));
                                });
                                let _ = btn.add_event_listener_with_callback(
                                    "click",
                                    cb.as_ref().unchecked_ref(),
                                );
                                BACKSTAGE_ACCT_CLOSURES.with(|b| b.borrow_mut().push(cb));
                                let _ = acts.append_child(&btn);
                            }
                        }
                    }

                    // Sign Out
                    if let Ok(b_el) = d.create_element("button") {
                        if let Ok(btn) = b_el.dyn_into::<HtmlButtonElement>() {
                            btn.set_class_name("btn btn-danger btn-small");
                            btn.set_text_content(Some("Sign Out"));
                            let c = Rc::clone(ctx);
                            let aid = acct.id.clone();
                            let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_| {
                                let c2 = Rc::clone(&c);
                                let aid2 = aid.clone();
                                spawn_local(async move {
                                    if let Ok(msg) = tauri::invoke::<_, String>(
                                        "remove_account",
                                        &AccountIdArg { account_id: aid2 },
                                    )
                                    .await
                                    {
                                        log(&msg, "warn");
                                        refresh_accounts_view_async(&c2).await;
                                        refresh_mounted_stores_async(&c2, true).await;
                                    }
                                });
                            });
                            let _ = btn
                                .add_event_listener_with_callback("click", cb.as_ref().unchecked_ref());
                            BACKSTAGE_ACCT_CLOSURES.with(|b| b.borrow_mut().push(cb));
                            let _ = acts.append_child(&btn);
                        }
                    }
                    let _ = card.append_child(&acts);
                }
                let _ = list_el.append_child(&card);
            }
        }
    }

    if let (Some(stats_el), Some(d)) = (get_el::<Element>("junk-stats-summary"), doc()) {
        stats_el.set_inner_html("");
        let tc_senders = settings
            .get("trust_center")
            .and_then(|t| t.get("trusted_senders"))
            .and_then(|v| v.as_array())
            .map(|a| a.len())
            .unwrap_or(0);
        let tc_domains = settings
            .get("trust_center")
            .and_then(|t| t.get("trusted_domains"))
            .and_then(|v| v.as_array())
            .map(|a| a.len())
            .unwrap_or(0);
        let pills = [
            format!(
                "Safe senders/domains: {}",
                junk_summary.safe_senders + junk_summary.safe_domains
            ),
            format!(
                "Blocked senders/domains: {}",
                junk_summary.blocked_senders + junk_summary.blocked_domains
            ),
            format!(
                "Junk keywords: {} (threshold {})",
                junk_summary.keywords_count, junk_summary.threshold
            ),
            format!("Trust Center allowlist: {}", tc_senders + tc_domains),
        ];
        for text in pills {
            if let Ok(sp) = d.create_element("span") {
                sp.set_class_name("pill-badge");
                sp.set_text_content(Some(&text));
                let _ = stats_el.append_child(&sp);
            }
        }
    }
}

pub fn refresh_accounts_view(ctx: &ShellCtx) {
    let c = Rc::clone(ctx);
    spawn_local(async move {
        refresh_accounts_view_async(&c).await;
    });
}

pub fn run_secret_probe() {
    spawn_local(async move {
        match tauri::invoke_no_args::<SecretProbeResp>("probe_secret_store").await {
            Ok(res) => log(
                &format!("OS Secret Store ({}): {}", res.backend, res.detail),
                if res.ok { "ok" } else { "warn" },
            ),
            Err(e) => log(&format!("Secret probe failed: {e}"), "err"),
        }
    });
}
