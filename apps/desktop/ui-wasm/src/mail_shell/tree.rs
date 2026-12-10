//! Multi-store folder tree rendering, store/folder collapse persistence, folder selection,
//! auto-spam check, and folder CRUD prompts (New / Rename / Delete / Mark All Read / Empty Trash).

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen_futures::spawn_local;
use serde::{Deserialize, Serialize};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlButtonElement, HtmlElement, MouseEvent, PointerEvent};

use crate::main_dialogs::{doc, get_el, set_hidden, set_input_val};
use crate::mail_shell::actions::{open_sample_pst, trigger_account_sync};
use crate::mail_shell::drag::{begin_folder_reorder_drag, begin_store_reorder_drag};
use crate::mail_shell::list::{
    render_message_list, run_search, update_load_more_bar, update_spam_info_bar,
};
use crate::mail_shell::reader::{clear_reading_pane, run_verify_pst, show_folder_properties};
use crate::mail_shell::state::{
    find_folder_in_store, flatten_folders, log, open_backstage, open_context_menu_at,
    save_collapsed_folders, save_collapsed_stores, set_status, update_store_metadata, ArrangeOpts,
    ArrangedMessagesResp, MenuItem, MessageRow, MountedStore, ShellCtx,
};
use crate::tauri::{self, ClosureBag};

thread_local! {
    static TREE_CLOSURES: RefCell<ClosureBag> = RefCell::new(ClosureBag::default());
}

