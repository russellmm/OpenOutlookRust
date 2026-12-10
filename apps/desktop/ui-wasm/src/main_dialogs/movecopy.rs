//! Outlook-style Move / Copy Items modal (`#move-copy-modal`, `Ctrl+Shift+V`).

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen_futures::spawn_local;
use serde::{Deserialize, Serialize};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement, HtmlInputElement, MouseEvent};

use crate::main_dialogs::{
    bind_backdrop_close, bind_click, bind_event, doc, flatten_folders, get_el, get_shell_snapshot,
    input_val, reset_modal_position_by_id, set_disabled, set_hidden, set_input_val, set_text,
};
use crate::tauri::{self, ClosureBag};

thread_local! {
    static MC_TREE_CLOSURES: RefCell<ClosureBag> = RefCell::new(ClosureBag::default());
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenMoveCopyArgs {
    pub src_store_id: String,
    pub nids: Vec<u32>,
    #[serde(default)]
    pub is_copy: bool,
}

#[derive(Debug, Clone, PartialEq)]
enum McSelectionKind {
    Root,
    Folder,
}

#[derive(Debug, Clone)]
struct McSelection {
    kind: McSelectionKind,
    store_id: String,
    folder_nid: Option<u32>,
    folder_name: String,
}

#[derive(Debug, Clone)]
struct McState {
    src_store_id: String,
    nids: Vec<u32>,
    is_copy: bool,
    selected: Option<McSelection>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CreateFolderArgs {
    store_id: String,
    parent_nid: Option<u32>,
    name: String,
}

#[derive(Deserialize)]
struct CreateFolderResult {
    #[serde(default)]
    ok: bool,
    #[serde(default)]
    message: String,
    #[serde(default)]
    nid: Option<u32>,
    #[serde(default)]
    name: Option<String>,
}

pub struct MoveCopyApi {
    pub open_move_copy: Rc<dyn Fn(OpenMoveCopyArgs)>,
    pub close_move_copy: Rc<dyn Fn()>,
}

pub fn init() -> MoveCopyApi {
    let state: Rc<RefCell<Option<McState>>> = Rc::new(RefCell::new(None));

    let close_modal: Rc<dyn Fn()> = {
        let state = Rc::clone(&state);
        Rc::new(move || {
            set_hidden("move-copy-modal", true);
            *state.borrow_mut() = None;
        })
    };

    let update_buttons: Rc<dyn Fn()> = {
        let state = Rc::clone(&state);
        Rc::new(move || {
            let guard = state.borrow();
            let Some(st) = guard.as_ref() else {
                return;
            };
            let sel = st.selected.as_ref();
            let is_folder = sel
                .map(|s| s.kind == McSelectionKind::Folder)
                .unwrap_or(false);
            set_disabled("btn-mc-ok", !is_folder);
            set_disabled("btn-mc-new", sel.is_none());

            let snap = get_shell_snapshot();
            let verb = if st.is_copy { "Copy" } else { "Move" };
            if let Some(s) = sel {
                match s.kind {
                    McSelectionKind::Folder => {
                        let cross = s.store_id != st.src_store_id;
                        if cross {
                            let dst_name = snap
                                .mounted_stores
                                .iter()
                                .find(|ms| ms.store_id == s.store_id)
                                .map(|ms| ms.display_name.as_str())
                                .unwrap_or("destination");
                            set_text(
                                "mc-hint",
                                &format!(
                                    "{verb} across stores into \"{}\" in {dst_name} (destination commits before removing originals).",
                                    s.folder_name
                                ),
                            );
                        } else {
                            set_text("mc-hint", &format!("{verb} into \"{}\".", s.folder_name));
                        }
                    }
                    McSelectionKind::Root => {
                        set_text(
                            "mc-hint",
                            "Mailbox root selected — click New… to create a top-level folder, or choose a folder below.",
                        );
                    }
                }
            } else {
                set_text(
                    "mc-hint",
                    "Select a destination folder, or click New… to create one.",
                );
            }
        })
    };

    let confirm_modal: Rc<dyn Fn()> = {
        let state = Rc::clone(&state);
        let close_modal = Rc::clone(&close_modal);
        Rc::new(move || {
            let snapshot_st = state.borrow().clone();
            let Some(st) = snapshot_st else {
                return;
            };
            let Some(sel) = st.selected else {
                return;
            };
            if sel.kind != McSelectionKind::Folder {
                return;
            }
            let Some(dest_nid) = sel.folder_nid else {
                return;
            };
            close_modal();
            spawn_local(async move {
                let nids_arr = js_sys::Array::new();
                for n in st.nids {
                    nids_arr.push(&wasm_bindgen::JsValue::from_f64(n as f64));
                }
                let _ = tauri::oo_call_async(
                    "executeMessageTransfer",
                    &[
                        wasm_bindgen::JsValue::from_str(&st.src_store_id),
                        wasm_bindgen::JsValue::from_str(&sel.store_id),
                        nids_arr.into(),
                        wasm_bindgen::JsValue::from_f64(dest_nid as f64),
                        wasm_bindgen::JsValue::from_str(&sel.folder_name),
                        wasm_bindgen::JsValue::from_bool(st.is_copy),
                    ],
                )
                .await;
            });
        })
    };

    let render_tree: crate::main_dialogs::DeferredFn = Rc::new(RefCell::new(None));
    {
        let state = Rc::clone(&state);
        let update_buttons = Rc::clone(&update_buttons);
        let confirm_modal = Rc::clone(&confirm_modal);
        let render_self = Rc::clone(&render_tree);
        *render_tree.borrow_mut() = Some(Rc::new(move || {
            let Some(tree_el) = get_el::<Element>("mc-tree") else {
                return;
            };
            let Some(st) = state.borrow().clone() else {
                return;
            };
            let Some(d) = doc() else {
                return;
            };
            let q = input_val("mc-filter").trim().to_ascii_lowercase();
            tree_el.set_inner_html("");
            MC_TREE_CLOSURES.with(|b| b.borrow_mut().clear_deferred());

            let snap = get_shell_snapshot();
            let writable_stores: Vec<_> = snap
                .mounted_stores
                .into_iter()
                .filter(|s| s.writable)
                .collect();
            if writable_stores.is_empty() {
                if let Ok(empty) = d.create_element("div") {
                    empty.set_class_name("muted");
                    let _ = empty.set_attribute("style", "padding:18px;text-align:center;");
                    empty.set_text_content(Some(
                        "No writable accounts or PST files are mounted. Enable editing on a PST in Account Settings → Data Files.",
                    ));
                    let _ = tree_el.append_child(&empty);
                }
                update_buttons();
                return;
            }

            for store in writable_stores {
                let mut flat = Vec::new();
                flatten_folders(&store.folders, 0, &mut flat);
                let store_lower = store.display_name.to_ascii_lowercase();
                let visible: Vec<_> = if q.is_empty() {
                    flat
                } else {
                    flat.into_iter()
                        .filter(|f| {
                            f.name.to_ascii_lowercase().contains(&q) || store_lower.contains(&q)
                        })
                        .collect()
                };
                if !q.is_empty() && visible.is_empty() {
                    continue;
                }

                // Store root row
                if let Ok(root_node) = d.create_element("div") {
                    let root_sel = st
                        .selected
                        .as_ref()
                        .map(|s| s.kind == McSelectionKind::Root && s.store_id == store.store_id)
                        .unwrap_or(false);
                    root_node.set_class_name(if root_sel {
                        "mc-node mc-root selected"
                    } else {
                        "mc-node mc-root"
                    });
                    if let Ok(ic) = d.create_element("span") {
                        ic.set_text_content(Some(if store.kind == "account" { "📬" } else { "📁" }));
                        let _ = root_node.append_child(&ic);
                    }
                    if let Ok(nm) = d.create_element("span") {
                        nm.set_text_content(Some(&store.display_name));
                        let _ = root_node.append_child(&nm);
                    }
                    if let Ok(badge) = d.create_element("span") {
                        badge.set_class_name("mc-node-badge");
                        let btxt = if store.kind == "account" {
                            "Account".to_string()
                        } else {
                            store.kind.to_ascii_uppercase()
                        };
                        badge.set_text_content(Some(&btxt));
                        let _ = root_node.append_child(&badge);
                    }

                    let st_c = Rc::clone(&state);
                    let r_c = Rc::clone(&render_self);
                    let sid = store.store_id.clone();
                    let sname = store.display_name.clone();
                    let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_| {
                        if let Some(m) = st_c.borrow_mut().as_mut() {
                            m.selected = Some(McSelection {
                                kind: McSelectionKind::Root,
                                store_id: sid.clone(),
                                folder_nid: None,
                                folder_name: sname.clone(),
                            });
                        }
                        if let Some(rf) = r_c.borrow().as_ref() {
                            rf();
                        }
                    });
                    let _ = root_node
                        .add_event_listener_with_callback("click", cb.as_ref().unchecked_ref());
                    MC_TREE_CLOSURES.with(|b| b.borrow_mut().push(cb));
                    let _ = tree_el.append_child(&root_node);
                }

                // Folder rows
                for f in visible {
                    let is_same_src = !st.is_copy
                        && store.store_id == st.src_store_id
                        && Some(f.nid) == snap.active_folder_nid;
                    let is_sel = st
                        .selected
                        .as_ref()
                        .map(|s| {
                            s.kind == McSelectionKind::Folder
                                && s.store_id == store.store_id
                                && s.folder_nid == Some(f.nid)
                        })
                        .unwrap_or(false);

                    if let Ok(node_el) = d.create_element("div") {
                        let mut cls = String::from("mc-node");
                        if is_sel {
                            cls.push_str(" selected");
                        }
                        if is_same_src {
                            cls.push_str(" is-disabled");
                        }
                        node_el.set_class_name(&cls);
                        if let Ok(h) = node_el.clone().dyn_into::<HtmlElement>() {
                            let _ = h
                                .style()
                                .set_property("padding-left", &format!("{}px", 24 + f.depth * 16));
                        }
                        if let Ok(ic) = d.create_element("span") {
                            ic.set_text_content(Some("📂"));
                            let _ = node_el.append_child(&ic);
                        }
                        if let Ok(nm) = d.create_element("span") {
                            nm.set_text_content(Some(&f.name));
                            let _ = node_el.append_child(&nm);
                        }
                        if f.unread_count > 0 {
                            if let Ok(badge) = d.create_element("span") {
                                badge.set_class_name("mc-node-badge");
                                badge.set_text_content(Some(&format!("({})", f.unread_count)));
                                let _ = node_el.append_child(&badge);
                            }
                        }

                        if !is_same_src {
                            let st_c = Rc::clone(&state);
                            let r_c = Rc::clone(&render_self);
                            let sid = store.store_id.clone();
                            let fnid = f.nid;
                            let fname = f.name.clone();
                            let cb_click = Closure::<dyn FnMut(MouseEvent)>::new(move |_| {
                                if let Some(m) = st_c.borrow_mut().as_mut() {
                                    m.selected = Some(McSelection {
                                        kind: McSelectionKind::Folder,
                                        store_id: sid.clone(),
                                        folder_nid: Some(fnid),
                                        folder_name: fname.clone(),
                                    });
                                }
                                if let Some(rf) = r_c.borrow().as_ref() {
                                    rf();
                                }
                            });
                            let _ = node_el.add_event_listener_with_callback(
                                "click",
                                cb_click.as_ref().unchecked_ref(),
                            );
                            MC_TREE_CLOSURES.with(|b| b.borrow_mut().push(cb_click));

                            let st_d = Rc::clone(&state);
                            let conf_d = Rc::clone(&confirm_modal);
                            let sid_d = store.store_id.clone();
                            let fname_d = f.name.clone();
                            let cb_dbl = Closure::<dyn FnMut(MouseEvent)>::new(move |_| {
                                if let Some(m) = st_d.borrow_mut().as_mut() {
                                    m.selected = Some(McSelection {
                                        kind: McSelectionKind::Folder,
                                        store_id: sid_d.clone(),
                                        folder_nid: Some(fnid),
                                        folder_name: fname_d.clone(),
                                    });
                                }
                                conf_d();
                            });
                            let _ = node_el.add_event_listener_with_callback(
                                "dblclick",
                                cb_dbl.as_ref().unchecked_ref(),
                            );
                            MC_TREE_CLOSURES.with(|b| b.borrow_mut().push(cb_dbl));
                        }
                        let _ = tree_el.append_child(&node_el);
                    }
                }
            }
            update_buttons();
        }));
    }

    let open_modal: Rc<dyn Fn(OpenMoveCopyArgs)> = {
        let state = Rc::clone(&state);
        let render_tree = Rc::clone(&render_tree);
        Rc::new(move |args: OpenMoveCopyArgs| {
            if args.nids.is_empty() || args.src_store_id.is_empty() {
                return;
            }
            let snap = get_shell_snapshot();
            let src_store = snap
                .mounted_stores
                .iter()
                .find(|s| s.store_id == args.src_store_id);
            if !args.is_copy && !src_store.map(|s| s.writable).unwrap_or(false) {
                tauri::oo_log(
                    "Source PST is read-only — use Copy to Folder… instead, or enable editing in Account Settings → Data Files.",
                    "warn",
                );
                return;
            }
            let default_store_id = if src_store.map(|s| s.writable).unwrap_or(false) {
                args.src_store_id.clone()
            } else {
                snap.mounted_stores
                    .iter()
                    .find(|s| s.writable)
                    .map(|s| s.store_id.clone())
                    .unwrap_or_else(|| args.src_store_id.clone())
            };
            let default_name = src_store
                .map(|s| s.display_name.clone())
                .unwrap_or_default();

            *state.borrow_mut() = Some(McState {
                src_store_id: args.src_store_id,
                nids: args.nids.clone(),
                is_copy: args.is_copy,
                selected: Some(McSelection {
                    kind: McSelectionKind::Root,
                    store_id: default_store_id,
                    folder_nid: None,
                    folder_name: default_name,
                }),
            });

            set_text("mc-title", if args.is_copy { "Copy Items" } else { "Move Items" });
            let noun = if args.nids.len() == 1 {
                "selected item".to_string()
            } else {
                format!("{} selected items", args.nids.len())
            };
            set_text(
                "mc-subtitle",
                &format!(
                    "{} the {noun} to folder:",
                    if args.is_copy { "Copy" } else { "Move" }
                ),
            );
            set_text("btn-mc-ok", if args.is_copy { "Copy" } else { "Move" });
            set_input_val("mc-filter", "");
            reset_modal_position_by_id("move-copy-modal");
            if let Some(rf) = render_tree.borrow().as_ref() {
                rf();
            }
            set_hidden("move-copy-modal", false);
            if let Some(inp) = get_el::<HtmlInputElement>("mc-filter") {
                let _ = inp.focus();
            }
        })
    };

    // Wire events
    {
        let r = Rc::clone(&render_tree);
        bind_event("mc-filter", "input", move |_| {
            if let Some(rf) = r.borrow().as_ref() {
                rf();
            }
        });
    }
    {
        let c = Rc::clone(&confirm_modal);
        bind_click("btn-mc-ok", move || c());
    }
    {
        let cl = Rc::clone(&close_modal);
        bind_click("btn-mc-cancel", move || cl());
    }
    {
        let cl = Rc::clone(&close_modal);
        bind_click("btn-mc-x", move || cl());
    }
    {
        let cl = Rc::clone(&close_modal);
        bind_backdrop_close("move-copy-modal", move || cl());
    }
    {
        let state = Rc::clone(&state);
        let render_tree = Rc::clone(&render_tree);
        let update_buttons = Rc::clone(&update_buttons);
        bind_click("btn-mc-new", move || {
            let Some(sel) = state.borrow().as_ref().and_then(|s| s.selected.clone()) else {
                return;
            };
            let parent_label = if sel.folder_name.is_empty() {
                "mailbox".to_string()
            } else {
                sel.folder_name.clone()
            };
            let Some(raw) = tauri::prompt_dialog(
                &format!("Create new folder inside \"{parent_label}\":"),
                "",
            ) else {
                return;
            };
            let name = raw.trim().to_string();
            if name.is_empty() {
                return;
            }
            let target_store_id = sel.store_id.clone();
            let parent_nid = if sel.kind == McSelectionKind::Folder {
                sel.folder_nid
            } else {
                None
            };
            set_disabled("btn-mc-new", true);
            set_text("mc-hint", &format!("Creating folder \"{name}\"…"));

            let st_c = Rc::clone(&state);
            let r_c = Rc::clone(&render_tree);
            let ub_c = Rc::clone(&update_buttons);
            spawn_local(async move {
                match tauri::invoke::<_, CreateFolderResult>(
                    "create_folder",
                    &CreateFolderArgs {
                        store_id: target_store_id.clone(),
                        parent_nid,
                        name: name.clone(),
                    },
                )
                .await
                {
                    Ok(res) => {
                        tauri::oo_log(&res.message, if res.ok { "ok" } else { "warn" });
                        if res.ok {
                            let _ = tauri::oo_call_async(
                                "refreshMountedStores",
                                &[wasm_bindgen::JsValue::FALSE],
                            )
                            .await;
                            if let Some(nid) = res.nid {
                                if let Some(m) = st_c.borrow_mut().as_mut() {
                                    m.selected = Some(McSelection {
                                        kind: McSelectionKind::Folder,
                                        store_id: target_store_id,
                                        folder_nid: Some(nid),
                                        folder_name: res.name.unwrap_or(name),
                                    });
                                }
                            }
                            if let Some(rf) = r_c.borrow().as_ref() {
                                rf();
                            }
                        }
                    }
                    Err(err) => {
                        tauri::oo_log(&format!("Create folder failed: {err}"), "err");
                        set_text("mc-hint", &format!("Create folder failed: {err}"));
                    }
                }
                ub_c();
            });
        });
    }

    MoveCopyApi {
        open_move_copy: open_modal,
        close_move_copy: close_modal,
    }
}
