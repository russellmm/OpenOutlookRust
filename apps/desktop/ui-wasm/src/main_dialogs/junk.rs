//! 5-Tab Junk E-mail Options modal, Clean Junk Now preview modal, and Backstage
//! Junk Cleaner / 20 rules / Keywords / Cleaner Log controller.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use wasm_bindgen_futures::spawn_local;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;
use web_sys::{Element, Event, HtmlButtonElement, HtmlInputElement, HtmlSelectElement, MouseEvent};

use crate::main_dialogs::{
    bind_backdrop_close, bind_click, bind_event, doc, format_reader_date, get_el,
    get_shell_snapshot, input_val, is_checked, is_hidden, reset_modal_position_by_id, set_checked,
    set_disabled, set_hidden, set_input_val, set_text, SharedState,
};
use crate::tauri::{self, ClosureBag, OpenDialogOptions, SaveDialogFilter, SaveDialogOptions};

thread_local! {
    static JC_RULES_CLOSURES: RefCell<ClosureBag> = RefCell::new(ClosureBag::default());
    static JK_LIST_CLOSURES: RefCell<ClosureBag> = RefCell::new(ClosureBag::default());
    static CJ_LIST_CLOSURES: RefCell<ClosureBag> = RefCell::new(ClosureBag::default());
}

pub fn rule_id_to_field(id: &str) -> Option<&'static str> {
    match id {
        "HighImportance" => Some("delete_high_importance"),
        "MissingTo" => Some("delete_missing_to"),
        "OnBehalfOf" => Some("delete_on_behalf_of"),
        "Flagged" => Some("delete_flagged"),
        "WithBcc" => Some("delete_with_bcc"),
        "NotToMe" => Some("delete_not_to_me"),
        "Unauthenticated" => Some("delete_unauthenticated"),
        "FakeSenderAddress" => Some("delete_fake_sender_address"),
        "Impersonation" => Some("delete_impersonation"),
        "HiddenText" => Some("delete_hidden_text"),
        "Invitations" => Some("delete_invitations"),
        "Crowd" => Some("delete_crowd"),
        "ForeignScript" => Some("delete_foreign_script"),
        "UsernameInSubject" => Some("delete_username_in_subject"),
        "EmojiSubject" => Some("delete_emoji_subject"),
        "Bulk" => Some("delete_bulk"),
        "SpamScore" => Some("delete_spam_score"),
        "FreeMail" => Some("delete_free_mail"),
        "RandomCode" => Some("delete_random_code"),
        "RandomMailer" => Some("delete_random_mailer"),
        _ => None,
    }
}

pub const ALL_RULE_FIELDS: &[&str] = &[
    "delete_high_importance",
    "delete_missing_to",
    "delete_on_behalf_of",
    "delete_flagged",
    "delete_with_bcc",
    "delete_not_to_me",
    "delete_unauthenticated",
    "delete_fake_sender_address",
    "delete_impersonation",
    "delete_hidden_text",
    "delete_invitations",
    "delete_crowd",
    "delete_foreign_script",
    "delete_username_in_subject",
    "delete_emoji_subject",
    "delete_bulk",
    "delete_spam_score",
    "delete_free_mail",
    "delete_random_code",
    "delete_random_mailer",
];

fn jo_tab_meta(tab: &str) -> (&'static str, &'static str) {
    match tab {
        "safe_senders" => (
            "E-mail from addresses or @domains on your Safe Senders List is never treated as junk.",
            "Enter email address or @domain (e.g. friend@example.com or @trusted.org):",
        ),
        "safe_recipients" => (
            "E-mail sent to mailing lists or group addresses on your Safe Recipients List is never treated as junk.",
            "Enter mailing list or recipient address (e.g. list@rust-lang.org):",
        ),
        "blocked_senders" => (
            "E-mail from addresses or @domains on your Blocked Senders List is always treated as junk.",
            "Enter email address or @domain to block (e.g. spam@bad.xyz or @bad.xyz):",
        ),
        "blocked_tlds" => (
            "E-mail from sender domains ending in any of these Top-Level Domains is automatically treated as junk.",
            "Enter Top-Level Domain (e.g. .xyz, .top, .ru, .cn):",
        ),
        _ => ("", "Enter value:"),
    }
}

#[derive(Debug, Clone, Deserialize)]
struct MutateListRes {
    #[serde(default)]
    entries: Vec<String>,
    #[serde(default)]
    lists: Value,
}

#[derive(Debug, Clone, Deserialize)]
struct CleanJunkItem {
    #[serde(default)]
    nid: u32,
    #[serde(default)]
    sender: String,
    #[serde(default)]
    subject: String,
    #[serde(default)]
    reason: String,
    #[serde(default, deserialize_with = "crate::tauri::null_as_default")]
    received_iso: String,
}

#[derive(Debug, Clone, Deserialize)]
struct CleanJunkPreview {
    #[serde(default)]
    store_id: String,
    #[serde(default)]
    store_name: String,
    #[serde(default)]
    scanned: u32,
    #[serde(default)]
    items: Vec<CleanJunkItem>,
}