fn retain_tree_closure<T: 'static>(cb: T) {
    TREE_CLOSURES.with(|b| b.borrow_mut().push(cb));
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StoreIdArg {
    store_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GetArrangedArgs {
    store_id: String,
    folder_nid: u32,
    folder_name: Option<String>,
    opts: ArrangeOpts,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SpamCheckArgs {
    store_id: String,
    folder_nid: u32,
    folder_role: String,
    force: bool,
}

#[derive(Deserialize)]
struct SpamHitDto {
    #[serde(default)]
    nid: u32,
    #[serde(default)]
    reason: String,
}

#[derive(Deserialize)]
struct SpamCheckResp {
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    scanned: u32,
    #[serde(default)]
    hits: Vec<SpamHitDto>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CreateFolderArgs {
    store_id: String,
    parent_nid: Option<u32>,
    name: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RenameFolderArgs {
    store_id: String,
    folder_nid: u32,
    new_name: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DeleteFolderArgs {
    store_id: String,
    folder_nid: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EmptyDeletedArgs {
    store_id: String,
    folder_nid: u32,
    confirmed: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GetMessagesArgs {
    store_id: String,
    folder_nid: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SetMsgStateArgs {
    store_id: String,
    msg_nids: Vec<u32>,
    read: Option<bool>,
    flag: Option<u32>,
}

#[derive(Deserialize)]
struct OpResult {
    #[serde(default)]
    ok: bool,
    #[serde(default)]
    message: String,
}

pub fn toggle_folder_collapsed(ctx: &ShellCtx, store_id: &str, nid: u32) {
    let key = format!("{store_id}|{nid}");
    {
        let mut g = ctx.borrow_mut();
        if !g.collapsed_folders.remove(&key) {
            g.collapsed_folders.insert(key);
        }
    }
    save_collapsed_folders(ctx);
    render_folder_tree(ctx);
}

pub fn set_all_folders_collapsed(ctx: &ShellCtx, store: &MountedStore, collapsed: bool) {
    let mut flat = Vec::new();
    flatten_folders(&store.folders, 0, &mut flat, &store.store_id, store.ipm_root);
    {
        let mut g = ctx.borrow_mut();
        for f in flat {
            let key = format!("{}|{}", store.store_id, f.nid);
            if collapsed && f.has_children {
                g.collapsed_folders.insert(key);
            } else {
                g.collapsed_folders.remove(&key);
            }
        }
    }
    save_collapsed_folders(ctx);
    render_folder_tree(ctx);
}

fn detach_store_action(ctx: &ShellCtx, store_id: String) {
    let ctx_c = Rc::clone(ctx);
    spawn_local(async move {
        match tauri::invoke::<_, String>(
            "detach_store",
            &StoreIdArg {
                store_id: store_id.clone(),
            },
        )
        .await
        {
            Ok(msg) => {
                log(&msg, "ok");
                let was_active = ctx_c.borrow().active_store_id.as_deref() == Some(store_id.as_str());
                if was_active {
                    {
                        let mut g = ctx_c.borrow_mut();
                        g.active_store_id = None;
                        g.active_folder_nid = None;
                        g.active_messages.clear();
                    }
                    clear_reading_pane(&ctx_c);
                }
                refresh_mounted_stores(&ctx_c, true);
            }
            Err(err) => log(&format!("Close PST failed: {err}"), "err"),
        }
    });
}

pub fn render_folder_tree(ctx: &ShellCtx) {
    let (Some(tree), Some(d)) = (get_el::<Element>("folder-tree"), doc()) else {
        return;
    };
    tree.set_inner_html("");
    TREE_CLOSURES.with(|b| b.borrow_mut().clear_deferred());

    let (stores, active_sid, active_fnid, collapsed_stores, collapsed_folders) = {
        let g = ctx.borrow();
        (
            g.mounted_stores.clone(),
            g.active_store_id.clone(),
            g.active_folder_nid,
            g.collapsed_stores.clone(),
            g.collapsed_folders.clone(),
        )
    };

    if stores.is_empty() {
        tree.set_inner_html(
            "<div class=\"empty-state\"><p>No mailbox loaded yet.</p><div style=\"display:flex;flex-direction:column;gap:6px;margin-top:8px;\"><button id=\"btn-empty-sample-dyn\" class=\"btn btn-primary\">Open Sample Mailbox</button><button id=\"btn-empty-file-dyn\" class=\"btn\">Add Account / Open PST…</button></div></div>",
        );
        if let Some(b) = get_el::<Element>("btn-empty-sample-dyn") {
            let c = Rc::clone(ctx);
            let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_| open_sample_pst(&c));
            let _ = b.add_event_listener_with_callback("click", cb.as_ref().unchecked_ref());
            retain_tree_closure(cb);
        }
        if let Some(b) = get_el::<Element>("btn-empty-file-dyn") {
            let c = Rc::clone(ctx);
            let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_| open_backstage(&c, "accounts"));
            let _ = b.add_event_listener_with_callback("click", cb.as_ref().unchecked_ref());
            retain_tree_closure(cb);
        }
        return;
    }

    for store in stores {
        let is_collapsed = collapsed_stores.contains(&store.store_id);
        let is_active_store = active_sid.as_deref() == Some(store.store_id.as_str());
        let is_root_selected = is_active_store && active_fnid.is_none();

        let Ok(root_el) = d.create_element("div") else {
            continue;
        };
        let mut root_cls = String::from("store-root-row");
        if is_active_store {
            root_cls.push_str(" active-store");
        }
        if is_root_selected {
            root_cls.push_str(" selected-root");
        }
        root_el.set_class_name(&root_cls);
        let _ = root_el.set_attribute("data-store-id", &store.store_id);
        let _ = root_el.set_attribute(
            "title",
            &format!(
                "{} — click to select; click arrow to expand/collapse",
                store.display_name
            ),
        );

        // Chevron
        if let Ok(chev) = d.create_element("span") {
            chev.set_class_name(if is_collapsed {
                "chevron tree-arrow collapsed"
            } else {
                "chevron tree-arrow"
            });
            let _ = chev.set_attribute(
                "title",
                if is_collapsed {
                    "Expand mailbox folders"
                } else {
                    "Collapse mailbox folders"
                },
            );
            let c = Rc::clone(ctx);
            let sid = store.store_id.clone();
            let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |e: MouseEvent| {
                e.stop_propagation();
                {
                    let mut g = c.borrow_mut();
                    if !g.collapsed_stores.remove(&sid) {
                        g.collapsed_stores.insert(sid.clone());
                    }
                }
                save_collapsed_stores(&c);
                render_folder_tree(&c);
            });
            let _ = chev.add_event_listener_with_callback("click", cb.as_ref().unchecked_ref());
            retain_tree_closure(cb);
            let _ = root_el.append_child(&chev);
        }

        // Store display name
        if let Ok(lbl) = d.create_element("span") {
            lbl.set_class_name("folder-name");
            lbl.set_text_content(Some(&store.display_name));
            let _ = root_el.append_child(&lbl);
        }

        if store.kind == "pst" || store.kind == "sample" {
            if let Ok(badge) = d.create_element("span") {
                badge.set_class_name("store-root-badge");
                badge.set_text_content(Some(if store.kind == "pst" { "PST" } else { "Sample" }));
                let _ = root_el.append_child(&badge);
            }
            if let Ok(b_el) = d.create_element("button") {
                if let Ok(btn) = b_el.dyn_into::<HtmlButtonElement>() {
                    btn.set_type("button");
                    btn.set_class_name("store-detach-btn");
                    btn.set_title(&format!(
                        "Close '{}' from folder tree (file kept on disk)",
                        store.display_name
                    ));
                    btn.set_text_content(Some("✕"));
                    let c = Rc::clone(ctx);
                    let sid = store.store_id.clone();
                    let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |e: MouseEvent| {
                        e.stop_propagation();
                        detach_store_action(&c, sid.clone());
                    });
                    let _ = btn.add_event_listener_with_callback("click", cb.as_ref().unchecked_ref());
                    retain_tree_closure(cb);
                    let _ = root_el.append_child(&btn);
                }
            }
        }

        // Pointer drag to reorder stores
        {
            let c = Rc::clone(ctx);
            let st_c = store.clone();
            let el_c = root_el.clone();
            let cb = Closure::<dyn FnMut(PointerEvent)>::new(move |e: PointerEvent| {
                begin_store_reorder_drag(&c, &e, &st_c, &el_c);
            });
            let _ = root_el.add_event_listener_with_callback("pointerdown", cb.as_ref().unchecked_ref());
            retain_tree_closure(cb);
        }

        // Root click -> select top-level root
        {
            let c = Rc::clone(ctx);
            let st_c = store.clone();
            let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_| {
                if js_sys::Date::now() < c.borrow().suppress_next_root_click_until {
                    return;
                }
                {
                    let mut g = c.borrow_mut();
                    g.active_store_id = Some(st_c.store_id.clone());
                    g.active_folder_nid = None;
                    g.active_folder_name = st_c.display_name.clone();
                    g.active_messages.clear();
                    g.checked_nids.clear();
                }
                clear_reading_pane(&c);
                let sid_call = st_c.store_id.clone();
                spawn_local(async move {
                    let _ = tauri::invoke_unit("set_active_store", &StoreIdArg { store_id: sid_call }).await;
                });
                update_store_metadata(&c);
                render_folder_tree(&c);
                render_message_list(&c, None);
                let status_msg = if st_c.writable {
                    format!(
                        "Selected \"{}\" — click Folder → New Folder (or right-click) to create a top-level folder.",
                        st_c.display_name
                    )
                } else {
                    format!(
                        "Selected \"{}\" (read-only — enable editing in Account Settings → Data Files to create folders).",
                        st_c.display_name
                    )
                };
                set_status(&status_msg);
            });
            let _ = root_el.add_event_listener_with_callback("click", cb.as_ref().unchecked_ref());
            retain_tree_closure(cb);
        }

        // Root dblclick -> toggle collapse
        {
            let c = Rc::clone(ctx);
            let sid = store.store_id.clone();
            let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |e: MouseEvent| {
                e.stop_propagation();
                {
                    let mut g = c.borrow_mut();
                    if !g.collapsed_stores.remove(&sid) {
                        g.collapsed_stores.insert(sid.clone());
                    }
                }
                save_collapsed_stores(&c);
                render_folder_tree(&c);
            });
            let _ = root_el.add_event_listener_with_callback("dblclick", cb.as_ref().unchecked_ref());
            retain_tree_closure(cb);
        }

        // Root contextmenu
        {
            let c = Rc::clone(ctx);
            let st_c = store.clone();
            let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |e: MouseEvent| {
                e.prevent_default();
                e.stop_propagation();
                let is_col = c.borrow().collapsed_stores.contains(&st_c.store_id);
                let c1 = Rc::clone(&c);
                let sid1 = st_c.store_id.clone();
                let c2 = Rc::clone(&c);
                let st2 = st_c.clone();
                let c3 = Rc::clone(&c);
                let st3 = st_c.clone();

                let mut items = vec![
                    MenuItem::action(
                        if is_col { "Expand Mailbox" } else { "Collapse Mailbox" },
                        move || {
                            {
                                let mut g = c1.borrow_mut();
                                if !g.collapsed_stores.remove(&sid1) {
                                    g.collapsed_stores.insert(sid1.clone());
                                }
                            }
                            save_collapsed_stores(&c1);
                            render_folder_tree(&c1);
                        },
                    ),
                    MenuItem::action("Expand All Folders", move || {
                        c2.borrow_mut().collapsed_stores.remove(&st2.store_id);
                        save_collapsed_stores(&c2);
                        set_all_folders_collapsed(&c2, &st2, false);
                    }),
                    MenuItem::action("Collapse All Folders", move || {
                        set_all_folders_collapsed(&c3, &st3, true);
                    }),
                ];
                if st_c.kind == "account" {
                    if let Some(aid) = st_c.account_id.clone() {
                        let c_s = Rc::clone(&c);
                        items.push(MenuItem::action("Sync Account Now", move || {
                            trigger_account_sync(&c_s, Some(aid.clone()));
                        }));
                    }
                }
                if st_c.writable {
                    let c_nf = Rc::clone(&c);
                    let sid_nf = st_c.store_id.clone();
                    items.push(MenuItem::action("New Top-Level Folder…", move || {
                        prompt_create_folder(&c_nf, Some(sid_nf.clone()), None);
                    }));
                }
                items.push(MenuItem::sep());
                {
                    let c_v = Rc::clone(&c);
                    let sid_v = st_c.store_id.clone();
                    items.push(MenuItem::action("Verify PST Integrity", move || {
                        run_verify_pst(&c_v, Some(sid_v.clone()));
                    }));
                }
                if st_c.kind == "pst" || st_c.kind == "sample" {
                    items.push(MenuItem::sep());
                    let c_d = Rc::clone(&c);
                    let sid_d = st_c.store_id.clone();
                    items.push(
                        MenuItem::action(format!("Close \"{}\"", st_c.display_name), move || {
                            detach_store_action(&c_d, sid_d.clone());
                        })
                        .danger(),
                    );
                }
                open_context_menu_at(e.client_x() as f64, e.client_y() as f64, items);
            });
            let _ = root_el
                .add_event_listener_with_callback("contextmenu", cb.as_ref().unchecked_ref());
            retain_tree_closure(cb);
        }

        let _ = tree.append_child(&root_el);

        if !is_collapsed {
            let mut flat = Vec::new();
            flatten_folders(&store.folders, 0, &mut flat, &store.store_id, store.ipm_root);
            let mut hide_below_depth: Option<usize> = None;

            for f in flat {
                if let Some(d_hide) = hide_below_depth {
                    if f.depth > d_hide {
                        continue;
                    }
                    hide_below_depth = None;
                }
                let folder_key = format!("{}|{}", store.store_id, f.nid);
                let folder_collapsed = f.has_children && collapsed_folders.contains(&folder_key);
                if folder_collapsed {
                    hide_below_depth = Some(f.depth);
                }

                let Ok(row) = d.create_element("div") else {
                    continue;
                };
                let has_unread = f.unread_count > 0;
                let is_active = is_active_store && active_fnid == Some(f.nid);
                let mut cls = String::from("folder-row");
                if is_active {
                    cls.push_str(" active");
                }
                if has_unread {
                    cls.push_str(" has-unread");
                }
                row.set_class_name(&cls);
                if let Ok(h) = row.clone().dyn_into::<HtmlElement>() {
                    let _ = h
                        .style()
                        .set_property("padding-left", &format!("{}px", 10 + f.depth * 14));
                }
                let _ = row.set_attribute("data-store-id", &store.store_id);
                let _ = row.set_attribute("data-folder-nid", &f.nid.to_string());
                let _ = row.set_attribute("data-folder-name", &f.name);
                let _ = row.set_attribute("data-parent-key", &f.parent_key);
                let _ = row.set_attribute("data-child-key", &f.child_key);
                let _ = row.set_attribute(
                    "title",
                    &format!("{} — drag to reorder sibling folders, or drop messages here", f.name),
                );

                // Folder chevron
                if let Ok(fchev) = d.create_element("span") {
                    let mut ccls = String::from("folder-chevron");
                    if f.has_children {
                        ccls.push_str(" tree-arrow");
                        if folder_collapsed {
                            ccls.push_str(" collapsed");
                        }
                        let _ = fchev.set_attribute(
                            "title",
                            if folder_collapsed {
                                "Expand subfolders"
                            } else {
                                "Collapse subfolders"
                            },
                        );
                        let stop_pd = Closure::<dyn FnMut(PointerEvent)>::new(|e: PointerEvent| {
                            e.stop_propagation();
                        });
                        let _ = fchev.add_event_listener_with_callback(
                            "pointerdown",
                            stop_pd.as_ref().unchecked_ref(),
                        );
                        retain_tree_closure(stop_pd);

                        let c = Rc::clone(ctx);
                        let sid = store.store_id.clone();
                        let fnid = f.nid;
                        let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |e: MouseEvent| {
                            e.stop_propagation();
                            toggle_folder_collapsed(&c, &sid, fnid);
                        });
                        let _ = fchev.add_event_listener_with_callback(
                            "click",
                            cb.as_ref().unchecked_ref(),
                        );
                        retain_tree_closure(cb);
                    }
                    fchev.set_class_name(&ccls);
                    let _ = row.append_child(&fchev);
                }

                if let Ok(name_el) = d.create_element("span") {
                    name_el.set_class_name("folder-name");
                    name_el.set_text_content(Some(&f.name));
                    let _ = row.append_child(&name_el);
                }
                if has_unread {
                    if let Ok(un_el) = d.create_element("span") {
                        un_el.set_class_name("folder-unread");
                        un_el.set_text_content(Some(&f.unread_count.to_string()));
                        let _ = row.append_child(&un_el);
                    }
                }

                // Drag reorder
                {
                    let c = Rc::clone(ctx);
                    let fc = f.clone();
                    let row_c = row.clone();
                    let cb = Closure::<dyn FnMut(PointerEvent)>::new(move |e: PointerEvent| {
                        begin_folder_reorder_drag(&c, &e, &fc, &row_c);
                    });
                    let _ = row
                        .add_event_listener_with_callback("pointerdown", cb.as_ref().unchecked_ref());
                    retain_tree_closure(cb);
                }

                // Click select folder
                {
                    let c = Rc::clone(ctx);
                    let sid = store.store_id.clone();
                    let fnid = f.nid;
                    let fname = f.name.clone();
                    let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_| {
                        if js_sys::Date::now() < c.borrow().suppress_next_folder_click_until {
                            return;
                        }
                        select_folder(&c, sid.clone(), fnid, fname.clone());
                    });
                    let _ = row.add_event_listener_with_callback("click", cb.as_ref().unchecked_ref());
                    retain_tree_closure(cb);
                }

                // Dblclick toggle collapse
                if f.has_children {
                    let c = Rc::clone(ctx);
                    let sid = store.store_id.clone();
                    let fnid = f.nid;
                    let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |e: MouseEvent| {
                        e.stop_propagation();
                        toggle_folder_collapsed(&c, &sid, fnid);
                    });
                    let _ = row.add_event_listener_with_callback("dblclick", cb.as_ref().unchecked_ref());
                    retain_tree_closure(cb);
                }

                // Context menu
                {
                    let c = Rc::clone(ctx);
                    let sid = store.store_id.clone();
                    let writable = store.writable;
                    let fnid = f.nid;
                    let fname = f.name.clone();
                    let has_ch = f.has_children;
                    let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |e: MouseEvent| {
                        e.prevent_default();
                        e.stop_propagation();
                        let lower = fname.to_ascii_lowercase();
                        let is_trash = lower == "deleted items" || lower == "trash";
                        let mut items: Vec<MenuItem> = Vec::new();
                        if has_ch {
                            let c0 = Rc::clone(&c);
                            let s0 = sid.clone();
                            items.push(MenuItem::action(
                                if folder_collapsed {
                                    "Expand Folder"
                                } else {
                                    "Collapse Folder"
                                },
                                move || toggle_folder_collapsed(&c0, &s0, fnid),
                            ));
                            items.push(MenuItem::sep());
                        }
                        let c1 = Rc::clone(&c);
                        let s1 = sid.clone();
                        let c2 = Rc::clone(&c);
                        let s2 = sid.clone();
                        let fn2 = fname.clone();
                        let c3 = Rc::clone(&c);
                        let s3 = sid.clone();
                        let fn3 = fname.clone();
                        let c4 = Rc::clone(&c);
                        let s4 = sid.clone();
                        items.push(
                            MenuItem::action("New Subfolder…", move || {
                                prompt_create_folder(&c1, Some(s1.clone()), Some(fnid));
                            })
                            .disabled(!writable),
                        );
                        items.push(
                            MenuItem::action("Rename Folder…", move || {
                                prompt_rename_folder(&c2, s2.clone(), fnid, fn2.clone());
                            })
                            .disabled(!writable),
                        );
                        items.push(
                            MenuItem::action("Delete Folder", move || {
                                confirm_delete_folder(&c3, s3.clone(), fnid, fn3.clone());
                            })
                            .disabled(!writable)
                            .danger(),
                        );
                        items.push(MenuItem::sep());
                        items.push(
                            MenuItem::action("Mark All as Read", move || {
                                mark_folder_all_read(&c4, Some(s4.clone()), Some(fnid));
                            })
                            .disabled(!writable),
                        );
                        if is_trash {
                            let c5 = Rc::clone(&c);
                            let s5 = sid.clone();
                            let fn5 = fname.clone();
                            items.push(
                                MenuItem::action(format!("Empty \"{fname}\"…"), move || {
                                    confirm_empty_deleted_items(&c5, s5.clone(), fnid, fn5.clone());
                                })
                                .disabled(!writable)
                                .danger(),
                            );
                        }
                        items.push(MenuItem::sep());
                        let c6 = Rc::clone(&c);
                        let s6 = sid.clone();
                        items.push(MenuItem::action("Properties…", move || {
                            show_folder_properties(&c6, s6.clone(), fnid);
                        }));
                        open_context_menu_at(e.client_x() as f64, e.client_y() as f64, items);
                    });
                    let _ = row
                        .add_event_listener_with_callback("contextmenu", cb.as_ref().unchecked_ref());
                    retain_tree_closure(cb);
                }

                let _ = tree.append_child(&row);
            }
        }
    }
}

