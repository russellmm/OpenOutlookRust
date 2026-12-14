//! Pure Rust-WASM Core 3-Pane Classic Outlook Mail Shell (`apps/desktop/ui-wasm/src/mail_shell/`).
//!
//! Replaces `apps/desktop/frontend/main.js` (4,076 lines) and `email-links.js` (46 lines):
//! - `state.rs`: Shared `AppShellState` (`ShellCtx`), DTOs, theme/zoom/resizable splitters,
//!   floating popup/context menus, classic ribbon/Backstage/module switching.
//! - `drag.rs`: Shift-drag range selection, left/right pointer drag-and-drop for messages,
//!   and drag-to-reorder for folders and mounted stores.
//! - `tree.rs`: Multi-account + pinned PST folder tree, collapse persistence, auto-spam check,
//!   and folder CRUD operations.
//! - `columns.rs`: Message-list column resize, drag-to-reorder and reset (saved in UI state).
//! - `list.rs`: Grouped message list (Single-Line Grid & Compact 2-Line), column sort,
//!   All/Unread/Flagged filter tabs, Ctrl/Shift multi-select, spam infobar, Load More, Search.
//! - `reader.rs`: Sandboxed Reading Pane (`sandbox="allow-same-origin"`), attachment save/open,
//!   EML export, popout reader launch, Message/Folder Properties, PST Integrity & About modals.
//! - `actions.rs`: Move/Copy, Delete, Archive, Read/Unread, Flag, Junk/Not-Junk, Scan, Compose
//!   launcher, PST mounting, OAuth sign-in, Account Sync, Backstage Accounts view, Secret Probe.
//! - `events.rs`: All DOM event wiring, classic keyboard shortcuts, Tauri backend listeners,
//!   and application boot sequence.

pub mod actions;
pub mod columns;
pub mod drag;
pub mod events;
pub mod junk_keyword;
pub mod list;
pub mod reader;
pub mod state;
pub mod tree;

use std::cell::RefCell;
use std::rc::Rc;

use js_sys::{Array, Object, Reflect};
use serde_json::Value;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{future_to_promise, spawn_local};
use web_sys::Element;

use crate::main_dialogs::set_text;
use crate::mail_shell::actions::{
    execute_message_transfer_async, open_compose, open_read_only_pst_async,
    refresh_accounts_view_async, start_oauth_sign_in, start_oauth_sign_in_with_hint,
    trigger_account_sync_async, OpenComposeOpts,
};
use crate::mail_shell::reader::{
    clear_reading_pane, export_message_as_eml, open_about_modal, open_attachment_file,
    open_message_async, open_message_popout, run_verify_pst, save_attachment_as,
};
use crate::mail_shell::state::{
    apply_runtime_options, apply_theme, close_backstage, log, open_backstage,
    open_popup_menu_from_js, save_collapsed_stores, set_status, switch_backstage_section,
    switch_main_view, update_reminders_badge, AccountInfo, AppShellState, AttachmentInfo, ShellCtx,
};
use crate::mail_shell::tree::{
    maybe_run_auto_spam_check_async, refresh_mounted_stores_async,
    refresh_stores_and_messages_async,
};
use crate::tauri;

fn set_fn0(obj: &Object, name: &str, f: impl FnMut() -> JsValue + 'static) {
    let cl = Closure::<dyn FnMut() -> JsValue>::new(f);
    let _ = Reflect::set(obj, &JsValue::from_str(name), cl.as_ref().unchecked_ref());
    cl.forget();
}

fn set_fn1(obj: &Object, name: &str, f: impl FnMut(JsValue) -> JsValue + 'static) {
    let cl = Closure::<dyn FnMut(JsValue) -> JsValue>::new(f);
    let _ = Reflect::set(obj, &JsValue::from_str(name), cl.as_ref().unchecked_ref());
    cl.forget();
}