#[derive(Debug, Clone, Deserialize)]
struct CleanJunkExecRes {
    #[serde(default)]
    ok: bool,
    #[serde(default)]
    message: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StoreIdArg {
    store_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExecCleanArgs {
    store_id: String,
    msg_nids: Vec<u32>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ImportTxtArgs {
    list_kind: String,
    path: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExportTxtArgs {
    list_kind: String,
    dest_path: String,
}

#[derive(Serialize)]
struct PathArg {
    path: String,
}

pub struct JunkDialogsApi {
    pub open_junk_options: Rc<dyn Fn(String)>,
    pub close_junk_options: Rc<dyn Fn()>,
    pub open_clean_junk: Rc<dyn Fn(Option<String>)>,
    pub close_clean_junk: Rc<dyn Fn()>,
    pub refresh_junk_security: Rc<dyn Fn()>,
}

pub fn init(shared: SharedState) -> JunkDialogsApi {
    let jo_working_lists: Rc<RefCell<Option<Value>>> = Rc::new(RefCell::new(None));
    let jo_active_tab: Rc<RefCell<String>> = Rc::new(RefCell::new("options".to_string()));
    let jk_working_keywords: Rc<RefCell<Option<Value>>> = Rc::new(RefCell::new(None));
    let jc_rules_tab: Rc<RefCell<String>> = Rc::new(RefCell::new("junk".to_string()));
    let jc_working_cleaner: Rc<RefCell<Option<Value>>> = Rc::new(RefCell::new(None));

    let cj_preview_store_id: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let cj_preview_items: Rc<RefCell<Vec<CleanJunkItem>>> = Rc::new(RefCell::new(Vec::new()));
    let cj_selected_nids: Rc<RefCell<BTreeSet<u32>>> = Rc::new(RefCell::new(BTreeSet::new()));

    // ---- Helper: render active Junk Options tab ----
    let render_jo_tab: Rc<dyn Fn()> = {
        let jo_working_lists = Rc::clone(&jo_working_lists);
        let jo_active_tab = Rc::clone(&jo_active_tab);
        Rc::new(move || {
            let tab = jo_active_tab.borrow().clone();
            if let Some(d) = doc() {
                if let Ok(tabs) = d.query_selector_all(".jo-tab") {
                    for i in 0..tabs.length() {
                        if let Some(el) = tabs.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                            let is_act = el.get_attribute("data-jo-tab").as_deref() == Some(tab.as_str());
                            let _ = if is_act {
                                el.class_list().add_1("active")
                            } else {
                                el.class_list().remove_1("active")
                            };
                        }
                    }
                }
            }
            let is_options = tab == "options";
            set_hidden("jo-pane-options", !is_options);
            set_hidden("jo-pane-list", is_options);
            if is_options {
                return;
            }
            let Some(lists) = jo_working_lists.borrow().clone() else {
                return;
            };
            let (desc, _) = jo_tab_meta(&tab);
            set_text("jo-list-desc", desc);
            let needle = input_val("jo-list-search").trim().to_ascii_lowercase();

            spawn_local(async move {
                let req = json!({ "req": { "lists": lists, "tab": tab, "action": "get" } });
                if let Ok(res) = tauri::invoke::<_, MutateListRes>("mutate_junk_options_list", &req).await {
                    let all_len = res.entries.len();
                    let filtered: Vec<String> = if needle.is_empty() {
                        res.entries
                    } else {
                        res.entries
                            .into_iter()
                            .filter(|e| e.to_ascii_lowercase().contains(&needle))
                            .collect()
                    };
                    if let (Some(sel), Some(d)) = (get_el::<HtmlSelectElement>("jo-list-select"), doc()) {
                        sel.set_inner_html("");
                        for entry in &filtered {
                            if let Ok(opt) = d.create_element("option") {
                                let _ = opt.set_attribute("value", entry);
                                opt.set_text_content(Some(entry));
                                let _ = sel.append_child(&opt);
                            }
                        }
                    }
                    let count_txt = if needle.is_empty() {
                        format!("{all_len} entry(ies)")
                    } else {
                        format!("Showing {} of {all_len} entries", filtered.len())
                    };
                    set_text("jo-list-count", &count_txt);
                }
            });
        })
    };

    let close_junk_options: Rc<dyn Fn()> = Rc::new(|| {
        set_hidden("junk-options-modal", true);
    });

    let open_junk_options: Rc<dyn Fn(String)> = {
        let shared = Rc::clone(&shared);
        let jo_working_lists = Rc::clone(&jo_working_lists);
        let jo_active_tab = Rc::clone(&jo_active_tab);
        let render_jo_tab = Rc::clone(&render_jo_tab);
        Rc::new(move |initial_tab: String| {
            let shared = Rc::clone(&shared);
            let jo_working_lists = Rc::clone(&jo_working_lists);
            let jo_active_tab = Rc::clone(&jo_active_tab);
            let render_jo_tab = Rc::clone(&render_jo_tab);
            spawn_local(async move {
                match tauri::invoke_no_args::<Value>("get_junk_options").await {
                    Ok(bundle) => {
                        let lists = bundle.get("lists").cloned().unwrap_or_else(|| json!({}));
                        shared.borrow_mut().cached_junk_bundle = Some(bundle);
                        let lvl = lists
                            .get("protection_level")
                            .and_then(|v| v.as_str())
                            .unwrap_or("low")
                            .to_string();
                        let trust_contacts = lists
                            .get("trust_contacts")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(true);
                        let auto_add = lists
                            .get("auto_add_emailed_to_safe")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        let perm_del = lists
                            .get("permanently_delete_junk")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);

                        *jo_working_lists.borrow_mut() = Some(lists);
                        *jo_active_tab.borrow_mut() = initial_tab;

                        if let Some(d) = doc() {
                            if let Ok(radios) = d.query_selector_all("input[name='jo-level']") {
                                for i in 0..radios.length() {
                                    if let Some(r) =
                                        radios.item(i).and_then(|n| n.dyn_into::<HtmlInputElement>().ok())
                                    {
                                        r.set_checked(r.value() == lvl);
                                    }
                                }
                            }
                        }
                        set_checked("jo-trust-contacts", trust_contacts);
                        set_checked("jo-auto-add-emailed", auto_add);
                        set_checked("jo-perm-delete", perm_del);
                        set_input_val("jo-list-search", "");

                        render_jo_tab();
                        reset_modal_position_by_id("junk-options-modal");
                        set_hidden("junk-options-modal", false);
                    }
                    Err(e) => {
                        tauri::oo_log(&format!("Failed opening Junk E-mail Options: {e}"), "err");
                    }
                }
            });
        })
    };

    // ---- Backstage Junk Cleaner Log & View ----
    let refresh_cleaner_log: Rc<dyn Fn()> = Rc::new(|| {
        spawn_local(async move {
            let Some(box_el) = get_el::<Element>("jc-log-box") else {
                return;
            };
            let Some(d) = doc() else {
                return;
            };
            if let Ok(lines) = tauri::invoke_no_args::<Vec<String>>("get_junk_cleaner_log").await {
                box_el.set_inner_html("");
            CJ_LIST_CLOSURES.with(|b| b.borrow_mut().clear_deferred());
                if lines.is_empty() {
                    if let Ok(div) = d.create_element("div") {
                        div.set_class_name("log-line info");
                        div.set_text_content(Some("No Junk Cleaner actions logged yet."));
                        let _ = box_el.append_child(&div);
                    }
                    return;
                }
                for line in lines {
                    if let Ok(div) = d.create_element("div") {
                        div.set_class_name("log-line info");
                        div.set_text_content(Some(&line));
                        let _ = box_el.append_child(&div);
                    }
                }
            }
        });
    });

    let capture_rule_numeric_inputs: Rc<dyn Fn()> = {
        let jc_working_cleaner = Rc::clone(&jc_working_cleaner);
        let jc_rules_tab = Rc::clone(&jc_rules_tab);
        Rc::new(move || {
            let mut guard = jc_working_cleaner.borrow_mut();
            let Some(cfg) = guard.as_mut() else {
                return;
            };
            let key = if *jc_rules_tab.borrow() == "inbox" {
                "inbox_rules"
            } else {
                "junk_rules"
            };
            let crowd = input_val("jc-crowd-size")
                .parse::<i64>()
                .unwrap_or(10)
                .clamp(2, 100);
            let bulk = input_val("jc-bulk-level")
                .parse::<i64>()
                .unwrap_or(5)
                .clamp(1, 9);
            if let Some(obj) = cfg.get_mut(key).and_then(|v| v.as_object_mut()) {
                obj.insert("crowd_size".to_string(), json!(crowd));
                obj.insert("bulk_level".to_string(), json!(bulk));
            }
        })
    };

    let render_rules_grid: Rc<dyn Fn()> = {
        let shared = Rc::clone(&shared);
        let jc_working_cleaner = Rc::clone(&jc_working_cleaner);
        let jc_rules_tab = Rc::clone(&jc_rules_tab);
        Rc::new(move || {
            let Some(rules_box) = get_el::<Element>("jc-rules-grid") else {
                return;
            };
            let Some(d) = doc() else {
                return;
            };
            let bundle_opt = shared.borrow().cached_junk_bundle.clone();
            let cfg_opt = jc_working_cleaner.borrow().clone();
            let (Some(bundle), Some(cfg)) = (bundle_opt, cfg_opt) else {
                return;
            };
            let tab = jc_rules_tab.borrow().clone();
            let is_inbox = tab == "inbox";
            let rules_key = if is_inbox { "inbox_rules" } else { "junk_rules" };
            let active_set = cfg.get(rules_key).cloned().unwrap_or_else(|| json!({}));

            if let Some(b) = get_el::<Element>("btn-rules-tab-junk") {
                let _ = if !is_inbox {
                    b.class_list().add_1("btn-primary")
                } else {
                    b.class_list().remove_1("btn-primary")
                };
            }
            if let Some(b) = get_el::<Element>("btn-rules-tab-inbox") {
                let _ = if is_inbox {
                    b.class_list().add_1("btn-primary")
                } else {
                    b.class_list().remove_1("btn-primary")
                };
            }
            set_text(
                "jc-rules-tab-desc",
                if is_inbox {
                    "Rules applied to your Inbox (Automatic Inbox Spam Check). Separate from Junk Cleaner so rules like Flagged or Not addressed to you suit Junk Email without cluttering your Inbox."
                } else {
                    "Rules applied to your Junk Email folder (Clean Junk Now, Junk Email marks, and automatic cleaning). Any checked rule matches immediately."
                },
            );
            let crowd = active_set
                .get("crowd_size")
                .and_then(|v| v.as_u64())
                .unwrap_or(10);
            let bulk = active_set
                .get("bulk_level")
                .and_then(|v| v.as_u64())
                .unwrap_or(5);
            set_input_val("jc-crowd-size", &crowd.to_string());
            set_input_val("jc-bulk-level", &bulk.to_string());

            rules_box.set_inner_html("");
            JC_RULES_CLOSURES.with(|b| b.borrow_mut().clear_deferred());
            let catalog = bundle
                .get("rule_catalog")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            for r in catalog {
                let rid = r.get("id").and_then(|v| v.as_str()).unwrap_or("");
                let rname = r.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let rcat = r.get("category").and_then(|v| v.as_str()).unwrap_or("");
                let rdesc = r.get("description").and_then(|v| v.as_str()).unwrap_or("");
                let field_opt = rule_id_to_field(rid);

                let Ok(lbl) = d.create_element("label") else {
                    continue;
                };
                lbl.set_class_name("jc-rule-item");
                if let Ok(cb_el) = d.create_element("input") {
                    if let Ok(cb) = cb_el.dyn_into::<HtmlInputElement>() {
                        cb.set_type("checkbox");
                        let _ = cb.set_attribute("data-rule-id", rid);
                        let checked = field_opt
                            .and_then(|f| active_set.get(f))
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        cb.set_checked(checked);

                        if let Some(field) = field_opt {
                            let cfg_rc = Rc::clone(&jc_working_cleaner);
                            let rkey = rules_key.to_string();
                            let cb_c = cb.clone();
                            let ev_cb = Closure::<dyn FnMut(Event)>::new(move |_| {
                                if let Some(c) = cfg_rc.borrow_mut().as_mut() {
                                    if let Some(obj) = c.get_mut(&rkey).and_then(|v| v.as_object_mut()) {
                                        obj.insert(field.to_string(), json!(cb_c.checked()));
                                    }
                                }
                            });
                            let _ = cb.add_event_listener_with_callback(
                                "change",
                                ev_cb.as_ref().unchecked_ref(),
                            );
                            JC_RULES_CLOSURES.with(|b| b.borrow_mut().push(ev_cb));
                        }
                        let _ = lbl.append_child(&cb);
                    }
                }
                if let Ok(meta) = d.create_element("div") {
                    meta.set_class_name("jc-rule-meta");
                    if let Ok(title) = d.create_element("div") {
                        title.set_class_name("jc-rule-title");
                        title.set_text_content(Some(rname));
                        let _ = meta.append_child(&title);
                    }
                    if let Ok(desc) = d.create_element("div") {
                        desc.set_class_name("jc-rule-desc");
                        desc.set_text_content(Some(&format!("[{rcat}] {rdesc}")));
                        let _ = meta.append_child(&desc);
                    }
                    let _ = lbl.append_child(&meta);
                }
                let _ = rules_box.append_child(&lbl);
            }
        })
    };

    let render_keywords_editor: crate::main_dialogs::DeferredFn = Rc::new(RefCell::new(None));
    {
        let jk_working_keywords = Rc::clone(&jk_working_keywords);
        let self_ref = Rc::clone(&render_keywords_editor);
        *render_keywords_editor.borrow_mut() = Some(Rc::new(move || {
            let Some(list_el) = get_el::<Element>("jk-list") else {
                return;
            };
            let Some(d) = doc() else {
                return;
            };
            let kws_val = jk_working_keywords.borrow().clone();
            let Some(kws_obj) = kws_val else {
                return;
            };
            let kws = kws_obj
                .get("keywords")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();

            let comma_joined: Vec<String> = kws
                .iter()
                .filter_map(|k| k.get("phrase").and_then(|v| v.as_str()).map(String::from))
                .collect();
            set_input_val("jk-comma-input", &comma_joined.join(", "));

            list_el.set_inner_html("");
            JK_LIST_CLOSURES.with(|b| b.borrow_mut().clear_deferred());
            if kws.is_empty() {
                list_el.set_inner_html(
                    "<div class=\"empty-state\" style=\"padding:12px;\">No From-line junk keywords configured yet. Type comma-separated keywords above or click <strong>Import Original OpenOutlook Rules &amp; Keywords</strong>.</div>",
                );
                return;
            }
            for (idx, kw) in kws.iter().enumerate() {
                let phrase_txt = kw.get("phrase").and_then(|v| v.as_str()).unwrap_or("");
                let Ok(row) = d.create_element("div") else {
                    continue;
                };
                row.set_class_name("jk-row");
                if let Ok(sp) = d.create_element("span") {
                    sp.set_text_content(Some(phrase_txt));
                    let _ = row.append_child(&sp);
                }
                if let Ok(btn_el) = d.create_element("button") {
                    if let Ok(btn) = btn_el.dyn_into::<HtmlButtonElement>() {
                        btn.set_type("button");
                        btn.set_class_name("btn btn-small");
                        btn.set_text_content(Some("Remove"));
                        let kw_rc = Rc::clone(&jk_working_keywords);
                        let r_rc = Rc::clone(&self_ref);
                        let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_| {
                            if let Some(obj) = kw_rc.borrow_mut().as_mut() {
                                if let Some(arr) = obj.get_mut("keywords").and_then(|v| v.as_array_mut())
                                {
                                    if idx < arr.len() {
                                        arr.remove(idx);
                                    }
                                }
                            }
                            if let Some(rf) = r_rc.borrow().as_ref() {
                                rf();
                            }
                        });
                        let _ = btn.add_event_listener_with_callback("click", cb.as_ref().unchecked_ref());
                        JK_LIST_CLOSURES.with(|b| b.borrow_mut().push(cb));
                        let _ = row.append_child(&btn);
                    }
                }
                let _ = list_el.append_child(&row);
            }
        }));
    }

    let refresh_junk_security: Rc<dyn Fn()> = {
        let shared = Rc::clone(&shared);
        let jk_working_keywords = Rc::clone(&jk_working_keywords);
        let jc_working_cleaner = Rc::clone(&jc_working_cleaner);
        let render_rules_grid = Rc::clone(&render_rules_grid);
        let render_keywords_editor = Rc::clone(&render_keywords_editor);
        let refresh_cleaner_log = Rc::clone(&refresh_cleaner_log);
        Rc::new(move || {
            let shared = Rc::clone(&shared);
            let jk_working_keywords = Rc::clone(&jk_working_keywords);
            let jc_working_cleaner = Rc::clone(&jc_working_cleaner);
            let render_rules_grid = Rc::clone(&render_rules_grid);
            let render_keywords_editor = Rc::clone(&render_keywords_editor);
            let refresh_cleaner_log = Rc::clone(&refresh_cleaner_log);
            spawn_local(async move {
                match tauri::invoke_no_args::<Value>("get_junk_options").await {
                    Ok(bundle) => {
                        let kws = bundle.get("keywords").cloned().unwrap_or_else(|| json!({}));
                        let cfg = bundle.get("cleaner").cloned().unwrap_or_else(|| json!({}));
                        let kpath = bundle
                            .get("keywords_path")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();

                        shared.borrow_mut().cached_junk_bundle = Some(bundle);
                        *jk_working_keywords.borrow_mut() = Some(kws);
                        *jc_working_cleaner.borrow_mut() = Some(cfg.clone());

                        set_checked("jc-enabled", cfg.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false));
                        set_checked(
                            "jc-inbox-check",
                            cfg.get("inbox_spam_check_enabled").and_then(|v| v.as_bool()).unwrap_or(false),
                        );
                        set_checked(
                            "jc-inbox-use-kw",
                            cfg.get("inbox_use_keywords").and_then(|v| v.as_bool()).unwrap_or(true),
                        );
                        set_checked(
                            "jc-auto-enforce",
                            cfg.get("auto_enforce_lists_enabled").and_then(|v| v.as_bool()).unwrap_or(false),
                        );
                        set_checked(
                            "jc-auto-clean",
                            cfg.get("auto_clean_junk_enabled").and_then(|v| v.as_bool()).unwrap_or(false),
                        );
                        let mins = cfg
                            .get("auto_clean_interval_mins")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(15);
                        set_input_val("jc-interval-mins", &mins.to_string());
                        set_text("jk-path-label", &format!("File: {kpath}"));

                        // Per-account toggles
                        if let (Some(accts_box), Some(d)) = (get_el::<Element>("jc-accounts-list"), doc()) {
                            accts_box.set_inner_html("");
                            let disabled_accts: BTreeSet<String> = cfg
                                .get("disabled_account_ids")
                                .and_then(|v| v.as_array())
                                .map(|arr| {
                                    arr.iter()
                                        .filter_map(|x| x.as_str().map(String::from))
                                        .collect()
                                })
                                .unwrap_or_default();
                            let snap = get_shell_snapshot();
                            if snap.connected_accounts.is_empty() {
                                accts_box.set_inner_html(
                                    "<span style=\"font-size:12px;color:var(--text-muted);\">No cloud accounts connected yet.</span>",
                                );
                            } else {
                                for acct in snap.connected_accounts {
                                    if let Ok(lbl) = d.create_element("label") {
                                        lbl.set_class_name("jc-check");
                                        let _ = lbl.set_attribute("style", "margin-right:14px;");
                                        if let Ok(cb_el) = d.create_element("input") {
                                            if let Ok(cb) = cb_el.dyn_into::<HtmlInputElement>() {
                                                cb.set_type("checkbox");
                                                let _ = cb.set_attribute("data-jc-acct-id", &acct.id);
                                                cb.set_checked(!disabled_accts.contains(&acct.id));
                                                let _ = lbl.append_child(&cb);
                                            }
                                        }
                                        let tn = d.create_text_node(&acct.email);
                                        let _ = lbl.append_child(&tn);
                                        let _ = accts_box.append_child(&lbl);
                                    }
                                }
                            }
                        }

                        render_rules_grid();
                        if let Some(rf) = render_keywords_editor.borrow().as_ref() {
                            rf();
                        }
                        refresh_cleaner_log();
                    }
                    Err(e) => {
                        tauri::oo_log(&format!("Failed loading Junk Cleaner settings: {e}"), "err");
                    }
                }
            });
        })
    };