pub async fn refresh_mounted_stores_async(ctx: &ShellCtx, auto_select_if_none: bool) {
    if let Ok(stores) = tauri::invoke_no_args::<Vec<MountedStore>>("list_mounted_stores").await {
        ctx.borrow_mut().mounted_stores = stores;
        update_store_metadata(ctx);
        render_folder_tree(ctx);

        let should_auto = {
            let g = ctx.borrow();
            auto_select_if_none
                && (g.active_store_id.is_none() || g.active_folder_nid.is_none())
                && !g.mounted_stores.is_empty()
        };
        if should_auto {
            let target = {
                let g = ctx.borrow();
                g.mounted_stores.first().and_then(|s| {
                    find_folder_in_store(s, "inbox")
                        .or_else(|| {
                            let mut fl = Vec::new();
                            flatten_folders(&s.folders, 0, &mut fl, &s.store_id, s.ipm_root);
                            fl.into_iter().next()
                        })
                        .map(|f| (s.store_id.clone(), f.nid, f.name))
                })
            };
            if let Some((sid, nid, name)) = target {
                select_folder_async(ctx, sid, nid, name).await;
            }
        }
    }
}

pub fn refresh_mounted_stores(ctx: &ShellCtx, auto_select_if_none: bool) {
    let c = Rc::clone(ctx);
    spawn_local(async move {
        refresh_mounted_stores_async(&c, auto_select_if_none).await;
    });
}

