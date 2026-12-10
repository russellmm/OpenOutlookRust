//! Pointer-event drag-and-drop controllers (messages onto folders with left/Ctrl/right drag,
//! Shift-drag range multi-select with auto-scroll, child folder reorder, and store root reorder).

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use wasm_bindgen_futures::spawn_local;
use serde::Serialize;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;
use web_sys::{Element, Event, HtmlElement, PointerEvent};

use crate::main_dialogs::{doc, get_el};
use crate::mail_shell::actions::execute_message_transfer;
use crate::mail_shell::list::{
    find_row_nid_at_client_y, get_visible_ordered_row_nids, select_range_between,
};
use crate::mail_shell::state::{
    clear_selection_ranges, log, open_context_menu_at, set_status, FlatFolderEntry, MenuItem,
    MessageRow, MountedStore, ShellCtx,
};
use crate::mail_shell::tree::{refresh_mounted_stores, render_folder_tree};
use crate::tauri;

type PtrSlot = Rc<RefCell<Option<Closure<dyn FnMut(PointerEvent)>>>>;
type EvSlot = Rc<RefCell<Option<Closure<dyn FnMut(Event)>>>>;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReorderFoldersArgs {
    parent_key: String,
    child_keys: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReorderStoresArgs {
    store_ids: Vec<String>,
}

fn attach_selectstart_blocker(ctx: &ShellCtx) -> EvSlot {
    let slot: EvSlot = Rc::new(RefCell::new(None));
    if let Some(d) = doc() {
        let ctx_c = Rc::clone(ctx);
        let cb = Closure::<dyn FnMut(Event)>::new(move |e: Event| {
            if ctx_c.borrow().any_drag_active {
                e.prevent_default();
            }
        });
        let _ = d.add_event_listener_with_callback("selectstart", cb.as_ref().unchecked_ref());
        *slot.borrow_mut() = Some(cb);
    }
    slot
}

fn detach_selectstart_blocker(slot: &EvSlot) {
    if let (Some(d), Some(ref cb)) = (doc(), &*slot.borrow()) {
        let _ = d.remove_event_listener_with_callback("selectstart", cb.as_ref().unchecked_ref());
    }
    *slot.borrow_mut() = None;
}

// ==================== 1. SHIFT-DRAG MULTI-SELECT ====================

pub fn begin_shift_range_drag(ctx: &ShellCtx, e: &PointerEvent, row: &MessageRow) {
    e.prevent_default();
    clear_selection_ranges();

    let ordered = get_visible_ordered_row_nids();
    let candidate_anchor = {
        let g = ctx.borrow();
        if let Some(a) = g.selection_anchor_nid.filter(|n| ordered.contains(n)) {
            a
        } else if let Some(a) = g.active_msg_nid.filter(|n| ordered.contains(n)) {
            a
        } else {
            row.nid
        }
    };
    ctx.borrow_mut().selection_anchor_nid = Some(candidate_anchor);
    ctx.borrow_mut().shift_last_target_nid = Some(row.nid);
    ctx.borrow_mut().any_drag_active = true;

    let additive = e.ctrl_key() || e.meta_key();
    let base_set: Option<BTreeSet<u32>> = if additive {
        Some(ctx.borrow().checked_nids.clone())
    } else {
        None
    };
    select_range_between(ctx, candidate_anchor, row.nid, additive, base_set.as_ref());

    if let Some(body) = doc().and_then(|d| d.body()) {
        let _ = body.class_list().add_1("row-dragging");
    }
    let Some(win) = web_sys::window() else {
        return;
    };

    let sel_blocker = attach_selectstart_blocker(ctx);
    let mv_slot: PtrSlot = Rc::new(RefCell::new(None));
    let up_slot: PtrSlot = Rc::new(RefCell::new(None));
    let last_target = Rc::new(RefCell::new(row.nid));

    let ctx_mv = Rc::clone(ctx);
    let lt_mv = Rc::clone(&last_target);
    let base_mv = base_set;
    let on_move = Closure::<dyn FnMut(PointerEvent)>::new(move |ev: PointerEvent| {
        clear_selection_ranges();
        let y = ev.client_y() as f64;
        if let Some(msg_list) = get_el::<Element>("message-list") {
            let rect = msg_list.get_bounding_client_rect();
            let edge = 28.0;
            if y < rect.top() + edge {
                msg_list.set_scroll_top(msg_list.scroll_top() - 18);
            } else if y > rect.bottom() - edge {
                msg_list.set_scroll_top(msg_list.scroll_top() + 18);
            }
        }
        if let Some(nid) = find_row_nid_at_client_y(y) {
            if *lt_mv.borrow() != nid {
                *lt_mv.borrow_mut() = nid;
                ctx_mv.borrow_mut().shift_last_target_nid = Some(nid);
                select_range_between(&ctx_mv, candidate_anchor, nid, additive, base_mv.as_ref());
            }
        }
    });

    let ctx_up = Rc::clone(ctx);
    let win_up = win.clone();
    let mv_ref = Rc::clone(&mv_slot);
    let up_ref = Rc::clone(&up_slot);
    let sb_ref = Rc::clone(&sel_blocker);
    let on_end = Closure::<dyn FnMut(PointerEvent)>::new(move |_| {
        ctx_up.borrow_mut().suppress_next_row_click_until = js_sys::Date::now() + 250.0;
        ctx_up.borrow_mut().any_drag_active = false;
        if let Some(body) = doc().and_then(|d| d.body()) {
            let _ = body.class_list().remove_1("row-dragging");
        }
        detach_selectstart_blocker(&sb_ref);
        if let Some(ref m) = *mv_ref.borrow() {
            let _ = win_up
                .remove_event_listener_with_callback("pointermove", m.as_ref().unchecked_ref());
        }
        if let Some(ref u) = *up_ref.borrow() {
            let _ =
                win_up.remove_event_listener_with_callback("pointerup", u.as_ref().unchecked_ref());
            let _ = win_up
                .remove_event_listener_with_callback("pointercancel", u.as_ref().unchecked_ref());
        }
        *mv_ref.borrow_mut() = None;
        *up_ref.borrow_mut() = None;
    });

    let _ = win.add_event_listener_with_callback("pointermove", on_move.as_ref().unchecked_ref());
    let _ = win.add_event_listener_with_callback("pointerup", on_end.as_ref().unchecked_ref());
    let _ = win.add_event_listener_with_callback("pointercancel", on_end.as_ref().unchecked_ref());
    *mv_slot.borrow_mut() = Some(on_move);
    *up_slot.borrow_mut() = Some(on_end);
}

// ==================== 2. MESSAGE -> FOLDER POINTER DRAG (LEFT / CTRL / RIGHT) ====================

pub fn begin_message_pointer_drag(ctx: &ShellCtx, e: &PointerEvent, row: &MessageRow, row_el: &Element) {
    if e.button() != 0 && e.button() != 2 {
        return;
    }
    if let Some(target_el) = e.target().and_then(|t| t.dyn_into::<Element>().ok()) {
        if target_el
            .closest("input[type='checkbox']")
            .ok()
            .flatten()
            .is_some()
        {
            return;
        }
    }
    if e.button() == 0 && e.shift_key() {
        begin_shift_range_drag(ctx, e, row);
        return;
    }

    let Some(win) = web_sys::window() else {
        return;
    };
    let (src_store_id, nids) = {
        let g = ctx.borrow();
        let sid = if !row.resolved_store_id.is_empty() {
            row.resolved_store_id.clone()
        } else {
            g.active_store_id.clone().unwrap_or_default()
        };
        let nids = if g.checked_nids.contains(&row.nid) && g.checked_nids.len() > 1 {
            g.checked_nids.iter().copied().collect()
        } else {
            vec![row.nid]
        };
        (sid, nids)
    };
    if src_store_id.is_empty() {
        return;
    }
    let subject = if row.subject.is_empty() {
        "(No subject)".to_string()
    } else {
        row.subject.clone()
    };
    let right_drag = e.button() == 2;
    let start_x = e.client_x() as f64;
    let start_y = e.client_y() as f64;

    ctx.borrow_mut().any_drag_active = true;
    let sel_blocker = attach_selectstart_blocker(ctx);
    let mv_slot: PtrSlot = Rc::new(RefCell::new(None));
    let up_slot: PtrSlot = Rc::new(RefCell::new(None));

    let active_flag = Rc::new(RefCell::new(false));
    let ghost_slot: Rc<RefCell<Option<HtmlElement>>> = Rc::new(RefCell::new(None));
    let hovered_folder: Rc<RefCell<Option<Element>>> = Rc::new(RefCell::new(None));

    let source_mv = row_el.clone();
    let act_mv = Rc::clone(&active_flag);
    let ghost_mv = Rc::clone(&ghost_slot);
    let hov_mv = Rc::clone(&hovered_folder);
    let nids_len = nids.len();
    let subj_mv = subject;
    let on_move = Closure::<dyn FnMut(PointerEvent)>::new(move |ev: PointerEvent| {
        let dx = ev.client_x() as f64 - start_x;
        let dy = ev.client_y() as f64 - start_y;
        if !*act_mv.borrow() {
            if dx.hypot(dy) < 6.0 {
                return;
            }
            *act_mv.borrow_mut() = true;
            clear_selection_ranges();
            let _ = source_mv.class_list().add_1("dragging-source");
            if let (Some(d), Some(body)) = (doc(), doc().and_then(|d| d.body())) {
                if let Ok(g_el) = d.create_element("div") {
                    if let Ok(ghost) = g_el.dyn_into::<HtmlElement>() {
                        ghost.set_class_name("drag-ghost");
                        let _ = body.append_child(&ghost);
                        *ghost_mv.borrow_mut() = Some(ghost);
                    }
                }
            }
        }
        if let Some(ref ghost) = *ghost_mv.borrow() {
            let action = if right_drag {
                "Move/Copy"
            } else if ev.ctrl_key() {
                "Copy"
            } else {
                "Move"
            };
            let label = if nids_len > 1 {
                format!("{action} {nids_len} messages")
            } else {
                format!("{action}: {subj_mv}")
            };
            ghost.set_text_content(Some(&label));
            let _ = ghost
                .style()
                .set_property("left", &format!("{}px", ev.client_x() + 14));
            let _ = ghost
                .style()
                .set_property("top", &format!("{}px", ev.client_y() + 12));
        }

        let folder_el = doc()
            .and_then(|d| d.element_from_point(ev.client_x() as f32, ev.client_y() as f32))
            .and_then(|el| el.closest(".folder-row").ok().flatten());
        let mut hov = hov_mv.borrow_mut();
        if hov.as_ref() != folder_el.as_ref() {
            if let Some(prev) = hov.as_ref() {
                let _ = prev.class_list().remove_1("drop-target");
            }
            if let Some(next) = folder_el.as_ref() {
                let _ = next.class_list().add_1("drop-target");
            }
            *hov = folder_el;
        }
    });

    let ctx_up = Rc::clone(ctx);
    let win_up = win.clone();
    let source_up = row_el.clone();
    let act_up = Rc::clone(&active_flag);
    let ghost_up = Rc::clone(&ghost_slot);
    let hov_up = Rc::clone(&hovered_folder);
    let mv_ref = Rc::clone(&mv_slot);
    let up_ref = Rc::clone(&up_slot);
    let sb_ref = Rc::clone(&sel_blocker);
    let on_end = Closure::<dyn FnMut(PointerEvent)>::new(move |ev: PointerEvent| {
        let was_active = *act_up.borrow();
        let target_folder = hov_up.borrow_mut().take();
        if let Some(ref f) = target_folder {
            let _ = f.class_list().remove_1("drop-target");
        }
        if let Some(ghost) = ghost_up.borrow_mut().take() {
            ghost.remove();
        }
        let _ = source_up.class_list().remove_1("dragging-source");
        ctx_up.borrow_mut().any_drag_active = false;
        detach_selectstart_blocker(&sb_ref);
        if let Some(ref m) = *mv_ref.borrow() {
            let _ = win_up
                .remove_event_listener_with_callback("pointermove", m.as_ref().unchecked_ref());
        }
        if let Some(ref u) = *up_ref.borrow() {
            let _ =
                win_up.remove_event_listener_with_callback("pointerup", u.as_ref().unchecked_ref());
            let _ = win_up
                .remove_event_listener_with_callback("pointercancel", u.as_ref().unchecked_ref());
        }
        *mv_ref.borrow_mut() = None;
        *up_ref.borrow_mut() = None;

        if !was_active || ev.type_() == "pointercancel" {
            return;
        }
        let now = js_sys::Date::now();
        ctx_up.borrow_mut().suppress_next_row_click_until = now + 250.0;
        if right_drag {
            ctx_up.borrow_mut().suppress_next_context_menu_until = now + 350.0;
        }
        let Some(folder_el) = target_folder else {
            return;
        };
        let dest_store_id = folder_el
            .get_attribute("data-store-id")
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| src_store_id.clone());
        let Some(dest_nid) = folder_el
            .get_attribute("data-folder-nid")
            .and_then(|s| s.parse::<u32>().ok())
        else {
            return;
        };
        let dest_name = folder_el
            .get_attribute("data-folder-name")
            .unwrap_or_default();

        if right_drag {
            let (same_folder, can_move, can_copy) = {
                let g = ctx_up.borrow();
                let same = dest_store_id == src_store_id && g.active_folder_nid == Some(dest_nid);
                let src_w = g
                    .get_store_by_id(&src_store_id)
                    .map(|s| s.writable)
                    .unwrap_or(false);
                let dst_w = g
                    .get_store_by_id(&dest_store_id)
                    .map(|s| s.writable)
                    .unwrap_or(false);
                (same, dst_w && src_w && !same, dst_w)
            };
            let _ = same_folder;
            let c1 = Rc::clone(&ctx_up);
            let s1 = src_store_id.clone();
            let d1 = dest_store_id.clone();
            let n1 = nids.clone();
            let dn1 = dest_name.clone();

            let c2 = Rc::clone(&ctx_up);
            let s2 = src_store_id.clone();
            let d2 = dest_store_id.clone();
            let n2 = nids.clone();
            let dn2 = dest_name.clone();

            open_context_menu_at(
                ev.client_x() as f64,
                ev.client_y() as f64,
                vec![
                    MenuItem::action(format!("Move Here ({dest_name})"), move || {
                        execute_message_transfer(
                            &c1,
                            s1.clone(),
                            d1.clone(),
                            n1.clone(),
                            dest_nid,
                            dn1.clone(),
                            false,
                        );
                    })
                    .disabled(!can_move),
                    MenuItem::action(format!("Copy Here ({dest_name})"), move || {
                        execute_message_transfer(
                            &c2,
                            s2.clone(),
                            d2.clone(),
                            n2.clone(),
                            dest_nid,
                            dn2.clone(),
                            true,
                        );
                    })
                    .disabled(!can_copy),
                    MenuItem::sep(),
                    MenuItem::action("Cancel", || {}),
                ],
            );
            return;
        }

        let is_copy = ev.ctrl_key();
        if !is_copy
            && dest_store_id == src_store_id
            && ctx_up.borrow().active_folder_nid == Some(dest_nid)
        {
            return;
        }
        execute_message_transfer(
            &ctx_up,
            src_store_id.clone(),
            dest_store_id,
            nids.clone(),
            dest_nid,
            dest_name,
            is_copy,
        );
    });

    let _ = win.add_event_listener_with_callback("pointermove", on_move.as_ref().unchecked_ref());
    let _ = win.add_event_listener_with_callback("pointerup", on_end.as_ref().unchecked_ref());
    let _ = win.add_event_listener_with_callback("pointercancel", on_end.as_ref().unchecked_ref());
    *mv_slot.borrow_mut() = Some(on_move);
    *up_slot.borrow_mut() = Some(on_end);
}