    // ---- Save Working Junk Options ----
    let save_working_junk_options: Rc<dyn Fn(bool)> = {
        let jo_working_lists = Rc::clone(&jo_working_lists);
        let close_junk_options = Rc::clone(&close_junk_options);
        let refresh_junk_security = Rc::clone(&refresh_junk_security);
        Rc::new(move |close_after: bool| {
            let mut guard = jo_working_lists.borrow_mut();
            let Some(lists) = guard.as_mut() else {
                return;
            };
            let checked_level = doc()
                .and_then(|d| d.query_selector("input[name='jo-level']:checked").ok().flatten())
                .and_then(|el| el.dyn_into::<HtmlInputElement>().ok())
                .map(|r| r.value())
                .unwrap_or_else(|| "low".to_string());
            if let Some(obj) = lists.as_object_mut() {
                obj.insert("protection_level".to_string(), json!(checked_level));
                obj.insert("trust_contacts".to_string(), json!(is_checked("jo-trust-contacts")));
                obj.insert(
                    "auto_add_emailed_to_safe".to_string(),
                    json!(is_checked("jo-auto-add-emailed")),
                );
                obj.insert(
                    "permanently_delete_junk".to_string(),
                    json!(is_checked("jo-perm-delete")),
                );
            }
            let payload = lists.clone();
            drop(guard);

            let close_jo = Rc::clone(&close_junk_options);
            let ref_sec = Rc::clone(&refresh_junk_security);
            spawn_local(async move {
                match tauri::invoke::<_, String>("save_junk_options", &json!({ "lists": payload })).await {
                    Ok(msg) => {
                        tauri::oo_log(&msg, "ok");
                        if close_after {
                            close_jo();
                        }
                        let _ = tauri::oo_call_async("refreshAccountsView", &[]).await;
                        if !is_hidden("bs-security") {
                            ref_sec();
                        }
                        let snap = get_shell_snapshot();
                        if let (Some(sid), Some(fnid)) = (snap.active_store_id, snap.active_folder_nid) {
                            let _ = tauri::oo_call_async(
                                "maybeRunAutoSpamCheck",
                                &[
                                    wasm_bindgen::JsValue::from_str(&sid),
                                    wasm_bindgen::JsValue::from_f64(fnid as f64),
                                    wasm_bindgen::JsValue::from_str(&snap.active_folder_name),
                                    wasm_bindgen::JsValue::TRUE,
                                ],
                            )
                            .await;
                        }
                    }
                    Err(e) => {
                        tauri::oo_log(&format!("Failed saving Junk E-mail Options: {e}"), "err");
                    }
                }
            });
        })
    };

