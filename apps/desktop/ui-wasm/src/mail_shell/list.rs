//! Classic Outlook grouped message list (Single-Line Grid & Compact 2-Line views),
//! column sort, All/Unread/Flagged filter tabs, Ctrl/Shift multi-select, spam infobar,
//! Load More footer, and Search execution.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use wasm_bindgen_futures::spawn_local;
use serde::Serialize;
use serde_json::json;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;
use web_sys::{Element, Event, HtmlInputElement, MouseEvent, PointerEvent};

use crate::main_dialogs::{doc, get_el, input_val, set_hidden, set_text};
use crate::mail_shell::actions::{
    archive_messages_for, delete_messages_for, open_compose, perform_junk_action,
    perform_not_junk_action, set_flag_for, set_read_state_for, OpenComposeOpts,
};
use crate::mail_shell::drag::begin_message_pointer_drag;
use crate::mail_shell::reader::{
    export_message_as_eml, open_message, open_message_popout, show_message_properties,
};
use crate::mail_shell::state::{
    clear_selection_ranges, format_bytes_mail, log, open_context_menu_at, persist_ui_state,
    set_status, ArrangeOpts, ArrangedItem, ArrangedList, ArrangedMessagesResp, MenuItem,
    MessageRow, ShellCtx,
};
use crate::mail_shell::tree::load_folder_messages_async;
use crate::tauri::{self, ClosureBag};

thread_local! {
    static LIST_CLOSURES: RefCell<ClosureBag> = RefCell::new(ClosureBag::default());
}

fn retain_list_closure<T: 'static>(cb: T) {
    LIST_CLOSURES.with(|b| b.borrow_mut().push(cb));
}

pub const SORT_ENTRIES: &[(&str, &str)] = &[
    ("date", "By date"),
    ("sender", "By From"),
    ("subject", "By Subject"),
    ("folder", "By In Folder"),
    ("size", "By Size"),
    ("unread", "By Unread"),
    ("flagged", "By Flagged"),
];

pub fn sort_label(field: &str) -> &'static str {
    SORT_ENTRIES
        .iter()
        .find(|(k, _)| *k == field)
        .map(|(_, v)| *v)
        .unwrap_or("By date")
}