pub async fn maybe_run_auto_spam_check_async(
    ctx: &ShellCtx,
    store_id: String,
    folder_nid: u32,
    folder_name: String,
    force: bool,
) {
    let role = {
        let g = ctx.borrow();
        let Some(r) = g.active_folder_junk_role.clone() else {
            return;
        };
        let is_acct = g
            .get_store_by_id(&store_id)
            .map(|s| s.kind == "account")
            .unwrap_or(false);
        if !is_acct {
            return;
        }
        r
    };
    match tauri::invoke::<_, SpamCheckResp>(
        "run_inbox_spam_check",
        &SpamCheckArgs {
            store_id: store_id.clone(),
            folder_nid,
            folder_role: role,
            force,
        },
    )
    .await
    {
        Ok(res) => {
            {
                let g = ctx.borrow();
                if g.active_store_id.as_deref() != Some(store_id.as_str())
                    || g.active_folder_nid != Some(folder_nid)
                {
                    return;
                }
            }
            if !res.enabled {
                return;
            }
            {
                let mut g = ctx.borrow_mut();
                let prev: Vec<u32> = g.spam_hit_nids.iter().copied().collect();
                for nid in prev {
                    g.checked_nids.remove(&nid);
                }
                g.spam_hit_nids.clear();
                g.spam_hit_reasons.clear();
                for hit in &res.hits {
                    g.spam_hit_nids.insert(hit.nid);
                    g.spam_hit_reasons.insert(
                        hit.nid,
                        if hit.reason.is_empty() {
                            "Matched Junk Cleaner rule".to_string()
                        } else {
                            hit.reason.clone()
                        },
                    );
                    g.checked_nids.insert(hit.nid);
                }
            }
            update_spam_info_bar(ctx);
            render_message_list(ctx, None);
            if force {
                let n = res.hits.len();
                log(
                    &format!(
                        "Spam check ({folder_name}): {n} flagged among newest {} message(s).",
                        res.scanned
                    ),
                    if n > 0 { "warn" } else { "ok" },
                );
            }
        }
        Err(e) => {
            if force {
                log(&format!("Spam check failed: {e}"), "err");
            }
        }
    }
}