    // ---- Clean Junk Now Modal ----
    let render_clean_junk_list: Rc<dyn Fn()> = {
        let cj_preview_items = Rc::clone(&cj_preview_items);
        let cj_selected_nids = Rc::clone(&cj_selected_nids);
        Rc::new(move || {
            let Some(box_el) = get_el::<Element>("cj-list") else {
                return;
            };
            let Some(d) = doc() else {
                return;
            };
            let items = cj_preview_items.borrow().clone();
            let sel_count = cj_selected_nids.borrow().len();
            box_el.set_inner_html("");
            CJ_LIST_CLOSURES.with(|b| b.borrow_mut().clear_deferred());
            set_text("cj-selected-count", &format!("{sel_count} of {} selected", items.len()));
            set_disabled("btn-cj-run", sel_count == 0);
            if items.is_empty() {
                box_el.set_inner_html(
                    "<div class=\"empty-state\" style=\"padding:18px;\">No messages in Junk Email matched the Junk Cleaner rules.</div>",
                );
                return;
            }
            let total_len = items.len();
            for item in items {
                let Ok(row) = d.create_element("label") else {
                    continue;
                };
                row.set_class_name("cj-row");
                if let Ok(cb_el) = d.create_element("input") {
                    if let Ok(cb) = cb_el.dyn_into::<HtmlInputElement>() {
                        cb.set_type("checkbox");
                        cb.set_checked(cj_selected_nids.borrow().contains(&item.nid));
                        let sel_rc = Rc::clone(&cj_selected_nids);
                        let cb_c = cb.clone();
                        let nid = item.nid;
                        let on_ch = Closure::<dyn FnMut(Event)>::new(move |_| {
                            if cb_c.checked() {
                                sel_rc.borrow_mut().insert(nid);
                            } else {
                                sel_rc.borrow_mut().remove(&nid);
                            }
                            let n = sel_rc.borrow().len();
                            set_text("cj-selected-count", &format!("{n} of {total_len} selected"));
                            set_disabled("btn-cj-run", n == 0);
                        });
                        let _ = cb.add_event_listener_with_callback("change", on_ch.as_ref().unchecked_ref());
                        CJ_LIST_CLOSURES.with(|b| b.borrow_mut().push(on_ch));
                        let _ = row.append_child(&cb);
                    }
                }
                if let Ok(meta) = d.create_element("div") {
                    let _ = meta.set_attribute("style", "flex:1;min-width:0;");
                    if let Ok(top) = d.create_element("div") {
                        let _ = top.set_attribute("style", "font-weight:600;");
                        let sender = if item.sender.is_empty() { "(Unknown)" } else { &item.sender };
                        let subj = if item.subject.is_empty() { "(No subject)" } else { &item.subject };
                        top.set_text_content(Some(&format!("{sender} — {subj}")));
                        let _ = meta.append_child(&top);
                    }
                    if let Ok(sub) = d.create_element("div") {
                        let _ = sub.set_attribute("style", "font-size:11.5px;color:var(--text-muted);");
                        let txt = if item.received_iso.is_empty() {
                            item.reason.clone()
                        } else {
                            format!("{} · {}", item.reason, format_reader_date(&item.received_iso))
                        };
                        sub.set_text_content(Some(&txt));
                        let _ = meta.append_child(&sub);
                    }
                    let _ = row.append_child(&meta);
                }
                let _ = box_el.append_child(&row);
            }
        })
    };