// ==================== 3. REORDER CHILD FOLDERS ====================

fn clear_folder_drop_indicators() {
    if let Some(tree) = get_el::<Element>("folder-tree") {
        if let Ok(rows) = tree.query_selector_all(".folder-row") {
            for i in 0..rows.length() {
                if let Some(el) = rows.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                    let _ = el.class_list().remove_2("drop-before", "drop-after");
                }
            }
        }
    }
}

pub fn begin_folder_reorder_drag(ctx: &ShellCtx, e: &PointerEvent, f: &FlatFolderEntry, row_el: &Element) {
    if e.button() != 0 {
        return;
    }
    let Some(win) = web_sys::window() else {
        return;
    };
    let parent_key = f.parent_key.clone();
    let child_key = f.child_key.clone();
    let folder_name = f.name.clone();
    let start_x = e.client_x() as f64;
    let start_y = e.client_y() as f64;

    ctx.borrow_mut().any_drag_active = true;
    let sel_blocker = attach_selectstart_blocker(ctx);
    let mv_slot: PtrSlot = Rc::new(RefCell::new(None));
    let up_slot: PtrSlot = Rc::new(RefCell::new(None));
    let active_flag = Rc::new(RefCell::new(false));
    let ghost_slot: Rc<RefCell<Option<HtmlElement>>> = Rc::new(RefCell::new(None));
    let target_child: Rc<RefCell<(Option<String>, bool)>> = Rc::new(RefCell::new((None, false))); // (key, is_before)

    let src_mv = row_el.clone();
    let act_mv = Rc::clone(&active_flag);
    let ghost_mv = Rc::clone(&ghost_slot);
    let tgt_mv = Rc::clone(&target_child);
    let pk_mv = parent_key.clone();
    let ck_mv = child_key.clone();
    let on_move = Closure::<dyn FnMut(PointerEvent)>::new(move |ev: PointerEvent| {
        let dx = ev.client_x() as f64 - start_x;
        let dy = ev.client_y() as f64 - start_y;
        if !*act_mv.borrow() {
            if dx.hypot(dy) < 6.0 {
                return;
            }
            *act_mv.borrow_mut() = true;
            clear_selection_ranges();
            let _ = src_mv.class_list().add_1("dragging-folder");
            if let (Some(d), Some(body)) = (doc(), doc().and_then(|d| d.body())) {
                if let Ok(g_el) = d.create_element("div") {
                    if let Ok(ghost) = g_el.dyn_into::<HtmlElement>() {
                        ghost.set_class_name("drag-ghost");
                        ghost.set_text_content(Some(&format!("Reorder folder: {folder_name}")));
                        let _ = body.append_child(&ghost);
                        *ghost_mv.borrow_mut() = Some(ghost);
                    }
                }
            }
        }
        if let Some(ref ghost) = *ghost_mv.borrow() {
            let _ = ghost
                .style()
                .set_property("left", &format!("{}px", ev.client_x() + 14));
            let _ = ghost
                .style()
                .set_property("top", &format!("{}px", ev.client_y() + 12));
        }

        clear_folder_drop_indicators();
        let Some(tree) = get_el::<Element>("folder-tree") else {
            return;
        };
        let Ok(rows) = tree.query_selector_all(".folder-row") else {
            return;
        };
        let mut target_el: Option<Element> = None;
        let mut is_before = false;
        for i in 0..rows.length() {
            let Some(el) = rows.item(i).and_then(|n| n.dyn_into::<Element>().ok()) else {
                continue;
            };
            if el.get_attribute("data-parent-key").as_deref() != Some(pk_mv.as_str()) {
                continue;
            }
            let rect = el.get_bounding_client_rect();
            let mid_y = rect.top() + rect.height() / 2.0;
            if (ev.client_y() as f64) < mid_y {
                target_el = Some(el);
                is_before = true;
                break;
            }
            target_el = Some(el);
            is_before = false;
        }
        let tk = target_el.as_ref().and_then(|el| el.get_attribute("data-child-key"));
        *tgt_mv.borrow_mut() = (tk.clone(), is_before);
        if let (Some(el), Some(k)) = (target_el, tk) {
            if k != ck_mv {
                let _ = el
                    .class_list()
                    .add_1(if is_before { "drop-before" } else { "drop-after" });
            }
        }
    });

    let ctx_up = Rc::clone(ctx);
    let win_up = win.clone();
    let src_up = row_el.clone();
    let act_up = Rc::clone(&active_flag);
    let ghost_up = Rc::clone(&ghost_slot);
    let tgt_up = Rc::clone(&target_child);
    let mv_ref = Rc::clone(&mv_slot);
    let up_ref = Rc::clone(&up_slot);
    let sb_ref = Rc::clone(&sel_blocker);
    let on_end = Closure::<dyn FnMut(PointerEvent)>::new(move |ev: PointerEvent| {
        let was_active = *act_up.borrow();
        let (target_ck, is_before) = tgt_up.borrow().clone();
        if let Some(ghost) = ghost_up.borrow_mut().take() {
            ghost.remove();
        }
        let _ = src_up.class_list().remove_1("dragging-folder");
        clear_folder_drop_indicators();
        ctx_up.borrow_mut().any_drag_active = false;
        detach_selectstart_blocker(&sb_ref);
        if let Some(ref m) = *mv_ref.borrow() {
            let _ = win_up
                .remove_event_listener_with_callback("pointermove", m.as_ref().unchecked_ref());
        }
        if let Some(ref u) = *up_ref.borrow() {
            let _ =
                win_up.remove_event_listener_with_callback("pointerup", u.as_ref().unchecked_ref());
            let _ = win_up
                .remove_event_listener_with_callback("pointercancel", u.as_ref().unchecked_ref());
        }
        *mv_ref.borrow_mut() = None;
        *up_ref.borrow_mut() = None;

        if !was_active || ev.type_() == "pointercancel" {
            return;
        }
        let Some(tck) = target_ck else {
            return;
        };
        if tck == child_key {
            return;
        }
        ctx_up.borrow_mut().suppress_next_folder_click_until = js_sys::Date::now() + 250.0;

        let mut siblings: Vec<String> = Vec::new();
        if let Some(tree) = get_el::<Element>("folder-tree") {
            if let Ok(rows) = tree.query_selector_all(".folder-row") {
                for i in 0..rows.length() {
                    if let Some(el) = rows.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                        if el.get_attribute("data-parent-key").as_deref() == Some(parent_key.as_str()) {
                            if let Some(ck) = el.get_attribute("data-child-key") {
                                if ck != child_key {
                                    siblings.push(ck);
                                }
                            }
                        }
                    }
                }
            }
        }
        let Some(idx) = siblings.iter().position(|k| k == &tck) else {
            return;
        };
        let insert_at = if is_before { idx } else { idx + 1 };
        siblings.insert(insert_at, child_key.clone());

        let pk = parent_key.clone();
        let ctx_async = Rc::clone(&ctx_up);
        spawn_local(async move {
            match tauri::invoke_unit(
                "reorder_child_folders",
                &ReorderFoldersArgs {
                    parent_key: pk,
                    child_keys: siblings,
                },
            )
            .await
            {
                Ok(()) => {
                    refresh_mounted_stores(&ctx_async, false);
                    set_status("Updated folder order.");
                }
                Err(err) => log(&format!("Folder reorder failed: {err}"), "err"),
            }
        });
    });

    let _ = win.add_event_listener_with_callback("pointermove", on_move.as_ref().unchecked_ref());
    let _ = win.add_event_listener_with_callback("pointerup", on_end.as_ref().unchecked_ref());
    let _ = win.add_event_listener_with_callback("pointercancel", on_end.as_ref().unchecked_ref());
    *mv_slot.borrow_mut() = Some(on_move);
    *up_slot.borrow_mut() = Some(on_end);
}