#[derive(Serialize)]
struct RearrangeArgs {
    opts: ArrangeOpts,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SearchArrangedArgs {
    query: String,
    store_id: Option<String>,
    folder_nid: Option<u32>,
    search_body: bool,
    skip_deleted: bool,
    opts: ArrangeOpts,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SpamExceptionArgs {
    store_id: String,
    msg_nid: u32,
    folder_role: String,
    is_exception: bool,
}

// ==================== SORT & FILTER UI ====================

pub fn sync_sort_ui(ctx: &ShellCtx) {
    let (sort_field, sort_dir, group_by_date, list_density) = {
        let g = ctx.borrow();
        (
            g.sort_field.clone(),
            g.sort_dir.clone(),
            g.group_by_date,
            g.list_density.clone(),
        )
    };
    set_text("sort-menu-label", sort_label(&sort_field));
    set_text("sort-menu-arrow", if sort_dir == "asc" { "↑" } else { "↓" });

    if let Some(d) = doc() {
        if let Ok(btns) = d.query_selector_all(".msg-col-btn[data-col-sort]") {
            for i in 0..btns.length() {
                if let Some(btn) = btns.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                    let is_sorted =
                        btn.get_attribute("data-col-sort").as_deref() == Some(sort_field.as_str());
                    let _ = if is_sorted {
                        btn.class_list().add_1("sorted")
                    } else {
                        btn.class_list().remove_1("sorted")
                    };
                    if let Ok(Some(ind)) = btn.query_selector(".col-sort-ind") {
                        ind.set_text_content(Some(if is_sorted {
                            if sort_dir == "asc" { "↑" } else { "↓" }
                        } else {
                            ""
                        }));
                    }
                }
            }
        }
    }

    if let Some(el) = get_el::<Element>("rib-group-date") {
        let _ = if group_by_date {
            el.class_list().add_1("active-toggle")
        } else {
            el.class_list().remove_1("active-toggle")
        };
    }
    if let Some(el) = get_el::<Element>("rib-density-grid") {
        let _ = if list_density == "grid" {
            el.class_list().add_1("active-toggle")
        } else {
            el.class_list().remove_1("active-toggle")
        };
    }
    if let Some(el) = get_el::<Element>("rib-density-compact") {
        let _ = if list_density == "compact" {
            el.class_list().add_1("active-toggle")
        } else {
            el.class_list().remove_1("active-toggle")
        };
    }
    set_hidden("msg-col-header", list_density != "grid");
    if let Some(list) = get_el::<Element>("message-list") {
        let _ = if list_density == "compact" {
            list.class_list().add_1("compact-mode")
        } else {
            list.class_list().remove_1("compact-mode")
        };
    }
}

pub fn sync_filter_tabs_ui(ctx: &ShellCtx) {
    let filter = ctx.borrow().list_filter.clone();
    if let Some(el) = get_el::<Element>("filter-tab-all") {
        let _ = if filter == "all" {
            el.class_list().add_1("active")
        } else {
            el.class_list().remove_1("active")
        };
    }
    if let Some(el) = get_el::<Element>("filter-tab-unread") {
        let _ = if filter == "unread" {
            el.class_list().add_1("active")
        } else {
            el.class_list().remove_1("active")
        };
    }
}

pub fn set_sort(ctx: &ShellCtx, field: &str) {
    let (sf, sd) = {
        let mut g = ctx.borrow_mut();
        if g.sort_field == field {
            g.sort_dir = if g.sort_dir == "desc" {
                "asc".to_string()
            } else {
                "desc".to_string()
            };
        } else {
            g.sort_field = field.to_string();
            g.sort_dir = if matches!(field, "date" | "size" | "unread" | "flagged" | "sent" | "importance") {
                "desc".to_string()
            } else {
                "asc".to_string()
            };
        }
        (g.sort_field.clone(), g.sort_dir.clone())
    };
    persist_ui_state(json!({ "sort_field": sf, "sort_dir": sd }));
    sync_sort_ui(ctx);
    render_message_list(ctx, None);
}

// ==================== SPAM BAR & LOAD MORE BAR ====================

pub fn update_spam_info_bar(ctx: &ShellCtx) {
    let (n, role, all_ticked) = {
        let g = ctx.borrow();
        (
            g.spam_hit_nids.len(),
            g.active_folder_junk_role.clone(),
            g.spam_hit_nids.iter().all(|n| g.checked_nids.contains(n)),
        )
    };
    if n == 0 {
        set_hidden("spam-infobar", true);
        return;
    }
    if !all_ticked {
        let is_junk = role.as_deref() == Some("junk");
        let what = match (is_junk, n == 1) {
            (true, true) => "1 junk message matches Junk Cleaner rules (highlighted).".to_string(),
            (true, false) => format!("{n} junk messages match Junk Cleaner rules (highlighted)."),
            (false, true) => "1 message looks like spam (highlighted).".to_string(),
            (false, false) => format!("{n} messages look like spam (highlighted)."),
        };
        set_text(
            "spam-infobar-text",
            &format!("{what} The buttons here act on them, or on the ticked messages."),
        );
        set_text(
            "btn-spam-primary",
            if is_junk { "Not Junk (to Inbox)" } else { "Move to Junk" },
        );
        set_hidden("btn-spam-block-delete", is_junk);
        set_hidden("spam-infobar", false);
        return;
    }
    if role.as_deref() == Some("junk") {
        let txt = if n == 1 {
            "1 junk message matches Junk Cleaner rules and is ticked. Untick to keep in Junk."
                .to_string()
        } else {
            format!("{n} junk messages match Junk Cleaner rules and are ticked. Untick any to keep in Junk.")
        };
        set_text("spam-infobar-text", &txt);
        set_text("btn-spam-primary", "Not Junk (to Inbox)");
        set_hidden("btn-spam-block-delete", true);
    } else {
        let txt = if n == 1 {
            "1 message looks like spam and is ticked. Untick if it is not spam.".to_string()
        } else {
            format!("{n} messages look like spam and are ticked. Untick any that are not spam.")
        };
        set_text("spam-infobar-text", &txt);
        set_text("btn-spam-primary", "Move to Junk");
        set_hidden("btn-spam-block-delete", false);
    }
    set_hidden("spam-infobar", false);
}

pub fn update_load_more_bar(ctx: &ShellCtx) {
    let show = {
        let g = ctx.borrow();
        let is_acct = g
            .active_store_id
            .as_deref()
            .and_then(|sid| g.get_store_by_id(sid))
            .map(|s| s.kind == "account")
            .unwrap_or(false);
        g.active_search_query.is_empty() && is_acct && g.active_folder_nid.is_some()
    };
    set_hidden("load-more-bar", !show);
}

// ==================== MULTI-SELECT & RANGE SELECTION ====================

pub fn get_visible_ordered_row_nids() -> Vec<u32> {
    let mut out = Vec::new();
    let Some(list) = get_el::<Element>("message-list") else {
        return out;
    };
    if let Ok(rows) = list.query_selector_all(".msg-row") {
        for i in 0..rows.length() {
            if let Some(el) = rows.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                if let Some(nid) = el
                    .get_attribute("data-msg-nid")
                    .and_then(|s| s.parse::<u32>().ok())
                {
                    out.push(nid);
                }
            }
        }
    }
    out
}

pub fn find_row_nid_at_client_y(client_y: f64) -> Option<u32> {
    let list = get_el::<Element>("message-list")?;
    let rows = list.query_selector_all(".msg-row").ok()?;
    let len = rows.length();
    if len == 0 {
        return None;
    }
    let mut first_top = 0.0;
    let mut first_nid = None;
    let mut last_nid = None;
    for i in 0..len {
        let Some(el) = rows.item(i).and_then(|n| n.dyn_into::<Element>().ok()) else {
            continue;
        };
        let nid = el
            .get_attribute("data-msg-nid")
            .and_then(|s| s.parse::<u32>().ok());
        let r = el.get_bounding_client_rect();
        if i == 0 {
            first_top = r.top();
            first_nid = nid;
        }
        last_nid = nid;
        if client_y >= r.top() && client_y <= r.bottom() {
            return nid;
        }
    }
    if client_y < first_top {
        first_nid
    } else {
        last_nid
    }
}