pub fn maybe_run_auto_spam_check(
    ctx: &ShellCtx,
    store_id: String,
    folder_nid: u32,
    folder_name: String,
    force: bool,
) {
    let c = Rc::clone(ctx);
    spawn_local(async move {
        maybe_run_auto_spam_check_async(&c, store_id, folder_nid, folder_name, force).await;
    });
}

pub async fn load_folder_messages_async(ctx: &ShellCtx, store_id: String, folder_nid: u32) {
    let (folder_name, opts) = {
        let g = ctx.borrow();
        (
            if g.active_folder_name.is_empty() {
                None
            } else {
                Some(g.active_folder_name.clone())
            },
            g.current_arrange_opts(),
        )
    };
    match tauri::invoke::<_, ArrangedMessagesResp>(
        "get_arranged_messages",
        &GetArrangedArgs {
            store_id: store_id.clone(),
            folder_nid,
            folder_name,
            opts,
        },
    )
    .await
    {
        Ok(mut res) => {
            for r in &mut res.rows {
                r.resolved_store_id = r
                    .store_id
                    .clone()
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| store_id.clone());
            }
            let count = res.rows.len();
            let (store_prefix, fname) = {
                let mut g = ctx.borrow_mut();
                g.active_folder_junk_role = res.junk_role;
                g.active_messages = res.rows;
                let sp = g
                    .get_store_by_id(&store_id)
                    .map(|s| format!("{} / ", s.display_name))
                    .unwrap_or_default();
                let fnm = if g.active_folder_name.is_empty() {
                    "folder".to_string()
                } else {
                    g.active_folder_name.clone()
                };
                (sp, fnm)
            };
            render_message_list(ctx, Some(res.arranged));
            update_load_more_bar(ctx);
            set_status(&format!("Loaded {count} item(s) in {store_prefix}{fname}."));
        }
        Err(e) => log(&format!("Failed loading messages: {e}"), "err"),
    }
}

