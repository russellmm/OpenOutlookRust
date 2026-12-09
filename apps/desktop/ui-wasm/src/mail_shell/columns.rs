//! Message-list columns: drag a header divider to resize, drag a header to
//! reorder, right-click the header to reset. Saved in `UiState`
//! (`list_columns`, `list_column_widths`).
//!
//! Rows are not rebuilt: the layout is one generated `<style>` that sets the
//! grid tracks and each column's CSS `order`, for the header and every
//! grid-mode row.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use serde_json::json;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;
use web_sys::{HtmlElement, MouseEvent, PointerEvent};

use crate::main_dialogs::doc;

use super::state::{open_context_menu_at, persist_ui_state, MenuItem, ShellCtx};

/// Column keys in default order (same as `oo_domain::ui_state::LIST_COLUMN_KEYS`).
pub const COL_KEYS: [&str; 5] = ["sender", "subject", "folder", "date", "size"];
const MIN_W: f64 = 40.0;
const MAX_W: f64 = 1200.0;
/// Pointer travel (px) before a header press becomes a reorder drag.
const DRAG_START_PX: f64 = 6.0;

type PtrSlot = Rc<RefCell<Option<Closure<dyn FnMut(PointerEvent)>>>>;

fn cell_class(key: &str) -> &'static str {
    match key {
        "sender" => "col-from",
        "subject" => "col-subject",
        "folder" => "col-folder",
        "date" => "col-date",
        _ => "col-size",
    }
}

fn default_track(key: &str, search: bool) -> &'static str {
    match (key, search) {
        ("sender", false) => "minmax(110px, 1.05fr)",
        ("sender", true) => "minmax(105px, 0.9fr)",
        ("subject", false) => "minmax(140px, 1.85fr)",
        ("subject", true) => "minmax(135px, 1.55fr)",
        ("folder", _) => "minmax(135px, 1.05fr)",
        ("date", _) => "128px",
        _ => "60px",
    }
}

/// The effective column order: the saved order, completed with any missing
/// keys, or the default order.
pub fn effective_order(saved: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in saved {
        if COL_KEYS.contains(&c.as_str()) && !out.contains(c) {
            out.push(c.clone());
        }
    }
    for k in COL_KEYS {
        if !out.iter().any(|c| c == k) {
            out.push(k.to_string());
        }
    }
    out
}