pub fn sync_selection_visuals(ctx: &ShellCtx) {
    let Some(list) = get_el::<Element>("message-list") else {
        return;
    };
    let checked = ctx.borrow().checked_nids.clone();
    let mut total_rows = 0usize;
    let mut checked_visible = 0usize;
    if let Ok(rows) = list.query_selector_all(".msg-row") {
        total_rows = rows.length() as usize;
        for i in 0..rows.length() {
            if let Some(el) = rows.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                let nid = el
                    .get_attribute("data-msg-nid")
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(0);
                let is_chk = checked.contains(&nid);
                if is_chk {
                    checked_visible += 1;
                }
                let _ = if is_chk {
                    el.class_list().add_1("checked-row")
                } else {
                    el.class_list().remove_1("checked-row")
                };
                if let Ok(Some(cb_el)) = el.query_selector(".row-check") {
                    if let Ok(cb) = cb_el.dyn_into::<HtmlInputElement>() {
                        cb.set_checked(is_chk);
                    }
                }
            }
        }
    }
    let _ = if !checked.is_empty() {
        list.class_list().add_1("has-checked")
    } else {
        list.class_list().remove_1("has-checked")
    };
    if let Some(chk_all) = get_el::<HtmlInputElement>("chk-select-all") {
        chk_all.set_checked(total_rows > 0 && checked_visible == total_rows);
        chk_all.set_indeterminate(checked_visible > 0 && checked_visible < total_rows);
    }
    let items_txt = if checked.len() > 1 {
        format!("Items: {total_rows} · {} selected", checked.len())
    } else {
        format!("Items: {total_rows}")
    };
    set_text("status-items", &items_txt);
}

pub fn select_range_between(
    ctx: &ShellCtx,
    anchor_nid: u32,
    target_nid: u32,
    additive: bool,
    base_set: Option<&BTreeSet<u32>>,
) {
    let ordered = get_visible_ordered_row_nids();
    if ordered.is_empty() {
        return;
    }
    let idx_a = ordered.iter().position(|&n| n == anchor_nid);
    let Some(idx_b) = ordered.iter().position(|&n| n == target_nid) else {
        return;
    };
    let (start, end) = match idx_a {
        Some(a) => (a.min(idx_b), a.max(idx_b)),
        None => (idx_b, idx_b),
    };

    let mut need_spam_bar = false;
    {
        let mut g = ctx.borrow_mut();
        if !additive {
            g.checked_nids.clear();
            if !g.spam_hit_nids.is_empty() {
                g.spam_hit_nids.clear();
                g.spam_hit_reasons.clear();
                need_spam_bar = true;
            }
        } else if let Some(base) = base_set {
            g.checked_nids = base.clone();
        }
        for &n in &ordered[start..=end] {
            g.checked_nids.insert(n);
        }
    }
    if need_spam_bar {
        update_spam_info_bar(ctx);
    }
    sync_selection_visuals(ctx);
}

fn handle_row_click(ctx: &ShellCtx, e: &MouseEvent, row: &MessageRow, row_store_id: &str) {
    if js_sys::Date::now() < ctx.borrow().suppress_next_row_click_until {
        return;
    }

    if e.shift_key() {
        e.prevent_default();
        clear_selection_ranges();
        let ordered = get_visible_ordered_row_nids();
        let anchor = {
            let g = ctx.borrow();
            if let Some(a) = g.selection_anchor_nid.filter(|n| ordered.contains(n)) {
                a
            } else if let Some(a) = g.active_msg_nid.filter(|n| ordered.contains(n)) {
                a
            } else {
                row.nid
            }
        };
        ctx.borrow_mut().selection_anchor_nid = Some(anchor);
        select_range_between(ctx, anchor, row.nid, e.ctrl_key() || e.meta_key(), None);
        return;
    }

    if e.ctrl_key() || e.meta_key() {
        e.prevent_default();
        clear_selection_ranges();
        let mut need_spam_bar = false;
        {
            let mut g = ctx.borrow_mut();
            if g.checked_nids.is_empty() {
                if let Some(active_nid) = g.active_msg_nid {
                    if active_nid != row.nid
                        && g.active_msg_store_id.as_deref() == Some(row_store_id)
                    {
                        g.checked_nids.insert(active_nid);
                    }
                }
            }
            if !g.checked_nids.remove(&row.nid) {
                g.checked_nids.insert(row.nid);
            } else if g.spam_hit_nids.remove(&row.nid) {
                g.spam_hit_reasons.remove(&row.nid);
                need_spam_bar = true;
            }
            g.selection_anchor_nid = Some(row.nid);
        }
        if need_spam_bar {
            update_spam_info_bar(ctx);
        }
        sync_selection_visuals(ctx);
        return;
    }

    // Plain click: select only the clicked message, as Outlook does. Spam
    // hits stay flagged (and the info bar's buttons still act on them), but
    // they are unticked so ribbon and keyboard actions hit only this row.
    let (had_checked, has_spam_hits) = {
        let mut g = ctx.borrow_mut();
        let had = !g.checked_nids.is_empty();
        g.checked_nids.clear();
        g.selection_anchor_nid = Some(row.nid);
        (had, !g.spam_hit_nids.is_empty())
    };
    if had_checked {
        if has_spam_hits {
            update_spam_info_bar(ctx);
        }
        sync_selection_visuals(ctx);
    }
    open_message(ctx, Some(row_store_id.to_string()), row.nid, false);
}

// ==================== RENDER MESSAGE LIST ====================

