//! Sandboxed Reading Pane (`open_message`, `clear_reading_pane`, `update_reading_body_mode`),
//! attachment Save/Open, EML export, Popout Reader launch, Message/Folder Properties modal,
//! PST Integrity Report modal, and About OpenOutlook modal.

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen_futures::spawn_local;
use serde::{Deserialize, Serialize};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlButtonElement, HtmlElement, HtmlIFrameElement, MouseEvent};

use crate::main_dialogs::{
    doc, format_reader_date, get_el, reset_modal_position_by_id, set_hidden, set_text,
};
use crate::mail_shell::state::{
    format_bytes_mail, log, open_popup_menu, set_status, AttachmentInfo, MenuItem, RenderedMessage,
    ShellCtx,
};
use crate::mail_shell::tree::refresh_mounted_stores;
use crate::tauri::{self, ClosureBag, SaveDialogFilter, SaveDialogOptions};

thread_local! {
    static ATT_CLOSURES: RefCell<ClosureBag> = RefCell::new(ClosureBag::default());
    static MARK_READ_CLOSURES: RefCell<ClosureBag> = RefCell::new(ClosureBag::default());
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReadMessageArgs {
    store_id: String,
    msg_nid: u32,
    load_external: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SetStateArgs {
    store_id: String,
    msg_nids: Vec<u32>,
    read: Option<bool>,
    flag: Option<u32>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OpenMsgWinArgs {
    store_id: String,
    msg_nid: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SaveAttArgs {
    store_id: String,
    msg_nid: u32,
    att_index: usize,
    dest_path: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OpenAttArgs {
    store_id: String,
    msg_nid: u32,
    att_index: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExportEmlArgs {
    store_id: String,
    msg_nid: u32,
    dest_path: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MsgPropsArgs {
    store_id: String,
    msg_nid: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FolderPropsArgs {
    store_id: String,
    folder_nid: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StoreIdArg {
    store_id: Option<String>,
}

#[derive(Deserialize)]
struct MessagePropsDto {
    #[serde(default)]
    nid: u32,
    #[serde(default)]
    subject: String,
    #[serde(default)]
    store_name: String,
    #[serde(default)]
    sender_name: String,
    #[serde(default)]
    sender_email: String,
    #[serde(default)]
    to: String,
    #[serde(default)]
    cc: String,
    #[serde(default, deserialize_with = "crate::tauri::null_as_default")]
    received_iso: String,
    #[serde(default, deserialize_with = "crate::tauri::null_as_default")]
    sent_iso: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    importance: u32,
    #[serde(default)]
    message_class: String,
    #[serde(default)]
    internet_message_id: String,
    #[serde(default)]
    raw_headers: String,
    #[serde(default)]
    attachments: Vec<AttachmentInfo>,
}

#[derive(Deserialize)]
struct FolderPropsDto {
    #[serde(default)]
    nid: u32,
    #[serde(default)]
    name: String,
    #[serde(default)]
    store_name: String,
    #[serde(default)]
    store_kind: String,
    #[serde(default)]
    writable: bool,
    #[serde(default)]
    content_count: u64,
    #[serde(default)]
    unread_count: u64,
    #[serde(default)]
    has_subfolders: bool,
    #[serde(default)]
    total_bytes: u64,
}

#[derive(Deserialize, Default)]
struct CheckHealthPart {
    #[serde(default)]
    problems: u64,
    #[serde(default)]
    refs_problems: u64,
    #[serde(default)]
    nids_problems: u64,
    #[serde(default)]
    tables_problems: u64,
    #[serde(default)]
    amap_problems: u64,
    #[serde(default)]
    folder_problems: u64,
}

#[derive(Deserialize, Default)]
struct VerifyHealthPart {
    #[serde(default)]
    blocks: u64,
    #[serde(default)]
    crc_errors: u64,
    #[serde(default)]
    problems: u64,
}

#[derive(Deserialize)]
struct PstHealthResp {
    #[serde(default)]
    check: Option<CheckHealthPart>,
    #[serde(default)]
    verify: Option<VerifyHealthPart>,
    #[serde(default)]
    check_text: Option<String>,
    #[serde(default)]
    verify_text: Option<String>,
}

// ==================== READING PANE ====================

pub fn clear_reading_pane(ctx: &ShellCtx) {
    {
        let mut g = ctx.borrow_mut();
        if let Some(tid) = g.mark_read_timer.take() {
            if let Some(win) = web_sys::window() {
                win.clear_timeout_with_handle(tid);
            }
            MARK_READ_CLOSURES.with(|b| b.borrow_mut().clear_deferred());
        }
        ATT_CLOSURES.with(|b| b.borrow_mut().clear_deferred());
        g.active_msg_nid = None;
        g.active_msg_store_id = None;
        g.active_rendered_msg = None;
        g.shown_msg_nid = None;
        g.shown_msg_store_id = None;
        g.read_seq = g.read_seq.wrapping_add(1);
    }
    set_hidden("reader-utility-bar", true);
    set_hidden("reader-header", true);
    set_hidden("reader-frame", true);
    set_hidden("reader-plaintext", true);
    set_hidden("reader-placeholder", false);
}

pub fn update_reading_body_mode(ctx: &ShellCtx) {
    let (show_plain, rendered_opt) = {
        let g = ctx.borrow();
        (g.show_plain_text, g.active_rendered_msg.clone())
    };
    let Some(rendered) = rendered_opt else {
        return;
    };
    if let Some(btn) = get_el::<Element>("btn-toggle-plaintext") {
        let _ = if show_plain {
            btn.class_list().add_1("active")
        } else {
            btn.class_list().remove_1("active")
        };
        btn.set_text_content(Some(if show_plain { "HTML view" } else { "Plain text" }));
    }
    if show_plain {
        set_hidden("reader-frame", true);
        let txt = if rendered.plain_text.is_empty() {
            "(No plain-text content)"
        } else {
            &rendered.plain_text
        };
        set_text("reader-plaintext", txt);
        set_hidden("reader-plaintext", false);
    } else {
        set_hidden("reader-plaintext", true);
        if let Some(frame) = get_el::<HtmlIFrameElement>("reader-frame") {
            frame.set_srcdoc(&rendered.safe_html);
        }
        set_hidden("reader-frame", false);
    }
}

fn mark_message_read_optimistic(ctx: &ShellCtx, sid: String, nid: u32) {
    let should_mark = {
        let mut g = ctx.borrow_mut();
        let active_sid = g.active_store_id.clone().unwrap_or_default();
        if let Some(row) = g.active_messages.iter_mut().find(|r| {
            r.nid == nid
                && (if !r.resolved_store_id.is_empty() {
                    r.resolved_store_id.as_str()
                } else {
                    active_sid.as_str()
                }) == sid.as_str()
        }) {
            if row.is_unread() {
                row.is_read = Some(true);
                row.flags |= 0x01;
                true
            } else {
                false
            }
        } else {
            false
        }
    };
    if !should_mark {
        return;
    }
    if let Some(list) = get_el::<Element>("message-list") {
        if let Ok(Some(row_el)) = list.query_selector(&format!(".msg-row[data-msg-nid=\"{nid}\"]")) {
            let _ = row_el.class_list().remove_1("unread");
        }
    }
    let sid1 = sid.clone();
    spawn_local(async move {
        let _ = tauri::invoke_unit(
            "update_cached_message_state",
            &SetStateArgs {
                store_id: sid1,
                msg_nids: vec![nid],
                read: Some(true),
                flag: None,
            },
        )
        .await;
    });
    let c = Rc::clone(ctx);
    spawn_local(async move {
        if tauri::invoke_unit(
            "set_message_state",
            &SetStateArgs {
                store_id: sid,
                msg_nids: vec![nid],
                read: Some(true),
                flag: None,
            },
        )
        .await
        .is_ok()
        {
            refresh_mounted_stores(&c, false);
        }
    });
}

pub async fn open_message_async(
    ctx: &ShellCtx,
    store_id: Option<String>,
    msg_nid: u32,
    load_external: bool,
) {
    let (sid, prev_sid, prev_nid, mark_on_sel, mark_on_view, wait_secs, seq) = {
        let mut g = ctx.borrow_mut();
        let sid = store_id
            .filter(|s| !s.is_empty())
            .or_else(|| g.active_store_id.clone())
            .unwrap_or_default();
        let prev_sid = g.shown_msg_store_id.clone();
        let prev_nid = g.shown_msg_nid;
        if let Some(tid) = g.mark_read_timer.take() {
            if let Some(win) = web_sys::window() {
                win.clear_timeout_with_handle(tid);
            }
            MARK_READ_CLOSURES.with(|b| b.borrow_mut().clear_deferred());
        }
        let opts = g
            .cached_app_settings
            .as_ref()
            .and_then(|s| s.get("options"));
        let mark_on_sel = opts
            .and_then(|o| o.get("read_pane_mark_on_selection_change"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let mark_on_view = opts
            .and_then(|o| o.get("read_pane_mark_on_view"))
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let wait_secs = opts
            .and_then(|o| o.get("read_pane_wait_seconds"))
            .and_then(|v| v.as_u64())
            .unwrap_or(2);

        g.active_msg_nid = Some(msg_nid);
        g.active_msg_store_id = Some(sid.clone());
        g.read_seq = g.read_seq.wrapping_add(1);
        (sid, prev_sid, prev_nid, mark_on_sel, mark_on_view, wait_secs, g.read_seq)
    };

    if mark_on_sel {
        if let (Some(psid), Some(pnid)) = (prev_sid, prev_nid) {
            if pnid != msg_nid || psid != sid {
                let writable = ctx
                    .borrow()
                    .get_store_by_id(&psid)
                    .map(|s| s.writable)
                    .unwrap_or(false);
                if writable {
                    mark_message_read_optimistic(ctx, psid, pnid);
                }
            }
        }
    }

    // Highlight active row in O(1)
    if let Some(list) = get_el::<Element>("message-list") {
        if let Ok(prev_active) = list.query_selector_all(".msg-row.active") {
            for i in 0..prev_active.length() {
                if let Some(el) = prev_active.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                    let _ = el.class_list().remove_1("active");
                }
            }
        }
        if let Ok(matches) = list.query_selector_all(&format!(".msg-row[data-msg-nid=\"{msg_nid}\"]")) {
            for i in 0..matches.length() {
                if let Some(el) = matches.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                    if el.get_attribute("data-store-id").as_deref() == Some(sid.as_str()) {
                        let _ = el.class_list().add_1("active");
                    }
                }
            }
        }
    }

    match tauri::invoke::<_, RenderedMessage>(
        "read_message",
        &ReadMessageArgs {
            store_id: sid.clone(),
            msg_nid,
            load_external,
        },
    )
    .await
    {
        Ok(msg) => {
            if ctx.borrow().read_seq != seq {
                return;
            }
            let (is_draft, search_loc) = {
                let mut g = ctx.borrow_mut();
                g.active_rendered_msg = Some(msg.clone());
                g.shown_msg_nid = Some(msg_nid);
                g.shown_msg_store_id = Some(sid.clone());
                let is_draft = g.active_folder_name.eq_ignore_ascii_case("drafts");
                let loc = if !g.active_search_query.is_empty() {
                    let active_s = g.active_store_id.clone().unwrap_or_default();
                    g.active_messages
                        .iter()
                        .enumerate()
                        .find(|(_, r)| {
                            r.nid == msg_nid
                                && (if !r.resolved_store_id.is_empty() {
                                    r.resolved_store_id.as_str()
                                } else {
                                    active_s.as_str()
                                }) == sid.as_str()
                        })
                        .and_then(|(idx, _)| g.arranged_meta.get(&idx))
                        .map(|m| m.location.clone())
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                (is_draft, loc)
            };

            set_hidden("reader-placeholder", true);
            set_hidden("reader-utility-bar", false);
            set_hidden("reader-header", false);

            let subj = if msg.subject.is_empty() {
                "(No subject)"
            } else {
                &msg.subject
            };
            set_text("hdr-subject", subj);
            let from_txt = if !msg.from_display.is_empty() {
                msg.from_display.as_str()
            } else if !msg.sender_name.is_empty() {
                msg.sender_name.as_str()
            } else if !msg.sender_email.is_empty() {
                msg.sender_email.as_str()
            } else {
                "(Unknown)"
            };
            set_text("hdr-from", from_txt);
            if let Some(av) = get_el::<HtmlElement>("hdr-avatar") {
                av.set_text_content(Some(if msg.avatar_initials.is_empty() {
                    "?"
                } else {
                    &msg.avatar_initials
                }));
                let bg = if msg.avatar_color.is_empty() {
                    "#0078d4"
                } else {
                    &msg.avatar_color
                };
                let _ = av.style().set_property("background", bg);
            }
            set_text(
                "hdr-to",
                if msg.to.is_empty() {
                    "(Undisclosed recipients)"
                } else {
                    &msg.to
                },
            );
            if search_loc.is_empty() {
                set_text("hdr-folder-line", "");
                set_hidden("hdr-folder-line", true);
            } else {
                set_text("hdr-folder-line", &format!("In: {search_loc}"));
                set_hidden("hdr-folder-line", false);
            }
            let date_str = if !msg.formatted_date.is_empty() {
                msg.formatted_date.as_str()
            } else if !msg.received_iso.is_empty() {
                msg.received_iso.as_str()
            } else {
                msg.sent_iso.as_str()
            };
            set_text("hdr-date", date_str);
            set_hidden("btn-edit-draft", !is_draft);

            // Attachment chips
            let visible_atts: Vec<(AttachmentInfo, String)> = msg
                .attachments
                .iter()
                .enumerate()
                .filter(|(_, a)| !a.hidden)
                .map(|(idx, a)| {
                    let stxt = msg
                        .attachment_size_texts
                        .get(idx)
                        .filter(|s| !s.is_empty())
                        .map(|s| format!(" ({s})"))
                        .unwrap_or_default();
                    (a.clone(), stxt)
                })
                .collect();
            if let (Some(atts_el), Some(d)) = (get_el::<Element>("hdr-attachments"), doc()) {
                if visible_atts.is_empty() {
                    ATT_CLOSURES.with(|b| b.borrow_mut().clear_deferred());
                    set_hidden("hdr-attachments", true);
                } else {
                    atts_el.set_inner_html("");
                    ATT_CLOSURES.with(|b| b.borrow_mut().clear_deferred());
                    for (att, size_txt) in visible_atts {
                        if let Ok(b_el) = d.create_element("button") {
                            if let Ok(chip) = b_el.dyn_into::<HtmlButtonElement>() {
                                chip.set_type("button");
                                chip.set_class_name("att-chip");
                                chip.set_title(&format!(
                                    "{} — click to Save As or Open",
                                    att.filename
                                ));
                                chip.set_text_content(Some(&format!(
                                    "📎 {}{size_txt} ▾",
                                    att.filename
                                )));
                                let chip_c = chip.clone();
                                let sid_a = sid.clone();
                                let att_a = att.clone();
                                let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |e: MouseEvent| {
                                    e.stop_propagation();
                                    let s1 = sid_a.clone();
                                    let a1 = att_a.clone();
                                    let s2 = sid_a.clone();
                                    let a2 = att_a.clone();
                                    open_popup_menu(
                                        chip_c.as_ref(),
                                        vec![
                                            MenuItem::action("Save As…", move || {
                                                save_attachment_as(s1.clone(), msg_nid, a1.clone());
                                            }),
                                            MenuItem::action("Open with Default App", move || {
                                                open_attachment_file(s2.clone(), msg_nid, a2.clone());
                                            }),
                                        ],
                                    );
                                });
                                let _ = chip.add_event_listener_with_callback(
                                    "click",
                                    cb.as_ref().unchecked_ref(),
                                );
                                ATT_CLOSURES.with(|b| b.borrow_mut().push(cb));
                                let _ = atts_el.append_child(&chip);
                            }
                        }
                    }
                    set_hidden("hdr-attachments", false);
                }
            }

            // Phishing / Trust / Junk banners
            let phish_msg = msg
                .stats
                .as_ref()
                .and_then(|s| s.phishing_warning.as_deref())
                .unwrap_or("");
            set_text("phish-text", phish_msg);
            set_hidden("phish-bar", phish_msg.is_empty());

            let blocked = msg
                .stats
                .as_ref()
                .map(|s| s.remote_images_blocked)
                .unwrap_or(0);
            if blocked > 0 && !msg.remote_loaded {
                set_text(
                    "trust-text",
                    &format!(
                        "To help protect your privacy, {blocked} external image(s) were blocked."
                    ),
                );
                set_hidden("trust-banner", false);
            } else {
                set_hidden("trust-banner", true);
            }

            if let Some(ref jv) = msg.junk_verdict {
                if jv.is_junk {
                    set_text(
                        "junk-summary",
                        &format!(
                            "This message matched junk filters (score {}): {}",
                            jv.score, jv.reason
                        ),
                    );
                    set_hidden("junk-bar", false);
                } else {
                    set_hidden("junk-bar", true);
                }
            } else {
                set_hidden("junk-bar", true);
            }

            update_reading_body_mode(ctx);

            let imgs = msg
                .stats
                .as_ref()
                .map(|s| s.inline_images_resolved + s.remote_images_loaded)
                .unwrap_or(0);
            if imgs > 0 {
                set_status(&format!(
                    "Showing {imgs} message image{}.",
                    if imgs == 1 { "" } else { "s" }
                ));
            } else {
                set_status(if msg.subject.is_empty() {
                    "Ready"
                } else {
                    &msg.subject
                });
            }

            // Auto mark-as-read timer
            let can_auto_read = {
                let g = ctx.borrow();
                let writable = g
                    .get_store_by_id(&sid)
                    .map(|s| s.writable)
                    .unwrap_or(false);
                let active_s = g.active_store_id.clone().unwrap_or_default();
                let unread = g
                    .active_messages
                    .iter()
                    .find(|r| {
                        r.nid == msg_nid
                            && (if !r.resolved_store_id.is_empty() {
                                r.resolved_store_id.as_str()
                            } else {
                                active_s.as_str()
                            }) == sid.as_str()
                    })
                    .map(|r| r.is_unread())
                    .unwrap_or(false);
                mark_on_view && writable && unread
            };
            if can_auto_read {
                if wait_secs == 0 {
                    mark_message_read_optimistic(ctx, sid, msg_nid);
                } else if let Some(win) = web_sys::window() {
                    MARK_READ_CLOSURES.with(|b| b.borrow_mut().clear_deferred());
                    let c = Rc::clone(ctx);
                    let sid_t = sid;
                    let cb = Closure::once(move || {
                        c.borrow_mut().mark_read_timer = None;
                        MARK_READ_CLOSURES.with(|b| b.borrow_mut().clear_deferred());
                        let still_same = {
                            let g = c.borrow();
                            g.active_msg_nid == Some(msg_nid)
                                && g.active_msg_store_id.as_deref() == Some(sid_t.as_str())
                        };
                        if still_same {
                            mark_message_read_optimistic(&c, sid_t, msg_nid);
                        }
                    });
                    if let Ok(tid) = win.set_timeout_with_callback_and_timeout_and_arguments_0(
                        cb.as_ref().unchecked_ref(),
                        (wait_secs * 1000) as i32,
                    ) {
                        ctx.borrow_mut().mark_read_timer = Some(tid);
                        MARK_READ_CLOSURES.with(|b| b.borrow_mut().push(cb));
                    }
                }
            }
        }
        Err(e) => {
            if ctx.borrow().read_seq == seq {
                log(&format!("Failed reading message: {e}"), "err");
            }
        }
    }
}

pub fn open_message(
    ctx: &ShellCtx,
    store_id: Option<String>,
    msg_nid: u32,
    load_external: bool,
) {
    let c = Rc::clone(ctx);
    spawn_local(async move {
        open_message_async(&c, store_id, msg_nid, load_external).await;
    });
}

// ==================== POPOUT, ATTACHMENTS & EML ====================

pub fn open_message_popout(ctx: &ShellCtx, store_id: Option<String>, msg_nid: Option<u32>) {
    let sid = store_id
        .filter(|s| !s.is_empty())
        .or_else(|| ctx.borrow().get_effective_target_store_id());
    let (Some(sid), Some(nid)) = (sid, msg_nid) else {
        return;
    };
    spawn_local(async move {
        if let Err(e) = tauri::invoke_unit(
            "open_message_window",
            &OpenMsgWinArgs {
                store_id: sid,
                msg_nid: nid,
            },
        )
        .await
        {
            log(&format!("Failed opening message window: {e}"), "err");
        }
    });
}

pub fn save_attachment_as(store_id: String, msg_nid: u32, att: AttachmentInfo) {
    spawn_local(async move {
        let title = format!("Save Attachment — {}", att.filename);
        let def_path = if att.filename.is_empty() {
            "attachment.bin"
        } else {
            &att.filename
        };
        let opts = SaveDialogOptions {
            title: &title,
            default_path: def_path,
            filters: None,
        };
        match tauri::dialog_save(&opts).await {
            Ok(Some(dest_path)) => {
                match tauri::invoke::<_, String>(
                    "save_attachment",
                    &SaveAttArgs {
                        store_id,
                        msg_nid,
                        att_index: att.index,
                        dest_path,
                    },
                )
                .await
                {
                    Ok(msg) => log(&msg, "ok"),
                    Err(e) => log(&format!("Save attachment failed: {e}"), "err"),
                }
            }
            Ok(None) => {}
            Err(e) => log(&format!("Save attachment failed: {e}"), "err"),
        }
    });
}

pub fn open_attachment_file(store_id: String, msg_nid: u32, att: AttachmentInfo) {
    spawn_local(async move {
        match tauri::invoke::<_, String>(
            "open_attachment",
            &OpenAttArgs {
                store_id,
                msg_nid,
                att_index: att.index,
            },
        )
        .await
        {
            Ok(msg) => log(&msg, "ok"),
            Err(e) => log(&format!("Open attachment failed: {e}"), "err"),
        }
    });
}

pub fn export_message_as_eml(
    ctx: &ShellCtx,
    store_id: Option<String>,
    msg_nid: Option<u32>,
    subject: Option<String>,
) {
    let sid = store_id
        .filter(|s| !s.is_empty())
        .or_else(|| ctx.borrow().get_effective_target_store_id());
    let (Some(sid), Some(nid)) = (sid, msg_nid) else {
        log("Select a message first to export as EML.", "warn");
        return;
    };
    let raw_subj = subject.unwrap_or_else(|| "message".to_string());
    let safe_base: String = raw_subj
        .chars()
        .map(|c| {
            if matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect::<String>()
        .trim()
        .chars()
        .take(80)
        .collect();
    let def_name = format!(
        "{}.eml",
        if safe_base.is_empty() {
            "message"
        } else {
            &safe_base
        }
    );
    spawn_local(async move {
        let opts = SaveDialogOptions {
            title: "Export Message as EML",
            default_path: &def_name,
            filters: Some(vec![SaveDialogFilter {
                name: "Email Message (*.eml)",
                extensions: vec!["eml"],
            }]),
        };
        match tauri::dialog_save(&opts).await {
            Ok(Some(dest_path)) => {
                match tauri::invoke::<_, String>(
                    "export_message_eml",
                    &ExportEmlArgs {
                        store_id: sid,
                        msg_nid: nid,
                        dest_path,
                    },
                )
                .await
                {
                    Ok(msg) => log(&msg, "ok"),
                    Err(e) => log(&format!("Export EML failed: {e}"), "err"),
                }
            }
            Ok(None) => {}
            Err(e) => log(&format!("Export EML failed: {e}"), "err"),
        }
    });
}

// ==================== PROPERTIES, PST INTEGRITY & ABOUT MODALS ====================

pub fn close_props_modal() {
    set_hidden("props-modal", true);
}

fn render_props_rows(rows: &[(&str, String)]) {
    let Some(d) = doc() else {
        return;
    };
    let Ok(Some(tbody)) = d.query_selector("#props-table tbody") else {
        return;
    };
    tbody.set_inner_html("");
    for (label, value) in rows {
        if let Ok(tr) = d.create_element("tr") {
            if let Ok(td1) = d.create_element("td") {
                td1.set_text_content(Some(label));
                let _ = tr.append_child(&td1);
            }
            if let Ok(td2) = d.create_element("td") {
                td2.set_text_content(Some(if value.is_empty() { "—" } else { value }));
                let _ = tr.append_child(&td2);
            }
            let _ = tbody.append_child(&tr);
        }
    }
}

fn set_props_headers_title(title: &str) {
    if let Some(wrap) = get_el::<Element>("props-headers-wrap") {
        if let Ok(Some(strong)) = wrap.query_selector("strong") {
            strong.set_text_content(Some(title));
        }
    }
}

pub fn show_message_properties(ctx: &ShellCtx, store_id: Option<String>, msg_nid: Option<u32>) {
    let sid = store_id
        .filter(|s| !s.is_empty())
        .or_else(|| ctx.borrow().get_effective_target_store_id());
    let (Some(sid), Some(nid)) = (sid, msg_nid) else {
        return;
    };
    spawn_local(async move {
        match tauri::invoke::<_, MessagePropsDto>(
            "get_message_properties",
            &MsgPropsArgs {
                store_id: sid,
                msg_nid: nid,
            },
        )
        .await
        {
            Ok(p) => {
                set_text("props-title", "Message Properties");
                let att_names: String = p
                    .attachments
                    .iter()
                    .filter(|a| !a.hidden)
                    .map(|a| format!("{} ({})", a.filename, format_bytes_mail(a.size)))
                    .collect::<Vec<_>>()
                    .join(", ");
                let imp = match p.importance {
                    0 => "Low",
                    2 => "High",
                    _ => "Normal",
                };
                let from_val = if !p.sender_email.is_empty()
                    && !p.sender_name.is_empty()
                    && p.sender_name != p.sender_email
                {
                    format!("{} <{}>", p.sender_name, p.sender_email)
                } else if !p.sender_email.is_empty() {
                    p.sender_email.clone()
                } else if !p.sender_name.is_empty() {
                    p.sender_name.clone()
                } else {
                    "(Unknown)".to_string()
                };
                let sz = format_bytes_mail(p.size);
                let rows = vec![
                    (
                        "Subject",
                        if p.subject.is_empty() {
                            "(No subject)".to_string()
                        } else {
                            p.subject
                        },
                    ),
                    ("Mailbox", p.store_name),
                    ("From", from_val),
                    ("To", p.to),
                    ("Cc", p.cc),
                    (
                        "Received",
                        if p.received_iso.is_empty() {
                            String::new()
                        } else {
                            format_reader_date(&p.received_iso)
                        },
                    ),
                    (
                        "Sent",
                        if p.sent_iso.is_empty() {
                            String::new()
                        } else {
                            format_reader_date(&p.sent_iso)
                        },
                    ),
                    ("Size", if sz.is_empty() { format!("{} B", p.size) } else { sz }),
                    ("Importance", imp.to_string()),
                    (
                        "Message Class",
                        if p.message_class.is_empty() {
                            "IPM.Note".to_string()
                        } else {
                            p.message_class
                        },
                    ),
                    ("Internet ID", p.internet_message_id),
                    (
                        "Attachments",
                        if att_names.is_empty() {
                            "None".to_string()
                        } else {
                            att_names
                        },
                    ),
                    ("PST Node ID", format!("0x{:X}", p.nid)),
                ];
                render_props_rows(&rows);
                set_props_headers_title("Internet Headers");
                set_text(
                    "props-headers",
                    if p.raw_headers.is_empty() {
                        "(No internet headers)"
                    } else {
                        &p.raw_headers
                    },
                );
                set_hidden("props-headers-wrap", false);
                reset_modal_position_by_id("props-modal");
                set_hidden("props-modal", false);
            }
            Err(e) => log(&format!("Failed loading message properties: {e}"), "err"),
        }
    });
}

pub fn show_folder_properties(_ctx: &ShellCtx, store_id: String, folder_nid: u32) {
    spawn_local(async move {
        match tauri::invoke::<_, FolderPropsDto>(
            "get_folder_properties",
            &FolderPropsArgs {
                store_id,
                folder_nid,
            },
        )
        .await
        {
            Ok(p) => {
                set_text("props-title", &format!("Folder Properties — {}", p.name));
                let sz = format_bytes_mail(p.total_bytes);
                let rows = vec![
                    ("Folder Name", p.name),
                    ("Mailbox", p.store_name),
                    ("Store Type", p.store_kind),
                    (
                        "Access Mode",
                        if p.writable { "Read / Write" } else { "Read-Only" }.to_string(),
                    ),
                    ("Total Items", p.content_count.to_string()),
                    ("Unread Items", p.unread_count.to_string()),
                    (
                        "Has Subfolders",
                        if p.has_subfolders { "Yes" } else { "No" }.to_string(),
                    ),
                    ("Estimated Size", if sz.is_empty() { "0 B".to_string() } else { sz }),
                    ("Folder NID", format!("0x{:X}", p.nid)),
                ];
                render_props_rows(&rows);
                set_hidden("props-headers-wrap", true);
                reset_modal_position_by_id("props-modal");
                set_hidden("props-modal", false);
            }
            Err(e) => log(&format!("Failed loading folder properties: {e}"), "err"),
        }
    });
}

fn parse_fmap_stale_count(check_text: &str) -> Option<String> {
    let idx = check_text.find(" FMap bytes disagree")?;
    let prefix = &check_text[..idx];
    let digits: String = prefix
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    if digits.is_empty() { None } else { Some(digits) }
}

pub fn run_verify_pst(ctx: &ShellCtx, store_id: Option<String>) {
    let (sid, store_name, store_path) = {
        let g = ctx.borrow();
        let sid = store_id
            .filter(|s| !s.is_empty())
            .or_else(|| g.active_store_id.clone());
        let st = sid.as_deref().and_then(|s| g.get_store_by_id(s));
        (
            sid,
            st.map(|s| s.display_name.clone())
                .unwrap_or_else(|| "PST".to_string()),
            st.map(|s| s.path.clone()).unwrap_or_default(),
        )
    };
    set_status(&format!("Verifying PST integrity for {store_name}…"));
    spawn_local(async move {
        match tauri::invoke::<_, PstHealthResp>("check_pst_health", &StoreIdArg { store_id: sid }).await
        {
            Ok(rep) => {
                let chk = rep.check.unwrap_or_default();
                let ver = rep.verify.unwrap_or_default();
                let ok = chk.problems == 0 && ver.crc_errors == 0 && ver.problems == 0;
                let check_text = rep.check_text.unwrap_or_default();
                let verify_text = rep.verify_text.unwrap_or_default();
                let fmap_digits = parse_fmap_stale_count(&check_text);
                let fmap_note = fmap_digits
                    .as_ref()
                    .map(|n| format!(" ({n} stale FMap bytes)"))
                    .unwrap_or_default();

                log(
                    &format!(
                        "PST Integrity ({store_name}): Check problems={} | Verify blocks={}, CRC errors={}, problems={}",
                        chk.problems, ver.blocks, ver.crc_errors, ver.problems
                    ),
                    if ok { "ok" } else { "warn" },
                );

                set_text("props-title", &format!("PST Integrity Report — {store_name}"));
                let total_issues = chk.problems + ver.crc_errors + ver.problems;
                let status_str = if ok {
                    "✓ Healthy (0 problems found)".to_string()
                } else {
                    format!("⚠ {total_issues} issue(s) detected{fmap_note}")
                };
                let struct_str = if fmap_digits.is_some() {
                    format!("{}{fmap_note}, minor; Repair rewrites them", chk.problems)
                } else {
                    chk.problems.to_string()
                };
                let rows = vec![
                    ("Status", status_str),
                    ("File", store_path),
                    ("Structure Check Problems", struct_str),
                    ("Verify Blocks Scanned", ver.blocks.to_string()),
                    ("Verify CRC Errors", ver.crc_errors.to_string()),
                    ("Verify Structural Problems", ver.problems.to_string()),
                    (
                        "Breakdown (Refs / NIDs / Tables / AMAP / Folders)",
                        format!(
                            "{} / {} / {} / {} / {}",
                            chk.refs_problems,
                            chk.nids_problems,
                            chk.tables_problems,
                            chk.amap_problems,
                            chk.folder_problems
                        ),
                    ),
                ];
                render_props_rows(&rows);
                let full_log = format!(
                    "=== opst_check ===\n{}\n\n=== opst_verify ===\n{}",
                    if check_text.trim().is_empty() {
                        "(no issues reported)"
                    } else {
                        check_text.trim()
                    },
                    if verify_text.trim().is_empty() {
                        "(no issues reported)"
                    } else {
                        verify_text.trim()
                    }
                );
                set_props_headers_title("Check & Verify Details");
                set_text("props-headers", &full_log);
                set_hidden("props-headers-wrap", false);
                reset_modal_position_by_id("props-modal");
                set_hidden("props-modal", false);
            }
            Err(e) => log(&format!("PST check failed: {e}"), "err"),
        }
    });
}

pub fn open_about_modal(ctx: &ShellCtx) {
    if let Some(env) = ctx.borrow().cached_env_info.clone() {
        let rev = env.revision_str();
        set_text(
            "about-version-line",
            &format!("Version {} (Rev {rev})", env.app_version),
        );
        set_text("about-ver", &env.app_version);
        set_text("about-rev", &format!("Rev {rev}"));
        set_text(
            "about-time",
            if env.build_timestamp.is_empty() {
                "—"
            } else {
                &env.build_timestamp
            },
        );
        set_text(
            "about-openpst",
            &format!("openpst-rs {} (Rust engine)", env.openpst_version),
        );
        set_text("about-platform", &format!("{} / {}", env.os, env.arch));
        let sess = if env.xdg_session().is_empty() {
            "native".to_string()
        } else if let Some(wl) = env.wayland_display.as_deref().filter(|s| !s.is_empty()) {
            format!("{} ({wl})", env.xdg_session())
        } else {
            env.xdg_session().to_string()
        };
        set_text("about-session", &sess);
    }
    reset_modal_position_by_id("about-modal");
    set_hidden("about-modal", false);
}

pub fn close_about_modal() {
    set_hidden("about-modal", true);
}