// ==================== 4. REORDER STORE ROOTS ====================

fn clear_store_drop_indicators() {
    if let Some(tree) = get_el::<Element>("folder-tree") {
        if let Ok(rows) = tree.query_selector_all(".store-root-row") {
            for i in 0..rows.length() {
                if let Some(el) = rows.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                    let _ = el.class_list().remove_2("drop-before", "drop-after");
                }
            }
        }
    }
}

pub fn begin_store_reorder_drag(
    ctx: &ShellCtx,
    e: &PointerEvent,
    store: &MountedStore,
    root_el: &Element,
) {
    if e.button() != 0 {
        return;
    }
    if let Some(target_el) = e.target().and_then(|t| t.dyn_into::<Element>().ok()) {
        if target_el
            .closest(".store-detach-btn, .chevron")
            .ok()
            .flatten()
            .is_some()
        {
            return;
        }
    }
    let Some(win) = web_sys::window() else {
        return;
    };
    let store_id = store.store_id.clone();
    let display_name = store.display_name.clone();
    let start_x = e.client_x() as f64;
    let start_y = e.client_y() as f64;

    ctx.borrow_mut().any_drag_active = true;
    let sel_blocker = attach_selectstart_blocker(ctx);
    let mv_slot: PtrSlot = Rc::new(RefCell::new(None));
    let up_slot: PtrSlot = Rc::new(RefCell::new(None));
    let active_flag = Rc::new(RefCell::new(false));
    let ghost_slot: Rc<RefCell<Option<HtmlElement>>> = Rc::new(RefCell::new(None));
    let target_store: Rc<RefCell<(Option<String>, bool)>> = Rc::new(RefCell::new((None, false)));

    let src_mv = root_el.clone();
    let act_mv = Rc::clone(&active_flag);
    let ghost_mv = Rc::clone(&ghost_slot);
    let tgt_mv = Rc::clone(&target_store);
    let sid_mv = store_id.clone();
    let on_move = Closure::<dyn FnMut(PointerEvent)>::new(move |ev: PointerEvent| {
        let dx = ev.client_x() as f64 - start_x;
        let dy = ev.client_y() as f64 - start_y;
        if !*act_mv.borrow() {
            if dx.hypot(dy) < 6.0 {
                return;
            }
            *act_mv.borrow_mut() = true;
            clear_selection_ranges();
            let _ = src_mv.class_list().add_1("dragging-store");
            if let (Some(d), Some(body)) = (doc(), doc().and_then(|d| d.body())) {
                if let Ok(g_el) = d.create_element("div") {
                    if let Ok(ghost) = g_el.dyn_into::<HtmlElement>() {
                        ghost.set_class_name("drag-ghost");
                        ghost.set_text_content(Some(&format!("Reorder: {display_name}")));
                        let _ = body.append_child(&ghost);
                        *ghost_mv.borrow_mut() = Some(ghost);
                    }
                }
            }
        }
        if let Some(ref ghost) = *ghost_mv.borrow() {
            let _ = ghost
                .style()
                .set_property("left", &format!("{}px", ev.client_x() + 14));
            let _ = ghost
                .style()
                .set_property("top", &format!("{}px", ev.client_y() + 12));
        }

        clear_store_drop_indicators();
        let Some(tree) = get_el::<Element>("folder-tree") else {
            return;
        };
        let Ok(roots) = tree.query_selector_all(".store-root-row") else {
            return;
        };
        let mut target_el: Option<Element> = None;
        let mut is_before = false;
        for i in 0..roots.length() {
            let Some(el) = roots.item(i).and_then(|n| n.dyn_into::<Element>().ok()) else {
                continue;
            };
            let rect = el.get_bounding_client_rect();
            let mid_y = rect.top() + rect.height() / 2.0;
            if (ev.client_y() as f64) < mid_y {
                target_el = Some(el);
                is_before = true;
                break;
            }
            target_el = Some(el);
            is_before = false;
        }
        let ts = target_el.as_ref().and_then(|el| el.get_attribute("data-store-id"));
        *tgt_mv.borrow_mut() = (ts.clone(), is_before);
        if let (Some(el), Some(k)) = (target_el, ts) {
            if k != sid_mv {
                let _ = el
                    .class_list()
                    .add_1(if is_before { "drop-before" } else { "drop-after" });
            }
        }
    });

    let ctx_up = Rc::clone(ctx);
    let win_up = win.clone();
    let src_up = root_el.clone();
    let act_up = Rc::clone(&active_flag);
    let ghost_up = Rc::clone(&ghost_slot);
    let tgt_up = Rc::clone(&target_store);
    let mv_ref = Rc::clone(&mv_slot);
    let up_ref = Rc::clone(&up_slot);
    let sb_ref = Rc::clone(&sel_blocker);
    let on_end = Closure::<dyn FnMut(PointerEvent)>::new(move |ev: PointerEvent| {
        let was_active = *act_up.borrow();
        let (target_sid, is_before) = tgt_up.borrow().clone();
        if let Some(ghost) = ghost_up.borrow_mut().take() {
            ghost.remove();
        }
        let _ = src_up.class_list().remove_1("dragging-store");
        clear_store_drop_indicators();
        ctx_up.borrow_mut().any_drag_active = false;
        detach_selectstart_blocker(&sb_ref);
        if let Some(ref m) = *mv_ref.borrow() {
            let _ = win_up
                .remove_event_listener_with_callback("pointermove", m.as_ref().unchecked_ref());
        }
        if let Some(ref u) = *up_ref.borrow() {
            let _ =
                win_up.remove_event_listener_with_callback("pointerup", u.as_ref().unchecked_ref());
            let _ = win_up
                .remove_event_listener_with_callback("pointercancel", u.as_ref().unchecked_ref());
        }
        *mv_ref.borrow_mut() = None;
        *up_ref.borrow_mut() = None;

        if !was_active || ev.type_() == "pointercancel" {
            return;
        }
        let Some(tsid) = target_sid else {
            return;
        };
        if tsid == store_id {
            return;
        }
        ctx_up.borrow_mut().suppress_next_root_click_until = js_sys::Date::now() + 250.0;

        let mut ids: Vec<String> = ctx_up
            .borrow()
            .mounted_stores
            .iter()
            .map(|s| s.store_id.clone())
            .filter(|id| id != &store_id)
            .collect();
        let Some(idx) = ids.iter().position(|id| id == &tsid) else {
            return;
        };
        let insert_at = if is_before { idx } else { idx + 1 };
        ids.insert(insert_at, store_id.clone());

        let ctx_async = Rc::clone(&ctx_up);
        spawn_local(async move {
            match tauri::invoke::<_, Vec<MountedStore>>(
                "reorder_stores",
                &ReorderStoresArgs { store_ids: ids },
            )
            .await
            {
                Ok(stores) => {
                    ctx_async.borrow_mut().mounted_stores = stores;
                    render_folder_tree(&ctx_async);
                    set_status("Updated mailbox order.");
                }
                Err(err) => log(&format!("Reorder failed: {err}"), "err"),
            }
        });
    });

    let _ = win.add_event_listener_with_callback("pointermove", on_move.as_ref().unchecked_ref());
    let _ = win.add_event_listener_with_callback("pointerup", on_end.as_ref().unchecked_ref());
    let _ = win.add_event_listener_with_callback("pointercancel", on_end.as_ref().unchecked_ref());
    *mv_slot.borrow_mut() = Some(on_move);
    *up_slot.borrow_mut() = Some(on_end);
}