pub fn render_message_list(ctx: &ShellCtx, pre_arranged: Option<ArrangedList>) {
    let seq = {
        let mut g = ctx.borrow_mut();
        g.arrange_seq = g.arrange_seq.wrapping_add(1);
        g.arrange_seq
    };
    if let Some(arr) = pre_arranged {
        paint_arranged_list(ctx, seq, arr);
        return;
    }
    let (empty, opts) = {
        let g = ctx.borrow();
        (g.active_messages.is_empty(), g.current_arrange_opts())
    };
    if empty {
        paint_arranged_list(ctx, seq, ArrangedList::default());
        return;
    }
    let c = Rc::clone(ctx);
    spawn_local(async move {
        let arr = match tauri::invoke::<_, ArrangedList>(
            "rearrange_active_messages",
            &RearrangeArgs { opts },
        )
        .await
        {
            Ok(a) => a,
            Err(err) => {
                log(&format!("Arranging the message list failed: {err}"), "err");
                let len = c.borrow().active_messages.len();
                ArrangedList {
                    items: (0..len)
                        .map(|i| ArrangedItem {
                            i,
                            date_text: String::new(),
                            sent_text: String::new(),
                            location: String::new(),
                            size_text: None,
                        })
                        .collect(),
                    groups: Vec::new(),
                }
            }
        };
        paint_arranged_list(&c, seq, arr);
    });
}

fn paint_arranged_list(ctx: &ShellCtx, seq: u32, arranged: ArrangedList) {
    if ctx.borrow().arrange_seq != seq {
        return;
    }
    let (Some(msg_list), Some(d)) = (get_el::<Element>("message-list"), doc()) else {
        return;
    };

    let (
        is_search_mode,
        list_filter,
        list_density,
        checked_nids,
        collapsed_groups,
        rows_to_render,
        groups,
    ) = {
        let mut g = ctx.borrow_mut();
        let src_len = g.active_messages.len();
        let mut indices = Vec::with_capacity(arranged.items.len());
        let mut meta_map = std::collections::HashMap::with_capacity(arranged.items.len());
        for it in arranged.items {
            if it.i < src_len {
                indices.push(it.i);
                meta_map.insert(it.i, it);
            }
        }
        g.arranged_indices = indices.clone();
        g.arranged_meta = meta_map;
        let rows: Vec<(usize, MessageRow, ArrangedItem)> = indices
            .iter()
            .map(|&idx| {
                (
                    idx,
                    g.active_messages[idx].clone(),
                    g.arranged_meta.get(&idx).cloned().unwrap_or_default(),
                )
            })
            .collect();
        (
            !g.active_search_query.is_empty(),
            g.list_filter.clone(),
            g.list_density.clone(),
            g.checked_nids.clone(),
            g.collapsed_groups.clone(),
            rows,
            arranged.groups,
        )
    };

    msg_list.set_inner_html("");
    LIST_CLOSURES.with(|b| b.borrow_mut().clear_deferred());
    let _ = if !checked_nids.is_empty() {
        msg_list.class_list().add_1("has-checked")
    } else {
        msg_list.class_list().remove_1("has-checked")
    };
    let _ = if is_search_mode {
        msg_list.class_list().add_1("search-mode")
    } else {
        msg_list.class_list().remove_1("search-mode")
    };
    if let Some(col_hdr) = get_el::<Element>("msg-col-header") {
        let _ = if is_search_mode {
            col_hdr.class_list().add_1("search-mode")
        } else {
            col_hdr.class_list().remove_1("search-mode")
        };
    }
    set_hidden("col-hdr-folder", !is_search_mode);

    let total = rows_to_render.len();
    let checked_in_rows = rows_to_render
        .iter()
        .filter(|(_, r, _)| checked_nids.contains(&r.nid))
        .count();
    let items_txt = if checked_nids.len() > 1 {
        format!("Items: {total} · {} selected", checked_nids.len())
    } else {
        format!("Items: {total}")
    };
    set_text("status-items", &items_txt);
    if let Some(chk_all) = get_el::<HtmlInputElement>("chk-select-all") {
        chk_all.set_checked(total > 0 && checked_in_rows == total);
        chk_all.set_indeterminate(checked_in_rows > 0 && checked_in_rows < total);
    }

    if rows_to_render.is_empty() {
        if let Ok(empty) = d.create_element("div") {
            empty.set_class_name("empty-state");
            empty.set_text_content(Some(if is_search_mode {
                "No messages match your search."
            } else if list_filter == "unread" {
                "No unread messages."
            } else {
                "This folder is empty."
            }));
            let _ = msg_list.append_child(&empty);
        }
        return;
    }

    if !groups.is_empty() {
        for g in groups {
            let start = g.start.min(rows_to_render.len());
            let end = (g.start + g.count).min(rows_to_render.len());
            let slice = &rows_to_render[start..end];
            let is_collapsed = collapsed_groups.contains(&g.label);

            if let Ok(hdr) = d.create_element("div") {
                hdr.set_class_name("date-group-hdr");
                if let Ok(ch) = d.create_element("span") {
                    ch.set_class_name("date-group-chevron");
                    ch.set_text_content(Some(if is_collapsed { "›" } else { "⌄" }));
                    let _ = hdr.append_child(&ch);
                }
                if let Ok(lb) = d.create_element("span") {
                    lb.set_text_content(Some(&g.label));
                    let _ = hdr.append_child(&lb);
                }
                if let Ok(ct) = d.create_element("span") {
                    ct.set_class_name("date-group-count");
                    ct.set_text_content(Some(&format!("({})", slice.len())));
                    let _ = hdr.append_child(&ct);
                }
                let c = Rc::clone(ctx);
                let bucket = g.label.clone();
                let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_| {
                    {
                        let mut st = c.borrow_mut();
                        if !st.collapsed_groups.remove(&bucket) {
                            st.collapsed_groups.insert(bucket.clone());
                        }
                    }
                    render_message_list(&c, None);
                });
                let _ = hdr.add_event_listener_with_callback("click", cb.as_ref().unchecked_ref());
                retain_list_closure(cb);
                let _ = msg_list.append_child(&hdr);
            }

            if !is_collapsed {
                for (_, row, meta) in slice {
                    if let Some(row_el) =
                        build_message_row_element(ctx, &d, row, meta, &list_density, is_search_mode)
                    {
                        let _ = msg_list.append_child(&row_el);
                    }
                }
            }
        }
    } else {
        for (_, row, meta) in &rows_to_render {
            if let Some(row_el) =
                build_message_row_element(ctx, &d, row, meta, &list_density, is_search_mode)
            {
                let _ = msg_list.append_child(&row_el);
            }
        }
    }
}

