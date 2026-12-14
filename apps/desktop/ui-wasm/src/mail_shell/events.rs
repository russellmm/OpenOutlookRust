//! All DOM event wiring, classic Outlook keyboard shortcuts, Tauri backend event listeners,
//! and application startup (`boot_app`) for the 3-pane Mail Shell.

use std::rc::Rc;

use wasm_bindgen_futures::spawn_local;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;
use web_sys::{
    Element, Event, HtmlButtonElement, HtmlIFrameElement, HtmlInputElement, KeyboardEvent,
    MouseEvent,
};

use crate::main_dialogs::{doc, get_el, input_val, set_input_val, set_text};
use crate::mail_shell::actions::{
    archive_selected_messages, delete_messages_for_async, delete_selected_messages,
    delete_selected_messages_permanently,
    execute_message_transfer, mark_current_sender, open_compose, open_read_only_pst,
    open_sample_pst, open_sample_pst_async, perform_junk_action,
    perform_not_junk_action, refresh_accounts_view_async,
    run_junk_scan, run_secret_probe, set_flag_selected, set_read_state_for, start_oauth_sign_in,
    toggle_unread_selected, trigger_account_sync, trigger_account_sync_async, OpenComposeOpts,
};
use crate::mail_shell::list::{
    get_visible_ordered_row_nids, render_message_list, run_search, select_range_between, set_sort,
    sync_filter_tabs_ui, sync_selection_visuals, sync_sort_ui, update_spam_info_bar, SORT_ENTRIES,
};
use crate::mail_shell::reader::{
    close_about_modal, close_props_modal, export_message_as_eml, open_about_modal, open_message,
    open_message_popout, run_verify_pst, save_attachment_as, show_message_properties,
    update_reading_body_mode,
};
use crate::mail_shell::state::{
    append_app_log_entry, apply_folder_pane_mode, apply_reader_zoom, apply_theme, close_backstage,
    close_popup_menu, find_folder_in_store, flatten_folders, init_resizable_panes, log,
    open_backstage, open_popup_menu, persist_ui_state, refresh_app_log, refresh_app_log_async,
    set_status, set_sync_status, switch_backstage_section, switch_main_view, switch_ribbon_tab,
    update_reminders_badge, update_store_metadata, EnvInfo, MenuItem, MountedStore, ShellCtx,
    UiStateDto,
};
use crate::mail_shell::tree::{
    mark_folder_all_read, maybe_run_auto_spam_check, prompt_create_folder, prompt_rename_folder,
    refresh_stores_and_messages, refresh_stores_and_messages_async, render_folder_tree,
    select_folder, select_folder_async,
};
use crate::tauri::{self, OpenDialogOptions, SaveDialogFilter};

// ==================== HELPERS ====================

fn on_click(id: &str, mut f: impl FnMut() + 'static) {
    let Some(el) = get_el::<Element>(id) else {
        return;
    };
    let cl = Closure::<dyn FnMut(MouseEvent)>::new(move |_: MouseEvent| {
        f();
    });
    let _ = el.add_event_listener_with_callback("click", cl.as_ref().unchecked_ref());
    cl.forget();
}

fn on_click_ev(id: &str, mut f: impl FnMut(MouseEvent) + 'static) {
    let Some(el) = get_el::<Element>(id) else {
        return;
    };
    let cl = Closure::<dyn FnMut(MouseEvent)>::new(move |e: MouseEvent| {
        f(e);
    });
    let _ = el.add_event_listener_with_callback("click", cl.as_ref().unchecked_ref());
    cl.forget();
}

fn is_modal_open(id: &str) -> bool {
    get_el::<Element>(id)
        .map(|m| !m.class_list().contains("hidden"))
        .unwrap_or(false)
}

fn toggle_folder_pane_condensed(ctx: &ShellCtx) {
    let next = if ctx.borrow().folder_pane_mode == "condensed" {
        "normal"
    } else {
        "condensed"
    };
    apply_folder_pane_mode(ctx, next, true);
}