pub async fn select_folder_async(
    ctx: &ShellCtx,
    store_id: String,
    folder_nid: u32,
    folder_name: String,
) {
    {
        let mut g = ctx.borrow_mut();
        g.active_store_id = Some(store_id.clone());
        g.active_folder_nid = Some(folder_nid);
        g.active_folder_name = folder_name.clone();
        g.active_search_query.clear();
        g.checked_nids.clear();
        g.spam_hit_nids.clear();
        g.spam_hit_reasons.clear();
        g.selection_anchor_nid = None;
    }
    set_input_val("search-input", "");
    set_hidden("btn-search-clear", true);
    update_spam_info_bar(ctx);
    update_store_metadata(ctx);
    render_folder_tree(ctx);

    let sid_call = store_id.clone();
    spawn_local(async move {
        let _ = tauri::invoke_unit("set_active_store", &StoreIdArg { store_id: sid_call }).await;
    });

    load_folder_messages_async(ctx, store_id.clone(), folder_nid).await;
    maybe_run_auto_spam_check(ctx, store_id, folder_nid, folder_name, false);
}

pub fn select_folder(ctx: &ShellCtx, store_id: String, folder_nid: u32, folder_name: String) {
    let c = Rc::clone(ctx);
    spawn_local(async move {
        select_folder_async(&c, store_id, folder_nid, folder_name).await;
    });
}