fn build_message_row_element(
    ctx: &ShellCtx,
    d: &web_sys::Document,
    row: &MessageRow,
    meta: &ArrangedItem,
    list_density: &str,
    is_search_mode: bool,
) -> Option<Element> {
    let is_unread = row.is_unread();
    let is_flagged = row.flag_status == 2;
    let (is_checked, is_active, is_spam_hit, spam_reason, row_store_id) = {
        let g = ctx.borrow();
        let sid = if !row.resolved_store_id.is_empty() {
            row.resolved_store_id.clone()
        } else {
            g.active_store_id.clone().unwrap_or_default()
        };
        (
            g.checked_nids.contains(&row.nid),
            g.active_msg_nid == Some(row.nid) && g.active_msg_store_id.as_deref() == Some(sid.as_str()),
            g.spam_hit_nids.contains(&row.nid),
            g.spam_hit_reasons.get(&row.nid).cloned(),
            sid,
        )
    };

    let el = d.create_element("div").ok()?;
    let mut cls = String::from("msg-row");
    if is_unread {
        cls.push_str(" unread");
    }
    if is_active {
        cls.push_str(" active");
    }
    if is_checked {
        cls.push_str(" checked-row");
    }
    if is_spam_hit {
        cls.push_str(" spam-hit");
    }
    el.set_class_name(&cls);
    let _ = el.set_attribute("data-msg-nid", &row.nid.to_string());
    let _ = el.set_attribute("data-store-id", &row_store_id);
    if is_spam_hit {
        if let Some(reason) = spam_reason {
            let _ = el.set_attribute("title", &reason);
        }
    }

    let date_text = meta.date_text.as_str();
    let search_loc = if is_search_mode {
        meta.location.as_str()
    } else {
        ""
    };
    let sender_txt = row.display_sender();
    let subject_txt = if row.subject.is_empty() {
        "(No subject)"
    } else {
        &row.subject
    };

    if list_density == "compact" {
        if let Ok(top) = d.create_element("div") {
            top.set_class_name("compact-top");
            if let Ok(sp) = d.create_element("span") {
                sp.set_class_name("compact-sender");
                sp.set_text_content(Some(&format!(
                    "{}{}{sender_txt}",
                    if row.has_attachments { "📎 " } else { "" },
                    if is_flagged { "⚑ " } else { "" }
                )));
                let _ = top.append_child(&sp);
            }
            if let Ok(dt) = d.create_element("span") {
                dt.set_class_name("compact-date");
                dt.set_text_content(Some(date_text));
                let _ = top.append_child(&dt);
            }
            let _ = el.append_child(&top);
        }
        if let Ok(sub) = d.create_element("div") {
            sub.set_class_name("compact-sub");
            sub.set_text_content(Some(subject_txt));
            let _ = el.append_child(&sub);
        }
        if !search_loc.is_empty() {
            if let Ok(cf) = d.create_element("div") {
                cf.set_class_name("compact-folder");
                cf.set_text_content(Some(search_loc));
                let _ = cf.set_attribute("title", search_loc);
                let _ = el.append_child(&cf);
            }
        }
    } else {
        // Checkbox col
        if let Ok(col_chk) = d.create_element("div") {
            col_chk.set_class_name("col-chk");
            if let Ok(cb_el) = d.create_element("input") {
                if let Ok(cb) = cb_el.dyn_into::<HtmlInputElement>() {
                    cb.set_type("checkbox");
                    cb.set_class_name("row-check");
                    cb.set_checked(is_checked);
                    let stop_cb = Closure::<dyn FnMut(MouseEvent)>::new(|e: MouseEvent| {
                        e.stop_propagation();
                    });
                    let _ = cb
                        .add_event_listener_with_callback("click", stop_cb.as_ref().unchecked_ref());
                    retain_list_closure(stop_cb);

                    let c = Rc::clone(ctx);
                    let cb_c = cb.clone();
                    let el_c = el.clone();
                    let nid = row.nid;
                    let rsid = row_store_id.clone();
                    let on_ch = Closure::<dyn FnMut(Event)>::new(move |_| {
                        let checked = cb_c.checked();
                        let mut exception_role: Option<String> = None;
                        {
                            let mut g = c.borrow_mut();
                            if checked {
                                g.checked_nids.insert(nid);
                                g.selection_anchor_nid = Some(nid);
                            } else {
                                g.checked_nids.remove(&nid);
                                if g.spam_hit_nids.remove(&nid) {
                                    g.spam_hit_reasons.remove(&nid);
                                    let _ = el_c.class_list().remove_1("spam-hit");
                                    let _ = el_c.remove_attribute("title");
                                    exception_role = g.active_folder_junk_role.clone();
                                }
                            }
                        }
                        if let Some(role) = exception_role {
                            let sid_c = rsid.clone();
                            spawn_local(async move {
                                let _ = tauri::invoke_unit(
                                    "record_spam_check_exception",
                                    &SpamExceptionArgs {
                                        store_id: sid_c,
                                        msg_nid: nid,
                                        folder_role: role,
                                        is_exception: true,
                                    },
                                )
                                .await;
                            });
                        }
                        let _ = if checked {
                            el_c.class_list().add_1("checked-row")
                        } else {
                            el_c.class_list().remove_1("checked-row")
                        };
                        sync_selection_visuals(&c);
                        update_spam_info_bar(&c);
                    });
                    let _ =
                        cb.add_event_listener_with_callback("change", on_ch.as_ref().unchecked_ref());
                    retain_list_closure(on_ch);
                    let _ = col_chk.append_child(&cb);
                }
            }
            let _ = el.append_child(&col_chk);
        }

        if let Ok(col_icons) = d.create_element("div") {
            col_icons.set_class_name("col-icons");
            col_icons.set_text_content(Some(&format!(
                "{}{}",
                if row.has_attachments { "📎" } else { "" },
                if is_flagged { "⚑" } else { "" }
            )));
            if is_flagged {
                let _ = col_icons.set_attribute("style", "color:var(--danger);");
            }
            let _ = el.append_child(&col_icons);
        }
        if let Ok(col_from) = d.create_element("div") {
            col_from.set_class_name("col-from");
            col_from.set_text_content(Some(sender_txt));
            let _ = el.append_child(&col_from);
        }
        if let Ok(col_subj) = d.create_element("div") {
            col_subj.set_class_name("col-subject");
            col_subj.set_text_content(Some(subject_txt));
            let _ = el.append_child(&col_subj);
        }
        if is_search_mode {
            if let Ok(col_f) = d.create_element("div") {
                col_f.set_class_name("col-folder");
                col_f.set_text_content(Some(search_loc));
                let _ = col_f.set_attribute("title", search_loc);
                let _ = el.append_child(&col_f);
            }
        }
        if let Ok(col_date) = d.create_element("div") {
            col_date.set_class_name("col-date");
            col_date.set_text_content(Some(date_text));
            let _ = el.append_child(&col_date);
        }
        if let Ok(col_size) = d.create_element("div") {
            col_size.set_class_name("col-size");
            let sz = meta
                .size_text
                .clone()
                .unwrap_or_else(|| format_bytes_mail(row.size));
            col_size.set_text_content(Some(&sz));
            let _ = el.append_child(&col_size);
        }
        // Field Chooser columns: always built, shown or hidden by the column
        // layout style (mail_shell/columns.rs), so toggling never re-renders.
        let (imp_txt, imp_cls) = match row.importance {
            i if i >= 2 => ("!", "col-importance imp-high"),
            0 => ("↓", "col-importance imp-low"),
            _ => ("", "col-importance"),
        };
        for (cls, txt, tip) in [
            ("col-to", row.to.as_str(), true),
            ("col-cc", row.cc.as_str(), true),
            ("col-sent", meta.sent_text.as_str(), false),
            (imp_cls, imp_txt, false),
            ("col-conversation", row.topic.as_str(), true),
            ("col-msgclass", row.message_class.as_str(), true),
        ] {
            if let Ok(cell) = d.create_element("div") {
                cell.set_class_name(cls);
                cell.set_text_content(Some(txt));
                if tip && !txt.is_empty() {
                    let _ = cell.set_attribute("title", txt);
                }
                let _ = el.append_child(&cell);
            }
        }
    }

    // Pointer drag
    {
        let c = Rc::clone(ctx);
        let row_c = row.clone();
        let el_c = el.clone();
        let cb = Closure::<dyn FnMut(PointerEvent)>::new(move |e: PointerEvent| {
            begin_message_pointer_drag(&c, &e, &row_c, &el_c);
        });
        let _ = el.add_event_listener_with_callback("pointerdown", cb.as_ref().unchecked_ref());
        retain_list_closure(cb);
    }
    // Click
    {
        let c = Rc::clone(ctx);
        let row_c = row.clone();
        let rsid = row_store_id.clone();
        let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |e: MouseEvent| {
            handle_row_click(&c, &e, &row_c, &rsid);
        });
        let _ = el.add_event_listener_with_callback("click", cb.as_ref().unchecked_ref());
        retain_list_closure(cb);
    }
    // Dblclick
    {
        let c = Rc::clone(ctx);
        let nid = row.nid;
        let rsid = row_store_id.clone();
        let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_| {
            let is_draft = c.borrow().active_folder_name.eq_ignore_ascii_case("drafts");
            if is_draft {
                open_compose(
                    &c,
                    OpenComposeOpts {
                        store_id: Some(rsid.clone()),
                        draft_nid: Some(nid),
                        ..Default::default()
                    },
                );
            } else {
                open_message_popout(&c, Some(rsid.clone()), Some(nid));
            }
        });
        let _ = el.add_event_listener_with_callback("dblclick", cb.as_ref().unchecked_ref());
        retain_list_closure(cb);
    }
    // Context menu
    {
        let c = Rc::clone(ctx);
        let row_c = row.clone();
        let rsid = row_store_id;
        let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |e: MouseEvent| {
            e.prevent_default();
            e.stop_propagation();
            if js_sys::Date::now() < c.borrow().suppress_next_context_menu_until {
                return;
            }
            let (target_nids, writable) = {
                let g = c.borrow();
                let nids = if g.checked_nids.contains(&row_c.nid) && g.checked_nids.len() > 1 {
                    g.checked_nids.iter().copied().collect()
                } else {
                    vec![row_c.nid]
                };
                let w = g.get_store_by_id(&rsid).map(|s| s.writable).unwrap_or(false);
                (nids, w)
            };
            let multi = target_nids.len() > 1;
            let row_unread = row_c.is_unread();
            let row_flagged = row_c.flag_status == 2;

            let c_pop = Rc::clone(&c);
            let s_pop = rsid.clone();
            let nid_r = row_c.nid;

            let c_rep = Rc::clone(&c);
            let s_rep = rsid.clone();
            let c_ra = Rc::clone(&c);
            let s_ra = rsid.clone();
            let c_fw = Rc::clone(&c);
            let s_fw = rsid.clone();
            let c_rd = Rc::clone(&c);
            let s_rd = rsid.clone();
            let n_rd = target_nids.clone();
            let c_fl = Rc::clone(&c);
            let s_fl = rsid.clone();
            let n_fl = target_nids.clone();
            let c_ar = Rc::clone(&c);
            let s_ar = rsid.clone();
            let n_ar = target_nids.clone();
            let s_mv = rsid.clone();
            let n_mv = target_nids.clone();
            let s_cp = rsid.clone();
            let n_cp = target_nids.clone();
            let c_dl = Rc::clone(&c);
            let s_dl = rsid.clone();
            let n_dl = target_nids.clone();
            let c_j1 = Rc::clone(&c);
            let s_j1 = rsid.clone();
            let n_j1 = target_nids.clone();
            let c_j2 = Rc::clone(&c);
            let s_j2 = rsid.clone();
            let n_j2 = target_nids.clone();
            let c_j3 = Rc::clone(&c);
            let s_j3 = rsid.clone();
            let n_j3 = target_nids.clone();
            let c_j4 = Rc::clone(&c);
            let s_j4 = rsid.clone();
            let n_j4 = target_nids.clone();
            let c_kw = Rc::clone(&c);
            let row_kw = row_c.clone();
            let n_kw = target_nids.clone();
            let c_nj = Rc::clone(&c);
            let s_nj = rsid.clone();
            let n_nj = target_nids.clone();
            let c_eml = Rc::clone(&c);
            let s_eml = rsid.clone();
            let subj_eml = row_c.subject.clone();
            let c_pr = Rc::clone(&c);
            let s_pr = rsid.clone();

            let items = vec![
                MenuItem::action("Open in New Window", move || {
                    open_message_popout(&c_pop, Some(s_pop.clone()), Some(nid_r));
                })
                .disabled(multi),
                MenuItem::sep(),
                MenuItem::action("Reply", move || {
                    open_compose(
                        &c_rep,
                        OpenComposeOpts {
                            store_id: Some(s_rep.clone()),
                            mode: Some("reply".to_string()),
                            source_nid: Some(nid_r),
                            ..Default::default()
                        },
                    );
                })
                .disabled(multi),
                MenuItem::action("Reply All", move || {
                    open_compose(
                        &c_ra,
                        OpenComposeOpts {
                            store_id: Some(s_ra.clone()),
                            mode: Some("reply_all".to_string()),
                            source_nid: Some(nid_r),
                            ..Default::default()
                        },
                    );
                })
                .disabled(multi),
                MenuItem::action("Forward", move || {
                    open_compose(
                        &c_fw,
                        OpenComposeOpts {
                            store_id: Some(s_fw.clone()),
                            mode: Some("forward".to_string()),
                            source_nid: Some(nid_r),
                            ..Default::default()
                        },
                    );
                })
                .disabled(multi),
                MenuItem::sep(),
                MenuItem::action(
                    if row_unread { "Mark as Read" } else { "Mark as Unread" },
                    move || set_read_state_for(&c_rd, s_rd.clone(), n_rd.clone(), row_unread),
                )
                .disabled(!writable),
                MenuItem::action(
                    if row_flagged { "Clear Flag" } else { "Flag for Follow Up" },
                    move || {
                        set_flag_for(
                            &c_fl,
                            s_fl.clone(),
                            n_fl.clone(),
                            if row_flagged { 0 } else { 2 },
                        )
                    },
                )
                .disabled(!writable),
                MenuItem::sep(),
                MenuItem::action(
                    if multi { format!("Archive ({})", target_nids.len()) } else { "Archive".to_string() },
                    move || archive_messages_for(&c_ar, s_ar.clone(), n_ar.clone()),
                )
                .disabled(!writable),
                MenuItem::action(
                    if multi { format!("Move ({}) to Folder…", target_nids.len()) } else { "Move to Folder…".to_string() },
                    move || {
                        crate::main_dialogs::open_move_copy_modal(
                            crate::main_dialogs::movecopy::OpenMoveCopyArgs {
                                src_store_id: s_mv.clone(),
                                nids: n_mv.clone(),
                                is_copy: false,
                            },
                        );
                    },
                )
                .disabled(!writable),
                MenuItem::action(
                    if multi { format!("Copy ({}) to Folder…", target_nids.len()) } else { "Copy to Folder…".to_string() },
                    move || {
                        crate::main_dialogs::open_move_copy_modal(
                            crate::main_dialogs::movecopy::OpenMoveCopyArgs {
                                src_store_id: s_cp.clone(),
                                nids: n_cp.clone(),
                                is_copy: true,
                            },
                        );
                    },
                ),
                MenuItem::action(
                    if multi { format!("Delete ({})", target_nids.len()) } else { "Delete".to_string() },
                    move || delete_messages_for(&c_dl, s_dl.clone(), n_dl.clone()),
                )
                .disabled(!writable)
                .danger(),
                MenuItem::sep(),
                MenuItem::action("Junk: Block Sender (Move to Junk)", move || {
                    perform_junk_action(&c_j1, s_j1.clone(), n_j1.clone(), "block_sender", false);
                })
                .disabled(!writable)
                .danger(),
                MenuItem::action("Junk: Add Junk Keyword…", move || {
                    super::junk_keyword::open_add_junk_keyword(&c_kw, &row_kw, &n_kw);
                }),
                MenuItem::action("Junk: Never Block Sender", move || {
                    perform_junk_action(&c_j2, s_j2.clone(), n_j2.clone(), "never_block_sender", false);
                }),
                MenuItem::action("Junk: Never Block Sender's Domain", move || {
                    perform_junk_action(&c_j3, s_j3.clone(), n_j3.clone(), "never_block_domain", false);
                }),
                MenuItem::action("Junk: Never Block Group / Mailing List", move || {
                    perform_junk_action(&c_j4, s_j4.clone(), n_j4.clone(), "never_block_list", false);
                }),
                MenuItem::action("Junk: Not Junk (Move to Inbox)…", move || {
                    perform_not_junk_action(&c_nj, s_nj.clone(), n_nj.clone());
                })
                .disabled(!writable),
                MenuItem::action("Junk: Junk E-mail Options…", || {
                    crate::main_dialogs::open_junk_options_modal("options");
                }),
                MenuItem::sep(),
                MenuItem::action("Export as EML…", move || {
                    export_message_as_eml(&c_eml, Some(s_eml.clone()), Some(nid_r), Some(subj_eml.clone()));
                })
                .disabled(multi),
                MenuItem::action("Message Properties…", move || {
                    show_message_properties(&c_pr, Some(s_pr.clone()), Some(nid_r));
                })
                .disabled(multi),
            ];
            open_context_menu_at(e.client_x() as f64, e.client_y() as f64, items);
        });
        let _ = el.add_event_listener_with_callback("contextmenu", cb.as_ref().unchecked_ref());
        retain_list_closure(cb);
    }

    Some(el)
}