    let close_clean_junk: Rc<dyn Fn()> = Rc::new(|| {
        set_hidden("clean-junk-modal", true);
    });

    let open_clean_junk: Rc<dyn Fn(Option<String>)> = {
        let cj_preview_store_id = Rc::clone(&cj_preview_store_id);
        let cj_preview_items = Rc::clone(&cj_preview_items);
        let cj_selected_nids = Rc::clone(&cj_selected_nids);
        let render_clean_junk_list = Rc::clone(&render_clean_junk_list);
        Rc::new(move |store_id: Option<String>| {
            let sid = store_id.or_else(|| get_shell_snapshot().active_store_id);
            let Some(sid) = sid else {
                tauri::oo_log("Open or sign in to a mailbox first.", "warn");
                return;
            };
            *cj_preview_store_id.borrow_mut() = Some(sid.clone());
            cj_preview_items.borrow_mut().clear();
            cj_selected_nids.borrow_mut().clear();
            set_text("cj-title", "Clean Junk Now");
            set_text("cj-subtitle", "Scanning Junk Email folder…");
            if let Some(el) = get_el::<Element>("cj-list") {
                el.set_inner_html("<div class=\"empty-state\" style=\"padding:18px;\">Scanning…</div>");
            }
            set_disabled("btn-cj-run", true);
            reset_modal_position_by_id("clean-junk-modal");
            set_hidden("clean-junk-modal", false);

            let sid_rc = Rc::clone(&cj_preview_store_id);
            let items_rc = Rc::clone(&cj_preview_items);
            let sel_rc = Rc::clone(&cj_selected_nids);
            let render_cb = Rc::clone(&render_clean_junk_list);
            spawn_local(async move {
                match tauri::invoke::<_, CleanJunkPreview>("preview_clean_junk", &StoreIdArg { store_id: sid }).await {
                    Ok(res) => {
                        *sid_rc.borrow_mut() = Some(res.store_id);
                        {
                            let mut sel = sel_rc.borrow_mut();
                            sel.clear();
                            for it in &res.items {
                                sel.insert(it.nid);
                            }
                        }
                        let count = res.items.len();
                        *items_rc.borrow_mut() = res.items;
                        set_text("cj-title", &format!("Clean Junk Now — {}", res.store_name));
                        set_text(
                            "cj-subtitle",
                            &format!(
                                "Scanned {} item(s) in Junk Email; {count} matched Junk Cleaner rules.",
                                res.scanned
                            ),
                        );
                        render_cb();
                    }
                    Err(e) => {
                        set_text("cj-subtitle", &e);
                        if let (Some(el), Some(d)) = (get_el::<Element>("cj-list"), doc()) {
                            el.set_inner_html("");
                            if let Ok(div) = d.create_element("div") {
                                div.set_class_name("empty-state");
                                let _ = div.set_attribute("style", "padding:18px;");
                                div.set_text_content(Some(&e));
                                let _ = el.append_child(&div);
                            }
                        }
                    }
                }
            });
        })
    };