pub async fn refresh_stores_and_messages_async(ctx: &ShellCtx) {
    refresh_mounted_stores_async(ctx, false).await;
    let (search_q, sid, fnid) = {
        let g = ctx.borrow();
        (
            g.active_search_query.clone(),
            g.active_store_id.clone(),
            g.active_folder_nid,
        )
    };
    if !search_q.is_empty() {
        run_search(ctx);
    } else if let (Some(s), Some(n)) = (sid, fnid) {
        load_folder_messages_async(ctx, s, n).await;
    }
}

pub fn refresh_stores_and_messages(ctx: &ShellCtx) {
    let c = Rc::clone(ctx);
    spawn_local(async move {
        refresh_stores_and_messages_async(&c).await;
    });
}

// ==================== FOLDER CRUD PROMPTS ====================

pub fn prompt_create_folder(ctx: &ShellCtx, store_id: Option<String>, parent_nid: Option<u32>) {
    let sid = store_id.or_else(|| ctx.borrow().active_store_id.clone());
    let Some(sid) = sid else {
        log("Select a mailbox, PST, or folder first.", "warn");
        return;
    };
    let (writable, store_name, active_fname) = {
        let g = ctx.borrow();
        let st = g.get_store_by_id(&sid);
        (
            st.map(|s| s.writable).unwrap_or(true),
            st.map(|s| s.display_name.clone())
                .unwrap_or_else(|| "mailbox".to_string()),
            g.active_folder_name.clone(),
        )
    };
    if !writable {
        log(
            &format!(
                "\"{store_name}\" is read-only. Enable editing in Account Settings → Data Files → Settings first."
            ),
            "warn",
        );
        return;
    }
    let prompt_lbl = if parent_nid.is_some() {
        let p = if active_fname.is_empty() {
            "selected folder"
        } else {
            &active_fname
        };
        format!("New subfolder inside \"{p}\":")
    } else {
        format!("New top-level folder inside \"{store_name}\":")
    };
    let Some(raw) = tauri::prompt_dialog(&prompt_lbl, "") else {
        return;
    };
    let name = raw.trim().to_string();
    if name.is_empty() {
        return;
    }
    let c = Rc::clone(ctx);
    spawn_local(async move {
        match tauri::invoke::<_, OpResult>(
            "create_folder",
            &CreateFolderArgs {
                store_id: sid.clone(),
                parent_nid,
                name,
            },
        )
        .await
        {
            Ok(res) => {
                log(&res.message, if res.ok { "ok" } else { "warn" });
                if res.ok {
                    c.borrow_mut().collapsed_stores.remove(&sid);
                    save_collapsed_stores(&c);
                    refresh_mounted_stores_async(&c, false).await;
                }
            }
            Err(e) => log(&format!("Create folder failed: {e}"), "err"),
        }
    });
}