/// Build the CSS for the given order and widths.
pub fn layout_css(order: &[String], widths: &BTreeMap<String, u32>) -> String {
    let tracks = |search: bool| -> String {
        order
            .iter()
            .filter(|k| search || k.as_str() != "folder")
            .map(|k| match widths.get(k) {
                Some(w) => format!("{w}px"),
                None => default_track(k, search).to_string(),
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    let mut css = format!(
        ".msg-col-header, .message-list:not(.compact-mode) .msg-row {{ grid-template-columns: 26px 20px {}; }}\n\
         .msg-col-header.search-mode, .message-list.search-mode:not(.compact-mode) .msg-row {{ grid-template-columns: 26px 20px {}; }}\n",
        tracks(false),
        tracks(true)
    );
    for (i, k) in order.iter().enumerate() {
        css.push_str(&format!(
            ".msg-col-header > .msg-col-btn[data-col-sort=\"{k}\"], .message-list:not(.compact-mode) .msg-row > .{} {{ order: {}; }}\n",
            cell_class(k),
            i + 1
        ));
    }
    css
}

/// Write the current layout into `<style id="oo-col-layout">`.
pub fn apply_column_layout(ctx: &ShellCtx) {
    let css = {
        let g = ctx.borrow();
        layout_css(&effective_order(&g.list_columns), &g.list_column_widths)
    };
    let Some(d) = doc() else {
        return;
    };
    let style = match d.get_element_by_id("oo-col-layout") {
        Some(s) => s,
        None => {
            let Ok(s) = d.create_element("style") else {
                return;
            };
            s.set_id("oo-col-layout");
            if let Some(head) = d.head() {
                let _ = head.append_child(&s);
            }
            s
        }
    };
    style.set_text_content(Some(&css));
}

fn save_columns(ctx: &ShellCtx) {
    let (order, widths) = {
        let g = ctx.borrow();
        (g.list_columns.clone(), g.list_column_widths.clone())
    };
    persist_ui_state(json!({ "list_columns": order, "list_column_widths": widths }));
}

fn header_buttons() -> Vec<HtmlElement> {
    let mut out = Vec::new();
    if let Some(list) = doc().and_then(|d| d.query_selector_all("#msg-col-header .msg-col-btn[data-col-sort]").ok()) {
        for i in 0..list.length() {
            if let Some(el) = list.item(i).and_then(|n| n.dyn_into::<HtmlElement>().ok()) {
                out.push(el);
            }
        }
    }
    out
}

fn clear_drop_marks() {
    for b in header_buttons() {
        let _ = b.class_list().remove_3("drop-before", "drop-after", "col-dragging");
    }
}

/// Where a header drag would drop: (target key, insert after it).
fn drop_target(x: f64, dragged: &str) -> Option<(String, bool)> {
    for b in header_buttons() {
        if b.offset_width() == 0 {
            continue; // hidden (In Folder outside search)
        }
        let r = b.get_bounding_client_rect();
        if x >= r.left() && x <= r.right() {
            let key = b.get_attribute("data-col-sort")?;
            if key == dragged {
                return None;
            }
            return Some((key, x > r.left() + r.width() / 2.0));
        }
    }
    None
}

/// Move `key` before or after `target` in `order`.
pub fn reorder(order: &[String], key: &str, target: &str, after: bool) -> Vec<String> {
    let mut out: Vec<String> = order.iter().filter(|k| k.as_str() != key).cloned().collect();
    let Some(mut idx) = out.iter().position(|k| k == target) else {
        return order.to_vec();
    };
    if after {
        idx += 1;
    }
    out.insert(idx, key.to_string());
    out
}

fn suppress_header_click(ctx: &ShellCtx) {
    ctx.borrow_mut().suppress_col_click_until = js_sys::Date::now() + 300.0;
}

/// Wire resize handles, drag-to-reorder and the reset menu on the header.
pub fn init_column_header(ctx: &ShellCtx) {
    apply_column_layout(ctx);
    let Some(d) = doc() else {
        return;
    };
    for btn in header_buttons() {
        let Some(key) = btn.get_attribute("data-col-sort") else {
            continue;
        };
        let _ = btn.set_attribute("title", "Click to sort · drag to move · drag the right edge to resize");

        // ---- Resize handle on the right edge ----
        if let Ok(handle) = d.create_element("span") {
            handle.set_class_name("col-resizer");
            let _ = handle.set_attribute("data-col-resize", &key);
            let _ = handle.set_attribute("title", "Drag to resize");
            let _ = btn.append_child(&handle);
            let c = Rc::clone(ctx);
            let k = key.clone();
            let btn_c = btn.clone();
            let on_down = Closure::<dyn FnMut(PointerEvent)>::new(move |e: PointerEvent| {
                if e.button() != 0 {
                    return;
                }
                e.prevent_default();
                e.stop_propagation();
                start_resize(&c, &k, &btn_c, e.client_x() as f64);
            });
            let _ = handle.add_event_listener_with_callback("pointerdown", on_down.as_ref().unchecked_ref());
            on_down.forget();
            // Double-click the divider: back to the default width.
            let c = Rc::clone(ctx);
            let k = key.clone();
            let on_dbl = Closure::<dyn FnMut(MouseEvent)>::new(move |e: MouseEvent| {
                e.stop_propagation();
                c.borrow_mut().list_column_widths.remove(&k);
                apply_column_layout(&c);
                save_columns(&c);
                suppress_header_click(&c);
            });
            let _ = handle.add_event_listener_with_callback("dblclick", on_dbl.as_ref().unchecked_ref());
            on_dbl.forget();
        }

        // ---- Drag the header to reorder ----
        let c = Rc::clone(ctx);
        let k = key.clone();
        let btn_c = btn.clone();
        let on_down = Closure::<dyn FnMut(PointerEvent)>::new(move |e: PointerEvent| {
            if e.button() != 0 {
                return;
            }
            start_reorder(&c, &k, &btn_c, e.client_x() as f64);
        });
        let _ = btn.add_event_listener_with_callback("pointerdown", on_down.as_ref().unchecked_ref());
        on_down.forget();
    }

    // ---- Right-click the header: reset ----
    if let Some(hdr) = d.get_element_by_id("msg-col-header") {
        let c = Rc::clone(ctx);
        let on_ctx = Closure::<dyn FnMut(MouseEvent)>::new(move |e: MouseEvent| {
            e.prevent_default();
            let customised = {
                let g = c.borrow();
                !g.list_columns.is_empty() || !g.list_column_widths.is_empty()
            };
            let c1 = Rc::clone(&c);
            let c2 = Rc::clone(&c);
            let c3 = Rc::clone(&c);
            let mut widths = MenuItem::action("Reset Column Widths", move || {
                c1.borrow_mut().list_column_widths.clear();
                apply_column_layout(&c1);
                save_columns(&c1);
            });
            let mut order = MenuItem::action("Reset Column Order", move || {
                c2.borrow_mut().list_columns.clear();
                apply_column_layout(&c2);
                save_columns(&c2);
            });
            let mut all = MenuItem::action("Reset Columns", move || {
                {
                    let mut g = c3.borrow_mut();
                    g.list_columns.clear();
                    g.list_column_widths.clear();
                }
                apply_column_layout(&c3);
                save_columns(&c3);
            });
            if !customised {
                widths.disabled = true;
                order.disabled = true;
                all.disabled = true;
            }
            open_context_menu_at(e.client_x() as f64, e.client_y() as f64, vec![all, MenuItem::sep(), widths, order]);
        });
        let _ = hdr.add_event_listener_with_callback("contextmenu", on_ctx.as_ref().unchecked_ref());
        on_ctx.forget();
    }
}

/// Add window pointermove/pointerup listeners that remove themselves on release.
fn track_pointer(
    on_move: impl FnMut(PointerEvent) + 'static,
    on_end: impl FnOnce(PointerEvent) + 'static,
) {
    let Some(win) = web_sys::window() else {
        return;
    };
    let mv_slot: PtrSlot = Rc::new(RefCell::new(None));
    let up_slot: PtrSlot = Rc::new(RefCell::new(None));
    let on_move = Closure::<dyn FnMut(PointerEvent)>::new(on_move);
    let win_up = win.clone();
    let mv_ref = Rc::clone(&mv_slot);
    let up_ref = Rc::clone(&up_slot);
    let mut end = Some(on_end);
    let on_up = Closure::<dyn FnMut(PointerEvent)>::new(move |e: PointerEvent| {
        if let Some(ref m) = *mv_ref.borrow() {
            let _ = win_up.remove_event_listener_with_callback("pointermove", m.as_ref().unchecked_ref());
        }
        if let Some(ref u) = *up_ref.borrow() {
            let _ = win_up.remove_event_listener_with_callback("pointerup", u.as_ref().unchecked_ref());
            let _ = win_up.remove_event_listener_with_callback("pointercancel", u.as_ref().unchecked_ref());
        }
        if let Some(f) = end.take() {
            f(e);
        }
        // Drop the closures after this call returns.
        let mv_ref = Rc::clone(&mv_ref);
        let up_ref = Rc::clone(&up_ref);
        wasm_bindgen_futures::spawn_local(async move {
            *mv_ref.borrow_mut() = None;
            *up_ref.borrow_mut() = None;
        });
    });
    let _ = win.add_event_listener_with_callback("pointermove", on_move.as_ref().unchecked_ref());
    let _ = win.add_event_listener_with_callback("pointerup", on_up.as_ref().unchecked_ref());
    let _ = win.add_event_listener_with_callback("pointercancel", on_up.as_ref().unchecked_ref());
    *mv_slot.borrow_mut() = Some(on_move);
    *up_slot.borrow_mut() = Some(on_up);
}

fn start_resize(ctx: &ShellCtx, key: &str, btn: &HtmlElement, start_x: f64) {
    let start_w = btn.get_bounding_client_rect().width();
    if let Some(body) = doc().and_then(|d| d.body()) {
        let _ = body.class_list().add_1("resizing-panes");
    }
    let c = Rc::clone(ctx);
    let k = key.to_string();
    let c_end = Rc::clone(ctx);
    track_pointer(
        move |ev: PointerEvent| {
            let w = (start_w + ev.client_x() as f64 - start_x).clamp(MIN_W, MAX_W).round() as u32;
            c.borrow_mut().list_column_widths.insert(k.clone(), w);
            apply_column_layout(&c);
        },
        move |_| {
            if let Some(body) = doc().and_then(|d| d.body()) {
                let _ = body.class_list().remove_1("resizing-panes");
            }
            save_columns(&c_end);
            suppress_header_click(&c_end);
        },
    );
}

fn start_reorder(ctx: &ShellCtx, key: &str, btn: &HtmlElement, start_x: f64) {
    let dragging = Rc::new(RefCell::new(false));
    let target: Rc<RefCell<Option<(String, bool)>>> = Rc::new(RefCell::new(None));
    let k = key.to_string();
    let btn_c = btn.clone();
    let drag_m = Rc::clone(&dragging);
    let target_m = Rc::clone(&target);
    let c = Rc::clone(ctx);
    let k_end = key.to_string();
    track_pointer(
        move |ev: PointerEvent| {
            let x = ev.client_x() as f64;
            if !*drag_m.borrow() {
                if (x - start_x).abs() < DRAG_START_PX {
                    return;
                }
                *drag_m.borrow_mut() = true;
                let _ = btn_c.class_list().add_1("col-dragging");
            }
            clear_drop_marks();
            let _ = btn_c.class_list().add_1("col-dragging");
            let t = drop_target(x, &k);
            if let Some((ref tk, after)) = t {
                if let Some(el) = doc()
                    .and_then(|d| d.query_selector(&format!("#msg-col-header .msg-col-btn[data-col-sort=\"{tk}\"]")).ok().flatten())
                {
                    let _ = el.class_list().add_1(if after { "drop-after" } else { "drop-before" });
                }
            }
            *target_m.borrow_mut() = t;
        },
        move |_| {
            clear_drop_marks();
            if !*dragging.borrow() {
                return; // a plain click: let it sort
            }
            suppress_header_click(&c);
            let Some((tk, after)) = target.borrow_mut().take() else {
                return;
            };
            let next = {
                let g = c.borrow();
                reorder(&effective_order(&g.list_columns), &k_end, &tk, after)
            };
            c.borrow_mut().list_columns = next;
            apply_column_layout(&c);
            save_columns(&c);
        },
    );
}

/// True while a header click should be ignored (it ended a resize or a drag).
pub fn header_click_suppressed(ctx: &ShellCtx) -> bool {
    js_sys::Date::now() < ctx.borrow().suppress_col_click_until
}