    // ---- Save Cleaner & Rule Settings ----
    let save_cleaner_from_ui: Rc<dyn Fn()> = {
        let shared = Rc::clone(&shared);
        let jc_working_cleaner = Rc::clone(&jc_working_cleaner);
        let capture = Rc::clone(&capture_rule_numeric_inputs);
        Rc::new(move || {
            capture();
            let Some(mut cfg) = jc_working_cleaner.borrow().clone() else {
                return;
            };
            let mut disabled_accts: Vec<String> = Vec::new();
            if let Some(d) = doc() {
                if let Ok(cbs) = d.query_selector_all("#jc-accounts-list input[data-jc-acct-id]") {
                    for i in 0..cbs.length() {
                        if let Some(cb) = cbs.item(i).and_then(|n| n.dyn_into::<HtmlInputElement>().ok()) {
                            if !cb.checked() {
                                if let Some(id) = cb.get_attribute("data-jc-acct-id") {
                                    disabled_accts.push(id);
                                }
                            }
                        }
                    }
                }
            }
            let interval = input_val("jc-interval-mins").parse::<u64>().unwrap_or(15);
            if let Some(obj) = cfg.as_object_mut() {
                obj.insert("enabled".to_string(), json!(is_checked("jc-enabled")));
                obj.insert(
                    "inbox_spam_check_enabled".to_string(),
                    json!(is_checked("jc-inbox-check")),
                );
                obj.insert(
                    "inbox_use_keywords".to_string(),
                    json!(is_checked("jc-inbox-use-kw")),
                );
                obj.insert(
                    "auto_enforce_lists_enabled".to_string(),
                    json!(is_checked("jc-auto-enforce")),
                );
                obj.insert(
                    "auto_clean_junk_enabled".to_string(),
                    json!(is_checked("jc-auto-clean")),
                );
                obj.insert("auto_clean_interval_mins".to_string(), json!(interval));
                obj.insert("disabled_account_ids".to_string(), json!(disabled_accts));
            }
            let shared = Rc::clone(&shared);
            let jc_working_cleaner = Rc::clone(&jc_working_cleaner);
            spawn_local(async move {
                match tauri::invoke::<_, Value>("save_junk_cleaner_config", &json!({ "config": cfg })).await {
                    Ok(saved) => {
                        *jc_working_cleaner.borrow_mut() = Some(saved.clone());
                        if let Some(bundle) = shared.borrow_mut().cached_junk_bundle.as_mut() {
                            if let Some(obj) = bundle.as_object_mut() {
                                obj.insert("cleaner".to_string(), saved);
                            }
                        }
                        tauri::oo_log("Saved Junk Cleaner & rule settings.", "ok");
                    }
                    Err(e) => {
                        tauri::oo_log(&format!("Save cleaner settings failed: {e}"), "err");
                    }
                }
            });
        })
    };

    // ==================== WIRE ALL EVENT LISTENERS ====================