fn open_move_copy_modal(src_store_id: &str, nids: &[u32], is_copy: bool) {
    crate::main_dialogs::open_move_copy_modal(crate::main_dialogs::movecopy::OpenMoveCopyArgs {
        src_store_id: src_store_id.to_string(),
        nids: nids.to_vec(),
        is_copy,
    });
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LoadMoreArgs {
    store_id: String,
    folder_nid: u32,
}

#[derive(Deserialize)]
struct ActionRes {
    #[serde(default)]
    ok: bool,
    #[serde(default)]
    message: String,
}

#[derive(Serialize)]
struct EmailArg {
    email: String,
}

#[derive(Serialize)]
struct DomainArg {
    domain: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SaveOAuthArgs {
    microsoft_client_id: String,
    microsoft_tenant: String,
    google_client_id: String,
    google_client_secret: String,
}

#[derive(Serialize)]
struct PathArg {
    path: String,
}

#[derive(Deserialize)]
struct DragDropPayload {
    #[serde(default)]
    paths: Vec<String>,
}

#[derive(Deserialize)]
struct SecondInstancePayload {
    #[serde(default)]
    count: u32,
}

// ==================== WIRE ALL DOM EVENTS ====================

pub fn wire_all_events(ctx: &ShellCtx) {
    // Wire sandboxed reading-pane iframe links (`http(s):` -> OS browser, `mailto:` -> Compose).
    if let Some(frame) = get_el::<HtmlIFrameElement>("reader-frame") {
        let c = Rc::clone(ctx);
        tauri::wire_email_frame_links_dyn(&frame, move || {
            let g = c.borrow();
            g.active_msg_store_id
                .clone()
                .or_else(|| g.active_store_id.clone())
        });
    }

    // Dismiss floating popup menu when clicking anywhere outside it.
    if let Some(d) = doc() {
        let on_doc_click = Closure::<dyn FnMut(MouseEvent)>::new(move |e: MouseEvent| {
            if let Some(menu) = get_el::<Element>("popup-menu") {
                if !menu.class_list().contains("hidden") {
                    let inside = e
                        .target()
                        .and_then(|t| t.dyn_into::<web_sys::Node>().ok())
                        .map(|n| menu.contains(Some(&n)))
                        .unwrap_or(false);
                    if !inside {
                        close_popup_menu();
                    }
                }
            }
        });
        let _ = d.add_event_listener_with_callback("click", on_doc_click.as_ref().unchecked_ref());
        on_doc_click.forget();
    }

    // Status bar reminders pill
    on_click("status-reminders-btn", || {
        spawn_local(async {
            let _ = tauri::invoke_unit_no_args("open_reminders_window").await;
        });
    });

    // QAT & Top Bar
    {
        let c = Rc::clone(ctx);
        on_click("qat-sync", move || trigger_account_sync(&c, None));
    }
    {
        let c = Rc::clone(ctx);
        on_click("qat-new", move || {
            open_compose(&c, OpenComposeOpts::default());
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("qat-delete", move || delete_selected_messages(&c));
    }
    {
        let c = Rc::clone(ctx);
        on_click("btn-search-go", move || run_search(&c));
    }
    {
        let c = Rc::clone(ctx);
        on_click("btn-search-clear", move || {
            set_input_val("search-input", "");
            run_search(&c);
        });
    }
    if let Some(inp) = get_el::<HtmlInputElement>("search-input") {
        let c = Rc::clone(ctx);
        let cl = Closure::<dyn FnMut(KeyboardEvent)>::new(move |e: KeyboardEvent| {
            let key = e.key();
            if key == "Enter" {
                run_search(&c);
            } else if key == "Escape" {
                set_input_val("search-input", "");
                run_search(&c);
            }
        });
        let _ = inp.add_event_listener_with_callback("keydown", cl.as_ref().unchecked_ref());
        cl.forget();
    }
    {
        let c = Rc::clone(ctx);
        on_click("btn-theme-top", move || {
            let next = if c.borrow().ui_theme == "dark" {
                "light"
            } else {
                "dark"
            };
            apply_theme(&c, next, true);
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("btn-avatar-accounts", move || open_backstage(&c, "accounts"));
    }

    // Module Rail & Ribbon Tabs & Backstage nav
    if let Some(d) = doc() {
        if let Ok(btns) = d.query_selector_all(".rail-btn[data-view]") {
            for i in 0..btns.length() {
                if let Some(btn) = btns.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                    let view = btn.get_attribute("data-view").unwrap_or_default();
                    let c = Rc::clone(ctx);
                    let cl = Closure::<dyn FnMut(MouseEvent)>::new(move |_| {
                        switch_main_view(&c, &view);
                    });
                    let _ = btn.add_event_listener_with_callback("click", cl.as_ref().unchecked_ref());
                    cl.forget();
                }
            }
        }
        if let Ok(tabs) = d.query_selector_all(".ribbon-tab[data-ribbon]") {
            for i in 0..tabs.length() {
                if let Some(tab) = tabs.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                    let rib = tab.get_attribute("data-ribbon").unwrap_or_default();
                    let c = Rc::clone(ctx);
                    let cl = Closure::<dyn FnMut(MouseEvent)>::new(move |_| {
                        switch_ribbon_tab(&c, &rib);
                    });
                    let _ = tab.add_event_listener_with_callback("click", cl.as_ref().unchecked_ref());
                    cl.forget();
                }
            }
        }
        if let Ok(bs_btns) = d.query_selector_all(".backstage-nav-btn[data-bs]") {
            for i in 0..bs_btns.length() {
                if let Some(btn) = bs_btns.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                    let sec = btn.get_attribute("data-bs").unwrap_or_default();
                    let cl = Closure::<dyn FnMut(MouseEvent)>::new(move |_| {
                        switch_backstage_section(&sec);
                    });
                    let _ = btn.add_event_listener_with_callback("click", cl.as_ref().unchecked_ref());
                    cl.forget();
                }
            }
        }
    }
    {
        let c = Rc::clone(ctx);
        on_click("rail-btn-file", move || open_backstage(&c, "accounts"));
    }
    {
        let c = Rc::clone(ctx);
        on_click("tab-file", move || open_backstage(&c, "accounts"));
    }
    on_click("btn-backstage-close", close_backstage);
    on_click("btn-backstage-exit", || {
        spawn_local(async {
            if tauri::invoke_unit_no_args("exit_app").await.is_err() {
                if let Some(w) = web_sys::window() {
                    let _ = w.close();
                }
            }
        });
    });

    // Folder Pane header "+ PST" button
    {
        let c = Rc::clone(ctx);
        on_click("btn-folders-add-pst", move || open_read_only_pst(&c));
    }

    // ==================== RIBBON HOME ====================
    {
        let c = Rc::clone(ctx);
        on_click("rib-new-email", move || {
            open_compose(&c, OpenComposeOpts::default());
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click_ev("rib-new-items", move |e| {
            e.stop_propagation();
            let Some(anchor) = e
                .current_target()
                .and_then(|t| t.dyn_into::<Element>().ok())
            else {
                return;
            };
            let c1 = Rc::clone(&c);
            let c2 = Rc::clone(&c);
            let c3 = Rc::clone(&c);
            let c4 = Rc::clone(&c);
            open_popup_menu(
                &anchor,
                vec![
                    MenuItem::action("New Email Message", move || {
                        open_compose(&c1, OpenComposeOpts::default());
                    })
                    .right("Ctrl+N"),
                    MenuItem::action("New Folder…", move || {
                        let sid = c2.borrow().active_store_id.clone();
                        prompt_create_folder(&c2, sid, None);
                    }),
                    MenuItem::sep(),
                    MenuItem::action("Add PST / OST File to Tree (Read-Only)…", move || {
                        open_read_only_pst(&c3);
                    }),
                    MenuItem::action("Add Sample Test PST", move || {
                        open_sample_pst(&c4);
                    }),
                ],
            );
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("rib-scan-junk", move || run_junk_scan(&c));
    }
    {
        let c = Rc::clone(ctx);
        on_click_ev("rib-junk-menu", move |e| {
            e.stop_propagation();
            let Some(anchor) = e
                .current_target()
                .and_then(|t| t.dyn_into::<Element>().ok())
            else {
                return;
            };
            let (nids, sid, active_sid) = {
                let g = c.borrow();
                (
                    g.get_effective_target_nids(),
                    g.get_effective_target_store_id(),
                    g.active_store_id.clone(),
                )
            };
            let has_msg = !nids.is_empty() && sid.is_some();
            let c1 = Rc::clone(&c);
            let s1 = sid.clone();
            let n1 = nids.clone();
            let c2 = Rc::clone(&c);
            let s2 = sid.clone();
            let n2 = nids.clone();
            let c3 = Rc::clone(&c);
            let s3 = sid.clone();
            let n3 = nids.clone();
            let c4 = Rc::clone(&c);
            let s4 = sid.clone();
            let n4 = nids.clone();
            let c5 = Rc::clone(&c);
            let s5 = sid.clone();
            let n5 = nids.clone();
            open_popup_menu(
                &anchor,
                vec![
                    MenuItem::action("Block Sender (Move to Junk)", move || {
                        if let Some(ref s) = s1 {
                            perform_junk_action(&c1, s.clone(), n1.clone(), "block_sender", false);
                        }
                    })
                    .disabled(!has_msg)
                    .danger(),
                    MenuItem::action("Never Block Sender", move || {
                        if let Some(ref s) = s2 {
                            perform_junk_action(&c2, s.clone(), n2.clone(), "never_block_sender", false);
                        }
                    })
                    .disabled(!has_msg),
                    MenuItem::action("Never Block Sender's Domain", move || {
                        if let Some(ref s) = s3 {
                            perform_junk_action(&c3, s.clone(), n3.clone(), "never_block_domain", false);
                        }
                    })
                    .disabled(!has_msg),
                    MenuItem::action("Never Block Group or Mailing List", move || {
                        if let Some(ref s) = s4 {
                            perform_junk_action(&c4, s.clone(), n4.clone(), "never_block_list", false);
                        }
                    })
                    .disabled(!has_msg),
                    MenuItem::action("Not Junk (Move to Inbox)…", move || {
                        if let Some(ref s) = s5 {
                            perform_not_junk_action(&c5, s.clone(), n5.clone());
                        }
                    })
                    .disabled(!has_msg),
                    MenuItem::sep(),
                    MenuItem::action("Clean Junk Folder Now…", move || {
                        crate::main_dialogs::open_clean_junk_modal(active_sid.clone());
                    }),
                    MenuItem::action("Junk E-mail Options…", || {
                        crate::main_dialogs::open_junk_options_modal("options");
                    }),
                    MenuItem::action("Junk Cleaner & 19 Rules Settings…", || {
                        crate::main_dialogs::open_account_settings_modal("junk");
                    }),
                ],
            );
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("rib-block-sender", move || {
            let (sid, nids) = {
                let g = c.borrow();
                (g.get_effective_target_store_id(), g.get_effective_target_nids())
            };
            if let Some(s) = sid {
                perform_junk_action(&c, s, nids, "block_sender", false);
            }
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("rib-safe-sender", move || {
            let (sid, nids) = {
                let g = c.borrow();
                (g.get_effective_target_store_id(), g.get_effective_target_nids())
            };
            if let Some(s) = sid {
                perform_junk_action(&c, s, nids, "never_block_sender", false);
            }
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("rib-delete", move || delete_selected_messages(&c));
    }
    {
        let c = Rc::clone(ctx);
        on_click("rib-archive", move || archive_selected_messages(&c));
    }
    {
        let c = Rc::clone(ctx);
        on_click("rib-reply", move || {
            let (sid, nid) = {
                let g = c.borrow();
                (g.active_msg_store_id.clone(), g.active_msg_nid)
            };
            if let Some(n) = nid {
                open_compose(
                    &c,
                    OpenComposeOpts {
                        store_id: sid,
                        mode: Some("reply".to_string()),
                        source_nid: Some(n),
                        ..Default::default()
                    },
                );
            }
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("rib-reply-all", move || {
            let (sid, nid) = {
                let g = c.borrow();
                (g.active_msg_store_id.clone(), g.active_msg_nid)
            };
            if let Some(n) = nid {
                open_compose(
                    &c,
                    OpenComposeOpts {
                        store_id: sid,
                        mode: Some("reply_all".to_string()),
                        source_nid: Some(n),
                        ..Default::default()
                    },
                );
            }
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("rib-forward", move || {
            let (sid, nid) = {
                let g = c.borrow();
                (g.active_msg_store_id.clone(), g.active_msg_nid)
            };
            if let Some(n) = nid {
                open_compose(
                    &c,
                    OpenComposeOpts {
                        store_id: sid,
                        mode: Some("forward".to_string()),
                        source_nid: Some(n),
                        ..Default::default()
                    },
                );
            }
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click_ev("rib-move", move |e| {
            e.stop_propagation();
            let Some(anchor) = e
                .current_target()
                .and_then(|t| t.dyn_into::<Element>().ok())
            else {
                return;
            };
            let (nids, src_sid, src_writable, active_fnid, stores) = {
                let g = c.borrow();
                let n = g.get_effective_target_nids();
                let sid = g.get_effective_target_store_id();
                let w = sid
                    .as_deref()
                    .and_then(|s| g.get_store_by_id(s))
                    .map(|st| st.writable)
                    .unwrap_or(false);
                (n, sid, w, g.active_folder_nid, g.mounted_stores.clone())
            };
            let Some(src_sid) = src_sid else {
                return;
            };
            if nids.is_empty() {
                return;
            }
            let s1 = src_sid.clone();
            let n1 = nids.clone();
            let s2 = src_sid.clone();
            let n2 = nids.clone();
            let mut items = vec![
                MenuItem::action("Other Folder… (Move Items)", move || {
                    open_move_copy_modal(&s1, &n1, false);
                })
                .right("Ctrl+Shift+V")
                .disabled(!src_writable),
                MenuItem::action("Copy to Folder…", move || {
                    open_move_copy_modal(&s2, &n2, true);
                })
                .right("Ctrl+Shift+Y"),
            ];
            for store in stores {
                if !store.writable {
                    continue;
                }
                items.push(MenuItem::sep());
                let mut flat = Vec::new();
                flatten_folders(&store.folders, 0, &mut flat, &store.store_id, store.ipm_root);
                for f in flat.into_iter().take(12) {
                    if store.store_id == src_sid && Some(f.nid) == active_fnid {
                        continue;
                    }
                    let cc = Rc::clone(&c);
                    let ss = src_sid.clone();
                    let ds = store.store_id.clone();
                    let nn = nids.clone();
                    let fnid = f.nid;
                    let fname = f.name.clone();
                    let indent = "  ".repeat(f.depth);
                    items.push(
                        MenuItem::action(
                            format!("{} / {indent}{}", store.display_name, f.name),
                            move || {
                                execute_message_transfer(
                                    &cc,
                                    ss.clone(),
                                    ds.clone(),
                                    nn.clone(),
                                    fnid,
                                    fname.clone(),
                                    false,
                                );
                            },
                        )
                        .disabled(!src_writable),
                    );
                }
            }
            if !items.is_empty() {
                open_popup_menu(&anchor, items);
            }
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("rib-rules", move || open_backstage(&c, "security"));
    }
    {
        let c = Rc::clone(ctx);
        on_click("rib-unread-read", move || toggle_unread_selected(&c));
    }
    {
        let c = Rc::clone(ctx);
        on_click("rib-flag", move || set_flag_selected(&c, 2));
    }
    {
        let c = Rc::clone(ctx);
        on_click("rib-clear-flag", move || set_flag_selected(&c, 0));
    }
    {
        let c = Rc::clone(ctx);
        on_click_ev("rib-save-att", move |e| {
            e.stop_propagation();
            let Some(anchor) = e
                .current_target()
                .and_then(|t| t.dyn_into::<Element>().ok())
            else {
                return;
            };
            let (sid, nid, atts) = {
                let g = c.borrow();
                let list = g
                    .active_rendered_msg
                    .as_ref()
                    .map(|m| {
                        m.attachments
                            .iter()
                            .filter(|a| !a.hidden)
                            .cloned()
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                (g.active_msg_store_id.clone(), g.active_msg_nid, list)
            };
            let (Some(sid), Some(nid)) = (sid, nid) else {
                log("Select a message with attachments first.", "warn");
                return;
            };
            if atts.is_empty() {
                log("The selected message has no attachments.", "warn");
                return;
            }
            if atts.len() == 1 {
                save_attachment_as(sid, nid, atts[0].clone());
                return;
            }
            let items: Vec<MenuItem> = atts
                .into_iter()
                .map(|att| {
                    let label = format!("Save {}", att.filename);
                    let right = crate::mail_shell::state::format_bytes_mail(att.size);
                    let s = sid.clone();
                    MenuItem::action(label, move || {
                        save_attachment_as(s.clone(), nid, att.clone());
                    })
                    .right(right)
                })
                .collect();
            open_popup_menu(&anchor, items);
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("rib-export-eml", move || {
            let (sid, nid, subj) = {
                let g = c.borrow();
                (
                    g.active_msg_store_id.clone(),
                    g.active_msg_nid,
                    g.active_rendered_msg
                        .as_ref()
                        .map(|m| m.subject.clone())
                        .unwrap_or_default(),
                )
            };
            if let (Some(s), Some(n)) = (sid, nid) {
                export_message_as_eml(&c, Some(s), Some(n), Some(subj));
            }
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("rib-address-book", move || switch_main_view(&c, "people"));
    }
    {
        let c = Rc::clone(ctx);
        on_click("rib-filter-unread", move || {
            {
                let mut g = c.borrow_mut();
                g.list_filter = if g.list_filter == "unread" {
                    "all".to_string()
                } else {
                    "unread".to_string()
                };
            }
            sync_filter_tabs_ui(&c);
            render_message_list(&c, None);
        });
    }

    // ==================== RIBBON SEND / RECEIVE ====================
    {
        let c = Rc::clone(ctx);
        on_click("rib-sync-all", move || trigger_account_sync(&c, None));
    }
    {
        let c = Rc::clone(ctx);
        on_click("rib-update-folder", move || refresh_stores_and_messages(&c));
    }
    {
        let c = Rc::clone(ctx);
        on_click("rib-add-ms", move || {
            start_oauth_sign_in(&c, "microsoft".to_string());
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("rib-add-google", move || {
            start_oauth_sign_in(&c, "google".to_string());
        });
    }
    on_click("rib-account-settings", || {
        crate::main_dialogs::open_account_settings_modal("email");
    });

    // ==================== RIBBON FOLDER ====================
    {
        let c = Rc::clone(ctx);
        on_click("rib-new-folder", move || {
            let (sid, fnid) = {
                let g = c.borrow();
                (g.active_store_id.clone(), g.active_folder_nid)
            };
            prompt_create_folder(&c, sid, fnid);
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("rib-mark-all-read", move || {
            let (sid, fnid) = {
                let g = c.borrow();
                (g.active_store_id.clone(), g.active_folder_nid)
            };
            mark_folder_all_read(&c, sid, fnid);
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("rib-folder-scan-junk", move || run_junk_scan(&c));
    }
    {
        let c = Rc::clone(ctx);
        on_click("rib-open-pst", move || open_read_only_pst(&c));
    }
    {
        let c = Rc::clone(ctx);
        on_click("rib-sample-pst", move || open_sample_pst(&c));
    }
    {
        let c = Rc::clone(ctx);
        on_click("rib-verify-pst", move || {
            let sid = c.borrow().active_store_id.clone();
            run_verify_pst(&c, sid);
        });
    }

    // ==================== RIBBON VIEW ====================
    {
        let c = Rc::clone(ctx);
        on_click("rib-density-grid", move || {
            c.borrow_mut().list_density = "grid".to_string();
            persist_ui_state(json!({ "list_density": "grid" }));
            sync_sort_ui(&c);
            render_message_list(&c, None);
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("rib-density-compact", move || {
            c.borrow_mut().list_density = "compact".to_string();
            persist_ui_state(json!({ "list_density": "compact" }));
            sync_sort_ui(&c);
            render_message_list(&c, None);
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("rib-toggle-theme", move || {
            let next = if c.borrow().ui_theme == "dark" {
                "light"
            } else {
                "dark"
            };
            apply_theme(&c, next, true);
        });
    }
    if let Some(d) = doc() {
        if let Ok(btns) = d.query_selector_all("[data-sort-pick]") {
            for i in 0..btns.length() {
                if let Some(btn) = btns.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                    let pick = btn.get_attribute("data-sort-pick").unwrap_or_default();
                    let c = Rc::clone(ctx);
                    let cl = Closure::<dyn FnMut(MouseEvent)>::new(move |_| {
                        set_sort(&c, &pick);
                    });
                    let _ = btn.add_event_listener_with_callback("click", cl.as_ref().unchecked_ref());
                    cl.forget();
                }
            }
        }
    }
    {
        let c = Rc::clone(ctx);
        on_click("rib-reverse-sort", move || {
            let next = {
                let mut g = c.borrow_mut();
                g.sort_dir = if g.sort_dir == "desc" {
                    "asc".to_string()
                } else {
                    "desc".to_string()
                };
                g.sort_dir.clone()
            };
            persist_ui_state(json!({ "sort_dir": next }));
            sync_sort_ui(&c);
            render_message_list(&c, None);
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("rib-group-date", move || {
            let next = {
                let mut g = c.borrow_mut();
                g.group_by_date = !g.group_by_date;
                g.group_by_date
            };
            persist_ui_state(json!({ "group_by_date": next }));
            sync_sort_ui(&c);
            render_message_list(&c, None);
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click_ev("rib-toggle-folders", move |e| {
            e.stop_propagation();
            let Some(anchor) = e
                .current_target()
                .and_then(|t| t.dyn_into::<Element>().ok())
            else {
                return;
            };
            let mode = c.borrow().folder_pane_mode.clone();
            let c1 = Rc::clone(&c);
            let c2 = Rc::clone(&c);
            let c3 = Rc::clone(&c);
            open_popup_menu(
                &anchor,
                vec![
                    MenuItem::action(
                        if mode == "normal" {
                            "✓ Normal"
                        } else {
                            "Normal"
                        },
                        move || apply_folder_pane_mode(&c1, "normal", true),
                    ),
                    MenuItem::action(
                        if mode == "condensed" {
                            "✓ Condensed"
                        } else {
                            "Condensed"
                        },
                        move || apply_folder_pane_mode(&c2, "condensed", true),
                    ),
                    MenuItem::action(
                        if mode == "off" {
                            "✓ Off (Hide)"
                        } else {
                            "Off (Hide)"
                        },
                        move || apply_folder_pane_mode(&c3, "off", true),
                    ),
                ],
            );
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("btn-folders-collapse", move || {
            toggle_folder_pane_condensed(&c);
        });
    }
    on_click_ev("rib-toggle-reader", |e| {
        e.stop_propagation();
        let Some(anchor) = e
            .current_target()
            .and_then(|t| t.dyn_into::<Element>().ok())
        else {
            return;
        };
        let is_shown = get_el::<Element>("pane-reader")
            .map(|p| !p.class_list().contains("hidden"))
            .unwrap_or(true);
        open_popup_menu(
            &anchor,
            vec![
                MenuItem::action(
                    if is_shown {
                        "✓ Right (Show)"
                    } else {
                        "Right (Show)"
                    },
                    || {
                        if let Some(p) = get_el::<Element>("pane-reader") {
                            let _ = p.class_list().remove_1("hidden");
                        }
                        if let Some(s) = get_el::<Element>("split-list-reader") {
                            let _ = s.class_list().remove_1("hidden");
                        }
                        if let Some(b) = get_el::<Element>("rib-toggle-reader") {
                            let _ = b.class_list().add_1("active-toggle");
                        }
                    },
                ),
                MenuItem::action(
                    if !is_shown {
                        "✓ Off (Hide)"
                    } else {
                        "Off (Hide)"
                    },
                    || {
                        if let Some(p) = get_el::<Element>("pane-reader") {
                            let _ = p.class_list().add_1("hidden");
                        }
                        if let Some(s) = get_el::<Element>("split-list-reader") {
                            let _ = s.class_list().add_1("hidden");
                        }
                        if let Some(b) = get_el::<Element>("rib-toggle-reader") {
                            let _ = b.class_list().remove_1("active-toggle");
                        }
                    },
                ),
                MenuItem::sep(),
                MenuItem::action("Options…", || {
                    crate::main_dialogs::open_reading_pane_options_modal(true);
                }),
            ],
        );
    });

    // ==================== RIBBON HELP & ABOUT MODAL ====================
    {
        let c = Rc::clone(ctx);
        on_click("rib-about", move || open_about_modal(&c));
    }
    on_click("btn-about-ok", close_about_modal);
    on_click("btn-about-x", close_about_modal);
    on_click_ev("about-modal", |e| {
        if e.target() == e.current_target() {
            close_about_modal();
        }
    });
    {
        let c = Rc::clone(ctx);
        on_click("btn-about-copy", move || {
            let env_opt = c.borrow().cached_env_info.clone();
            let Some(env) = env_opt else {
                return;
            };
            let sess = if env.xdg_session().is_empty() {
                "native"
            } else {
                env.xdg_session()
            };
            let text = format!(
                "OpenOutlook v{} (Rev {}) | Built {} | openpst-rs {} | {}/{} ({sess})",
                env.app_version,
                env.build_revision,
                env.build_timestamp,
                env.openpst_version,
                env.os,
                env.arch
            );
            spawn_local(async move {
                if tauri::copy_text_to_clipboard(&text).await.is_ok() {
                    set_status("Copied version info to clipboard.");
                } else {
                    set_status(&text);
                }
            });
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("rib-open-diag", move || open_backstage(&c, "diagnostics"));
    }
    {
        let c = Rc::clone(ctx);
        on_click("rib-sr-log", move || open_backstage(&c, "diagnostics"));
    }
    {
        let c = Rc::clone(ctx);
        on_click("status-sync", move || open_backstage(&c, "diagnostics"));
    }
    on_click("rib-secret-probe", run_secret_probe);

    // ==================== MESSAGE LIST CONTROLS & SPAM INFOBAR ====================
    {
        let c = Rc::clone(ctx);
        on_click("filter-tab-all", move || {
            c.borrow_mut().list_filter = "all".to_string();
            sync_filter_tabs_ui(&c);
            render_message_list(&c, None);
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("filter-tab-unread", move || {
            c.borrow_mut().list_filter = "unread".to_string();
            sync_filter_tabs_ui(&c);
            render_message_list(&c, None);
        });
    }
    if let Some(d) = doc() {
        if let Ok(btns) = d.query_selector_all(".msg-col-btn[data-col-sort]") {
            for i in 0..btns.length() {
                if let Some(btn) = btns.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                    let col = btn.get_attribute("data-col-sort").unwrap_or_default();
                    let c = Rc::clone(ctx);
                    let cl = Closure::<dyn FnMut(MouseEvent)>::new(move |_| {
                        if super::columns::header_click_suppressed(&c) {
                            return; // the click ended a column resize or drag
                        }
                        set_sort(&c, &col);
                    });
                    let _ = btn.add_event_listener_with_callback("click", cl.as_ref().unchecked_ref());
                    cl.forget();
                }
            }
        }
    }
    {
        let c = Rc::clone(ctx);
        on_click_ev("btn-sort-menu", move |e| {
            e.stop_propagation();
            let Some(anchor) = e
                .current_target()
                .and_then(|t| t.dyn_into::<Element>().ok())
            else {
                return;
            };
            let (cur_field, cur_dir, cur_group) = {
                let g = c.borrow();
                (g.sort_field.clone(), g.sort_dir.clone(), g.group_by_date)
            };
            let mut items: Vec<MenuItem> = SORT_ENTRIES
                .iter()
                .map(|(k, label)| {
                    let cc = Rc::clone(&c);
                    let key = (*k).to_string();
                    let is_act = cur_field == *k;
                    let arrow = if is_act {
                        if cur_dir == "asc" { "↑" } else { "↓" }
                    } else {
                        ""
                    };
                    MenuItem::action(*label, move || set_sort(&cc, &key))
                        .active(is_act)
                        .right(arrow)
                })
                .collect();
            items.push(MenuItem::sep());
            let cc = Rc::clone(&c);
            items.push(MenuItem::action(
                if cur_group {
                    "✓ Show in Date Groups"
                } else {
                    "Show in Date Groups"
                },
                move || {
                    let next = {
                        let mut g = cc.borrow_mut();
                        g.group_by_date = !g.group_by_date;
                        g.group_by_date
                    };
                    persist_ui_state(json!({ "group_by_date": next }));
                    sync_sort_ui(&cc);
                    render_message_list(&cc, None);
                },
            ));
            open_popup_menu(&anchor, items);
        });
    }
    if let Some(chk) = get_el::<HtmlInputElement>("chk-select-all") {
        let c = Rc::clone(ctx);
        let chk_c = chk.clone();
        let cl = Closure::<dyn FnMut(Event)>::new(move |_| {
            if chk_c.checked() {
                let visible = get_visible_ordered_row_nids();
                let mut g = c.borrow_mut();
                for nid in visible {
                    g.checked_nids.insert(nid);
                }
            } else {
                let mut g = c.borrow_mut();
                g.checked_nids.clear();
                g.spam_hit_nids.clear();
            }
            update_spam_info_bar(&c);
            render_message_list(&c, None);
        });
        let _ = chk.add_event_listener_with_callback("change", cl.as_ref().unchecked_ref());
        cl.forget();
    }
    {
        let c = Rc::clone(ctx);
        on_click_ev("btn-spam-delete", move |e| {
            let btn = e
                .current_target()
                .and_then(|t| t.dyn_into::<HtmlButtonElement>().ok());
            let (sid, nids) = {
                let g = c.borrow();
                (g.active_store_id.clone(), g.spam_bar_target_nids())
            };
            let Some(sid) = sid else {
                return;
            };
            if nids.is_empty() {
                return;
            }
            if let Some(ref b) = btn {
                b.set_disabled(true);
            }
            let cc = Rc::clone(&c);
            spawn_local(async move {
                delete_messages_for_async(&cc, sid, nids).await;
                if let Some(ref b) = btn {
                    b.set_disabled(false);
                }
            });
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("btn-spam-primary", move || {
            let (sid, nids, role) = {
                let g = c.borrow();
                (
                    g.active_store_id.clone(),
                    g.spam_bar_target_nids(),
                    g.active_folder_junk_role.clone(),
                )
            };
            let Some(sid) = sid else {
                return;
            };
            if nids.is_empty() {
                return;
            }
            if role.as_deref() == Some("junk") {
                perform_not_junk_action(&c, sid, nids);
            } else {
                perform_junk_action(&c, sid, nids, "block_sender", false);
            }
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click_ev("btn-spam-menu", move |e| {
            e.stop_propagation();
            let Some(anchor) = e
                .current_target()
                .and_then(|t| t.dyn_into::<Element>().ok())
            else {
                return;
            };
            let (role, sid, fnid, fname) = {
                let g = c.borrow();
                (
                    g.active_folder_junk_role.clone(),
                    g.active_store_id.clone(),
                    g.active_folder_nid,
                    g.active_folder_name.clone(),
                )
            };
            let is_junk = role.as_deref() == Some("junk");
            let c1 = Rc::clone(&c);
            let c2 = Rc::clone(&c);
            let c3 = Rc::clone(&c);
            let c4 = Rc::clone(&c);
            let c5 = Rc::clone(&c);
            let s_clean = sid.clone();
            open_popup_menu(
                &anchor,
                vec![
                    MenuItem::action("Tick All Flagged", move || {
                        {
                            let mut g = c1.borrow_mut();
                            let hits: Vec<u32> = g.spam_hit_nids.iter().copied().collect();
                            for nid in hits {
                                g.checked_nids.insert(nid);
                            }
                        }
                        update_spam_info_bar(&c1);
                        render_message_list(&c1, None);
                    }),
                    MenuItem::action("Untick All", move || {
                        {
                            let mut g = c2.borrow_mut();
                            g.checked_nids.clear();
                            g.spam_hit_nids.clear();
                            g.spam_hit_reasons.clear();
                        }
                        update_spam_info_bar(&c2);
                        render_message_list(&c2, None);
                    }),
                    MenuItem::action("Check Again Now", move || {
                        if let (Some(s), Some(n)) = (sid.clone(), fnid) {
                            maybe_run_auto_spam_check(&c3, s, n, fname.clone(), true);
                        }
                    }),
                    MenuItem::sep(),
                    MenuItem::action(
                        if is_junk {
                            "Clean Junk Folder Now…"
                        } else {
                            "Junk & Inbox Cleaner Rules…"
                        },
                        move || {
                            if is_junk {
                                crate::main_dialogs::open_clean_junk_modal(s_clean.clone());
                            } else {
                                open_backstage(&c4, "security");
                            }
                        },
                    ),
                    MenuItem::action("Junk E-mail Options…", || {
                        crate::main_dialogs::open_junk_options_modal("options");
                    }),
                    MenuItem::sep(),
                    MenuItem::action("Turn Off Automatic Inbox Spam Check", move || {
                        let cc = Rc::clone(&c5);
                        spawn_local(async move {
                            match tauri::invoke_no_args::<Value>("get_junk_options").await {
                                Ok(mut bundle) => {
                                    if let Some(cleaner) = bundle.get_mut("cleaner") {
                                        cleaner["inbox_spam_check_enabled"] = Value::Bool(false);
                                        if let Err(err) = tauri::invoke_unit(
                                            "save_junk_cleaner_config",
                                            &json!({ "config": cleaner }),
                                        )
                                        .await
                                        {
                                            log(&format!("Failed updating cleaner settings: {err}"), "err");
                                            return;
                                        }
                                    }
                                    {
                                        let mut g = cc.borrow_mut();
                                        g.spam_hit_nids.clear();
                                        g.spam_hit_reasons.clear();
                                    }
                                    update_spam_info_bar(&cc);
                                    render_message_list(&cc, None);
                                    log(
                                        "Turned off automatic Inbox Spam Check (re-enable anytime under File → Junk & Security).",
                                        "warn",
                                    );
                                }
                                Err(err) => {
                                    log(&format!("Failed updating cleaner settings: {err}"), "err");
                                }
                            }
                        });
                    })
                    .danger(),
                ],
            );
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("btn-spam-block-delete", move || {
            let emails: Vec<String> = {
                let g = c.borrow();
                g.spam_bar_target_nids()
                    .into_iter()
                    .filter_map(|nid| {
                        g.active_messages
                            .iter()
                            .find(|r| r.nid == nid)
                            .and_then(|r| {
                                if r.sender.contains('@') {
                                    Some(r.sender.clone())
                                } else {
                                    None
                                }
                            })
                    })
                    .collect()
            };
            let cc = Rc::clone(&c);
            spawn_local(async move {
                for email in emails {
                    let _ = tauri::invoke_unit("mark_sender_blocked", &EmailArg { email }).await;
                }
                delete_selected_messages(&cc);
            });
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("btn-spam-dismiss", move || {
            c.borrow_mut().spam_hit_nids.clear();
            update_spam_info_bar(&c);
        });
    }

    // Load More Older Messages
    {
        let c = Rc::clone(ctx);
        on_click("btn-load-more", move || {
            let (sid, fnid) = {
                let g = c.borrow();
                (g.active_store_id.clone(), g.active_folder_nid)
            };
            let (Some(sid), Some(fnid)) = (sid, fnid) else {
                return;
            };
            let btn = get_el::<HtmlButtonElement>("btn-load-more");
            let orig = btn
                .as_ref()
                .and_then(|b| b.text_content())
                .unwrap_or_else(|| "Load More Older Messages".to_string());
            if let Some(ref b) = btn {
                b.set_disabled(true);
                b.set_text_content(Some("Loading…"));
            }
            set_status("Fetching older messages from server…");
            let cc = Rc::clone(&c);
            spawn_local(async move {
                match tauri::invoke::<_, ActionRes>(
                    "load_more_folder_messages",
                    &LoadMoreArgs {
                        store_id: sid,
                        folder_nid: fnid,
                    },
                )
                .await
                {
                    Ok(res) => {
                        log(&res.message, if res.ok { "ok" } else { "warn" });
                        refresh_stores_and_messages_async(&cc).await;
                    }
                    Err(e) => log(&format!("Load more failed: {e}"), "err"),
                }
                if let Some(ref b) = btn {
                    b.set_disabled(false);
                    b.set_text_content(Some(&orig));
                }
            });
        });
    }

    // ==================== PROPERTIES MODAL ====================
    on_click("btn-props-ok", close_props_modal);
    on_click("btn-props-x", close_props_modal);
    on_click_ev("props-modal", |e| {
        if e.target() == e.current_target() {
            close_props_modal();
        }
    });
    on_click("btn-props-copy-headers", || {
        let txt = get_el::<Element>("props-headers")
            .and_then(|el| el.text_content())
            .unwrap_or_default();
        if txt.is_empty() {
            return;
        }
        spawn_local(async move {
            if tauri::copy_text_to_clipboard(&txt).await.is_ok() {
                set_status("Copied internet headers to clipboard.");
            } else {
                set_status("Could not copy headers to clipboard.");
            }
        });
    });

    // ==================== READING PANE BUTTONS ====================
    {
        let c = Rc::clone(ctx);
        on_click("btn-toggle-plaintext", move || {
            {
                let mut g = c.borrow_mut();
                g.show_plain_text = !g.show_plain_text;
            }
            update_reading_body_mode(&c);
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("btn-open-popout", move || {
            let (sid, nid) = {
                let g = c.borrow();
                (g.active_msg_store_id.clone(), g.active_msg_nid)
            };
            if let (Some(s), Some(n)) = (sid, nid) {
                open_message_popout(&c, Some(s), Some(n));
            }
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("btn-edit-draft", move || {
            let (sid, nid) = {
                let g = c.borrow();
                (g.active_msg_store_id.clone(), g.active_msg_nid)
            };
            if let Some(n) = nid {
                open_compose(
                    &c,
                    OpenComposeOpts {
                        store_id: sid,
                        draft_nid: Some(n),
                        ..Default::default()
                    },
                );
            }
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click_ev("btn-reader-more", move |e| {
            e.stop_propagation();
            let Some(anchor) = e
                .current_target()
                .and_then(|t| t.dyn_into::<Element>().ok())
            else {
                return;
            };
            let (sid, nid, subj) = {
                let g = c.borrow();
                (
                    g.active_msg_store_id.clone(),
                    g.active_msg_nid,
                    g.active_rendered_msg
                        .as_ref()
                        .map(|m| m.subject.clone())
                        .unwrap_or_default(),
                )
            };
            let (Some(sid), Some(nid)) = (sid, nid) else {
                return;
            };
            let s1 = sid.clone();
            let s2 = sid.clone();
            let s3 = sid.clone();
            let c_pop = Rc::clone(&c);
            let c_eml = Rc::clone(&c);
            let c_prop = Rc::clone(&c);
            let c1 = Rc::clone(&c);
            let c2 = Rc::clone(&c);
            let c3 = Rc::clone(&c);
            let c4 = Rc::clone(&c);
            let c5 = Rc::clone(&c);
            let c6 = Rc::clone(&c);
            open_popup_menu(
                &anchor,
                vec![
                    MenuItem::action("Open in New Window", move || {
                        open_message_popout(&c_pop, Some(s1.clone()), Some(nid));
                    }),
                    MenuItem::action("Export as EML…", move || {
                        export_message_as_eml(&c_eml, Some(s2.clone()), Some(nid), Some(subj.clone()));
                    }),
                    MenuItem::action("Message Properties…", move || {
                        show_message_properties(&c_prop, Some(s3.clone()), Some(nid));
                    }),
                    MenuItem::sep(),
                    MenuItem::action("Mark as Unread", move || toggle_unread_selected(&c1)),
                    MenuItem::action("Flag for Follow Up", move || set_flag_selected(&c2, 2)),
                    MenuItem::action("Clear Flag", move || set_flag_selected(&c3, 0)),
                    MenuItem::sep(),
                    MenuItem::action("Add Sender to Safe Senders", move || {
                        mark_current_sender(&c4, "safe");
                    }),
                    MenuItem::action("Block Sender", move || {
                        mark_current_sender(&c5, "blocked");
                    }),
                    MenuItem::sep(),
                    MenuItem::action("Delete Message", move || delete_selected_messages(&c6))
                        .danger(),
                ],
            );
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("btn-reply", move || {
            let (sid, nid) = {
                let g = c.borrow();
                (g.active_msg_store_id.clone(), g.active_msg_nid)
            };
            if let Some(n) = nid {
                open_compose(
                    &c,
                    OpenComposeOpts {
                        store_id: sid,
                        mode: Some("reply".to_string()),
                        source_nid: Some(n),
                        ..Default::default()
                    },
                );
            }
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("btn-reply-all", move || {
            let (sid, nid) = {
                let g = c.borrow();
                (g.active_msg_store_id.clone(), g.active_msg_nid)
            };
            if let Some(n) = nid {
                open_compose(
                    &c,
                    OpenComposeOpts {
                        store_id: sid,
                        mode: Some("reply_all".to_string()),
                        source_nid: Some(n),
                        ..Default::default()
                    },
                );
            }
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("btn-forward", move || {
            let (sid, nid) = {
                let g = c.borrow();
                (g.active_msg_store_id.clone(), g.active_msg_nid)
            };
            if let Some(n) = nid {
                open_compose(
                    &c,
                    OpenComposeOpts {
                        store_id: sid,
                        mode: Some("forward".to_string()),
                        source_nid: Some(n),
                        ..Default::default()
                    },
                );
            }
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("btn-load-external", move || {
            let (sid, nid) = {
                let g = c.borrow();
                (g.active_msg_store_id.clone(), g.active_msg_nid)
            };
            if let (Some(s), Some(n)) = (sid, nid) {
                open_message(&c, Some(s), n, true);
            }
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("btn-trust-sender", move || {
            let (email, sid, nid) = {
                let g = c.borrow();
                (
                    g.active_rendered_msg
                        .as_ref()
                        .map(|m| m.sender_email.clone())
                        .unwrap_or_default(),
                    g.active_msg_store_id.clone(),
                    g.active_msg_nid,
                )
            };
            if email.is_empty() {
                return;
            }
            let cc = Rc::clone(&c);
            spawn_local(async move {
                match tauri::invoke::<_, String>("trust_sender", &EmailArg { email }).await {
                    Ok(msg) => {
                        log(&msg, "ok");
                        if let (Some(s), Some(n)) = (sid, nid) {
                            open_message(&cc, Some(s), n, true);
                        }
                    }
                    Err(e) => log(&format!("Trust sender failed: {e}"), "err"),
                }
            });
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("btn-trust-domain", move || {
            let (email, sid, nid) = {
                let g = c.borrow();
                (
                    g.active_rendered_msg
                        .as_ref()
                        .map(|m| m.sender_email.clone())
                        .unwrap_or_default(),
                    g.active_msg_store_id.clone(),
                    g.active_msg_nid,
                )
            };
            if email.is_empty() {
                return;
            }
            let cc = Rc::clone(&c);
            spawn_local(async move {
                match tauri::invoke::<_, String>("trust_domain", &DomainArg { domain: email }).await
                {
                    Ok(msg) => {
                        log(&msg, "ok");
                        if let (Some(s), Some(n)) = (sid, nid) {
                            open_message(&cc, Some(s), n, true);
                        }
                    }
                    Err(e) => log(&format!("Trust domain failed: {e}"), "err"),
                }
            });
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("btn-safe-sender", move || mark_current_sender(&c, "safe"));
    }
    {
        let c = Rc::clone(ctx);
        on_click("btn-block-sender", move || {
            mark_current_sender(&c, "blocked");
        });
    }

    // Zoom controls
    if let Some(slider) = get_el::<HtmlInputElement>("reader-zoom") {
        let c = Rc::clone(ctx);
        let sl_c = slider.clone();
        let cl = Closure::<dyn FnMut(Event)>::new(move |_| {
            let v: f64 = sl_c.value().parse().unwrap_or(100.0);
            apply_reader_zoom(&c, v, true);
        });
        let _ = slider.add_event_listener_with_callback("input", cl.as_ref().unchecked_ref());
        cl.forget();
    }
    {
        let c = Rc::clone(ctx);
        on_click("btn-zoom-out", move || {
            let z = c.borrow().reader_zoom as f64;
            apply_reader_zoom(&c, z - 10.0, true);
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("btn-zoom-in", move || {
            let z = c.borrow().reader_zoom as f64;
            apply_reader_zoom(&c, z + 10.0, true);
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("reader-zoom-pct", move || apply_reader_zoom(&c, 100.0, true));
    }

    // ==================== BACKSTAGE BUTTONS ====================
    {
        let c = Rc::clone(ctx);
        on_click("btn-signin-ms", move || {
            start_oauth_sign_in(&c, "microsoft".to_string());
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("btn-signin-google", move || {
            start_oauth_sign_in(&c, "google".to_string());
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("btn-save-oauth", move || {
            let args = SaveOAuthArgs {
                microsoft_client_id: input_val("oauth-ms-client"),
                microsoft_tenant: input_val("oauth-ms-tenant"),
                google_client_id: input_val("oauth-google-client"),
                google_client_secret: input_val("oauth-google-secret"),
            };
            let cc = Rc::clone(&c);
            spawn_local(async move {
                match tauri::invoke_unit("save_oauth_config", &args).await {
                    Ok(()) => {
                        set_input_val("oauth-google-secret", "");
                        log("Saved OAuth client override.", "ok");
                        refresh_accounts_view_async(&cc).await;
                    }
                    Err(e) => log(&format!("Save OAuth failed: {e}"), "err"),
                }
            });
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("bs-btn-open-pst", move || open_read_only_pst(&c));
    }
    {
        let c = Rc::clone(ctx);
        on_click("bs-btn-sample-pst", move || open_sample_pst(&c));
    }
    {
        let c = Rc::clone(ctx);
        on_click("bs-btn-verify-pst", move || {
            let sid = c.borrow().active_store_id.clone();
            run_verify_pst(&c, sid);
        });
    }
    {
        let c = Rc::clone(ctx);
        on_click("btn-import-ost-junk", move || {
            let cc = Rc::clone(&c);
            spawn_local(async move {
                let picked = match tauri::dialog_open_file(&OpenDialogOptions {
                    title: "Select Outlook .ost or .pst (Read-Only Junk Lists Import)",
                    multiple: false,
                    filters: Some(vec![SaveDialogFilter {
                        name: "Outlook Data Files",
                        extensions: vec!["ost", "pst"],
                    }]),
                })
                .await
                {
                    Ok(p) => p,
                    Err(e) => {
                        log(&format!("OST Junk import failed: {e}"), "err");
                        return;
                    }
                };
                let Some(path) = picked else {
                    return;
                };
                match tauri::invoke::<_, String>("import_ost_junk_lists", &PathArg { path }).await {
                    Ok(msg) => {
                        log(&msg, "ok");
                        refresh_accounts_view_async(&cc).await;
                    }
                    Err(e) => log(&format!("OST Junk import failed: {e}"), "err"),
                }
            });
        });
    }
    on_click("bs-btn-secret-probe", run_secret_probe);
    on_click("bs-btn-refresh-log", refresh_app_log);
    on_click("bs-btn-copy-log", || {
        let text = get_el::<Element>("diag-log")
            .and_then(|el| el.text_content())
            .unwrap_or_default();
        if text.trim().is_empty() {
            set_status("Sync & Activity Log is empty.");
            return;
        }
        let lines = get_el::<Element>("diag-log")
            .map(|el| {
                let mut buf = Vec::new();
                let children = el.children();
                for i in 0..children.length() {
                    if let Some(ch) = children.item(i) {
                        if let Some(t) = ch.text_content() {
                            buf.push(t);
                        }
                    }
                }
                buf.join("\n")
            })
            .filter(|s| !s.is_empty())
            .unwrap_or(text);
        spawn_local(async move {
            if tauri::copy_text_to_clipboard(&lines).await.is_ok() {
                set_status("Copied Sync & Activity Log to clipboard.");
            } else {
                set_status("Could not copy log to clipboard.");
            }
        });
    });
    on_click("bs-btn-open-log-folder", || {
        spawn_local(async move {
            match tauri::invoke_no_args::<String>("open_app_log_folder").await {
                Ok(msg) => set_status(&msg),
                Err(e) => set_status(&format!("Open log folder failed: {e}")),
            }
        });
    });
    on_click("bs-btn-clear-log", || {
        if let Some(el) = get_el::<Element>("diag-log") {
            el.set_inner_html("");
        }
        spawn_local(async move {
            if let Err(e) = tauri::invoke_unit_no_args("clear_app_log").await {
                set_status(&format!("Clear log failed: {e}"));
            } else {
                set_status("Cleared Sync & Activity Log.");
            }
        });
    });

    // ==================== KEYBOARD SHORTCUTS ====================
    if let Some(d) = doc() {
        let c = Rc::clone(ctx);
        let on_key = Closure::<dyn FnMut(KeyboardEvent)>::new(move |e: KeyboardEvent| {
            let key = e.key();
            if key == "Escape" {
                close_popup_menu();
                if crate::calendar::is_editor_open() {
                    crate::calendar::close_editor();
                    return;
                }
                if crate::people::is_editor_open() {
                    crate::people::close_editor();
                    return;
                }
                if is_modal_open("add-junk-keyword-modal") {
                    super::junk_keyword::close_add_junk_keyword();
                    return;
                }
                if is_modal_open("field-chooser-modal") {
                    super::columns::close_field_chooser();
                    return;
                }
                if is_modal_open("signatures-modal") {
                    crate::main_dialogs::close_signatures_modal();
                    return;
                }
                if is_modal_open("editor-options-modal") {
                    crate::main_dialogs::close_editor_options_modal();
                    return;
                }
                if is_modal_open("reading-pane-options-modal") {
                    crate::main_dialogs::close_reading_pane_options_modal();
                    return;
                }
                if is_modal_open("outlook-options-modal") {
                    crate::main_dialogs::close_outlook_options_modal();
                    return;
                }
                if is_modal_open("datafile-settings-modal") {
                    crate::main_dialogs::close_data_file_settings_modal();
                    return;
                }
                if is_modal_open("account-settings-modal") {
                    crate::main_dialogs::close_account_settings_modal();
                    return;
                }
                if is_modal_open("junk-options-modal") {
                    crate::main_dialogs::close_junk_options_modal();
                    return;
                }
                if is_modal_open("clean-junk-modal") {
                    crate::main_dialogs::close_clean_junk_modal();
                    return;
                }
                if is_modal_open("props-modal") {
                    close_props_modal();
                    return;
                }
                if is_modal_open("move-copy-modal") {
                    crate::main_dialogs::close_move_copy_modal();
                    return;
                }
                if is_modal_open("about-modal") {
                    close_about_modal();
                    return;
                }
                if is_modal_open("backstage") {
                    close_backstage();
                    return;
                }
            }

            // Ignore shortcuts when typing inside inputs/textareas/selects/contentEditable.
            if let Some(target_el) = e
                .target()
                .and_then(|t| t.dyn_into::<web_sys::HtmlElement>().ok())
            {
                let tag = target_el.tag_name().to_ascii_uppercase();
                if matches!(tag.as_str(), "INPUT" | "TEXTAREA" | "SELECT")
                    || target_el.is_content_editable()
                {
                    return;
                }
            }

            if handle_outlook_shortcut(&c, &e) {
                return;
            }
            // Everything below acts on the message list: never from Calendar or People
            // (Delete there must not delete the mail message still selected underneath).
            if c.borrow().active_main_view != "mail" {
                return;
            }

            let lower = key.to_ascii_lowercase();
            let ctrl = e.ctrl_key();
            let shift = e.shift_key();

            if ctrl && shift && lower == "v" {
                let (nids, src_sid) = {
                    let g = c.borrow();
                    (g.get_effective_target_nids(), g.get_effective_target_store_id())
                };
                if !nids.is_empty() {
                    if let Some(sid) = src_sid {
                        e.prevent_default();
                        open_move_copy_modal(&sid, &nids, false);
                    }
                }
            } else if ctrl && lower == "n" {
                e.prevent_default();
                open_compose(&c, OpenComposeOpts::default());
            } else if ctrl && lower == "r" {
                let (sid, nid) = {
                    let g = c.borrow();
                    (g.active_msg_store_id.clone(), g.active_msg_nid)
                };
                if let Some(n) = nid {
                    e.prevent_default();
                    open_compose(
                        &c,
                        OpenComposeOpts {
                            store_id: sid,
                            mode: Some("reply".to_string()),
                            source_nid: Some(n),
                            ..Default::default()
                        },
                    );
                }
            } else if ctrl && lower == "q" {
                let (has_msg, sid, nids) = {
                    let g = c.borrow();
                    (
                        g.active_msg_nid.is_some(),
                        g.get_effective_target_store_id(),
                        g.get_effective_target_nids(),
                    )
                };
                if has_msg {
                    if let Some(s) = sid {
                        e.prevent_default();
                        set_read_state_for(&c, s, nids, true);
                    }
                }
            } else if ctrl && lower == "u" {
                let (has_msg, sid, nids) = {
                    let g = c.borrow();
                    (
                        g.active_msg_nid.is_some(),
                        g.get_effective_target_store_id(),
                        g.get_effective_target_nids(),
                    )
                };
                if has_msg {
                    if let Some(s) = sid {
                        e.prevent_default();
                        set_read_state_for(&c, s, nids, false);
                    }
                }
            } else if key == "Delete" {
                e.prevent_default();
                delete_selected_messages(&c);
            } else if key == "F9" {
                e.prevent_default();
                trigger_account_sync(&c, None);
            } else if ctrl && lower == "a" && c.borrow().active_main_view == "mail" {
                e.prevent_default();
                let visible = get_visible_ordered_row_nids();
                {
                    let mut g = c.borrow_mut();
                    for nid in visible {
                        g.checked_nids.insert(nid);
                    }
                }
                sync_selection_visuals(&c);
            } else if key == "ArrowDown" || key == "ArrowUp" {
                let ordered = get_visible_ordered_row_nids();
                if ordered.is_empty() {
                    return;
                }
                e.prevent_default();
                let cur_nid = {
                    let g = c.borrow();
                    if shift {
                        g.shift_last_target_nid.or(g.active_msg_nid)
                    } else {
                        g.active_msg_nid
                    }
                };
                let cur_idx = cur_nid.and_then(|nid| ordered.iter().position(|&x| x == nid));
                let next_idx = if key == "ArrowDown" {
                    match cur_idx {
                        None => 0,
                        Some(i) => (i + 1).min(ordered.len() - 1),
                    }
                } else {
                    match cur_idx {
                        None => 0,
                        Some(i) => i.saturating_sub(1),
                    }
                };
                let target_nid = ordered[next_idx];
                let target_store = {
                    let g = c.borrow();
                    g.active_messages
                        .iter()
                        .find(|r| r.nid == target_nid)
                        .map(|r| {
                            if !r.resolved_store_id.is_empty() {
                                r.resolved_store_id.clone()
                            } else {
                                g.active_store_id.clone().unwrap_or_default()
                            }
                        })
                };
                if let Some(target_sid) = target_store {
                    if shift {
                        let anchor = {
                            let mut g = c.borrow_mut();
                            let anc = g
                                .selection_anchor_nid
                                .filter(|n| ordered.contains(n))
                                .or_else(|| g.active_msg_nid.filter(|n| ordered.contains(n)))
                                .unwrap_or(target_nid);
                            g.selection_anchor_nid = Some(anc);
                            g.active_msg_nid = Some(target_nid);
                            g.active_msg_store_id = Some(target_sid);
                            anc
                        };
                        select_range_between(&c, anchor, target_nid, false, None);
                        if let Some(list) = get_el::<Element>("message-list") {
                            if let Ok(rows) = list.query_selector_all(".msg-row") {
                                for i in 0..rows.length() {
                                    if let Some(r) =
                                        rows.item(i).and_then(|n| n.dyn_into::<Element>().ok())
                                    {
                                        let is_act = r
                                            .get_attribute("data-msg-nid")
                                            .and_then(|s| s.parse::<u32>().ok())
                                            == Some(target_nid);
                                        let _ = if is_act {
                                            r.class_list().add_1("active")
                                        } else {
                                            r.class_list().remove_1("active")
                                        };
                                    }
                                }
                            }
                        }
                    } else {
                        let need_sync = {
                            let mut g = c.borrow_mut();
                            let clear = !g.checked_nids.is_empty() && g.spam_hit_nids.is_empty();
                            if clear {
                                g.checked_nids.clear();
                            }
                            g.selection_anchor_nid = Some(target_nid);
                            clear
                        };
                        if need_sync {
                            sync_selection_visuals(&c);
                        }
                        open_message(&c, Some(target_sid), target_nid, false);
                    }
                    if let Some(list) = get_el::<Element>("message-list") {
                        if let Ok(Some(row_el)) =
                            list.query_selector(&format!(".msg-row[data-msg-nid=\"{target_nid}\"]"))
                        {
                            super::state::scroll_row_into_view(&row_el);
                        }
                    }
                }
            } else if key == " " {
                let allowed = c
                    .borrow()
                    .cached_app_settings
                    .as_ref()
                    .and_then(|s| s.get("options"))
                    .and_then(|o| o.get("read_pane_single_key_reading"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                if !allowed {
                    return;
                }
                e.prevent_default();
                let scroller = get_el::<Element>("reader-plaintext")
                    .filter(|el| !el.class_list().contains("hidden"))
                    .or_else(|| get_el::<Element>("message-list"));
                if let Some(sc) = scroller {
                    let step = ((sc.client_height() as f64) * 0.8).round() as i32
                        * if shift { -1 } else { 1 };
                    sc.set_scroll_top(sc.scroll_top() + step);
                }
            }
        });
        let _ = d.add_event_listener_with_callback("keydown", on_key.as_ref().unchecked_ref());
        on_key.forget();
    }
}

// ==================== OUTLOOK-STANDARD SHORTCUTS ====================

/// Click a button by id (reuses the ribbon's own handler, so a shortcut and its button
/// always do the same thing). Returns false when the element is missing.
fn click_id(id: &str) -> bool {
    match get_el::<web_sys::HtmlElement>(id) {
        Some(el) => {
            el.click();
            true
        }
        None => false,
    }
}

/// Folder lookup for Ctrl+Y "Go to Folder": exact (case-insensitive) name in the active
/// store first, then any store; then a substring match in the same order.
fn find_folder_for_goto(ctx: &ShellCtx, query: &str) -> Option<(String, u32, String)> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return None;
    }
    let g = ctx.borrow();
    let mut stores: Vec<&MountedStore> = g.mounted_stores.iter().collect();
    if let Some(active) = g.active_store_id.as_deref() {
        stores.sort_by_key(|s| s.store_id != active);
    }
    let flat_for = |s: &MountedStore| {
        let mut flat = Vec::new();
        flatten_folders(&s.folders, 0, &mut flat, &s.store_id, s.ipm_root);
        flat
    };
    for exact in [true, false] {
        for s in &stores {
            if let Some(f) = flat_for(s).into_iter().find(|f| {
                let n = f.name.to_ascii_lowercase();
                if exact { n == q } else { n.contains(&q) }
            }) {
                return Some((s.store_id.clone(), f.nid, f.name));
            }
        }
    }
    None
}

/// Opens a compose window for the active message in `mode` (reply / reply_all / forward).
fn compose_for_active(ctx: &ShellCtx, mode: &str) -> bool {
    let (sid, nid) = {
        let g = ctx.borrow();
        (g.active_msg_store_id.clone(), g.active_msg_nid)
    };
    let Some(n) = nid else {
        return false;
    };
    open_compose(
        ctx,
        OpenComposeOpts {
            store_id: sid,
            mode: Some(mode.to_string()),
            source_nid: Some(n),
            ..Default::default()
        },
    );
    true
}

/// Outlook keyboard map for the main window. Returns true when the key was handled
/// (the caller then skips the older shortcut chain). Message-level keys only act in Mail.
fn handle_outlook_shortcut(c: &ShellCtx, e: &KeyboardEvent) -> bool {
    let key = e.key();
    let lower = key.to_ascii_lowercase();
    let ctrl = e.ctrl_key() || e.meta_key();
    let shift = e.shift_key();
    let alt = e.alt_key();
    let in_mail = c.borrow().active_main_view == "mail";
    let has_msg = c.borrow().active_msg_nid.is_some();

    // ---- Create anywhere / switch modules (any view) ----
    if ctrl && shift && !alt {
        match lower.as_str() {
            "m" => {
                e.prevent_default();
                open_compose(c, OpenComposeOpts::default());
                return true;
            }
            "a" | "q" => {
                e.prevent_default();
                switch_main_view(c, "calendar");
                click_id(if lower == "a" { "rib-cal-new-appt" } else { "rib-cal-new-meeting" });
                return true;
            }
            "c" => {
                e.prevent_default();
                switch_main_view(c, "people");
                click_id("rib-ppl-new");
                return true;
            }
            "b" => {
                e.prevent_default();
                switch_main_view(c, "people");
                return true;
            }
            _ => {}
        }
    }
    if ctrl && !shift && !alt {
        let view = match key.as_str() {
            "1" => Some("mail"),
            "2" => Some("calendar"),
            "3" => Some("people"),
            _ => None,
        };
        if let Some(v) = view {
            e.prevent_default();
            switch_main_view(c, v);
            return true;
        }
        if lower == "m" {
            e.prevent_default();
            trigger_account_sync(c, None);
            return true;
        }
    }
    if key == "F9" && !shift && !ctrl {
        e.prevent_default();
        trigger_account_sync(c, None);
        return true;
    }
    if ctrl && !shift && !alt && lower == "n" {
        e.prevent_default();
        open_compose(c, OpenComposeOpts::default());
        return true;
    }
    if key == "F9" && shift {
        // Shift+F9: Send/Receive only the account behind the active mailbox.
        e.prevent_default();
        let acct = {
            let g = c.borrow();
            g.active_store_id
                .as_deref()
                .and_then(|sid| g.get_store_by_id(sid))
                .and_then(|s| s.account_id.clone())
        };
        match acct {
            Some(a) => trigger_account_sync(c, Some(a)),
            None => set_status("The active mailbox is not a connected account; nothing to sync."),
        }
        return true;
    }

    if !in_mail {
        return false;
    }

    // ---- Search: Ctrl+E / F3 (Ctrl+F is Forward, as in Outlook) ----
    if (ctrl && !shift && lower == "e") || (key == "F3" && !ctrl) {
        e.prevent_default();
        if let Some(inp) = get_el::<HtmlInputElement>("search-input") {
            let _ = inp.focus();
            inp.select();
        }
        return true;
    }

    // ---- Respond ----
    if ctrl && !alt && lower == "r" && shift {
        if compose_for_active(c, "reply_all") {
            e.prevent_default();
        }
        return true;
    }
    if ctrl && !alt && !shift && lower == "f" {
        e.prevent_default();
        compose_for_active(c, "forward");
        return true;
    }

    // ---- Open / print / save ----
    if (key == "Enter" && !ctrl && !alt) || (ctrl && !shift && !alt && lower == "o") {
        // Enter on a focused button/link activates that control, not the message.
        let on_control = e
            .target()
            .and_then(|t| t.dyn_into::<Element>().ok())
            .map(|el| matches!(el.tag_name().to_ascii_uppercase().as_str(), "BUTTON" | "A"))
            .unwrap_or(false);
        if key == "Enter" && on_control {
            return false;
        }
        let (sid, nid) = {
            let g = c.borrow();
            (g.active_msg_store_id.clone(), g.active_msg_nid)
        };
        if nid.is_some() {
            e.prevent_default();
            open_message_popout(c, sid, nid);
            return true;
        }
        return false;
    }
    if ctrl && !shift && !alt && lower == "p" {
        e.prevent_default();
        if has_msg {
            if let Some(w) = web_sys::window() {
                let _ = w.print();
            }
        }
        return true;
    }
    if key == "F12" {
        e.prevent_default();
        click_id("rib-export-eml");
        return true;
    }

    // ---- Delete / archive / flag / junk / copy ----
    if key == "Delete" && shift && !ctrl {
        e.prevent_default();
        delete_selected_messages_permanently(c);
        return true;
    }
    if ctrl && !shift && !alt && lower == "d" {
        e.prevent_default();
        delete_selected_messages(c);
        return true;
    }
    if key == "Backspace" && !ctrl && !shift && !alt {
        e.prevent_default();
        archive_selected_messages(c);
        return true;
    }
    if key == "Insert" && !ctrl && !shift {
        e.prevent_default();
        let flagged = {
            let g = c.borrow();
            g.active_msg_nid
                .and_then(|n| g.active_messages.iter().find(|r| r.nid == n))
                .map(|r| r.flag_status == 2)
                .unwrap_or(false)
        };
        set_flag_selected(c, if flagged { 0 } else { 2 });
        return true;
    }
    if ctrl && alt && lower == "j" {
        e.prevent_default();
        let (sid, nids) = {
            let g = c.borrow();
            (g.get_effective_target_store_id(), g.get_effective_target_nids())
        };
        if let Some(s) = sid {
            if !nids.is_empty() {
                if shift {
                    perform_not_junk_action(c, s, nids);
                } else {
                    perform_junk_action(c, s, nids, "block_sender", false);
                }
            }
        }
        return true;
    }
    if ctrl && shift && !alt && lower == "y" {
        e.prevent_default();
        let (nids, sid) = {
            let g = c.borrow();
            (g.get_effective_target_nids(), g.get_effective_target_store_id())
        };
        if let Some(s) = sid {
            if !nids.is_empty() {
                open_move_copy_modal(&s, &nids, true);
            }
        }
        return true;
    }

    // ---- Folders ----
    if ctrl && shift && !alt && lower == "i" {
        e.prevent_default();
        let target = {
            let g = c.borrow();
            g.active_store_id.as_deref().and_then(|sid| {
                g.get_store_by_id(sid)
                    .and_then(|s| find_folder_in_store(s, "inbox"))
                    .map(|f| (sid.to_string(), f.nid, f.name))
            })
        };
        if let Some((sid, nid, name)) = target {
            select_folder(c, sid, nid, name);
        }
        return true;
    }
    if ctrl && !shift && !alt && lower == "y" {
        e.prevent_default();
        if let Some(q) = tauri::prompt_dialog("Go to folder (name):", "") {
            match find_folder_for_goto(c, &q) {
                Some((sid, nid, name)) => select_folder(c, sid, nid, name),
                None => set_status(&format!("No folder named \"{}\".", q.trim())),
            }
        }
        return true;
    }
    if ctrl && shift && !alt && lower == "e" {
        e.prevent_default();
        click_id("rib-new-folder");
        return true;
    }
    if key == "F2" && !ctrl && !shift {
        e.prevent_default();
        let target = {
            let g = c.borrow();
            match (g.active_store_id.clone(), g.active_folder_nid) {
                (Some(s), Some(n)) => Some((s, n, g.active_folder_name.clone())),
                _ => None,
            }
        };
        if let Some((s, n, name)) = target {
            prompt_rename_folder(c, s, n, name);
        }
        return true;
    }

    // ---- Reading-pane zoom ----
    if ctrl && !alt && matches!(key.as_str(), "=" | "+" | "-" | "_" | "0") {
        e.prevent_default();
        let cur = c.borrow().reader_zoom as f64;
        let next = match key.as_str() {
            "=" | "+" => cur + 10.0,
            "-" | "_" => cur - 10.0,
            _ => 100.0,
        };
        apply_reader_zoom(c, next, true);
        return true;
    }

    // ---- First / last message ----
    if (key == "Home" || key == "End") && !ctrl && !shift {
        let ordered = get_visible_ordered_row_nids();
        let target = if key == "Home" { ordered.first() } else { ordered.last() };
        let Some(&nid) = target else {
            return false;
        };
        e.prevent_default();
        let sid = {
            let g = c.borrow();
            g.active_messages
                .iter()
                .find(|r| r.nid == nid)
                .map(|r| r.resolved_store_id.clone())
                .filter(|s| !s.is_empty())
                .or_else(|| g.active_store_id.clone())
        };
        {
            let mut g = c.borrow_mut();
            g.checked_nids.clear();
            g.selection_anchor_nid = Some(nid);
        }
        sync_selection_visuals(c);
        open_message(c, sid, nid, false);
        if let Some(list) = get_el::<Element>("message-list") {
            if let Ok(Some(row)) = list.query_selector(&format!(".msg-row[data-msg-nid=\"{nid}\"]")) {
                super::state::scroll_row_into_view(&row);
            }
        }
        return true;
    }

    false
}

// ==================== TAURI BACKEND EVENT LISTENERS ====================

async fn setup_listeners(ctx: &ShellCtx) {
    let _ = tauri::listen_forever("tauri://drag-drop", |ev| {
        if let Some(p) = tauri::decode_event_payload::<DragDropPayload>(&ev) {
            log(
                &format!(
                    "OS Drag & Drop received {} file(s): {}",
                    p.paths.len(),
                    p.paths.join(", ")
                ),
                "ok",
            );
        }
    })
    .await;

    let _ = tauri::listen_forever("second-instance", |ev| {
        let count = tauri::decode_event_payload::<SecondInstancePayload>(&ev)
            .map(|p| if p.count == 0 { 1 } else { p.count })
            .unwrap_or(1);
        if let Some(el) = get_el::<Element>("badge-single") {
            el.set_text_content(Some(&format!("Single-instance: {count}")));
            el.set_class_name("pill-badge pill-ok");
        }
        log(&format!("Single-instance focused main window (#{count})."), "ok");
    })
    .await;

    let _ = tauri::listen_forever("sync-status", |ev| {
        let Some(txt) = tauri::decode_event_payload::<String>(&ev) else {
            return;
        };
        if txt.is_empty() {
            return;
        }
        if txt.starts_with('✓') {
            let now_time = js_sys::Date::new_0()
                .to_locale_time_string("en-US")
                .as_string()
                .unwrap_or_default();
            set_sync_status(&format!("{txt} · {now_time}"));
        } else {
            set_sync_status(&txt);
        }
    })
    .await;

    let _ = tauri::listen_forever("app-log", |ev| {
        if let Some(entry) = tauri::decode_event_payload::<oo_ipc::AppLogEntry>(&ev) {
            append_app_log_entry(&entry);
        }
    })
    .await;

    {
        let c = Rc::clone(ctx);
        let _ = tauri::listen_forever("account-auth-changed", move |_| {
            let cc = Rc::clone(&c);
            spawn_local(async move {
                refresh_accounts_view_async(&cc).await;
            });
        })
        .await;
    }

    {
        let c = Rc::clone(ctx);
        let _ = tauri::listen_forever("store-updated", move |_| {
            let cc = Rc::clone(&c);
            spawn_local(async move {
                refresh_stores_and_messages_async(&cc).await;
            });
        })
        .await;
    }

    {
        let c = Rc::clone(ctx);
        let _ = tauri::listen_forever("compose-sent", move |ev| {
            if let Some(msg) = tauri::decode_event_payload::<String>(&ev) {
                if !msg.is_empty() {
                    log(&msg, "ok");
                }
            }
            let cc = Rc::clone(&c);
            spawn_local(async move {
                refresh_stores_and_messages_async(&cc).await;
            });
        })
        .await;
    }

    {
        let c = Rc::clone(ctx);
        let _ = tauri::listen_forever("accounts-updated", move |_| {
            let cc = Rc::clone(&c);
            spawn_local(async move {
                refresh_accounts_view_async(&cc).await;
                let view = cc.borrow().active_main_view.clone();
                if view == "calendar" {
                    crate::calendar::on_activate();
                } else if view == "people" {
                    crate::people::on_activate();
                }
            });
        })
        .await;
    }

    let _ = tauri::listen_forever("reminders-updated", |ev| {
        let count = tauri::decode_event_payload::<Vec<Value>>(&ev)
            .map(|v| v.len())
            .unwrap_or(0);
        update_reminders_badge(count);
    })
    .await;

    {
        let c = Rc::clone(ctx);
        let _ = tauri::listen_forever("open-calendar-date", move |ev| {
            let iso = tauri::decode_event_payload::<String>(&ev).unwrap_or_default();
            switch_main_view(&c, "calendar");
            if !iso.is_empty() {
                crate::calendar::jump_to_iso_date(iso);
            }
        })
        .await;
    }

    {
        let c = Rc::clone(ctx);
        let _ = tauri::listen_forever("calendar-updated", move |_| {
            if c.borrow().active_main_view == "calendar" {
                crate::calendar::refresh_events();
            }
        })
        .await;
    }

    {
        let c = Rc::clone(ctx);
        let _ = tauri::listen_forever("tray-open-inbox", move |ev| {
            let target_sid = tauri::decode_event_payload::<String>(&ev).unwrap_or_default();
            switch_main_view(&c, "mail");
            let picked = {
                let g = c.borrow();
                let store = if !target_sid.is_empty() {
                    g.get_store_by_id(&target_sid)
                } else {
                    None
                }
                .or_else(|| g.mounted_stores.first());
                store.and_then(|st| {
                    find_folder_in_store(st, "inbox")
                        .or_else(|| {
                            let mut flat = Vec::new();
                            flatten_folders(&st.folders, 0, &mut flat, &st.store_id, st.ipm_root);
                            flat.into_iter().next()
                        })
                        .map(|f| (st.store_id.clone(), f.nid, f.name))
                })
            };
            if let Some((sid, nid, name)) = picked {
                let cc = Rc::clone(&c);
                spawn_local(async move {
                    select_folder_async(&cc, sid, nid, name).await;
                });
            }
        })
        .await;
    }

    {
        let c = Rc::clone(ctx);
        let _ = tauri::listen_forever("tray-sync-now", move |_| {
            let cc = Rc::clone(&c);
            spawn_local(async move {
                trigger_account_sync_async(&cc, None).await;
            });
        })
        .await;
    }
}

// ==================== APPLICATION BOOT ====================

pub fn boot_app(ctx: &ShellCtx) {
    let c = Rc::clone(ctx);
    spawn_local(async move {
        if let Ok(ui) = tauri::invoke_no_args::<UiStateDto>("get_ui_state").await {
            let mut g = c.borrow_mut();
            if !ui.theme.is_empty() {
                g.ui_theme = ui.theme;
            }
            if !ui.list_density.is_empty() {
                g.list_density = ui.list_density;
            }
            if !ui.sort_field.is_empty() {
                g.sort_field = ui.sort_field;
            }
            if !ui.sort_dir.is_empty() {
                g.sort_dir = ui.sort_dir;
            }
            if let Some(gbd) = ui.group_by_date {
                g.group_by_date = gbd;
            }
            if let Some(rz) = ui.reader_zoom.filter(|&z| z > 0) {
                g.reader_zoom = rz;
            }
            g.saved_folders_width = ui.folders_width;
            g.saved_list_width = ui.list_width;
            if !ui.folder_pane_mode.is_empty() {
                g.folder_pane_mode = ui.folder_pane_mode;
            }
            g.list_columns = ui.list_columns;
            g.list_column_widths = ui.list_column_widths;
            g.list_visible_columns = ui.list_visible_columns;
            g.collapsed_stores.clear();
            for s in ui.collapsed_stores {
                g.collapsed_stores.insert(s);
            }
            g.collapsed_folders.clear();
            for f in ui.collapsed_folders {
                g.collapsed_folders.insert(f);
            }
        }

        let (theme, zoom, folder_pane_mode) = {
            let g = c.borrow();
            (
                g.ui_theme.clone(),
                g.reader_zoom as f64,
                g.folder_pane_mode.clone(),
            )
        };
        apply_theme(&c, &theme, false);
        apply_reader_zoom(&c, zoom, false);
        init_resizable_panes(&c);
        apply_folder_pane_mode(&c, &folder_pane_mode, false);
        super::columns::init_column_header(&c);
        super::columns::init_field_chooser(&c);
        super::junk_keyword::init_add_junk_keyword(&c);
        sync_sort_ui(&c);
        sync_filter_tabs_ui(&c);

        if let Ok(env) = tauri::invoke_no_args::<EnvInfo>("get_env_info").await {
            let sess = if env.xdg_session().is_empty() {
                "native"
            } else {
                env.xdg_session()
            };
            set_text(
                "badge-env",
                &format!(
                    "v{} (Rev {}) · {}/{} · openpst-rs {} · {sess}",
                    env.app_version, env.build_revision, env.os, env.arch, env.openpst_version
                ),
            );
            c.borrow_mut().cached_env_info = Some(env);
        }

        setup_listeners(&c).await;
        refresh_app_log_async().await;
        refresh_accounts_view_async(&c).await;

        if let Ok(rems) = tauri::invoke_no_args::<Vec<Value>>("get_reminders").await {
            update_reminders_badge(rems.len());
        }

        // Mount ALL connected accounts + ALL pinned PST files simultaneously.
        match tauri::invoke_no_args::<Vec<MountedStore>>("mount_all_stores").await {
            Ok(stores) => {
                let first_pick = stores.first().and_then(|st| {
                    find_folder_in_store(st, "inbox")
                        .or_else(|| {
                            let mut flat = Vec::new();
                            flatten_folders(&st.folders, 0, &mut flat, &st.store_id, st.ipm_root);
                            flat.into_iter().next()
                        })
                        .map(|f| (st.store_id.clone(), f.nid, f.name))
                });
                let empty = stores.is_empty();
                c.borrow_mut().mounted_stores = stores;
                update_store_metadata(&c);
                crate::main_dialogs::refresh_backstage_info_header();
                render_folder_tree(&c);
                if !empty {
                    if let Some((sid, nid, name)) = first_pick {
                        select_folder_async(&c, sid, nid, name).await;
                    }
                } else {
                    open_sample_pst_async(&c).await;
                }
            }
            Err(e) => {
                log(&format!("Startup store mount warning: {e}"), "warn");
                open_sample_pst_async(&c).await;
            }
        }
    });
}