fn set_fn2(obj: &Object, name: &str, f: impl FnMut(JsValue, JsValue) -> JsValue + 'static) {
    let cl = Closure::<dyn FnMut(JsValue, JsValue) -> JsValue>::new(f);
    let _ = Reflect::set(obj, &JsValue::from_str(name), cl.as_ref().unchecked_ref());
    cl.forget();
}

fn set_fn3(
    obj: &Object,
    name: &str,
    f: impl FnMut(JsValue, JsValue, JsValue) -> JsValue + 'static,
) {
    let cl = Closure::<dyn FnMut(JsValue, JsValue, JsValue) -> JsValue>::new(f);
    let _ = Reflect::set(obj, &JsValue::from_str(name), cl.as_ref().unchecked_ref());
    cl.forget();
}

fn set_fn4(
    obj: &Object,
    name: &str,
    f: impl FnMut(JsValue, JsValue, JsValue, JsValue) -> JsValue + 'static,
) {
    let cl = Closure::<dyn FnMut(JsValue, JsValue, JsValue, JsValue) -> JsValue>::new(f);
    let _ = Reflect::set(obj, &JsValue::from_str(name), cl.as_ref().unchecked_ref());
    cl.forget();
}

fn set_fn6(
    obj: &Object,
    name: &str,
    f: impl FnMut(JsValue, JsValue, JsValue, JsValue, JsValue, JsValue) -> JsValue + 'static,
) {
    let cl = Closure::<
        dyn FnMut(JsValue, JsValue, JsValue, JsValue, JsValue, JsValue) -> JsValue,
    >::new(f);
    let _ = Reflect::set(obj, &JsValue::from_str(name), cl.as_ref().unchecked_ref());
    cl.forget();
}