    // Junk Options tabs
    if let Some(d) = doc() {
        if let Ok(tabs) = d.query_selector_all(".jo-tab") {
            for i in 0..tabs.length() {
                if let Some(btn) = tabs.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                    let tab_name = btn.get_attribute("data-jo-tab").unwrap_or_else(|| "options".to_string());
                    let tab_rc = Rc::clone(&jo_active_tab);
                    let r = Rc::clone(&render_jo_tab);
                    let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_| {
                        *tab_rc.borrow_mut() = tab_name.clone();
                        set_input_val("jo-list-search", "");
                        r();
                    });
                    let _ = btn.add_event_listener_with_callback("click", cb.as_ref().unchecked_ref());
                    cb.forget();
                }
            }
        }
    }
    {
        let r = Rc::clone(&render_jo_tab);
        bind_event("jo-list-search", "input", move |_| r());
    }
    {
        let lists_rc = Rc::clone(&jo_working_lists);
        let tab_rc = Rc::clone(&jo_active_tab);
        let r = Rc::clone(&render_jo_tab);
        bind_click("btn-jo-add", move || {
            let tab = tab_rc.borrow().clone();
            let (_, placeholder) = jo_tab_meta(&tab);
            let Some(val) = tauri::prompt_dialog(placeholder, "") else {
                return;
            };
            if val.trim().is_empty() {
                return;
            }
            let Some(lists) = lists_rc.borrow().clone() else {
                return;
            };
            let lists_rc = Rc::clone(&lists_rc);
            let r = Rc::clone(&r);
            spawn_local(async move {
                let req = json!({ "req": { "lists": lists, "tab": tab, "action": "add", "value": val } });
                if let Ok(res) = tauri::invoke::<_, MutateListRes>("mutate_junk_options_list", &req).await {
                    *lists_rc.borrow_mut() = Some(res.lists);
                    r();
                }
            });
        });
    }
    {
        let lists_rc = Rc::clone(&jo_working_lists);
        let tab_rc = Rc::clone(&jo_active_tab);
        let r = Rc::clone(&render_jo_tab);
        bind_click("btn-jo-remove", move || {
            let Some(sel) = get_el::<HtmlSelectElement>("jo-list-select") else {
                return;
            };
            let mut chosen: Vec<String> = Vec::new();
            if let Ok(opts) = sel.query_selector_all("option:checked") {
                for i in 0..opts.length() {
                    if let Some(el) = opts.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                        if let Some(v) = el.get_attribute("value") {
                            chosen.push(v);
                        }
                    }
                }
            }
            if chosen.is_empty() {
                return;
            }
            let Some(lists) = lists_rc.borrow().clone() else {
                return;
            };
            let tab = tab_rc.borrow().clone();
            let lists_rc = Rc::clone(&lists_rc);
            let r = Rc::clone(&r);
            spawn_local(async move {
                let req = json!({ "req": { "lists": lists, "tab": tab, "action": "remove", "values": chosen } });
                if let Ok(res) = tauri::invoke::<_, MutateListRes>("mutate_junk_options_list", &req).await {
                    *lists_rc.borrow_mut() = Some(res.lists);
                    r();
                }
            });
        });
    }
    {
        let lists_rc = Rc::clone(&jo_working_lists);
        let tab_rc = Rc::clone(&jo_active_tab);
        let r = Rc::clone(&render_jo_tab);
        bind_click("btn-jo-import", move || {
            let tab = tab_rc.borrow().clone();
            let lists_rc = Rc::clone(&lists_rc);
            let r = Rc::clone(&r);
            spawn_local(async move {
                let title = format!("Import Outlook .txt List ({tab})");
                let opts = OpenDialogOptions {
                    title: &title,
                    multiple: false,
                    filters: Some(vec![SaveDialogFilter {
                        name: "Text Files (*.txt)",
                        extensions: vec!["txt"],
                    }]),
                };
                match tauri::dialog_open_file(&opts).await {
                    Ok(Some(path)) => {
                        match tauri::invoke::<_, String>(
                            "import_junk_list_txt",
                            &ImportTxtArgs { list_kind: tab, path },
                        )
                        .await
                        {
                            Ok(msg) => {
                                tauri::oo_log(&msg, "ok");
                                if let Ok(bundle) = tauri::invoke_no_args::<Value>("get_junk_options").await {
                                    *lists_rc.borrow_mut() = bundle.get("lists").cloned();
                                    r();
                                }
                            }
                            Err(e) => tauri::oo_log(&format!("Import list failed: {e}"), "err"),
                        }
                    }
                    Ok(None) => {}
                    Err(e) => tauri::oo_log(&format!("Import list failed: {e}"), "err"),
                }
            });
        });
    }
    {
        let tab_rc = Rc::clone(&jo_active_tab);
        let save_jo = Rc::clone(&save_working_junk_options);
        bind_click("btn-jo-export", move || {
            let tab = tab_rc.borrow().clone();
            let save_jo = Rc::clone(&save_jo);
            spawn_local(async move {
                let title = format!("Export Outlook .txt List ({tab})");
                let def = format!("{tab}.txt");
                let opts = SaveDialogOptions {
                    title: &title,
                    default_path: &def,
                    filters: Some(vec![SaveDialogFilter {
                        name: "Text Files (*.txt)",
                        extensions: vec!["txt"],
                    }]),
                };
                match tauri::dialog_save(&opts).await {
                    Ok(Some(dest_path)) => {
                        save_jo(false);
                        match tauri::invoke::<_, String>(
                            "export_junk_list_txt",
                            &ExportTxtArgs {
                                list_kind: tab,
                                dest_path,
                            },
                        )
                        .await
                        {
                            Ok(msg) => tauri::oo_log(&msg, "ok"),
                            Err(e) => tauri::oo_log(&format!("Export list failed: {e}"), "err"),
                        }
                    }
                    Ok(None) => {}
                    Err(e) => tauri::oo_log(&format!("Export list failed: {e}"), "err"),
                }
            });
        });
    }
    {
        let save_jo = Rc::clone(&save_working_junk_options);
        bind_click("btn-jo-save", move || save_jo(true));
    }
    {
        let cl = Rc::clone(&close_junk_options);
        bind_click("btn-jo-cancel", move || cl());
    }
    {
        let cl = Rc::clone(&close_junk_options);
        bind_click("btn-jo-x", move || cl());
    }
    {
        let cl = Rc::clone(&close_junk_options);
        bind_backdrop_close("junk-options-modal", move || cl());
    }

    // Clean Junk Now modal buttons
    {
        let items_rc = Rc::clone(&cj_preview_items);
        let sel_rc = Rc::clone(&cj_selected_nids);
        let r = Rc::clone(&render_clean_junk_list);
        bind_click("btn-cj-all", move || {
            {
                let mut sel = sel_rc.borrow_mut();
                for it in items_rc.borrow().iter() {
                    sel.insert(it.nid);
                }
            }
            r();
        });
    }
    {
        let sel_rc = Rc::clone(&cj_selected_nids);
        let r = Rc::clone(&render_clean_junk_list);
        bind_click("btn-cj-none", move || {
            sel_rc.borrow_mut().clear();
            r();
        });
    }
    {
        let cl = Rc::clone(&close_clean_junk);
        bind_click("btn-cj-cancel", move || cl());
    }
    {
        let cl = Rc::clone(&close_clean_junk);
        bind_click("btn-cj-x", move || cl());
    }
    {
        let cl = Rc::clone(&close_clean_junk);
        bind_backdrop_close("clean-junk-modal", move || cl());
    }
    {
        let sid_rc = Rc::clone(&cj_preview_store_id);
        let sel_rc = Rc::clone(&cj_selected_nids);
        let cl = Rc::clone(&close_clean_junk);
        let ref_log = Rc::clone(&refresh_cleaner_log);
        bind_click("btn-cj-run", move || {
            let nids: Vec<u32> = sel_rc.borrow().iter().copied().collect();
            let Some(store_id) = sid_rc.borrow().clone() else {
                return;
            };
            if nids.is_empty() {
                return;
            }
            let cl = Rc::clone(&cl);
            let ref_log = Rc::clone(&ref_log);
            spawn_local(async move {
                match tauri::invoke::<_, CleanJunkExecRes>(
                    "execute_clean_junk",
                    &ExecCleanArgs {
                        store_id,
                        msg_nids: nids,
                    },
                )
                .await
                {
                    Ok(res) => {
                        tauri::oo_log(&res.message, if res.ok { "ok" } else { "warn" });
                        cl();
                        let _ = tauri::oo_call_async("refreshStoresAndMessages", &[]).await;
                        if !is_hidden("bs-security") {
                            ref_log();
                        }
                    }
                    Err(e) => tauri::oo_log(&format!("Clean Junk failed: {e}"), "err"),
                }
            });
        });
    }

    // Backstage Junk & Security controls
    {
        let cap = Rc::clone(&capture_rule_numeric_inputs);
        let tab_rc = Rc::clone(&jc_rules_tab);
        let r = Rc::clone(&render_rules_grid);
        bind_click("btn-rules-tab-junk", move || {
            cap();
            *tab_rc.borrow_mut() = "junk".to_string();
            r();
        });
    }
    {
        let cap = Rc::clone(&capture_rule_numeric_inputs);
        let tab_rc = Rc::clone(&jc_rules_tab);
        let r = Rc::clone(&render_rules_grid);
        bind_click("btn-rules-tab-inbox", move || {
            cap();
            *tab_rc.borrow_mut() = "inbox".to_string();
            r();
        });
    }
    {
        let open_cj = Rc::clone(&open_clean_junk);
        bind_click("btn-clean-junk-now", move || {
            let _ = tauri::oo_call("closeBackstage", &[]);
            open_cj(get_shell_snapshot().active_store_id);
        });
    }
    {
        let open_jo = Rc::clone(&open_junk_options);
        bind_click("btn-open-junk-options", move || open_jo("options".to_string()));
    }
    {
        let ref_sec = Rc::clone(&refresh_junk_security);
        bind_click("btn-import-orig-oo", move || {
            let ref_sec = Rc::clone(&ref_sec);
            spawn_local(async move {
                match tauri::invoke_no_args::<String>("import_original_openoutlook_junk").await {
                    Ok(msg) => {
                        tauri::oo_log(&msg, "ok");
                        ref_sec();
                        let _ = tauri::oo_call_async("refreshAccountsView", &[]).await;
                    }
                    Err(e) => tauri::oo_log(&format!("Original OpenOutlook import failed: {e}"), "err"),
                }
            });
        });
    }
    {
        let save = Rc::clone(&save_cleaner_from_ui);
        bind_click("btn-save-cleaner-cfg", move || save());
    }
    {
        let save = Rc::clone(&save_cleaner_from_ui);
        bind_click("btn-save-rules", move || save());
    }
    {
        let cfg_rc = Rc::clone(&jc_working_cleaner);
        let tab_rc = Rc::clone(&jc_rules_tab);
        let r = Rc::clone(&render_rules_grid);
        bind_click("btn-rules-all-on", move || {
            if let Some(cfg) = cfg_rc.borrow_mut().as_mut() {
                let key = if *tab_rc.borrow() == "inbox" {
                    "inbox_rules"
                } else {
                    "junk_rules"
                };
                if let Some(obj) = cfg.get_mut(key).and_then(|v| v.as_object_mut()) {
                    for f in ALL_RULE_FIELDS {
                        obj.insert((*f).to_string(), json!(true));
                    }
                }
            }
            r();
        });
    }
    {
        let shared = Rc::clone(&shared);
        let cfg_rc = Rc::clone(&jc_working_cleaner);
        let tab_rc = Rc::clone(&jc_rules_tab);
        let r = Rc::clone(&render_rules_grid);
        bind_click("btn-rules-defaults", move || {
            let catalog = shared
                .borrow()
                .cached_junk_bundle
                .as_ref()
                .and_then(|b| b.get("rule_catalog"))
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            if catalog.is_empty() {
                return;
            }
            let is_inbox = *tab_rc.borrow() == "inbox";
            let key = if is_inbox { "inbox_rules" } else { "junk_rules" };
            if let Some(cfg) = cfg_rc.borrow_mut().as_mut() {
                if let Some(obj) = cfg.get_mut(key).and_then(|v| v.as_object_mut()) {
                    for r_item in &catalog {
                        let rid = r_item.get("id").and_then(|v| v.as_str()).unwrap_or("");
                        if let Some(field) = rule_id_to_field(rid) {
                            let def_on = r_item
                                .get(if is_inbox { "default_inbox_on" } else { "default_junk_on" })
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);
                            obj.insert(field.to_string(), json!(def_on));
                        }
                    }
                    obj.insert("crowd_size".to_string(), json!(10));
                    obj.insert("bulk_level".to_string(), json!(5));
                }
            }
            r();
        });
    }
    {
        let kw_rc = Rc::clone(&jk_working_keywords);
        let r = Rc::clone(&render_keywords_editor);
        bind_click("btn-jk-add", move || {
            let phrase = input_val("jk-new-phrase").trim().to_ascii_lowercase();
            if phrase.is_empty() {
                return;
            }
            if let Some(obj) = kw_rc.borrow_mut().as_mut() {
                if let Some(arr) = obj.get_mut("keywords").and_then(|v| v.as_array_mut()) {
                    let exists = arr.iter().any(|k| {
                        k.get("phrase")
                            .and_then(|v| v.as_str())
                            .map(|s| s.eq_ignore_ascii_case(&phrase))
                            .unwrap_or(false)
                    });
                    if !exists {
                        arr.push(json!({ "phrase": phrase, "weight": 100 }));
                    }
                }
            }
            set_input_val("jk-new-phrase", "");
            if let Some(rf) = r.borrow().as_ref() {
                rf();
            }
        });
    }
    {
        let kw_rc = Rc::clone(&jk_working_keywords);
        let r = Rc::clone(&render_keywords_editor);
        bind_click("btn-jk-save", move || {
            let Some(mut kw_obj) = kw_rc.borrow().clone() else {
                return;
            };
            let comma_text = input_val("jk-comma-input");
            let mut seen = BTreeSet::new();
            let mut parsed: Vec<Value> = Vec::new();
            for raw_part in comma_text.split([',', '\n', '\r', ';']) {
                let p = raw_part.trim().to_ascii_lowercase();
                if !p.is_empty() && seen.insert(p.clone()) {
                    parsed.push(json!({ "phrase": p, "weight": 100 }));
                }
            }
            if let Some(obj) = kw_obj.as_object_mut() {
                obj.insert("keywords".to_string(), json!(parsed));
            }
            *kw_rc.borrow_mut() = Some(kw_obj.clone());

            let r = Rc::clone(&r);
            spawn_local(async move {
                match tauri::invoke::<_, String>("save_junk_keywords", &json!({ "keywords": kw_obj })).await {
                    Ok(msg) => {
                        tauri::oo_log(&msg, "ok");
                        if let Some(rf) = r.borrow().as_ref() {
                            rf();
                        }
                        let _ = tauri::oo_call_async("refreshAccountsView", &[]).await;
                    }
                    Err(e) => tauri::oo_log(&format!("Save keywords failed: {e}"), "err"),
                }
            });
        });
    }
    {
        let ref_sec = Rc::clone(&refresh_junk_security);
        bind_click("btn-jk-reload", move || ref_sec());
    }
    bind_click("btn-jk-open-file", || {
        spawn_local(async move {
            match tauri::invoke_no_args::<String>("open_junk_keywords_file").await {
                Ok(msg) => tauri::oo_log(&msg, "ok"),
                Err(e) => tauri::oo_log(&format!("Open keywords file failed: {e}"), "err"),
            }
        });
    });
    {
        let ref_sec = Rc::clone(&refresh_junk_security);
        bind_click("btn-jk-import-legacy", move || {
            let ref_sec = Rc::clone(&ref_sec);
            spawn_local(async move {
                let opts = OpenDialogOptions {
                    title: "Import OutlookJunkCleaner config.json / junk-keywords.json / junk-cleaner.json",
                    multiple: false,
                    filters: Some(vec![SaveDialogFilter {
                        name: "JSON Config (*.json)",
                        extensions: vec!["json"],
                    }]),
                };
                match tauri::dialog_open_file(&opts).await {
                    Ok(Some(path)) => {
                        match tauri::invoke::<_, String>("import_legacy_cleaner_config", &PathArg { path }).await {
                            Ok(msg) => {
                                tauri::oo_log(&msg, "ok");
                                ref_sec();
                                let _ = tauri::oo_call_async("refreshAccountsView", &[]).await;
                            }
                            Err(e) => tauri::oo_log(&format!("Legacy import failed: {e}"), "err"),
                        }
                    }
                    Ok(None) => {}
                    Err(e) => tauri::oo_log(&format!("Legacy import failed: {e}"), "err"),
                }
            });
        });
    }
    {
        let ref_log = Rc::clone(&refresh_cleaner_log);
        bind_click("btn-jc-refresh-log", move || ref_log());
    }

    JunkDialogsApi {
        open_junk_options,
        close_junk_options,
        open_clean_junk,
        close_clean_junk,
        refresh_junk_security,
    }
}