// ==================== SEARCH ====================

pub fn run_search(ctx: &ShellCtx) {
    let query = input_val("search-input").trim().to_string();
    if query.is_empty() {
        ctx.borrow_mut().active_search_query.clear();
        set_hidden("btn-search-clear", true);
        let (sid, fnid) = {
            let g = ctx.borrow();
            (g.active_store_id.clone(), g.active_folder_nid)
        };
        if let (Some(s), Some(n)) = (sid, fnid) {
            let c = Rc::clone(ctx);
            spawn_local(async move {
                load_folder_messages_async(&c, s, n).await;
            });
        }
        update_load_more_bar(ctx);
        return;
    }
    let scope = input_val("search-scope");
    ctx.borrow_mut().active_search_query = query.clone();
    set_hidden("btn-search-clear", false);
    update_load_more_bar(ctx);

    let (store_id, folder_nid, opts) = {
        let g = ctx.borrow();
        (
            if scope == "folder" { g.active_store_id.clone() } else { None },
            if scope == "folder" { g.active_folder_nid } else { None },
            g.current_arrange_opts(),
        )
    };
    let search_body = scope == "body";
    let c = Rc::clone(ctx);
    spawn_local(async move {
        match tauri::invoke::<_, ArrangedMessagesResp>(
            "search_arranged_messages",
            &SearchArrangedArgs {
                query: query.clone(),
                store_id,
                folder_nid,
                search_body,
                skip_deleted: false,
                opts,
            },
        )
        .await
        {
            Ok(mut res) => {
                for r in &mut res.rows {
                    r.resolved_store_id = r.store_id.clone().unwrap_or_default();
                }
                let count = res.rows.len();
                {
                    let mut g = c.borrow_mut();
                    g.active_folder_junk_role = None;
                    g.active_messages = res.rows;
                }
                render_message_list(&c, Some(res.arranged));
                set_status(&format!("Found {count} message(s) matching \"{query}\"."));
            }
            Err(e) => log(&format!("Search failed: {e}"), "err"),
        }
    });
}