fn register_window_oo(ctx: &ShellCtx) {
    let oo = Object::new();

    // Forward raw Tauri invoke/listen if any external caller still checks `window.OO.invoke` / `.listen`.
    if let Some(win) = web_sys::window() {
        if let Ok(t) = Reflect::get(&win, &JsValue::from_str("__TAURI__")) {
            if let Ok(core) = Reflect::get(&t, &JsValue::from_str("core")) {
                if let Ok(inv) = Reflect::get(&core, &JsValue::from_str("invoke")) {
                    let _ = Reflect::set(&oo, &JsValue::from_str("invoke"), &inv);
                }
            }
            if let Ok(ev) = Reflect::get(&t, &JsValue::from_str("event")) {
                if let Ok(lst) = Reflect::get(&ev, &JsValue::from_str("listen")) {
                    let _ = Reflect::set(&oo, &JsValue::from_str("listen"), &lst);
                }
            }
        }
    }

    set_fn2(&oo, "log", |msg, level| {
        let m = msg.as_string().unwrap_or_default();
        let lvl = level.as_string().unwrap_or_else(|| "info".to_string());
        log(&m, &lvl);
        JsValue::UNDEFINED
    });

    set_fn1(&oo, "setStatus", |msg| {
        set_status(&msg.as_string().unwrap_or_default());
        JsValue::UNDEFINED
    });

    {
        let c = Rc::clone(ctx);
        set_fn0(&oo, "getConnectedAccounts", move || {
            tauri::to_json_js(&c.borrow().connected_accounts)
        });
    }
    {
        let c = Rc::clone(ctx);
        set_fn1(&oo, "setConnectedAccounts", move |val| {
            let accts: Vec<AccountInfo> = serde_wasm_bindgen::from_value(val).unwrap_or_default();
            c.borrow_mut().connected_accounts = accts;
            JsValue::UNDEFINED
        });
    }
    {
        let c = Rc::clone(ctx);
        set_fn0(&oo, "getAppSettings", move || {
            match c.borrow().cached_app_settings {
                Some(ref s) => tauri::to_json_js(s),
                None => JsValue::NULL,
            }
        });
    }
    {
        let c = Rc::clone(ctx);
        set_fn1(&oo, "setCachedAppSettings", move |val| {
            let parsed: Option<Value> = if val.is_null() || val.is_undefined() {
                None
            } else {
                serde_wasm_bindgen::from_value(val).ok()
            };
            c.borrow_mut().cached_app_settings = parsed;
            JsValue::UNDEFINED
        });
    }
    {
        let c = Rc::clone(ctx);
        set_fn0(&oo, "getDialogSnapshot", move || {
            tauri::to_json_js(&c.borrow().build_dialog_snapshot())
        });
    }
    {
        let c = Rc::clone(ctx);
        set_fn2(&oo, "openComposeTo", move |email, acct_id| {
            let store_id = acct_id
                .as_string()
                .filter(|s| !s.is_empty())
                .map(|id| format!("acct:{id}"));
            let to = email.as_string().unwrap_or_default();
            open_compose(
                &c,
                OpenComposeOpts {
                    store_id,
                    to_email: if to.is_empty() { None } else { Some(to) },
                    ..Default::default()
                },
            );
            JsValue::UNDEFINED
        });
    }
    {
        let c = Rc::clone(ctx);
        set_fn1(&oo, "switchMainView", move |view| {
            if let Some(v) = view.as_string() {
                switch_main_view(&c, &v);
            }
            JsValue::UNDEFINED
        });
    }
    set_fn1(&oo, "resetModalPosition", |backdrop| {
        if let Ok(el) = backdrop.dyn_into::<web_sys::Element>() {
            crate::main_dialogs::reset_modal_position_el(&el);
        }
        JsValue::UNDEFINED
    });
    set_fn1(&oo, "updateRemindersBadge", |list| {
        let count = if Array::is_array(&list) {
            Array::from(&list).length() as usize
        } else {
            list.as_f64().map(|n| n.max(0.0) as usize).unwrap_or(0)
        };
        update_reminders_badge(count);
        JsValue::UNDEFINED
    });
    set_fn1(&oo, "setItemsStatus", |txt| {
        set_text("status-items", &txt.as_string().unwrap_or_default());
        JsValue::UNDEFINED
    });
    set_fn0(&oo, "openRemindersWindow", || {
        future_to_promise(async {
            let _ = tauri::invoke_unit_no_args("open_reminders_window").await;
            Ok(JsValue::UNDEFINED)
        })
        .into()
    });
    set_fn2(&oo, "openPopupMenu", |anchor, items| {
        if let Ok(el) = anchor.dyn_into::<Element>() {
            open_popup_menu_from_js(&el, &items);
        }
        JsValue::UNDEFINED
    });

    // Async bridge methods returning Promises (awaited by `main_dialogs` via `tauri::oo_call_async`)
    {
        let c = Rc::clone(ctx);
        set_fn6(
            &oo,
            "executeMessageTransfer",
            move |src_sid, dest_sid, nids_val, dest_fnid, dest_name, is_copy| {
                let cc = Rc::clone(&c);
                let src = src_sid.as_string().unwrap_or_default();
                let dst = dest_sid.as_string().unwrap_or_default();
                let nids: Vec<u32> = serde_wasm_bindgen::from_value(nids_val).unwrap_or_default();
                let fnid = dest_fnid.as_f64().unwrap_or(0.0) as u32;
                let fname = dest_name.as_string().unwrap_or_default();
                let copy = is_copy.as_bool().unwrap_or(false);
                future_to_promise(async move {
                    execute_message_transfer_async(&cc, src, dst, nids, fnid, fname, copy).await;
                    Ok(JsValue::UNDEFINED)
                })
                .into()
            },
        );
    }
    {
        let c = Rc::clone(ctx);
        set_fn1(&oo, "refreshMountedStores", move |preserve_active| {
            let cc = Rc::clone(&c);
            let keep = preserve_active.as_bool().unwrap_or(true);
            future_to_promise(async move {
                refresh_mounted_stores_async(&cc, keep).await;
                Ok(JsValue::UNDEFINED)
            })
            .into()
        });
    }
    {
        let c = Rc::clone(ctx);
        set_fn0(&oo, "refreshStoresAndMessages", move || {
            let cc = Rc::clone(&c);
            future_to_promise(async move {
                refresh_stores_and_messages_async(&cc).await;
                Ok(JsValue::UNDEFINED)
            })
            .into()
        });
    }
    {
        let c = Rc::clone(ctx);
        set_fn0(&oo, "refreshAccountsView", move || {
            let cc = Rc::clone(&c);
            future_to_promise(async move {
                refresh_accounts_view_async(&cc).await;
                Ok(JsValue::UNDEFINED)
            })
            .into()
        });
    }
    {
        let c = Rc::clone(ctx);
        set_fn4(
            &oo,
            "maybeRunAutoSpamCheck",
            move |store_id, folder_nid, folder_name, force| {
                let cc = Rc::clone(&c);
                let sid = store_id.as_string();
                let fnid = folder_nid.as_f64().map(|n| n as u32);
                let fname = folder_name.as_string().unwrap_or_default();
                let f = force.as_bool().unwrap_or(false);
                future_to_promise(async move {
                    if let (Some(s), Some(n)) = (sid, fnid) {
                        maybe_run_auto_spam_check_async(&cc, s, n, fname, f).await;
                    }
                    Ok(JsValue::UNDEFINED)
                })
                .into()
            },
        );
    }
    set_fn0(&oo, "closeBackstage", || {
        close_backstage();
        JsValue::UNDEFINED
    });
    {
        let c = Rc::clone(ctx);
        set_fn1(&oo, "openBackstage", move |section| {
            let sec = section.as_string().unwrap_or_else(|| "accounts".to_string());
            open_backstage(&c, &sec);
            JsValue::UNDEFINED
        });
    }
    set_fn1(&oo, "switchBackstageSection", |section| {
        if let Some(sec) = section.as_string() {
            switch_backstage_section(&sec);
        }
        JsValue::UNDEFINED
    });
    {
        let c = Rc::clone(ctx);
        set_fn1(&oo, "triggerAccountSync", move |acct_id| {
            let cc = Rc::clone(&c);
            let aid = acct_id.as_string().filter(|s| !s.is_empty());
            future_to_promise(async move {
                trigger_account_sync_async(&cc, aid).await;
                Ok(JsValue::UNDEFINED)
            })
            .into()
        });
    }
    {
        let c = Rc::clone(ctx);
        set_fn2(&oo, "startOAuthSignIn", move |provider, email_hint| {
            let prov = provider.as_string().unwrap_or_default();
            let hint = email_hint.as_string().filter(|s| !s.trim().is_empty());
            if hint.is_some() {
                start_oauth_sign_in_with_hint(&c, prov, hint);
            } else {
                start_oauth_sign_in(&c, prov);
            }
            JsValue::UNDEFINED
        });
    }
    {
        let c = Rc::clone(ctx);
        set_fn0(&oo, "openReadOnlyPst", move || {
            let cc = Rc::clone(&c);
            future_to_promise(async move {
                open_read_only_pst_async(&cc).await;
                Ok(JsValue::UNDEFINED)
            })
            .into()
        });
    }
    {
        let c = Rc::clone(ctx);
        set_fn1(&oo, "uncollapseStore", move |store_id| {
            if let Some(sid) = store_id.as_string() {
                c.borrow_mut().collapsed_stores.remove(&sid);
                save_collapsed_stores(&c);
            }
            JsValue::UNDEFINED
        });
    }
    {
        let c = Rc::clone(ctx);
        set_fn1(&oo, "clearActiveStoreIfMatches", move |store_id| {
            if let Some(sid) = store_id.as_string() {
                let matched = {
                    let mut g = c.borrow_mut();
                    if g.active_store_id.as_deref() == Some(sid.as_str()) {
                        g.active_store_id = None;
                        g.active_folder_nid = None;
                        g.active_messages.clear();
                        true
                    } else {
                        false
                    }
                };
                if matched {
                    clear_reading_pane(&c);
                }
            }
            JsValue::UNDEFINED
        });
    }
    {
        let c = Rc::clone(ctx);
        set_fn1(&oo, "runVerifyPst", move |store_id| {
            let sid = store_id.as_string().filter(|s| !s.is_empty());
            run_verify_pst(&c, sid);
            JsValue::UNDEFINED
        });
    }
    set_fn3(&oo, "saveAttachmentAs", |store_id, msg_nid, att_val| {
        let sid = store_id.as_string().unwrap_or_default();
        let nid = msg_nid.as_f64().unwrap_or(0.0) as u32;
        if let Ok(att) = serde_wasm_bindgen::from_value::<AttachmentInfo>(att_val) {
            save_attachment_as(sid, nid, att);
        }
        JsValue::UNDEFINED
    });
    set_fn3(&oo, "openAttachmentFile", |store_id, msg_nid, att_val| {
        let sid = store_id.as_string().unwrap_or_default();
        let nid = msg_nid.as_f64().unwrap_or(0.0) as u32;
        if let Ok(att) = serde_wasm_bindgen::from_value::<AttachmentInfo>(att_val) {
            open_attachment_file(sid, nid, att);
        }
        JsValue::UNDEFINED
    });
    {
        let c = Rc::clone(ctx);
        set_fn3(&oo, "exportMessageAsEml", move |store_id, msg_nid, subject| {
            let sid = store_id.as_string();
            let nid = msg_nid.as_f64().map(|n| n as u32);
            let subj = subject.as_string();
            export_message_as_eml(&c, sid, nid, subj);
            JsValue::UNDEFINED
        });
    }
    {
        let c = Rc::clone(ctx);
        set_fn2(&oo, "openMessagePopout", move |store_id, msg_nid| {
            let sid = store_id.as_string();
            let nid = msg_nid.as_f64().map(|n| n as u32);
            open_message_popout(&c, sid, nid);
            JsValue::UNDEFINED
        });
    }
    {
        let c = Rc::clone(ctx);
        set_fn2(&oo, "applyTheme", move |theme, persist| {
            let t = theme.as_string().unwrap_or_else(|| "light".to_string());
            let p = persist.as_bool().unwrap_or(true);
            apply_theme(&c, &t, p);
            JsValue::UNDEFINED
        });
    }
    {
        let c = Rc::clone(ctx);
        set_fn0(&oo, "openAboutModal", move || {
            open_about_modal(&c);
            JsValue::UNDEFINED
        });
    }
    {
        let c = Rc::clone(ctx);
        set_fn1(&oo, "applyRuntimeOptions", move |settings| {
            if let Ok(val) = serde_wasm_bindgen::from_value::<Value>(settings) {
                apply_runtime_options(&c, val);
            }
            JsValue::UNDEFINED
        });
    }
    {
        let c = Rc::clone(ctx);
        set_fn3(&oo, "openMessage", move |store_id, msg_nid, load_ext| {
            let cc = Rc::clone(&c);
            let sid = store_id.as_string().unwrap_or_default();
            let nid = msg_nid.as_f64().unwrap_or(0.0) as u32;
            let ext = load_ext.as_bool().unwrap_or(false);
            future_to_promise(async move {
                let sid_opt = if sid.is_empty() { None } else { Some(sid) };
                open_message_async(&cc, sid_opt, nid, ext).await;
                Ok(JsValue::UNDEFINED)
            })
            .into()
        });
    }

    tauri::register_window_object("OO", &oo);
}

/// Mount the entire 3-pane Mail Shell, register `window.OO`, wire all DOM & Tauri events,
/// and kick off the startup boot sequence.
pub fn mount_mail_shell() {
    let ctx: ShellCtx = Rc::new(RefCell::new(AppShellState::default()));
    register_window_oo(&ctx);
    events::wire_all_events(&ctx);

    // Wait one microtask tick so `mount_calendar()`, `mount_people()`, and `mount_main_dialogs()`
    // finish registering `window.OOCalendar`, `window.OOPeople`, and `window.OOMainDialogs`
    // before `boot_app()` invokes `refresh_accounts_view_async()` (which calls Backstage headers).
    let c = Rc::clone(&ctx);
    spawn_local(async move {
        events::boot_app(&c);
    });
}
