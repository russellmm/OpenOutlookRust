//! Classic Outlook `File -> Options` dialog (declarative `data-opt` / `data-tc-opt` schema binding),
//! Trust Center trusted lists, Linux Multi-GPU picker, and Reading Pane / Editor Options / Signatures sub-dialogs.

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen_futures::spawn_local;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;
use web_sys::{
    Element, Event, HtmlButtonElement, HtmlInputElement, HtmlSelectElement, HtmlTextAreaElement,
    MouseEvent,
};

use crate::main_dialogs::{
    bind_backdrop_close, bind_click, bind_event, doc, get_el, get_shell_snapshot, input_val,
    is_checked, reset_modal_position_by_id, set_checked, set_disabled, set_hidden, set_input_val,
    set_text,
};
use crate::tauri::{self, ClosureBag};

thread_local! {
    static TRUSTED_SENDERS_CLOSURES: RefCell<ClosureBag> = RefCell::new(ClosureBag::default());
    static TRUSTED_DOMAINS_CLOSURES: RefCell<ClosureBag> = RefCell::new(ClosureBag::default());
}

fn placeholder_label(cat: &str) -> Option<(&'static str, &'static str)> {
    match cat {
        "groups" => Some((
            "Groups",
            "Microsoft 365 Groups settings are planned for a future update.",
        )),
        "people" => Some((
            "People",
            "People & contact card preferences are planned for Phase E alongside the full People module.",
        )),
        "tasks" => Some((
            "Tasks",
            "To Do / Tasks preferences are planned for a future update.",
        )),
        "language" => Some((
            "Language",
            "OpenOutlook currently uses your system display language. Multi-language proofing packs are planned for a future update.",
        )),
        "accessibility" => Some((
            "Accessibility",
            "High-contrast theme and interface text scaling are available today under the General category.",
        )),
        "ribbon" => Some((
            "Customize Ribbon",
            "Ribbon layout customization is planned for a future update.",
        )),
        "qat" => Some((
            "Quick Access Toolbar",
            "The Quick Access Toolbar currently provides Send/Receive All Folders (F9), New Email (Ctrl+N), and Delete (Del). Customization is planned for a future update.",
        )),
        "addins" => Some((
            "Add-ins",
            "OpenOutlook uses native compiled Rust crates (including the openpst-rs PST engine) instead of COM/VSTO add-ins.",
        )),
        _ => None,
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
struct GpuEntryDto {
    #[serde(default)]
    id: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    model: String,
    #[serde(default)]
    is_default_display: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct GpuInfoDto {
    #[serde(default)]
    supported: bool,
    #[serde(default)]
    gpus: Vec<GpuEntryDto>,
    #[serde(default)]
    active_gpu: String,
    #[serde(default)]
    dmabuf_disabled: bool,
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
struct SaveOptionsArgs {
    options: Value,
    trust_center: Value,
    confirm_permanent_delete: bool,
}

fn set_opt_feedback(msg: &str) {
    set_text("opt-feedback", msg);
}

fn apply_bound_options(root: &Element, attr: &str, obj: &Value) {
    let Some(map) = obj.as_object() else {
        return;
    };
    let Ok(nodes) = root.query_selector_all(&format!("[{attr}]")) else {
        return;
    };
    for i in 0..nodes.length() {
        let Some(el) = nodes.item(i).and_then(|n| n.dyn_into::<Element>().ok()) else {
            continue;
        };
        let Some(key) = el.get_attribute(attr) else {
            continue;
        };
        let v = map.get(&key);
        if let Ok(inp) = el.clone().dyn_into::<HtmlInputElement>() {
            if inp.type_() == "checkbox" {
                inp.set_checked(v.and_then(|x| x.as_bool()).unwrap_or(false));
            } else if let Some(val) = v.and_then(json_to_control_string) {
                inp.set_value(&val);
            }
        } else if let Ok(sel) = el.clone().dyn_into::<HtmlSelectElement>() {
            if let Some(val) = v.and_then(json_to_control_string) {
                sel.set_value(&val);
            }
        } else if let Ok(ta) = el.dyn_into::<HtmlTextAreaElement>() {
            if let Some(val) = v.and_then(json_to_control_string) {
                ta.set_value(&val);
            }
        }
    }
}

fn json_to_control_string(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn collect_bound_options(root: &Element, attr: &str, base: Option<&Value>) -> Value {
    let mut out = base
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    let Ok(nodes) = root.query_selector_all(&format!("[{attr}]")) else {
        return Value::Object(out);
    };
    for i in 0..nodes.length() {
        let Some(el) = nodes.item(i).and_then(|n| n.dyn_into::<Element>().ok()) else {
            continue;
        };
        let Some(key) = el.get_attribute(attr) else {
            continue;
        };
        let is_num = el.get_attribute("data-opt-type").as_deref() == Some("num");
        if let Ok(inp) = el.clone().dyn_into::<HtmlInputElement>() {
            if inp.type_() == "checkbox" {
                out.insert(key, json!(inp.checked()));
            } else if is_num {
                if let Ok(n) = inp.value().trim().parse::<f64>() {
                    if n.is_finite() {
                        out.insert(key, json!(n.round() as i64));
                    }
                }
            } else {
                out.insert(key, json!(inp.value()));
            }
        } else if let Ok(sel) = el.clone().dyn_into::<HtmlSelectElement>() {
            if is_num {
                if let Ok(n) = sel.value().trim().parse::<f64>() {
                    if n.is_finite() {
                        out.insert(key, json!(n.round() as i64));
                    }
                }
            } else {
                out.insert(key, json!(sel.value()));
            }
        } else if let Ok(ta) = el.dyn_into::<HtmlTextAreaElement>() {
            out.insert(key, json!(ta.value()));
        }
    }
    Value::Object(out)
}

pub struct OptionsDialogsApi {
    pub open_options: Rc<dyn Fn(String)>,
    pub close_options: Rc<dyn Fn()>,
    pub open_reading_pane: Rc<dyn Fn(bool)>,
    pub close_reading_pane: Rc<dyn Fn()>,
    pub close_editor_options: Rc<dyn Fn()>,
    pub close_signatures: Rc<dyn Fn()>,
}

pub fn init(open_account_settings: Rc<dyn Fn(String)>) -> OptionsDialogsApi {
    let opt_working_settings: Rc<RefCell<Option<Value>>> = Rc::new(RefCell::new(None));
    let rp_standalone_mode: Rc<RefCell<bool>> = Rc::new(RefCell::new(false));

    let select_options_category = Rc::new(|cat: &str| {
        if let Some(d) = doc() {
            if let Ok(btns) = d.query_selector_all(".opt-cat-btn[data-opt-cat]") {
                for i in 0..btns.length() {
                    if let Some(btn) = btns.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                        let act = btn.get_attribute("data-opt-cat").as_deref() == Some(cat);
                        let _ = if act {
                            btn.class_list().add_1("active")
                        } else {
                            btn.class_list().remove_1("active")
                        };
                    }
                }
            }
        }
        for p in ["general", "mail", "calendar", "search", "advanced", "trust"] {
            set_hidden(&format!("opt-page-{p}"), p != cat);
        }
        if let Some((heading, desc)) = placeholder_label(cat) {
            set_hidden("opt-page-placeholder", false);
            set_text("opt-placeholder-heading", heading);
            set_text("opt-placeholder-desc", desc);
        } else {
            set_hidden("opt-page-placeholder", true);
        }
        if let Some(sc) = get_el::<Element>("opt-content-scroll") {
            sc.set_scroll_top(0);
        }
        set_opt_feedback("");
    });

    let select_trust_center_tab = Rc::new(|tab: &str| {
        if let Some(d) = doc() {
            if let Ok(btns) = d.query_selector_all(".tc-sub-btn[data-tc-tab]") {
                for i in 0..btns.length() {
                    if let Some(btn) = btns.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                        let act = btn.get_attribute("data-tc-tab").as_deref() == Some(tab);
                        let _ = if act {
                            btn.class_list().add_1("active")
                        } else {
                            btn.class_list().remove_1("active")
                        };
                    }
                }
            }
        }
        set_hidden("tc-pane-autodownload", tab != "autodownload");
        set_hidden("tc-pane-privacy", tab != "privacy");
    });

    let sync_interlocked_controls = Rc::new(|| {
        set_disabled("opt-autosave-mins", !is_checked("opt-autosave"));
        set_disabled("opt-expire-days", !is_checked("opt-mark-expired"));
        set_disabled("opt-new-mail-mins", !is_checked("opt-new-mail-check"));
        let block_pics = is_checked("tc-dont-download-pics");
        if let Some(sub_wrap) = get_el::<Element>("tc-autodownload-subs") {
            let _ = if !block_pics {
                sub_wrap.class_list().add_1("subdued")
            } else {
                sub_wrap.class_list().remove_1("subdued")
            };
        }
        set_disabled("tc-permit-safe-senders", !block_pics);
    });

    let render_trusted_lists: crate::main_dialogs::DeferredValFn = Rc::new(RefCell::new(None));
    {
        let working_rc = Rc::clone(&opt_working_settings);
        let self_r = Rc::clone(&render_trusted_lists);
        *render_trusted_lists.borrow_mut() = Some(Rc::new(move |settings: &Value| {
            let Some(d) = doc() else {
                return;
            };
            let tc = settings.get("trust_center");
            if let Some(senders_box) = get_el::<Element>("tc-trusted-senders-list") {
                senders_box.set_inner_html("");
                TRUSTED_SENDERS_CLOSURES.with(|b| b.borrow_mut().clear_deferred());
                let list: Vec<String> = tc
                    .and_then(|t| t.get("trusted_senders"))
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default();
                if list.is_empty() {
                    senders_box.set_inner_html(
                        "<div class=\"opt-hint-block\" style=\"padding:6px;\">No trusted image senders yet. Use \"Trust Sender\" on a message banner to add one.</div>",
                    );
                } else {
                    for email in list {
                        if let Ok(row) = d.create_element("div") {
                            row.set_class_name("tc-trusted-item");
                            if let Ok(sp) = d.create_element("span") {
                                sp.set_text_content(Some(&email));
                                let _ = row.append_child(&sp);
                            }
                            if let Ok(b_el) = d.create_element("button") {
                                if let Ok(btn) = b_el.dyn_into::<HtmlButtonElement>() {
                                    btn.set_type("button");
                                    btn.set_class_name("btn btn-small");
                                    btn.set_text_content(Some("Remove"));
                                    let em = email.clone();
                                    let w_rc = Rc::clone(&working_rc);
                                    let r_rc = Rc::clone(&self_r);
                                    let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_| {
                                        let em2 = em.clone();
                                        let w_rc2 = Rc::clone(&w_rc);
                                        let r_rc2 = Rc::clone(&r_rc);
                                        spawn_local(async move {
                                            match tauri::invoke::<_, Value>(
                                                "remove_trusted_sender",
                                                &EmailArg { email: em2.clone() },
                                            )
                                            .await
                                            {
                                                Ok(updated) => {
                                                    let _ = tauri::oo_call(
                                                        "setCachedAppSettings",
                                                        &[tauri::to_json_js(&updated)],
                                                    );
                                                    if let Some(ws) = w_rc2.borrow_mut().as_mut() {
                                                        if let (Some(ws_tc), Some(new_list)) = (
                                                            ws.get_mut("trust_center").and_then(|v| v.as_object_mut()),
                                                            updated
                                                                .get("trust_center")
                                                                .and_then(|t| t.get("trusted_senders"))
                                                                .cloned(),
                                                        ) {
                                                            ws_tc.insert("trusted_senders".to_string(), new_list);
                                                        }
                                                    }
                                                    if let Some(rf) = r_rc2.borrow().as_ref() {
                                                        rf(&updated);
                                                    }
                                                    set_opt_feedback(&format!(
                                                        "Removed '{em2}' from trusted senders."
                                                    ));
                                                }
                                                Err(e) => set_opt_feedback(&format!("Failed: {e}")),
                                            }
                                        });
                                    });
                                    let _ = btn.add_event_listener_with_callback(
                                        "click",
                                        cb.as_ref().unchecked_ref(),
                                    );
                                    TRUSTED_SENDERS_CLOSURES.with(|b| b.borrow_mut().push(cb));
                                    let _ = row.append_child(&btn);
                                }
                            }
                            let _ = senders_box.append_child(&row);
                        }
                    }
                }
            }
            if let Some(domains_box) = get_el::<Element>("tc-trusted-domains-list") {
                domains_box.set_inner_html("");
                TRUSTED_DOMAINS_CLOSURES.with(|b| b.borrow_mut().clear_deferred());
                let list: Vec<String> = tc
                    .and_then(|t| t.get("trusted_domains"))
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default();
                if list.is_empty() {
                    domains_box.set_inner_html(
                        "<div class=\"opt-hint-block\" style=\"padding:6px;\">No trusted image domains yet. Use \"Trust Domain\" on a message banner to add one.</div>",
                    );
                } else {
                    for domain in list {
                        if let Ok(row) = d.create_element("div") {
                            row.set_class_name("tc-trusted-item");
                            if let Ok(sp) = d.create_element("span") {
                                sp.set_text_content(Some(&domain));
                                let _ = row.append_child(&sp);
                            }
                            if let Ok(b_el) = d.create_element("button") {
                                if let Ok(btn) = b_el.dyn_into::<HtmlButtonElement>() {
                                    btn.set_type("button");
                                    btn.set_class_name("btn btn-small");
                                    btn.set_text_content(Some("Remove"));
                                    let dom = domain.clone();
                                    let w_rc = Rc::clone(&working_rc);
                                    let r_rc = Rc::clone(&self_r);
                                    let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_| {
                                        let dom2 = dom.clone();
                                        let w_rc2 = Rc::clone(&w_rc);
                                        let r_rc2 = Rc::clone(&r_rc);
                                        spawn_local(async move {
                                            match tauri::invoke::<_, Value>(
                                                "remove_trusted_domain",
                                                &DomainArg { domain: dom2.clone() },
                                            )
                                            .await
                                            {
                                                Ok(updated) => {
                                                    let _ = tauri::oo_call(
                                                        "setCachedAppSettings",
                                                        &[tauri::to_json_js(&updated)],
                                                    );
                                                    if let Some(ws) = w_rc2.borrow_mut().as_mut() {
                                                        if let (Some(ws_tc), Some(new_list)) = (
                                                            ws.get_mut("trust_center").and_then(|v| v.as_object_mut()),
                                                            updated
                                                                .get("trust_center")
                                                                .and_then(|t| t.get("trusted_domains"))
                                                                .cloned(),
                                                        ) {
                                                            ws_tc.insert("trusted_domains".to_string(), new_list);
                                                        }
                                                    }
                                                    if let Some(rf) = r_rc2.borrow().as_ref() {
                                                        rf(&updated);
                                                    }
                                                    set_opt_feedback(&format!(
                                                        "Removed '{dom2}' from trusted domains."
                                                    ));
                                                }
                                                Err(e) => set_opt_feedback(&format!("Failed: {e}")),
                                            }
                                        });
                                    });
                                    let _ = btn.add_event_listener_with_callback(
                                        "click",
                                        cb.as_ref().unchecked_ref(),
                                    );
                                    TRUSTED_DOMAINS_CLOSURES.with(|b| b.borrow_mut().push(cb));
                                    let _ = row.append_child(&btn);
                                }
                            }
                            let _ = domains_box.append_child(&row);
                        }
                    }
                }
            }
        }));
    }

    let apply_options_to_ui = {
        let render_tl = Rc::clone(&render_trusted_lists);
        let sync_int = Rc::clone(&sync_interlocked_controls);
        Rc::new(move |settings: &Value| {
            let empty = json!({});
            let o = settings.get("options").unwrap_or(&empty);
            let tc = settings.get("trust_center").unwrap_or(&empty);
            if let Some(modal) = get_el::<Element>("outlook-options-modal") {
                apply_bound_options(&modal, "data-opt", o);
                apply_bound_options(&modal, "data-tc-opt", tc);
            }
            let confirm_del = settings
                .get("confirm_permanent_delete")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            set_checked("opt-gen-confirm-del", confirm_del);
            set_checked("opt-adv-confirm-del", confirm_del);

            let rr_policy = o
                .get("read_receipt_policy")
                .and_then(|v| v.as_str())
                .unwrap_or("Never send a read receipt");
            if let Some(d) = doc() {
                if let Ok(radios) = d.query_selector_all("input[name=\"opt-rr-policy\"]") {
                    for i in 0..radios.length() {
                        if let Some(r) =
                            radios.item(i).and_then(|n| n.dyn_into::<HtmlInputElement>().ok())
                        {
                            r.set_checked(r.value() == rr_policy);
                        }
                    }
                }
            }
            let mp = tc
                .get("picture_memory_megapixels")
                .and_then(|v| v.as_u64())
                .filter(|&m| matches!(m, 64 | 128 | 256))
                .unwrap_or(64);
            set_input_val("tc-picture-memory", &mp.to_string());

            if let Some(rf) = render_tl.borrow().as_ref() {
                rf(settings);
            }
            sync_int();
        })
    };

    let collect_options_from_ui = {
        let opt_working_settings = Rc::clone(&opt_working_settings);
        Rc::new(move || -> (Value, Value, bool) {
            let ws = opt_working_settings.borrow();
            let modal = get_el::<Element>("outlook-options-modal");
            let mut options = modal
                .as_ref()
                .map(|m| {
                    collect_bound_options(
                        m,
                        "data-opt",
                        ws.as_ref().and_then(|s| s.get("options")),
                    )
                })
                .unwrap_or_else(|| json!({}));
            let rr_policy = doc()
                .and_then(|d| {
                    d.query_selector("input[name=\"opt-rr-policy\"]:checked")
                        .ok()
                        .flatten()
                })
                .and_then(|el| el.dyn_into::<HtmlInputElement>().ok())
                .map(|r| r.value())
                .unwrap_or_else(|| "Never send a read receipt".to_string());
            if let Some(obj) = options.as_object_mut() {
                obj.insert("read_receipt_policy".to_string(), json!(rr_policy));
            }
            let trust_center = modal
                .as_ref()
                .map(|m| {
                    collect_bound_options(
                        m,
                        "data-tc-opt",
                        ws.as_ref().and_then(|s| s.get("trust_center")),
                    )
                })
                .unwrap_or_else(|| json!({}));
            let confirm_permanent_delete = is_checked("opt-gen-confirm-del");
            (options, trust_center, confirm_permanent_delete)
        })
    };

    async fn populate_gpu_options_ui(saved_pref: &str) {
        let (Some(section), Some(select), Some(d)) = (
            get_el::<Element>("opt-gpu-section"),
            get_el::<HtmlSelectElement>("opt-webkit-gpu"),
            doc(),
        ) else {
            return;
        };
        match tauri::invoke_no_args::<GpuInfoDto>("get_gpu_info").await {
            Ok(inv) => {
                if !inv.supported {
                    let _ = section.class_list().add_1("hidden");
                    return;
                }
                let _ = section.class_list().remove_1("hidden");
                let want = if saved_pref.is_empty() { "auto" } else { saved_pref };
                let def_gpu = inv.gpus.iter().find(|g| g.is_default_display);

                select.set_inner_html("");
                if let Ok(opt) = d.create_element("option") {
                    let _ = opt.set_attribute("value", "auto");
                    let txt = match def_gpu {
                        Some(g) => format!("Automatic — Default display GPU ({})", g.model),
                        None => "Automatic — Default display GPU (Recommended)".to_string(),
                    };
                    opt.set_text_content(Some(&txt));
                    let _ = select.append_child(&opt);
                }

                let mut matched_saved = want == "auto" || want == "system";
                for g in &inv.gpus {
                    if let Ok(opt) = d.create_element("option") {
                        let _ = opt.set_attribute("value", &g.id);
                        opt.set_text_content(Some(&g.label));
                        if g.id == want {
                            matched_saved = true;
                        }
                        let _ = select.append_child(&opt);
                    }
                }
                if !matched_saved && !want.is_empty() {
                    if let Ok(opt) = d.create_element("option") {
                        let _ = opt.set_attribute("value", want);
                        opt.set_text_content(Some(&format!(
                            "Saved GPU ({want}) — not detected, falling back to default display GPU"
                        )));
                        let _ = select.append_child(&opt);
                    }
                }
                if let Ok(opt) = d.create_element("option") {
                    let _ = opt.set_attribute("value", "system");
                    opt.set_text_content(Some("System default (no GPU isolation)"));
                    let _ = select.append_child(&opt);
                }
                select.set_value(want);

                let dmabuf_note = if inv.dmabuf_disabled {
                    " · Multi-GPU safe mode (XWayland / DMABUF off)"
                } else {
                    ""
                };
                set_text(
                    "opt-webkit-gpu-active",
                    &format!("Active this session: {}{dmabuf_note}", inv.active_gpu),
                );
            }
            Err(e) => {
                set_text("opt-webkit-gpu-active", &format!("GPU inventory unavailable: {e}"));
            }
        }
    }

    let close_options: Rc<dyn Fn()> = {
        let opt_working_settings = Rc::clone(&opt_working_settings);
        Rc::new(move || {
            set_hidden("outlook-options-modal", true);
            *opt_working_settings.borrow_mut() = None;
        })
    };

    let open_options: Rc<dyn Fn(String)> = {
        let opt_working_settings = Rc::clone(&opt_working_settings);
        let apply_ui = Rc::clone(&apply_options_to_ui);
        let sel_cat = Rc::clone(&select_options_category);
        let sel_tc = Rc::clone(&select_trust_center_tab);
        Rc::new(move |initial_cat: String| {
            let _ = tauri::oo_call("closeBackstage", &[]);
            let opt_working_settings = Rc::clone(&opt_working_settings);
            let apply_ui = Rc::clone(&apply_ui);
            let sel_cat = Rc::clone(&sel_cat);
            let sel_tc = Rc::clone(&sel_tc);
            spawn_local(async move {
                match tauri::invoke_no_args::<Value>("get_settings").await {
                    Ok(settings) => {
                        let _ = tauri::oo_call(
                            "setCachedAppSettings",
                            &[tauri::to_json_js(&settings)],
                        );
                        let saved_gpu = settings
                            .get("options")
                            .and_then(|o| o.get("webkit_gpu_preference"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("auto")
                            .to_string();
                        *opt_working_settings.borrow_mut() = Some(settings.clone());
                        populate_gpu_options_ui(&saved_gpu).await;
                        apply_ui(&settings);
                        sel_cat(&initial_cat);
                        sel_tc("autodownload");
                        reset_modal_position_by_id("outlook-options-modal");
                        set_hidden("outlook-options-modal", false);
                    }
                    Err(e) => tauri::oo_log(&format!("Failed loading settings: {e}"), "err"),
                }
            });
        })
    };

    // ---- Reading Pane Sub-Dialog ----
    let close_reading_pane: Rc<dyn Fn()> = {
        let opt_working_settings = Rc::clone(&opt_working_settings);
        let rp_standalone_mode = Rc::clone(&rp_standalone_mode);
        Rc::new(move || {
            set_hidden("reading-pane-options-modal", true);
            if *rp_standalone_mode.borrow() {
                *opt_working_settings.borrow_mut() = None;
            }
        })
    };

    let open_reading_pane: Rc<dyn Fn(bool)> = {
        let opt_working_settings = Rc::clone(&opt_working_settings);
        let rp_standalone_mode = Rc::clone(&rp_standalone_mode);
        Rc::new(move |standalone: bool| {
            *rp_standalone_mode.borrow_mut() = standalone;
            let need_fetch = standalone || opt_working_settings.borrow().is_none();
            let opt_working_settings = Rc::clone(&opt_working_settings);
            spawn_local(async move {
                if need_fetch {
                    match tauri::invoke_no_args::<Value>("get_settings").await {
                        Ok(settings) => {
                            let _ = tauri::oo_call(
                                "setCachedAppSettings",
                                &[tauri::to_json_js(&settings)],
                            );
                            *opt_working_settings.borrow_mut() = Some(settings);
                        }
                        Err(e) => {
                            tauri::oo_log(&format!("Failed loading Reading Pane options: {e}"), "err");
                            return;
                        }
                    }
                }
                let guard = opt_working_settings.borrow();
                let empty = json!({});
                let o = guard.as_ref().and_then(|s| s.get("options")).unwrap_or(&empty);
                let mark_on_view = o
                    .get("read_pane_mark_on_view")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                set_checked("rp-mark-on-view", mark_on_view);
                let wait_secs = o
                    .get("read_pane_wait_seconds")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(2);
                set_input_val("rp-wait-secs", &wait_secs.to_string());
                set_checked(
                    "rp-mark-on-sel",
                    o.get("read_pane_mark_on_selection_change")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false),
                );
                set_checked(
                    "rp-single-key",
                    o.get("read_pane_single_key_reading")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(true),
                );
                set_checked(
                    "rp-full-portrait",
                    o.get("read_pane_full_screen_portrait")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(true),
                );
                set_checked(
                    "rp-always-preview",
                    o.get("read_pane_always_preview")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false),
                );
                set_disabled("rp-wait-secs", !mark_on_view);
                reset_modal_position_by_id("reading-pane-options-modal");
                set_hidden("reading-pane-options-modal", false);
            });
        })
    };

    // ---- Editor Options (Proofing) Sub-Dialog ----
    let select_editor_category = Rc::new(|cat: &str| {
        if let Some(d) = doc() {
            if let Ok(btns) = d.query_selector_all(".opt-cat-btn[data-ed-cat]") {
                for i in 0..btns.length() {
                    if let Some(btn) = btns.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                        let act = btn.get_attribute("data-ed-cat").as_deref() == Some(cat);
                        let _ = if act {
                            btn.class_list().add_1("active")
                        } else {
                            btn.class_list().remove_1("active")
                        };
                    }
                }
            }
        }
        set_hidden("ed-page-proofing", cat != "proofing");
        set_hidden("ed-page-placeholder", cat == "proofing");
        set_text(
            "ed-placeholder-heading",
            if cat == "advanced" { "Advanced" } else { "Accessibility" },
        );
    });

    let open_editor_options: Rc<dyn Fn()> = {
        let opt_working_settings = Rc::clone(&opt_working_settings);
        let sel_ed = Rc::clone(&select_editor_category);
        Rc::new(move || {
            let guard = opt_working_settings.borrow();
            let Some(ws) = guard.as_ref() else {
                return;
            };
            let empty = json!({});
            let o = ws.get("options").unwrap_or(&empty);
            set_checked(
                "ed-ignore-upper",
                o.get("spell_ignore_uppercase").and_then(|v| v.as_bool()).unwrap_or(true),
            );
            set_checked(
                "ed-ignore-nums",
                o.get("spell_ignore_numbers").and_then(|v| v.as_bool()).unwrap_or(true),
            );
            set_checked(
                "ed-ignore-inet",
                o.get("spell_ignore_internet_addresses")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true),
            );
            set_checked(
                "ed-flag-repeated",
                o.get("spell_flag_repeated_words")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true),
            );
            set_checked(
                "ed-french-accent",
                o.get("spell_french_accented_uppercase")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
            );
            set_checked(
                "ed-main-dict",
                o.get("spell_main_dictionary_only")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
            );
            set_input_val(
                "ed-french-mode",
                o.get("french_mode")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Traditional and new spellings"),
            );
            set_input_val(
                "ed-spanish-mode",
                o.get("spanish_mode")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Tuteo verb forms only"),
            );
            set_checked(
                "ed-check-typing",
                o.get("spell_check_as_you_type").and_then(|v| v.as_bool()).unwrap_or(true),
            );
            set_checked(
                "ed-mark-grammar",
                o.get("spell_mark_grammar_errors")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true),
            );
            set_checked(
                "ed-confused-words",
                o.get("spell_frequently_confused_words")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true),
            );
            set_checked(
                "ed-grammar-spell",
                o.get("spell_grammar_with_spelling")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
            );
            sel_ed("proofing");
            reset_modal_position_by_id("editor-options-modal");
            set_hidden("editor-options-modal", false);
        })
    };

    let close_editor_options: Rc<dyn Fn()> = Rc::new(|| {
        set_hidden("editor-options-modal", true);
    });

    // ---- Signatures Sub-Dialog ----
    let open_signatures: Rc<dyn Fn()> = {
        let opt_working_settings = Rc::clone(&opt_working_settings);
        Rc::new(move || {
            let guard = opt_working_settings.borrow();
            let Some(ws) = guard.as_ref() else {
                return;
            };
            let sig = ws
                .get("options")
                .and_then(|o| o.get("default_signature"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            set_input_val("sig-textarea", sig);
            reset_modal_position_by_id("signatures-modal");
            set_hidden("signatures-modal", false);
        })
    };

    let close_signatures: Rc<dyn Fn()> = Rc::new(|| {
        set_hidden("signatures-modal", true);
    });

    // ==================== WIRE EVENTS ====================

    bind_event("opt-gen-confirm-del", "change", |e: Event| {
        if let Some(cb) = e.target().and_then(|t| t.dyn_into::<HtmlInputElement>().ok()) {
            set_checked("opt-adv-confirm-del", cb.checked());
        }
    });
    bind_event("opt-adv-confirm-del", "change", |e: Event| {
        if let Some(cb) = e.target().and_then(|t| t.dyn_into::<HtmlInputElement>().ok()) {
            set_checked("opt-gen-confirm-del", cb.checked());
        }
    });

    for id in [
        "opt-autosave",
        "opt-mark-expired",
        "opt-new-mail-check",
        "tc-dont-download-pics",
    ] {
        let sync = Rc::clone(&sync_interlocked_controls);
        bind_event(id, "change", move |_| sync());
    }

    if let Some(d) = doc() {
        if let Ok(btns) = d.query_selector_all(".opt-cat-btn[data-opt-cat]") {
            for i in 0..btns.length() {
                if let Some(btn) = btns.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                    let cat = btn.get_attribute("data-opt-cat").unwrap_or_else(|| "general".to_string());
                    let sc = Rc::clone(&select_options_category);
                    let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_| sc(&cat));
                    let _ = btn.add_event_listener_with_callback("click", cb.as_ref().unchecked_ref());
                    cb.forget();
                }
            }
        }
        if let Ok(btns) = d.query_selector_all(".tc-sub-btn[data-tc-tab]") {
            for i in 0..btns.length() {
                if let Some(btn) = btns.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                    let tab = btn
                        .get_attribute("data-tc-tab")
                        .unwrap_or_else(|| "autodownload".to_string());
                    let st = Rc::clone(&select_trust_center_tab);
                    let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_| st(&tab));
                    let _ = btn.add_event_listener_with_callback("click", cb.as_ref().unchecked_ref());
                    cb.forget();
                }
            }
        }
        if let Ok(btns) = d.query_selector_all("[data-planned]") {
            for i in 0..btns.length() {
                if let Some(btn) = btns.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                    let label = btn.get_attribute("data-planned").unwrap_or_default();
                    let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_| {
                        set_opt_feedback(&format!(
                            "{label} is planned for a future version of OpenOutlook."
                        ));
                    });
                    let _ = btn.add_event_listener_with_callback("click", cb.as_ref().unchecked_ref());
                    cb.forget();
                }
            }
        }
        if let Ok(btns) = d.query_selector_all(".opt-cat-btn[data-ed-cat]") {
            for i in 0..btns.length() {
                if let Some(btn) = btns.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                    let cat = btn.get_attribute("data-ed-cat").unwrap_or_else(|| "proofing".to_string());
                    let se = Rc::clone(&select_editor_category);
                    let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_| se(&cat));
                    let _ = btn.add_event_listener_with_callback("click", cb.as_ref().unchecked_ref());
                    cb.forget();
                }
            }
        }
    }

    {
        let open_o = Rc::clone(&open_options);
        bind_click("btn-backstage-options", move || open_o("general".to_string()));
    }
    bind_click("btn-opt-help", || {
        set_opt_feedback(
            "OK saves every page to openoutlook-rust-settings.json. Cancel or Esc discards changes.",
        );
    });
    {
        let cl = Rc::clone(&close_options);
        bind_click("btn-opt-cancel", move || cl());
    }
    {
        let cl = Rc::clone(&close_options);
        bind_click("btn-opt-x", move || cl());
    }
    {
        let cl = Rc::clone(&close_options);
        bind_backdrop_close("outlook-options-modal", move || cl());
    }
    {
        let ws_rc = Rc::clone(&opt_working_settings);
        let collect = Rc::clone(&collect_options_from_ui);
        let cl = Rc::clone(&close_options);
        bind_click("btn-opt-ok", move || {
            if ws_rc.borrow().is_none() {
                return;
            }
            let snap = get_shell_snapshot();
            let prev_block = snap
                .cached_app_settings
                .as_ref()
                .and_then(|s| s.get("trust_center"))
                .and_then(|t| t.get("block_external_images"))
                .and_then(|v| v.as_bool());
            let prev_safe_permit = snap
                .cached_app_settings
                .as_ref()
                .and_then(|s| s.get("trust_center"))
                .and_then(|t| t.get("permit_safe_senders_download"))
                .and_then(|v| v.as_bool());
            let prev_gpu_pref = snap
                .cached_app_settings
                .as_ref()
                .and_then(|s| s.get("options"))
                .and_then(|o| o.get("webkit_gpu_preference"))
                .and_then(|v| v.as_str())
                .unwrap_or("auto")
                .to_string();
            let prev_dmabuf = snap
                .cached_app_settings
                .as_ref()
                .and_then(|s| s.get("options"))
                .and_then(|o| o.get("webkit_disable_dmabuf_on_nvidia_wayland"))
                .and_then(|v| v.as_bool())
                .unwrap_or(true);

            let (options, trust_center, confirm_permanent_delete) = collect();
            let cl = Rc::clone(&cl);
            spawn_local(async move {
                match tauri::invoke::<_, Value>(
                    "save_outlook_options",
                    &SaveOptionsArgs {
                        options,
                        trust_center,
                        confirm_permanent_delete,
                    },
                )
                .await
                {
                    Ok(saved) => {
                        let _ = tauri::oo_call("applyRuntimeOptions", &[tauri::to_json_js(&saved)]);
                        cl();
                        let new_gpu = saved
                            .get("options")
                            .and_then(|o| o.get("webkit_gpu_preference"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("auto");
                        let new_dmabuf = saved
                            .get("options")
                            .and_then(|o| o.get("webkit_disable_dmabuf_on_nvidia_wayland"))
                            .and_then(|v| v.as_bool())
                            .unwrap_or(true);
                        if new_gpu != prev_gpu_pref || new_dmabuf != prev_dmabuf {
                            tauri::oo_set_status(
                                "Outlook Options saved — restart OpenOutlook to apply GPU rendering changes.",
                            );
                            tauri::oo_log(
                                "Saved Outlook Options (restart OpenOutlook to apply new GPU selection).",
                                "ok",
                            );
                        } else {
                            tauri::oo_set_status("Outlook Options saved.");
                            tauri::oo_log("Saved Outlook Options.", "ok");
                        }

                        let new_block = saved
                            .get("trust_center")
                            .and_then(|t| t.get("block_external_images"))
                            .and_then(|v| v.as_bool());
                        let new_safe = saved
                            .get("trust_center")
                            .and_then(|t| t.get("permit_safe_senders_download"))
                            .and_then(|v| v.as_bool());
                        let snap_now = get_shell_snapshot();
                        if let (Some(sid), Some(nid)) = (snap_now.active_msg_store_id, snap_now.active_msg_nid) {
                            if new_block != prev_block || new_safe != prev_safe_permit {
                                let _ = tauri::oo_call_async(
                                    "openMessage",
                                    &[
                                        wasm_bindgen::JsValue::from_str(&sid),
                                        wasm_bindgen::JsValue::from_f64(nid as f64),
                                        wasm_bindgen::JsValue::FALSE,
                                    ],
                                )
                                .await;
                            }
                        }
                    }
                    Err(e) => {
                        set_opt_feedback(&format!("Could not save options: {e}"));
                        tauri::oo_log(&format!("Save Outlook Options failed: {e}"), "err");
                    }
                }
            });
        });
    }

    // Quick action buttons
    {
        let cl = Rc::clone(&close_options);
        let open_as = Rc::clone(&open_account_settings);
        bind_click("opt-btn-open-datafiles", move || {
            cl();
            open_as("datafiles".to_string());
        });
    }
    {
        let cl = Rc::clone(&close_options);
        bind_click("opt-btn-check-archive", move || {
            cl();
            let sid = get_shell_snapshot()
                .active_store_id
                .as_deref()
                .map(wasm_bindgen::JsValue::from_str)
                .unwrap_or(wasm_bindgen::JsValue::NULL);
            let _ = tauri::oo_call("runVerifyPst", &[sid]);
        });
    }
    {
        let cl = Rc::clone(&close_options);
        bind_click("opt-btn-open-diagnostics", move || {
            cl();
            let _ = tauri::oo_call(
                "openBackstage",
                &[wasm_bindgen::JsValue::from_str("diagnostics")],
            );
        });
    }

    let run_import_orig: Rc<dyn Fn()> = {
        let ws_rc = Rc::clone(&opt_working_settings);
        let apply_ui = Rc::clone(&apply_options_to_ui);
        Rc::new(move || {
            let ws_rc = Rc::clone(&ws_rc);
            let apply_ui = Rc::clone(&apply_ui);
            spawn_local(async move {
                match tauri::invoke_no_args::<Value>("import_original_openoutlook_options").await {
                    Ok(saved) => {
                        let _ = tauri::oo_call("applyRuntimeOptions", &[tauri::to_json_js(&saved)]);
                        *ws_rc.borrow_mut() = Some(saved.clone());
                        apply_ui(&saved);
                        set_opt_feedback(
                            "Imported options from original OpenOutlook (~/.config/OpenOutlook/options.json, read-only).",
                        );
                        tauri::oo_log("Imported options from original OpenOutlook (read-only).", "ok");
                    }
                    Err(e) => {
                        set_opt_feedback(&format!("Import note: {e}"));
                        tauri::oo_log(
                            &format!("Import original OpenOutlook options failed: {e}"),
                            "warn",
                        );
                    }
                }
            });
        })
    };
    {
        let imp = Rc::clone(&run_import_orig);
        bind_click("opt-btn-import-orig", move || imp());
    }
    {
        let imp = Rc::clone(&run_import_orig);
        bind_click("opt-btn-adv-import-orig", move || imp());
    }

    // Reading Pane sub-dialog events
    bind_event("rp-mark-on-view", "change", |e: Event| {
        if let Some(cb) = e.target().and_then(|t| t.dyn_into::<HtmlInputElement>().ok()) {
            set_disabled("rp-wait-secs", !cb.checked());
        }
    });
    {
        let open_rp = Rc::clone(&open_reading_pane);
        bind_click("opt-btn-reading-pane", move || open_rp(false));
    }
    {
        let cl = Rc::clone(&close_reading_pane);
        bind_click("btn-rp-cancel", move || cl());
    }
    {
        let cl = Rc::clone(&close_reading_pane);
        bind_click("btn-rp-x", move || cl());
    }
    {
        let cl = Rc::clone(&close_reading_pane);
        bind_backdrop_close("reading-pane-options-modal", move || cl());
    }
    {
        let ws_rc = Rc::clone(&opt_working_settings);
        let standalone_rc = Rc::clone(&rp_standalone_mode);
        let cl = Rc::clone(&close_reading_pane);
        bind_click("btn-rp-ok", move || {
            let Some(mut ws) = ws_rc.borrow().clone() else {
                return;
            };
            let mut o = ws.get("options").cloned().unwrap_or_else(|| json!({}));
            let wait = input_val("rp-wait-secs")
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .map(|n| (n.round() as i64).clamp(0, 300))
                .unwrap_or(2);
            if let Some(obj) = o.as_object_mut() {
                obj.insert(
                    "read_pane_mark_on_view".to_string(),
                    json!(is_checked("rp-mark-on-view")),
                );
                obj.insert("read_pane_wait_seconds".to_string(), json!(wait));
                obj.insert(
                    "read_pane_mark_on_selection_change".to_string(),
                    json!(is_checked("rp-mark-on-sel")),
                );
                obj.insert(
                    "read_pane_single_key_reading".to_string(),
                    json!(is_checked("rp-single-key")),
                );
                obj.insert(
                    "read_pane_full_screen_portrait".to_string(),
                    json!(is_checked("rp-full-portrait")),
                );
                obj.insert(
                    "read_pane_always_preview".to_string(),
                    json!(is_checked("rp-always-preview")),
                );
            }
            if let Some(ws_obj) = ws.as_object_mut() {
                ws_obj.insert("options".to_string(), o.clone());
            }
            *ws_rc.borrow_mut() = Some(ws.clone());

            let is_standalone = *standalone_rc.borrow();
            let cl = Rc::clone(&cl);
            if is_standalone {
                let tc = ws.get("trust_center").cloned().unwrap_or_else(|| json!({}));
                let confirm_del = ws
                    .get("confirm_permanent_delete")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                spawn_local(async move {
                    match tauri::invoke::<_, Value>(
                        "save_outlook_options",
                        &SaveOptionsArgs {
                            options: o,
                            trust_center: tc,
                            confirm_permanent_delete: confirm_del,
                        },
                    )
                    .await
                    {
                        Ok(saved) => {
                            let _ = tauri::oo_call("applyRuntimeOptions", &[tauri::to_json_js(&saved)]);
                            tauri::oo_set_status("Reading Pane options saved.");
                        }
                        Err(e) => tauri::oo_log(&format!("Failed saving Reading Pane options: {e}"), "err"),
                    }
                    cl();
                });
            } else {
                set_opt_feedback("Reading Pane options updated. Click OK to save all changes.");
                cl();
            }
        });
    }

    // Editor Options sub-dialog events
    {
        let open_ed = Rc::clone(&open_editor_options);
        bind_click("opt-btn-editor-options", move || open_ed());
    }
    {
        let open_ed = Rc::clone(&open_editor_options);
        bind_click("opt-btn-spelling", move || open_ed());
    }
    {
        let cl = Rc::clone(&close_editor_options);
        bind_click("btn-ed-cancel", move || cl());
    }
    {
        let cl = Rc::clone(&close_editor_options);
        bind_click("btn-ed-x", move || cl());
    }
    {
        let cl = Rc::clone(&close_editor_options);
        bind_backdrop_close("editor-options-modal", move || cl());
    }
    {
        let ws_rc = Rc::clone(&opt_working_settings);
        let cl = Rc::clone(&close_editor_options);
        bind_click("btn-ed-ok", move || {
            if let Some(ws) = ws_rc.borrow_mut().as_mut() {
                let mut o = ws.get("options").cloned().unwrap_or_else(|| json!({}));
                let fr = input_val("ed-french-mode");
                let sp = input_val("ed-spanish-mode");
                if let Some(obj) = o.as_object_mut() {
                    obj.insert("spell_ignore_uppercase".to_string(), json!(is_checked("ed-ignore-upper")));
                    obj.insert("spell_ignore_numbers".to_string(), json!(is_checked("ed-ignore-nums")));
                    obj.insert("spell_ignore_internet_addresses".to_string(), json!(is_checked("ed-ignore-inet")));
                    obj.insert("spell_flag_repeated_words".to_string(), json!(is_checked("ed-flag-repeated")));
                    obj.insert("spell_french_accented_uppercase".to_string(), json!(is_checked("ed-french-accent")));
                    obj.insert("spell_main_dictionary_only".to_string(), json!(is_checked("ed-main-dict")));
                    obj.insert(
                        "french_mode".to_string(),
                        json!(if fr.is_empty() { "Traditional and new spellings".to_string() } else { fr }),
                    );
                    obj.insert(
                        "spanish_mode".to_string(),
                        json!(if sp.is_empty() { "Tuteo verb forms only".to_string() } else { sp }),
                    );
                    obj.insert("spell_check_as_you_type".to_string(), json!(is_checked("ed-check-typing")));
                    obj.insert("spell_mark_grammar_errors".to_string(), json!(is_checked("ed-mark-grammar")));
                    obj.insert("spell_frequently_confused_words".to_string(), json!(is_checked("ed-confused-words")));
                    obj.insert("spell_grammar_with_spelling".to_string(), json!(is_checked("ed-grammar-spell")));
                }
                if let Some(ws_obj) = ws.as_object_mut() {
                    ws_obj.insert("options".to_string(), o);
                }
                set_opt_feedback("Editor Options updated. Click OK to save all changes.");
                cl();
            }
        });
    }

    // Signatures sub-dialog events
    {
        let open_sig = Rc::clone(&open_signatures);
        bind_click("opt-btn-signatures", move || open_sig());
    }
    {
        let cl = Rc::clone(&close_signatures);
        bind_click("btn-sig-cancel", move || cl());
    }
    {
        let cl = Rc::clone(&close_signatures);
        bind_click("btn-sig-x", move || cl());
    }
    {
        let cl = Rc::clone(&close_signatures);
        bind_backdrop_close("signatures-modal", move || cl());
    }
    {
        let ws_rc = Rc::clone(&opt_working_settings);
        let cl = Rc::clone(&close_signatures);
        bind_click("btn-sig-ok", move || {
            if let Some(ws) = ws_rc.borrow_mut().as_mut() {
                let mut o = ws.get("options").cloned().unwrap_or_else(|| json!({}));
                if let Some(obj) = o.as_object_mut() {
                    obj.insert("default_signature".to_string(), json!(input_val("sig-textarea")));
                }
                if let Some(ws_obj) = ws.as_object_mut() {
                    ws_obj.insert("options".to_string(), o);
                }
                set_opt_feedback("Signature updated. Click OK to save all changes.");
                cl();
            }
        });
    }

    OptionsDialogsApi {
        open_options,
        close_options,
        open_reading_pane,
        close_reading_pane,
        close_editor_options,
        close_signatures,
    }
}