pub fn prompt_rename_folder(ctx: &ShellCtx, store_id: String, folder_nid: u32, current_name: String) {
    let Some(raw) = tauri::prompt_dialog("Rename folder to:", &current_name) else {
        return;
    };
    let next = raw.trim().to_string();
    if next.is_empty() || next == current_name {
        return;
    }
    let c = Rc::clone(ctx);
    spawn_local(async move {
        match tauri::invoke::<_, OpResult>(
            "rename_folder",
            &RenameFolderArgs {
                store_id: store_id.clone(),
                folder_nid,
                new_name: next.clone(),
            },
        )
        .await
        {
            Ok(res) => {
                log(&res.message, if res.ok { "ok" } else { "warn" });
                if res.ok {
                    {
                        let mut g = c.borrow_mut();
                        if g.active_store_id.as_deref() == Some(store_id.as_str())
                            && g.active_folder_nid == Some(folder_nid)
                        {
                            g.active_folder_name = next;
                        }
                    }
                    refresh_mounted_stores_async(&c, false).await;
                }
            }
            Err(e) => log(&format!("Rename folder failed: {e}"), "err"),
        }
    });
}

pub fn confirm_delete_folder(ctx: &ShellCtx, store_id: String, folder_nid: u32, folder_name: String) {
    if !tauri::confirm_dialog(&format!("Delete folder \"{folder_name}\"?")) {
        return;
    }
    let c = Rc::clone(ctx);
    spawn_local(async move {
        match tauri::invoke::<_, OpResult>(
            "delete_folder",
            &DeleteFolderArgs {
                store_id: store_id.clone(),
                folder_nid,
            },
        )
        .await
        {
            Ok(res) => {
                log(&res.message, if res.ok { "ok" } else { "warn" });
                if res.ok {
                    let was_active = {
                        let g = c.borrow();
                        g.active_store_id.as_deref() == Some(store_id.as_str())
                            && g.active_folder_nid == Some(folder_nid)
                    };
                    if was_active {
                        {
                            let mut g = c.borrow_mut();
                            g.active_folder_nid = None;
                            g.active_messages.clear();
                        }
                        clear_reading_pane(&c);
                    }
                    refresh_mounted_stores_async(&c, true).await;
                }
            }
            Err(e) => log(&format!("Delete folder failed: {e}"), "err"),
        }
    });
}

pub fn mark_folder_all_read(ctx: &ShellCtx, store_id: Option<String>, folder_nid: Option<u32>) {
    let (sid, fnid) = {
        let g = ctx.borrow();
        (
            store_id.or_else(|| g.active_store_id.clone()),
            folder_nid.or(g.active_folder_nid),
        )
    };
    let (Some(sid), Some(fnid)) = (sid, fnid) else {
        return;
    };
    let c = Rc::clone(ctx);
    spawn_local(async move {
        let is_active = {
            let g = c.borrow();
            g.active_store_id.as_deref() == Some(sid.as_str()) && g.active_folder_nid == Some(fnid)
        };
        let rows: Vec<MessageRow> = if is_active {
            c.borrow().active_messages.clone()
        } else {
            tauri::invoke::<_, Vec<MessageRow>>(
                "get_messages",
                &GetMessagesArgs {
                    store_id: sid.clone(),
                    folder_nid: fnid,
                },
            )
            .await
            .unwrap_or_default()
        };
        let unread_nids: Vec<u32> = rows
            .iter()
            .filter(|r| r.is_unread())
            .map(|r| r.nid)
            .collect();
        if unread_nids.is_empty() {
            set_status("No unread messages in folder.");
            return;
        }
        match tauri::invoke::<_, OpResult>(
            "set_message_state",
            &SetMsgStateArgs {
                store_id: sid,
                msg_nids: unread_nids,
                read: Some(true),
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
            Err(e) => log(&format!("Mark all read failed: {e}"), "err"),
        }
    });
}

pub fn confirm_empty_deleted_items(
    ctx: &ShellCtx,
    store_id: String,
    folder_nid: u32,
    folder_name: String,
) {
    if !tauri::confirm_dialog(&format!(
        "Permanently delete ALL items in \"{folder_name}\"?\n\nThis cannot be undone."
    )) {
        return;
    }
    set_status(&format!("Emptying \"{folder_name}\"…"));
    let c = Rc::clone(ctx);
    spawn_local(async move {
        match tauri::invoke::<_, OpResult>(
            "empty_deleted_items",
            &EmptyDeletedArgs {
                store_id: store_id.clone(),
                folder_nid,
                confirmed: true,
            },
        )
        .await
        {
            Ok(res) => {
                log(&res.message, if res.ok { "ok" } else { "warn" });
                if res.ok {
                    let was_active = {
                        let g = c.borrow();
                        g.active_store_id.as_deref() == Some(store_id.as_str())
                            && g.active_folder_nid == Some(folder_nid)
                    };
                    if was_active {
                        clear_reading_pane(&c);
                    }
                    refresh_stores_and_messages_async(&c).await;
                }
            }
            Err(e) => log(&format!("Empty Deleted Items failed: {e}"), "err"),
        }
    });
}
