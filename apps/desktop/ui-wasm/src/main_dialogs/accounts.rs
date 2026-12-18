//! Classic Outlook Backstage controllers (Info, Save As, Save Attachments, Print,
//! Office Account), 4-Tab Account Settings modal (`Email | Data Files | Junk Cleaner | Inbox Cleaner`),
//! and Data File Settings + Check/Repair sub-modal.

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen_futures::spawn_local;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;
use web_sys::{
    Element, Event, HtmlButtonElement, HtmlElement, HtmlInputElement, HtmlSelectElement, MouseEvent,
};

use crate::main_dialogs::junk::rule_id_to_field;
use crate::main_dialogs::{
    avatar_color, bind_backdrop_close, bind_click, bind_click_event, bind_event, doc, format_bytes,
    get_el, get_shell_snapshot, initials_from, input_val, is_checked, open_popup_menu,
    reset_modal_position_by_id, set_checked, set_disabled, set_hidden, set_input_val, set_text,
    AccountSummaryDto, PopupItem, SharedState,
};
use crate::tauri::{self, ClosureBag, SaveDialogFilter, SaveDialogOptions};

thread_local! {
    static BS_ATTS_CLOSURES: RefCell<ClosureBag> = RefCell::new(ClosureBag::default());
    static AS_EMAIL_CLOSURES: RefCell<ClosureBag> = RefCell::new(ClosureBag::default());
    static AS_DF_CLOSURES: RefCell<ClosureBag> = RefCell::new(ClosureBag::default());
    static AS_JUNK_RULES_CLOSURES: RefCell<ClosureBag> = RefCell::new(ClosureBag::default());
    static AS_INBOX_RULES_CLOSURES: RefCell<ClosureBag> = RefCell::new(ClosureBag::default());
}

use oo_ipc::{DataFileRow as DataFileRowDto, StoreSummary as PstSummaryDto};

#[derive(Debug, Clone, Default, Deserialize)]
struct CheckReport {
    #[serde(default)]
    problems: u64,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct VerifyReport {
    #[serde(default)]
    blocks: u64,
    #[serde(default)]
    crc_errors: u64,
    #[serde(default)]
    problems: u64,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct RepairReportDto {
    #[serde(default)]
    store_name: String,
    #[serde(default)]
    check: Option<CheckReport>,
    #[serde(default)]
    verify: Option<VerifyReport>,
    #[serde(default)]
    fix: Option<Value>,
    #[serde(default)]
    check_text: Option<String>,
    #[serde(default)]
    verify_text: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AccountIdArg {
    account_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SetSyncWindowArgs {
    account_id: String,
    months: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReorderAccountsArgs {
    account_ids: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CreateNewPstArgs {
    dest_path: String,
    display_name: Option<String>,
}

#[derive(Serialize)]
struct PathArg {
    path: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StoreIdArg {
    store_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SetEditableArgs {
    store_id: String,
    allow_editing: bool,
    create_backup: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RepairPstArgs {
    store_id: String,
    apply: bool,
}

#[derive(Serialize)]
struct UrlArg {
    url: String,
}

fn account_type_display(provider: &str) -> &'static str {
    match provider.to_ascii_lowercase().as_str() {
        "google" => "Gmail (send and receive)",
        "microsoft" => "Outlook.com / Hotmail (mail and calendar)",
        _ => "Local Outlook Data File (.pst)",
    }
}

pub struct AccountsDialogsApi {
    pub refresh_backstage_info_header: Rc<dyn Fn()>,
    pub refresh_backstage_message_pages: Rc<dyn Fn()>,
    pub refresh_office_account_page: Rc<dyn Fn()>,
    pub open_account_settings: Rc<dyn Fn(String)>,
    pub close_account_settings: Rc<dyn Fn()>,
    pub close_data_file_settings: Rc<dyn Fn()>,
}

pub fn init(
    shared: SharedState,
    open_junk_options: Rc<dyn Fn(String)>,
    open_clean_junk: Rc<dyn Fn(Option<String>)>,
) -> AccountsDialogsApi {
    let as_selected_account_id: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let as_selected_store_id: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let as_default_account_id: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let as_accounts: Rc<RefCell<Vec<AccountSummaryDto>>> = Rc::new(RefCell::new(Vec::new()));
    let as_data_files: Rc<RefCell<Vec<DataFileRowDto>>> = Rc::new(RefCell::new(Vec::new()));
    let as_cleaner_draft: Rc<RefCell<Option<Value>>> = Rc::new(RefCell::new(None));
    let dfs_current_row: Rc<RefCell<Option<DataFileRowDto>>> = Rc::new(RefCell::new(None));

    // ==================== BACKSTAGE CONTROLLERS ====================

    let get_selected_backstage_account = || -> Option<AccountSummaryDto> {
        let snap = get_shell_snapshot();
        let chosen_id = input_val("bs-account-select");
        if !chosen_id.is_empty() {
            if let Some(a) = snap.connected_accounts.iter().find(|a| a.id == chosen_id) {
                return Some(a.clone());
            }
        }
        let active_acct_id = snap
            .active_store_id
            .as_deref()
            .and_then(|sid| snap.mounted_stores.iter().find(|s| s.store_id == sid))
            .and_then(|s| s.account_id.as_deref());
        if let Some(aid) = active_acct_id {
            if let Some(a) = snap.connected_accounts.iter().find(|a| a.id == aid) {
                return Some(a.clone());
            }
        }
        snap.connected_accounts.into_iter().next()
    };

    let update_backstage_selected_account_display = Rc::new(move || {
        let acct = get_selected_backstage_account();
        if let Some(a) = acct {
            if let Some(el) = get_el::<HtmlElement>("bs-profile-initials") {
                el.set_text_content(Some(&initials_from(&a.display_name, &a.email)));
                let _ = el.style().set_property("background", avatar_color(&a.email));
            }
            let lbl = if a.display_name.is_empty() {
                a.email.as_str()
            } else {
                a.display_name.as_str()
            };
            set_text("bs-profile-label", lbl);
            let is_google = a.provider.eq_ignore_ascii_case("google");
            set_text(
                "bs-weblink-btn",
                if is_google {
                    "https://mail.google.com/"
                } else {
                    "https://outlook.live.com/owa/"
                },
            );
        } else {
            set_text("bs-profile-initials", "O");
            set_text("bs-profile-label", "No account connected");
            set_text("bs-weblink-btn", "https://outlook.live.com/owa/");
        }
    });

    let refresh_backstage_info_header: Rc<dyn Fn()> = {
        let upd_disp = Rc::clone(&update_backstage_selected_account_display);
        Rc::new(move || {
            let snap = get_shell_snapshot();
            if let (Some(sel), Some(d)) = (get_el::<HtmlSelectElement>("bs-account-select"), doc()) {
                let prev = sel.value();
                sel.set_inner_html("");
                if snap.connected_accounts.is_empty() {
                    if let Ok(opt) = d.create_element("option") {
                        let _ = opt.set_attribute("value", "");
                        opt.set_text_content(Some("No cloud account signed in — click + Add Account"));
                        let _ = sel.append_child(&opt);
                    }
                } else {
                    for acct in &snap.connected_accounts {
                        if let Ok(opt) = d.create_element("option") {
                            let _ = opt.set_attribute("value", &acct.id);
                            let kind = if acct.provider.eq_ignore_ascii_case("google") {
                                "Gmail / Google"
                            } else {
                                "Microsoft Exchange / Outlook.com"
                            };
                            let suffix = if snap.auth_expired.contains_key(&acct.id) {
                                " — ⚠ Sign-in expired"
                            } else {
                                ""
                            };
                            opt.set_text_content(Some(&format!(
                                "{}  ({kind}{suffix})",
                                acct.email
                            )));
                            let _ = sel.append_child(&opt);
                        }
                    }
                    if !prev.is_empty() && snap.connected_accounts.iter().any(|a| a.id == prev) {
                        sel.set_value(&prev);
                    } else if let Some(aid) = snap
                        .active_store_id
                        .as_deref()
                        .and_then(|sid| snap.mounted_stores.iter().find(|s| s.store_id == sid))
                        .and_then(|s| s.account_id.as_deref())
                    {
                        sel.set_value(aid);
                    }
                }
            }
            upd_disp();

            let acct_count = snap
                .mounted_stores
                .iter()
                .filter(|s| s.kind == "account")
                .count();
            let pst_count = snap
                .mounted_stores
                .iter()
                .filter(|s| s.kind == "pst")
                .count();
            set_text(
                "bs-mailbox-storage-summary",
                &format!(
                    "Mounted stores: {acct_count} cloud mailbox(es) and {pst_count} local PST archive(s). Manage data files or open read-only PST/OST files."
                ),
            );
            if snap.connected_accounts.is_empty() || !snap.auth_expired.is_empty() {
                set_hidden("bs-manage-accounts-drawer", false);
            }
        })
    };

    let refresh_backstage_message_pages: Rc<dyn Fn()> = Rc::new(|| {
        let snap = get_shell_snapshot();
        let has_msg = snap.active_msg_nid.is_some() && snap.active_rendered_msg.is_some();
        let subj = snap
            .active_rendered_msg
            .as_ref()
            .map(|m| m.subject.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("(No subject)");

        // Save As
        let save_summary = if has_msg {
            format!("Selected message: \"{subj}\". Export it as a standard RFC 2822 .eml file.")
        } else {
            "Select a message in Mail first to export it as an .eml file.".to_string()
        };
        set_text("bs-saveas-summary", &save_summary);
        set_disabled("bs-btn-save-eml", !has_msg);

        // Save Attachments
        if let (Some(att_list), Some(d)) = (get_el::<Element>("bs-atts-list"), doc()) {
            att_list.set_inner_html("");
            BS_ATTS_CLOSURES.with(|b| b.borrow_mut().clear_deferred());
            let visible_atts: Vec<_> = snap
                .active_rendered_msg
                .as_ref()
                .map(|m| m.attachments.iter().filter(|a| !a.hidden).cloned().collect())
                .unwrap_or_default();
            if !has_msg {
                set_text(
                    "bs-atts-summary",
                    "Select a message in Mail first to view and save its attachments.",
                );
            } else if visible_atts.is_empty() {
                set_text("bs-atts-summary", &format!("\"{subj}\" has no file attachments."));
            } else {
                set_text(
                    "bs-atts-summary",
                    &format!("{} attachment(s) on \"{subj}\":", visible_atts.len()),
                );
                let msg_sid = snap.active_msg_store_id.clone().unwrap_or_default();
                let msg_nid = snap.active_msg_nid.unwrap_or(0);
                for att in visible_atts {
                    let Ok(row) = d.create_element("div") else {
                        continue;
                    };
                    row.set_class_name("bs-row");
                    let _ = row.set_attribute("style", "margin-bottom:0;");

                    let att_json = json!({
                        "index": att.index,
                        "filename": att.filename,
                        "size": att.size,
                        "hidden": att.hidden
                    });
                    if let Ok(b_el) = d.create_element("button") {
                        if let Ok(btn) = b_el.dyn_into::<HtmlButtonElement>() {
                            btn.set_type("button");
                            btn.set_class_name("bs-action-btn");
                            let sz = format_bytes(att.size);
                            let sz_label = if sz.is_empty() { "file" } else { &sz };
                            btn.set_text_content(Some(&format!(
                                "📎 Save \"{}\" ({sz_label})…",
                                att.filename
                            )));
                            let sid = msg_sid.clone();
                            let aj = att_json.clone();
                            let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_| {
                                let _ = tauri::oo_call(
                                    "saveAttachmentAs",
                                    &[
                                        wasm_bindgen::JsValue::from_str(&sid),
                                        wasm_bindgen::JsValue::from_f64(msg_nid as f64),
                                        tauri::to_json_js(&aj),
                                    ],
                                );
                            });
                            let _ = btn.add_event_listener_with_callback(
                                "click",
                                cb.as_ref().unchecked_ref(),
                            );
                            BS_ATTS_CLOSURES.with(|b| b.borrow_mut().push(cb));
                            let _ = row.append_child(&btn);
                        }
                    }
                    if let Ok(b_el) = d.create_element("button") {
                        if let Ok(btn) = b_el.dyn_into::<HtmlButtonElement>() {
                            btn.set_type("button");
                            btn.set_class_name("btn btn-small");
                            btn.set_text_content(Some("Open"));
                            let sid = msg_sid.clone();
                            let aj = att_json;
                            let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_| {
                                let _ = tauri::oo_call(
                                    "openAttachmentFile",
                                    &[
                                        wasm_bindgen::JsValue::from_str(&sid),
                                        wasm_bindgen::JsValue::from_f64(msg_nid as f64),
                                        tauri::to_json_js(&aj),
                                    ],
                                );
                            });
                            let _ = btn.add_event_listener_with_callback(
                                "click",
                                cb.as_ref().unchecked_ref(),
                            );
                            BS_ATTS_CLOSURES.with(|b| b.borrow_mut().push(cb));
                            let _ = row.append_child(&btn);
                        }
                    }
                    let _ = att_list.append_child(&row);
                }
            }
        }

        // Print
        let print_summary = if has_msg {
            format!("Selected message: \"{subj}\". Open in a standalone window or print.")
        } else {
            "Select a message in Mail first to open or print it.".to_string()
        };
        set_text("bs-print-summary", &print_summary);
        set_disabled("bs-btn-print-popout", !has_msg);
    });

    let refresh_office_account_page: Rc<dyn Fn()> = Rc::new(|| {
        let snap = get_shell_snapshot();
        if let (Some(users_el), Some(d)) = (get_el::<Element>("bs-office-users"), doc()) {
            users_el.set_inner_html("");
            if snap.connected_accounts.is_empty() {
                users_el.set_inner_html(
                    "<div style=\"font-size:12.5px;color:var(--text-muted);\">No cloud accounts signed in.</div>",
                );
            } else {
                for acct in &snap.connected_accounts {
                    if let Ok(div) = d.create_element("div") {
                        let _ = div.set_attribute(
                            "style",
                            "display:flex;align-items:center;gap:10px;margin-bottom:8px;",
                        );
                        if let Ok(av) = d.create_element("div") {
                            av.set_class_name("sender-avatar");
                            let _ = av.set_attribute(
                                "style",
                                &format!(
                                    "width:30px;height:30px;font-size:12px;background:{};",
                                    avatar_color(&acct.email)
                                ),
                            );
                            av.set_text_content(Some(&initials_from(&acct.display_name, &acct.email)));
                            let _ = div.append_child(&av);
                        }
                        if let Ok(info) = d.create_element("div") {
                            if let Ok(nm) = d.create_element("div") {
                                let _ = nm.set_attribute("style", "font-weight:600;font-size:13px;");
                                let name_txt = if acct.display_name.is_empty() {
                                    acct.email.as_str()
                                } else {
                                    acct.display_name.as_str()
                                };
                                nm.set_text_content(Some(name_txt));
                                if let Some(reason) = snap.auth_expired.get(&acct.id) {
                                    if let Ok(badge) = d.create_element("span") {
                                        badge.set_class_name("auth-expired-badge");
                                        let _ = badge.set_attribute("title", reason);
                                        badge.set_text_content(Some("⚠ Sign-in expired"));
                                        let _ = nm.append_child(&badge);
                                    }
                                }
                                let _ = info.append_child(&nm);
                            }
                            if let Ok(em) = d.create_element("div") {
                                let _ = em.set_attribute(
                                    "style",
                                    "font-size:12px;color:var(--text-secondary);",
                                );
                                em.set_text_content(Some(&format!(
                                    "{} ({})",
                                    acct.email, acct.provider
                                )));
                                let _ = info.append_child(&em);
                            }
                            let _ = div.append_child(&info);
                        }
                        let _ = users_el.append_child(&div);
                    }
                }
            }
        }
        if !snap.ui_theme.is_empty() {
            set_input_val("bs-theme-select", &snap.ui_theme);
        }
        if let Some(env) = snap.cached_env_info {
            set_text(
                "bs-office-ver-line",
                &format!("Version {} (Rev {})", env.app_version, env.build_revision),
            );
            let ts = if env.build_timestamp.is_empty() {
                "—"
            } else {
                &env.build_timestamp
            };
            let sess = if env.xdg_session_type.is_empty() {
                "native"
            } else {
                &env.xdg_session_type
            };
            set_text(
                "bs-office-details",
                &format!(
                    "Built {ts} · openpst-rs {} (Rust engine) · {}/{} ({sess})",
                    env.openpst_version, env.os, env.arch
                ),
            );
        }
    });

    // ==================== 4-TAB ACCOUNT SETTINGS & DATA FILE SETTINGS ====================

    let close_account_settings: Rc<dyn Fn()> = Rc::new(|| {
        set_hidden("account-settings-modal", true);
    });

    let close_data_file_settings: Rc<dyn Fn()> = Rc::new(|| {
        set_hidden("datafile-settings-modal", true);
    });

    let open_data_file_settings: Rc<dyn Fn(DataFileRowDto)> = {
        let dfs_current_row = Rc::clone(&dfs_current_row);
        Rc::new(move |row: DataFileRowDto| {
            *dfs_current_row.borrow_mut() = Some(row.clone());
            set_text("dfs-title", &format!("Data File Settings — {}", row.name));
            if let Some(d) = doc() {
                if let Ok(Some(tbody)) = d.query_selector("#dfs-table tbody") {
                    tbody.set_inner_html("");
                    let sz = format_bytes(row.size_bytes);
                    let sz_txt = if sz.is_empty() { "0 B".to_string() } else { sz };
                    let kind_txt = if row.kind == "account" {
                        "Local Offline Account Mirror (.pst)"
                    } else {
                        "Outlook Data File (.pst / .ost)"
                    };
                    let info_rows = [
                        ("Display Name", row.name.as_str()),
                        ("File Path", row.location.as_str()),
                        ("Size on Disk", sz_txt.as_str()),
                        ("Type", kind_txt),
                        ("Access Status", row.status.as_str()),
                    ];
                    for (k, v) in info_rows {
                        if let Ok(tr) = d.create_element("tr") {
                            if let Ok(td1) = d.create_element("td") {
                                td1.set_text_content(Some(k));
                                let _ = tr.append_child(&td1);
                            }
                            if let Ok(td2) = d.create_element("td") {
                                td2.set_text_content(Some(v));
                                let _ = td2.set_attribute("style", "word-break:break-all;");
                                let _ = tr.append_child(&td2);
                            }
                            let _ = tbody.append_child(&tr);
                        }
                    }
                }
            }
            if row.can_enable_editing {
                set_hidden("dfs-edit-box", false);
                set_checked("dfs-allow-editing", row.writable);
                set_checked("dfs-create-bak", true);
            } else {
                set_hidden("dfs-edit-box", true);
            }
            set_disabled("btn-dfs-repair", !row.writable);
            set_hidden("dfs-repair-log", true);
            set_text("dfs-repair-log", "");
            reset_modal_position_by_id("datafile-settings-modal");
            set_hidden("datafile-settings-modal", false);
        })
    };

    let update_as_email_toolbar: Rc<dyn Fn()> = {
        let as_accounts = Rc::clone(&as_accounts);
        let as_selected_account_id = Rc::clone(&as_selected_account_id);
        let as_default_account_id = Rc::clone(&as_default_account_id);
        Rc::new(move || {
            let accts = as_accounts.borrow();
            let sel = as_selected_account_id.borrow();
            let def = as_default_account_id.borrow();
            let idx = sel
                .as_deref()
                .and_then(|sid| accts.iter().position(|a| a.id == sid));
            let has_sel = idx.is_some();
            let is_default = has_sel && sel.as_deref() == def.as_deref();
            let snap = get_shell_snapshot();
            let sel_expired = sel
                .as_deref()
                .map(|id| snap.auth_expired.contains_key(id))
                .unwrap_or(false);
            set_disabled("as-email-repair", !has_sel);
            if let Some(btn) = get_el::<Element>("as-email-repair") {
                if let Ok(Some(span)) = btn.query_selector("span") {
                    span.set_text_content(Some(if sel_expired {
                        "Sign In Again"
                    } else {
                        "Repair…"
                    }));
                }
                let _ = if sel_expired {
                    btn.class_list().add_1("btn-danger-solid")
                } else {
                    btn.class_list().remove_1("btn-danger-solid")
                };
            }
            set_disabled("as-email-change", !has_sel);
            set_disabled("as-email-default", !has_sel || is_default);
            set_disabled("as-email-remove", !has_sel);
            set_disabled("as-email-up", !has_sel || idx.unwrap_or(0) == 0);
            set_disabled(
                "as-email-down",
                !has_sel || idx.unwrap_or(0) + 1 >= accts.len(),
            );
        })
    };

    let update_as_data_files_toolbar: Rc<dyn Fn()> = {
        let as_data_files = Rc::clone(&as_data_files);
        let as_selected_store_id = Rc::clone(&as_selected_store_id);
        Rc::new(move || {
            let dfs = as_data_files.borrow();
            let sel = as_selected_store_id.borrow();
            let row = sel
                .as_deref()
                .and_then(|sid| dfs.iter().find(|r| r.store_id == sid));
            let has_sel = row.is_some();
            set_disabled("as-df-settings", !has_sel);
            set_disabled(
                "as-df-default",
                !row.map(|r| r.kind == "account" && !r.is_default).unwrap_or(false),
            );
            set_disabled(
                "as-df-remove",
                !row.map(|r| r.kind == "pst" || r.kind == "sample").unwrap_or(false),
            );
            set_disabled("as-df-open-loc", !has_sel);
        })
    };

    // Forward declarations for recursive refresh/render calls
    let refresh_as_modal_data: crate::main_dialogs::DeferredFn = Rc::new(RefCell::new(None));
    let render_as_email_table: crate::main_dialogs::DeferredFn = Rc::new(RefCell::new(None));
    let render_as_df_table: crate::main_dialogs::DeferredFn = Rc::new(RefCell::new(None));

    {
        let as_accounts = Rc::clone(&as_accounts);
        let as_selected_account_id = Rc::clone(&as_selected_account_id);
        let as_default_account_id = Rc::clone(&as_default_account_id);
        let update_tb = Rc::clone(&update_as_email_toolbar);
        let self_r = Rc::clone(&render_as_email_table);
        let ref_data = Rc::clone(&refresh_as_modal_data);
        *render_as_email_table.borrow_mut() = Some(Rc::new(move || {
            let Some(d) = doc() else {
                return;
            };
            let Ok(Some(tbody)) = d.query_selector("#as-email-table tbody") else {
                return;
            };
            tbody.set_inner_html("");
            AS_EMAIL_CLOSURES.with(|b| b.borrow_mut().clear_deferred());
            let accts = as_accounts.borrow().clone();
            if accts.is_empty() {
                if let Ok(tr) = d.create_element("tr") {
                    if let Ok(td) = d.create_element("td") {
                        let _ = td.set_attribute("colspan", "3");
                        let _ = td.set_attribute(
                            "style",
                            "color:var(--text-muted);text-align:center;padding:26px;",
                        );
                        td.set_text_content(Some(
                            "No email accounts connected yet. Click New… above to sign in with Microsoft or Google.",
                        ));
                        let _ = tr.append_child(&td);
                    }
                    let _ = tbody.append_child(&tr);
                }
                *as_selected_account_id.borrow_mut() = None;
                update_tb();
                return;
            }
            {
                let mut sel = as_selected_account_id.borrow_mut();
                if sel.as_deref().map(|id| !accts.iter().any(|a| a.id == id)).unwrap_or(true) {
                    *sel = Some(accts[0].id.clone());
                }
            }
            let cur_sel = as_selected_account_id.borrow().clone();
            let def_id = as_default_account_id.borrow().clone();
            let auth_expired = get_shell_snapshot().auth_expired;

            for acct in accts {
                let Ok(tr) = d.create_element("tr") else {
                    continue;
                };
                let is_def = def_id.as_deref() == Some(acct.id.as_str());
                if cur_sel.as_deref() == Some(acct.id.as_str()) {
                    let _ = tr.class_list().add_1("selected");
                }

                // Name cell
                if let Ok(td_name) = d.create_element("td") {
                    if let Ok(wrap) = d.create_element("div") {
                        wrap.set_class_name("as-name-cell");
                        if let Ok(chk) = d.create_element("span") {
                            chk.set_class_name("as-default-check");
                            chk.set_text_content(Some(if is_def { "✓" } else { "" }));
                            let _ = wrap.append_child(&chk);
                        }
                        if let Ok(nm) = d.create_element("span") {
                            nm.set_text_content(Some(&acct.email));
                            if is_def {
                                let _ = nm.set_attribute("style", "font-weight:600;");
                            }
                            let _ = wrap.append_child(&nm);
                        }
                        if let Some(reason) = auth_expired.get(&acct.id) {
                            if let Ok(badge) = d.create_element("span") {
                                badge.set_class_name("auth-expired-badge");
                                let _ = badge.set_attribute("title", reason);
                                badge.set_text_content(Some("⚠ Sign-in expired"));
                                let _ = wrap.append_child(&badge);
                            }
                        }
                        let _ = td_name.append_child(&wrap);
                    }
                    let _ = tr.append_child(&td_name);
                }

                // Type cell
                if let Ok(td_type) = d.create_element("td") {
                    let _ = td_type.set_attribute("style", "color:var(--text-secondary);");
                    td_type.set_text_content(Some(account_type_display(&acct.provider)));
                    let _ = tr.append_child(&td_type);
                }

                // Mail-to-keep-offline window cell
                if let Ok(td_win) = d.create_element("td") {
                    if let Ok(sel_el) = d.create_element("select") {
                        if let Ok(sel) = sel_el.dyn_into::<HtmlSelectElement>() {
                            sel.set_class_name("as-window-select");
                            sel.set_title("How much mail this computer keeps a copy of");
                            let cur = acct.sync_months.unwrap_or(12);
                            let mut opts: Vec<(u32, String)> = vec![
                                (1, "1 month".to_string()),
                                (3, "3 months".to_string()),
                                (6, "6 months".to_string()),
                                (12, "12 months".to_string()),
                                (24, "24 months".to_string()),
                                (0, "All".to_string()),
                            ];
                            if !opts.iter().any(|(m, _)| *m == cur) {
                                opts.push((cur, format!("{cur} months")));
                            }
                            for (m, label) in opts {
                                if let Ok(o) = d.create_element("option") {
                                    let _ = o.set_attribute("value", &m.to_string());
                                    o.set_text_content(Some(&label));
                                    let _ = sel.append_child(&o);
                                }
                            }
                            sel.set_value(&cur.to_string());
                            let stop_cb = Closure::<dyn FnMut(MouseEvent)>::new(|e: MouseEvent| {
                                e.stop_propagation();
                            });
                            let _ = sel.add_event_listener_with_callback(
                                "click",
                                stop_cb.as_ref().unchecked_ref(),
                            );
                            AS_EMAIL_CLOSURES.with(|b| b.borrow_mut().push(stop_cb));

                            let sel_c = sel.clone();
                            let aid = acct.id.clone();
                            let aemail = acct.email.clone();
                            let ref_d = Rc::clone(&ref_data);
                            let ch_cb = Closure::<dyn FnMut(Event)>::new(move |_| {
                                let months = sel_c.value().parse::<u32>().unwrap_or(12);
                                let shrinks = months != 0 && (cur == 0 || months < cur);
                                let sel_err = sel_c.clone();
                                let aid2 = aid.clone();
                                let aemail2 = aemail.clone();
                                let ref_d2 = Rc::clone(&ref_d);
                                spawn_local(async move {
                                    if shrinks
                                        && !tauri::confirm_dialog(&format!(
                                            "Keep only the last {months} month(s) of '{aemail2}' on this computer? Older messages are removed from this computer (they stay in the online mailbox)."
                                        ))
                                        .await
                                    {
                                        sel_err.set_value(&cur.to_string());
                                        return;
                                    }
                                    match tauri::invoke::<_, String>(
                                        "set_account_sync_window",
                                        &SetSyncWindowArgs {
                                            account_id: aid2.clone(),
                                            months,
                                        },
                                    )
                                    .await
                                    {
                                        Ok(msg) => {
                                            tauri::oo_log(&msg, "ok");
                                            if let Some(rf) = ref_d2.borrow().as_ref() {
                                                rf();
                                            }
                                            let _ = tauri::oo_call(
                                                "triggerAccountSync",
                                                &[wasm_bindgen::JsValue::from_str(&aid2)],
                                            );
                                        }
                                        Err(e) => {
                                            tauri::oo_log(
                                                &format!("Changing the offline window failed: {e}"),
                                                "err",
                                            );
                                            sel_err.set_value(&cur.to_string());
                                        }
                                    }
                                });
                            });
                            let _ = sel.add_event_listener_with_callback(
                                "change",
                                ch_cb.as_ref().unchecked_ref(),
                            );
                            AS_EMAIL_CLOSURES.with(|b| b.borrow_mut().push(ch_cb));
                            let _ = td_win.append_child(&sel);
                        }
                    }
                    let _ = tr.append_child(&td_win);
                }

                let sel_rc = Rc::clone(&as_selected_account_id);
                let r_rc = Rc::clone(&self_r);
                let aid = acct.id.clone();
                let click_cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_| {
                    *sel_rc.borrow_mut() = Some(aid.clone());
                    if let Some(rf) = r_rc.borrow().as_ref() {
                        rf();
                    }
                });
                let _ = tr.add_event_listener_with_callback("click", click_cb.as_ref().unchecked_ref());
                AS_EMAIL_CLOSURES.with(|b| b.borrow_mut().push(click_cb));
                let _ = tbody.append_child(&tr);
            }
            update_tb();
        }));
    }

    {
        let as_data_files = Rc::clone(&as_data_files);
        let as_selected_store_id = Rc::clone(&as_selected_store_id);
        let update_tb = Rc::clone(&update_as_data_files_toolbar);
        let open_dfs = Rc::clone(&open_data_file_settings);
        let self_r = Rc::clone(&render_as_df_table);
        *render_as_df_table.borrow_mut() = Some(Rc::new(move || {
            let Some(d) = doc() else {
                return;
            };
            let Ok(Some(tbody)) = d.query_selector("#as-df-table tbody") else {
                return;
            };
            tbody.set_inner_html("");
            AS_DF_CLOSURES.with(|b| b.borrow_mut().clear_deferred());
            let rows = as_data_files.borrow().clone();
            if rows.is_empty() {
                if let Ok(tr) = d.create_element("tr") {
                    if let Ok(td) = d.create_element("td") {
                        let _ = td.set_attribute("colspan", "4");
                        let _ = td.set_attribute(
                            "style",
                            "color:var(--text-muted);text-align:center;padding:26px;",
                        );
                        td.set_text_content(Some("No data files mounted yet. Click New… or Add… above."));
                        let _ = tr.append_child(&td);
                    }
                    let _ = tbody.append_child(&tr);
                }
                *as_selected_store_id.borrow_mut() = None;
                update_tb();
                return;
            }
            {
                let mut sel = as_selected_store_id.borrow_mut();
                if sel
                    .as_deref()
                    .map(|sid| !rows.iter().any(|r| r.store_id == sid))
                    .unwrap_or(true)
                {
                    *sel = Some(rows[0].store_id.clone());
                }
            }
            let cur_sel = as_selected_store_id.borrow().clone();

            for row in rows {
                let Ok(tr) = d.create_element("tr") else {
                    continue;
                };
                if cur_sel.as_deref() == Some(row.store_id.as_str()) {
                    let _ = tr.class_list().add_1("selected");
                }

                // Name
                if let Ok(td_name) = d.create_element("td") {
                    let _ = td_name.set_attribute("title", &row.name);
                    if let Ok(wrap) = d.create_element("div") {
                        wrap.set_class_name("as-name-cell");
                        if let Ok(ic) = d.create_element("span") {
                            let _ = ic.set_attribute("style", "font-size:14px;opacity:0.75;");
                            ic.set_text_content(Some(if row.kind == "account" { "✉" } else { "📁" }));
                            let _ = wrap.append_child(&ic);
                        }
                        if let Ok(nm) = d.create_element("span") {
                            nm.set_text_content(Some(&row.name));
                            if row.kind == "account" {
                                let _ = nm.set_attribute("style", "font-weight:600;");
                            }
                            let _ = wrap.append_child(&nm);
                        }
                        let _ = td_name.append_child(&wrap);
                    }
                    let _ = tr.append_child(&td_name);
                }

                // Location
                if let Ok(td_loc) = d.create_element("td") {
                    let _ = td_loc.set_attribute("style", "color:var(--text-secondary);");
                    let _ = td_loc.set_attribute("title", &row.location);
                    td_loc.set_text_content(Some(&row.location));
                    let _ = tr.append_child(&td_loc);
                }

                // Size
                if let Ok(td_sz) = d.create_element("td") {
                    let _ = td_sz.set_attribute("style", "color:var(--text-secondary);");
                    let sz = format_bytes(row.size_bytes);
                    td_sz.set_text_content(Some(if sz.is_empty() { "—" } else { &sz }));
                    let _ = tr.append_child(&td_sz);
                }

                // Status
                if let Ok(td_st) = d.create_element("td") {
                    let _ = td_st.set_attribute("style", "color:var(--text-secondary);");
                    if let Ok(dot) = d.create_element("span") {
                        dot.set_class_name(if row.writable {
                            "as-status-dot ok"
                        } else {
                            "as-status-dot ro"
                        });
                        let _ = td_st.append_child(&dot);
                    }
                    let tn = d.create_text_node(&row.status);
                    let _ = td_st.append_child(&tn);
                    let _ = tr.append_child(&td_st);
                }

                let sel_rc = Rc::clone(&as_selected_store_id);
                let r_rc = Rc::clone(&self_r);
                let sid = row.store_id.clone();
                let click_cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_| {
                    *sel_rc.borrow_mut() = Some(sid.clone());
                    if let Some(rf) = r_rc.borrow().as_ref() {
                        rf();
                    }
                });
                let _ = tr.add_event_listener_with_callback("click", click_cb.as_ref().unchecked_ref());
                AS_DF_CLOSURES.with(|b| b.borrow_mut().push(click_cb));

                let sel_d = Rc::clone(&as_selected_store_id);
                let open_d = Rc::clone(&open_dfs);
                let row_d = row.clone();
                let dbl_cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_| {
                    *sel_d.borrow_mut() = Some(row_d.store_id.clone());
                    open_d(row_d.clone());
                });
                let _ = tr.add_event_listener_with_callback("dblclick", dbl_cb.as_ref().unchecked_ref());
                AS_DF_CLOSURES.with(|b| b.borrow_mut().push(dbl_cb));

                let _ = tbody.append_child(&tr);
            }
            update_tb();
        }));
    }

    let render_as_rules_grid = {
        let shared = Rc::clone(&shared);
        let as_cleaner_draft = Rc::clone(&as_cleaner_draft);
        Rc::new(move |container_id: &str, rules_key: &'static str| {
            let Some(box_el) = get_el::<Element>(container_id) else {
                return;
            };
            let Some(d) = doc() else {
                return;
            };
            let catalog = shared
                .borrow()
                .cached_junk_bundle
                .as_ref()
                .and_then(|b| b.get("rule_catalog"))
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let draft_opt = as_cleaner_draft.borrow().clone();
            let Some(draft) = draft_opt else {
                return;
            };
            let rule_set = draft.get(rules_key).cloned().unwrap_or_else(|| json!({}));

            box_el.set_inner_html("");
            let is_inbox_rules = rules_key == "inbox_rules";
            if is_inbox_rules {
                AS_INBOX_RULES_CLOSURES.with(|b| b.borrow_mut().clear_deferred());
            } else {
                AS_JUNK_RULES_CLOSURES.with(|b| b.borrow_mut().clear_deferred());
            }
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
                        let checked = field_opt
                            .and_then(|f| rule_set.get(f))
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        cb.set_checked(checked);
                        if let Some(field) = field_opt {
                            let draft_rc = Rc::clone(&as_cleaner_draft);
                            let cb_c = cb.clone();
                            let on_ch = Closure::<dyn FnMut(Event)>::new(move |_| {
                                if let Some(dr) = draft_rc.borrow_mut().as_mut() {
                                    if let Some(obj) = dr.get_mut(rules_key).and_then(|v| v.as_object_mut())
                                    {
                                        obj.insert(field.to_string(), json!(cb_c.checked()));
                                    }
                                }
                            });
                            let _ = cb.add_event_listener_with_callback(
                                "change",
                                on_ch.as_ref().unchecked_ref(),
                            );
                            if is_inbox_rules {
                                AS_INBOX_RULES_CLOSURES.with(|b| b.borrow_mut().push(on_ch));
                            } else {
                                AS_JUNK_RULES_CLOSURES.with(|b| b.borrow_mut().push(on_ch));
                            }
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
                let _ = box_el.append_child(&lbl);
            }
        })
    };

    {
        let shared = Rc::clone(&shared);
        let as_accounts = Rc::clone(&as_accounts);
        let as_default_account_id = Rc::clone(&as_default_account_id);
        let as_data_files = Rc::clone(&as_data_files);
        let as_cleaner_draft = Rc::clone(&as_cleaner_draft);
        let r_email = Rc::clone(&render_as_email_table);
        let r_df = Rc::clone(&render_as_df_table);
        let r_rules = Rc::clone(&render_as_rules_grid);
        *refresh_as_modal_data.borrow_mut() = Some(Rc::new(move || {
            let shared = Rc::clone(&shared);
            let as_accounts = Rc::clone(&as_accounts);
            let as_default_account_id = Rc::clone(&as_default_account_id);
            let as_data_files = Rc::clone(&as_data_files);
            let as_cleaner_draft = Rc::clone(&as_cleaner_draft);
            let r_email = Rc::clone(&r_email);
            let r_df = Rc::clone(&r_df);
            let r_rules = Rc::clone(&r_rules);
            spawn_local(async move {
                let res_accounts = tauri::invoke_no_args::<Vec<AccountSummaryDto>>("list_accounts").await;
                let res_settings = tauri::invoke_no_args::<Value>("get_settings").await;
                let res_dfs = tauri::invoke_no_args::<Vec<DataFileRowDto>>("list_data_files").await;
                let res_junk = tauri::invoke_no_args::<Value>("get_junk_options").await;

                match (res_accounts, res_settings, res_dfs, res_junk) {
                    (Ok(accounts), Ok(settings), Ok(data_files), Ok(junk_bundle)) => {
                        let def_id = settings
                            .get("default_account_id")
                            .and_then(|v| v.as_str())
                            .map(String::from)
                            .or_else(|| accounts.first().map(|a| a.id.clone()));

                        let _ = tauri::oo_call("setConnectedAccounts", &[tauri::to_json_js(&accounts)]);
                        *as_accounts.borrow_mut() = accounts;
                        *as_default_account_id.borrow_mut() = def_id;
                        *as_data_files.borrow_mut() = data_files;

                        let cleaner = junk_bundle.get("cleaner").cloned().unwrap_or_else(|| json!({}));
                        shared.borrow_mut().cached_junk_bundle = Some(junk_bundle);
                        *as_cleaner_draft.borrow_mut() = Some(cleaner.clone());

                        if let Some(rf) = r_email.borrow().as_ref() {
                            rf();
                        }
                        if let Some(rf) = r_df.borrow().as_ref() {
                            rf();
                        }
                        r_rules("as-junk-rules-grid", "junk_rules");
                        r_rules("as-inbox-rules-grid", "inbox_rules");

                        set_checked(
                            "as-inbox-enabled",
                            cleaner
                                .get("inbox_spam_check_enabled")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false),
                        );
                        set_checked(
                            "as-inbox-use-kw",
                            cleaner
                                .get("inbox_use_keywords")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(true),
                        );
                    }
                    (Err(e), _, _, _) | (_, Err(e), _, _) | (_, _, Err(e), _) | (_, _, _, Err(e)) => {
                        tauri::oo_log(&format!("Failed loading Account Settings: {e}"), "err");
                    }
                }
            });
        }));
    }

    let switch_as_tab = Rc::new(|tab: &str| {
        if let Some(d) = doc() {
            if let Ok(tabs) = d.query_selector_all(".as-tab") {
                for i in 0..tabs.length() {
                    if let Some(t) = tabs.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                        let act = t.get_attribute("data-as-tab").as_deref() == Some(tab);
                        let _ = if act {
                            t.class_list().add_1("active")
                        } else {
                            t.class_list().remove_1("active")
                        };
                    }
                }
            }
            let pane_id = format!("as-pane-{tab}");
            if let Ok(panes) = d.query_selector_all(".as-pane") {
                for i in 0..panes.length() {
                    if let Some(p) = panes.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                        let hide = p.id() != pane_id;
                        let _ = if hide {
                            p.class_list().add_1("hidden")
                        } else {
                            p.class_list().remove_1("hidden")
                        };
                    }
                }
            }
        }
    });

    let open_account_settings: Rc<dyn Fn(String)> = {
        let sw = Rc::clone(&switch_as_tab);
        let ref_data = Rc::clone(&refresh_as_modal_data);
        Rc::new(move |initial_tab: String| {
            sw(&initial_tab);
            reset_modal_position_by_id("account-settings-modal");
            set_hidden("account-settings-modal", false);
            if let Some(rf) = ref_data.borrow().as_ref() {
                rf();
            }
        })
    };

    let move_selected_account = {
        let as_accounts = Rc::clone(&as_accounts);
        let as_selected_account_id = Rc::clone(&as_selected_account_id);
        let r_email = Rc::clone(&render_as_email_table);
        Rc::new(move |delta: isize| {
            let accts = as_accounts.borrow().clone();
            let sel = as_selected_account_id.borrow().clone();
            let Some(sid) = sel else {
                return;
            };
            let Some(idx) = accts.iter().position(|a| a.id == sid) else {
                return;
            };
            let target = idx as isize + delta;
            if target < 0 || target as usize >= accts.len() {
                return;
            }
            let mut ids: Vec<String> = accts.iter().map(|a| a.id.clone()).collect();
            let moved = ids.remove(idx);
            ids.insert(target as usize, moved);

            let as_accounts = Rc::clone(&as_accounts);
            let r_email = Rc::clone(&r_email);
            spawn_local(async move {
                match tauri::invoke::<_, Vec<AccountSummaryDto>>(
                    "reorder_accounts",
                    &ReorderAccountsArgs { account_ids: ids },
                )
                .await
                {
                    Ok(reordered) => {
                        let _ = tauri::oo_call(
                            "setConnectedAccounts",
                            &[tauri::to_json_js(&reordered)],
                        );
                        *as_accounts.borrow_mut() = reordered;
                        if let Some(rf) = r_email.borrow().as_ref() {
                            rf();
                        }
                    }
                    Err(e) => tauri::oo_log(&format!("Reorder accounts failed: {e}"), "err"),
                }
            });
        })
    };

    let save_as_cleaner_draft: Rc<dyn Fn()> = {
        let shared = Rc::clone(&shared);
        let as_cleaner_draft = Rc::clone(&as_cleaner_draft);
        Rc::new(move || {
            let Some(mut draft) = as_cleaner_draft.borrow().clone() else {
                return;
            };
            if let Some(obj) = draft.as_object_mut() {
                obj.insert(
                    "inbox_spam_check_enabled".to_string(),
                    json!(is_checked("as-inbox-enabled")),
                );
                obj.insert(
                    "inbox_use_keywords".to_string(),
                    json!(is_checked("as-inbox-use-kw")),
                );
            }
            let shared = Rc::clone(&shared);
            let as_cleaner_draft = Rc::clone(&as_cleaner_draft);
            spawn_local(async move {
                match tauri::invoke::<_, Value>("save_junk_cleaner_config", &json!({ "config": draft })).await {
                    Ok(saved) => {
                        *as_cleaner_draft.borrow_mut() = Some(saved.clone());
                        if let Some(bundle) = shared.borrow_mut().cached_junk_bundle.as_mut() {
                            if let Some(obj) = bundle.as_object_mut() {
                                obj.insert("cleaner".to_string(), saved);
                            }
                        }
                        tauri::oo_log("Saved Cleaner rules.", "ok");
                    }
                    Err(e) => tauri::oo_log(&format!("Save Cleaner rules failed: {e}"), "err"),
                }
            });
        })
    };

    let run_dfs_repair = {
        let dfs_current_row = Rc::clone(&dfs_current_row);
        Rc::new(move |apply: bool| {
            let Some(row) = dfs_current_row.borrow().clone() else {
                return;
            };
            spawn_local(async move {
                if apply
                    && !tauri::confirm_dialog(&format!(
                        "Run opst_fix repair on '{}'?\n\nThis writes structural repairs (R1–R13) directly to the file.",
                        row.name
                    ))
                    .await
                {
                    return;
                }
                set_hidden("dfs-repair-log", false);
                set_text(
                    "dfs-repair-log",
                    if apply {
                        "Running opst_fix + check + verify…"
                    } else {
                        "Scanning PST integrity…"
                    },
                );
                match tauri::invoke::<_, RepairReportDto>(
                    "repair_pst_store",
                    &RepairPstArgs {
                        store_id: row.store_id,
                        apply,
                    },
                )
                .await
                {
                    Ok(rep) => {
                        let chk_p = rep.check.as_ref().map(|c| c.problems).unwrap_or(0);
                        let ver_b = rep.verify.as_ref().map(|v| v.blocks).unwrap_or(0);
                        let ver_crc = rep.verify.as_ref().map(|v| v.crc_errors).unwrap_or(0);
                        let ver_p = rep.verify.as_ref().map(|v| v.problems).unwrap_or(0);
                        let mut lines = vec![
                            format!(
                                "{} — {}",
                                if apply { "REPAIR COMPLETE" } else { "SCAN COMPLETE" },
                                rep.store_name
                            ),
                            format!(
                                "Check problems: {chk_p} | Verify blocks: {ver_b}, CRC errors: {ver_crc}, structural problems: {ver_p}"
                            ),
                        ];
                        if let Some(fix) = rep.fix {
                            lines.push(format!("Fix summary: {fix}"));
                        }
                        if let Some(ct) = rep.check_text.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                            lines.push(String::new());
                            lines.push("=== opst_check ===".to_string());
                            lines.push(ct.to_string());
                        }
                        if let Some(vt) = rep.verify_text.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                            lines.push(String::new());
                            lines.push("=== opst_verify ===".to_string());
                            lines.push(vt.to_string());
                        }
                        set_text("dfs-repair-log", &lines.join("\n"));
                        let level = if chk_p == 0 && ver_crc == 0 && ver_p == 0 {
                            "ok"
                        } else {
                            "warn"
                        };
                        tauri::oo_log(
                            &format!(
                                "{} ({}): check={chk_p}, blocks={ver_b}, crc={ver_crc}",
                                if apply { "PST Repair" } else { "PST Scan" },
                                rep.store_name
                            ),
                            level,
                        );
                    }
                    Err(e) => {
                        set_text("dfs-repair-log", &format!("Error: {e}"));
                        tauri::oo_log(&format!("PST scan/repair failed: {e}"), "err");
                    }
                }
            });
        })
    };

    // ==================== WIRE ALL BACKSTAGE & ACCOUNT SETTINGS EVENTS ====================

    {
        let upd = Rc::clone(&update_backstage_selected_account_display);
        bind_event("bs-account-select", "change", move |_| upd());
    }
    bind_click("bs-btn-add-account-toggle", || {
        if let Some(el) = get_el::<Element>("bs-manage-accounts-drawer") {
            let _ = el.class_list().toggle("hidden");
        }
    });
    {
        let open_as = Rc::clone(&open_account_settings);
        bind_click("bs-btn-info-datafiles", move || {
            let _ = tauri::oo_call("closeBackstage", &[]);
            open_as("datafiles".to_string());
        });
    }
    {
        let open_as = Rc::clone(&open_account_settings);
        bind_click_event("bs-tile-account-settings", move |e: MouseEvent| {
            e.stop_propagation();
            let Some(anchor) = e.current_target().and_then(|t| t.dyn_into::<Element>().ok()) else {
                return;
            };
            let acct = get_selected_backstage_account();
            let open_as1 = Rc::clone(&open_as);
            let open_as2 = Rc::clone(&open_as);
            let sync_label = acct
                .as_ref()
                .map(|a| format!("Sync {} Now", a.email))
                .unwrap_or_else(|| "Sync All Accounts".to_string());
            let sync_id = acct.map(|a| a.id);

            open_popup_menu(
                &anchor,
                vec![
                    PopupItem::action(
                        "Account Settings… (Email, Data Files, Junk & Inbox Cleaner)",
                        move || {
                            let _ = tauri::oo_call("closeBackstage", &[]);
                            open_as1("email".to_string());
                        },
                    ),
                    PopupItem::action("Data Files…", move || {
                        let _ = tauri::oo_call("closeBackstage", &[]);
                        open_as2("datafiles".to_string());
                    }),
                    PopupItem::action(sync_label, move || {
                        let _ = tauri::oo_call("closeBackstage", &[]);
                        let arg = sync_id
                            .as_deref()
                            .map(wasm_bindgen::JsValue::from_str)
                            .unwrap_or(wasm_bindgen::JsValue::NULL);
                        let _ = tauri::oo_call("triggerAccountSync", &[arg]);
                    }),
                    PopupItem::separator(),
                    PopupItem::action("Manage OAuth Credentials & Sign In…", || {
                        set_hidden("bs-manage-accounts-drawer", false);
                    }),
                ],
            );
        });
    }
    bind_click("bs-weblink-btn", || {
        let url = get_el::<Element>("bs-weblink-btn")
            .and_then(|el| el.text_content())
            .unwrap_or_default()
            .trim()
            .to_string();
        if !url.is_empty() {
            spawn_local(async move {
                if let Err(e) = tauri::invoke_unit("open_external_url", &UrlArg { url }).await {
                    tauri::oo_log(&format!("Open link failed: {e}"), "err");
                }
            });
        }
    });
    bind_click("bs-tile-junk-rules", || {
        let _ = tauri::oo_call("switchBackstageSection", &[wasm_bindgen::JsValue::from_str("security")]);
    });
    {
        let open_cj = Rc::clone(&open_clean_junk);
        bind_click("bs-info-clean-junk", move || {
            let _ = tauri::oo_call("closeBackstage", &[]);
            open_cj(get_shell_snapshot().active_store_id);
        });
    }
    {
        let open_jo = Rc::clone(&open_junk_options);
        bind_click("bs-info-junk-opts", move || open_jo("options".to_string()));
    }
    bind_click("bs-tile-tools", || {
        let _ = tauri::oo_call("switchBackstageSection", &[wasm_bindgen::JsValue::from_str("open")]);
    });
    bind_click("bs-tile-check-repair", || {
        let _ = tauri::oo_call("closeBackstage", &[]);
        let sid = get_shell_snapshot()
            .active_store_id
            .as_deref()
            .map(wasm_bindgen::JsValue::from_str)
            .unwrap_or(wasm_bindgen::JsValue::NULL);
        let _ = tauri::oo_call("runVerifyPst", &[sid]);
    });
    bind_click("bs-open-btn-import-oo", || {
        spawn_local(async move {
            match tauri::invoke_no_args::<String>("import_original_openoutlook_junk").await {
                Ok(msg) => {
                    tauri::oo_log(&msg, "ok");
                    let _ = tauri::oo_call_async("refreshAccountsView", &[]).await;
                }
                Err(e) => tauri::oo_log(&format!("Import failed: {e}"), "err"),
            }
        });
    });
    bind_click("bs-btn-save-eml", || {
        let snap = get_shell_snapshot();
        if let (Some(sid), Some(nid)) = (snap.active_msg_store_id, snap.active_msg_nid) {
            let subj = snap
                .active_rendered_msg
                .map(|m| m.subject)
                .unwrap_or_default();
            let _ = tauri::oo_call(
                "exportMessageAsEml",
                &[
                    wasm_bindgen::JsValue::from_str(&sid),
                    wasm_bindgen::JsValue::from_f64(nid as f64),
                    wasm_bindgen::JsValue::from_str(&subj),
                ],
            );
        }
    });
    bind_click("bs-btn-print-popout", || {
        let _ = tauri::oo_call("closeBackstage", &[]);
        let snap = get_shell_snapshot();
        if let (Some(sid), Some(nid)) = (snap.active_msg_store_id, snap.active_msg_nid) {
            let _ = tauri::oo_call(
                "openMessagePopout",
                &[
                    wasm_bindgen::JsValue::from_str(&sid),
                    wasm_bindgen::JsValue::from_f64(nid as f64),
                ],
            );
        }
    });
    bind_click("bs-btn-print-now", || {
        let _ = tauri::oo_call("closeBackstage", &[]);
        if let Some(win) = web_sys::window() {
            let _ = win.print();
        }
    });
    bind_event("bs-theme-select", "change", |e: Event| {
        if let Some(sel) = e.target().and_then(|t| t.dyn_into::<HtmlSelectElement>().ok()) {
            let _ = tauri::oo_call("applyTheme", &[wasm_bindgen::JsValue::from_str(&sel.value())]);
        }
    });
    bind_click("bs-office-about-btn", || {
        let _ = tauri::oo_call("closeBackstage", &[]);
        let _ = tauri::oo_call("openAboutModal", &[]);
    });
    bind_click("bs-office-diag-btn", || {
        let _ = tauri::oo_call(
            "switchBackstageSection",
            &[wasm_bindgen::JsValue::from_str("diagnostics")],
        );
    });

    // Account Settings tabs & close
    if let Some(d) = doc() {
        if let Ok(tabs) = d.query_selector_all(".as-tab") {
            for i in 0..tabs.length() {
                if let Some(btn) = tabs.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                    let tab_name = btn.get_attribute("data-as-tab").unwrap_or_else(|| "email".to_string());
                    let sw = Rc::clone(&switch_as_tab);
                    let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_| sw(&tab_name));
                    let _ = btn.add_event_listener_with_callback("click", cb.as_ref().unchecked_ref());
                    cb.forget();
                }
            }
        }
    }
    {
        let cl = Rc::clone(&close_account_settings);
        bind_click("btn-as-close", move || cl());
    }
    {
        let cl = Rc::clone(&close_account_settings);
        bind_click("btn-as-x", move || cl());
    }
    {
        let cl = Rc::clone(&close_account_settings);
        bind_backdrop_close("account-settings-modal", move || cl());
    }

    // Tab 1 (Email) toolbar
    {
        let cl = Rc::clone(&close_account_settings);
        bind_click_event("as-email-new", move |e: MouseEvent| {
            e.stop_propagation();
            let Some(anchor) = e.current_target().and_then(|t| t.dyn_into::<Element>().ok()) else {
                return;
            };
            let cl1 = Rc::clone(&cl);
            let cl2 = Rc::clone(&cl);
            open_popup_menu(
                &anchor,
                vec![
                    PopupItem::action("Sign In with Microsoft (Hotmail / Outlook.com)…", move || {
                        cl1();
                        let _ = tauri::oo_call(
                            "startOAuthSignIn",
                            &[wasm_bindgen::JsValue::from_str("microsoft")],
                        );
                    }),
                    PopupItem::action("Sign In with Google (Gmail)…", move || {
                        cl2();
                        let _ = tauri::oo_call(
                            "startOAuthSignIn",
                            &[wasm_bindgen::JsValue::from_str("google")],
                        );
                    }),
                ],
            );
        });
    }
    {
        let accts_rc = Rc::clone(&as_accounts);
        let sel_rc = Rc::clone(&as_selected_account_id);
        let cl = Rc::clone(&close_account_settings);
        bind_click("as-email-repair", move || {
            let sel = sel_rc.borrow().clone();
            let acct = sel
                .as_deref()
                .and_then(|id| accts_rc.borrow().iter().find(|a| a.id == id).cloned());
            let Some(a) = acct else {
                return;
            };
            cl();
            let prov = if a.provider.is_empty() {
                "microsoft".to_string()
            } else {
                a.provider.to_ascii_lowercase()
            };
            let _ = tauri::oo_call(
                "startOAuthSignIn",
                &[
                    wasm_bindgen::JsValue::from_str(&prov),
                    wasm_bindgen::JsValue::from_str(&a.email),
                ],
            );
        });
    }
    {
        let sel_rc = Rc::clone(&as_selected_account_id);
        let cl = Rc::clone(&close_account_settings);
        bind_click("as-email-change", move || {
            let Some(id) = sel_rc.borrow().clone() else {
                return;
            };
            cl();
            let _ = tauri::oo_call("triggerAccountSync", &[wasm_bindgen::JsValue::from_str(&id)]);
        });
    }
    {
        let sel_rc = Rc::clone(&as_selected_account_id);
        let ref_d = Rc::clone(&refresh_as_modal_data);
        bind_click("as-email-default", move || {
            let Some(id) = sel_rc.borrow().clone() else {
                return;
            };
            let ref_d = Rc::clone(&ref_d);
            spawn_local(async move {
                match tauri::invoke::<_, String>("set_default_account", &AccountIdArg { account_id: id }).await {
                    Ok(msg) => {
                        tauri::oo_log(&msg, "ok");
                        if let Some(rf) = ref_d.borrow().as_ref() {
                            rf();
                        }
                    }
                    Err(e) => tauri::oo_log(&format!("Set default failed: {e}"), "err"),
                }
            });
        });
    }
    {
        let accts_rc = Rc::clone(&as_accounts);
        let sel_rc = Rc::clone(&as_selected_account_id);
        let ref_d = Rc::clone(&refresh_as_modal_data);
        bind_click("as-email-remove", move || {
            let sel = sel_rc.borrow().clone();
            let acct = sel
                .as_deref()
                .and_then(|id| accts_rc.borrow().iter().find(|a| a.id == id).cloned());
            let Some(a) = acct else {
                return;
            };
            let ref_d = Rc::clone(&ref_d);
            spawn_local(async move {
                if !tauri::confirm_dialog(&format!(
                    "Sign out and remove '{}' from OpenOutlook?",
                    a.email
                ))
                .await
                {
                    return;
                }
                match tauri::invoke::<_, String>("remove_account", &AccountIdArg { account_id: a.id }).await {
                    Ok(msg) => {
                        tauri::oo_log(&msg, "warn");
                        let _ = tauri::oo_call_async("refreshMountedStores", &[wasm_bindgen::JsValue::TRUE]).await;
                        if let Some(rf) = ref_d.borrow().as_ref() {
                            rf();
                        }
                    }
                    Err(e) => tauri::oo_log(&format!("Remove account failed: {e}"), "err"),
                }
            });
        });
    }
    {
        let mv = Rc::clone(&move_selected_account);
        bind_click("as-email-up", move || mv(-1));
    }
    {
        let mv = Rc::clone(&move_selected_account);
        bind_click("as-email-down", move || mv(1));
    }

    // Tab 2 (Data Files) toolbar
    {
        let ref_d = Rc::clone(&refresh_as_modal_data);
        bind_click("as-df-new", move || {
            let ref_d = Rc::clone(&ref_d);
            spawn_local(async move {
                let opts = SaveDialogOptions {
                    title: "Create New Empty Outlook Data File (.pst)",
                    default_path: "Archive.pst",
                    filters: Some(vec![SaveDialogFilter {
                        name: "Outlook Data File (*.pst)",
                        extensions: vec!["pst"],
                    }]),
                };
                match tauri::dialog_save(&opts).await {
                    Ok(Some(dest_path)) => {
                        match tauri::invoke::<_, PstSummaryDto>(
                            "create_new_pst",
                            &CreateNewPstArgs {
                                dest_path,
                                display_name: None,
                            },
                        )
                        .await
                        {
                            Ok(summary) => {
                                tauri::oo_log(
                                    &format!(
                                        "Created new Unicode-512 PST: {} ({})",
                                        summary.display_name, summary.path
                                    ),
                                    "ok",
                                );
                                let _ = tauri::oo_call_async(
                                    "refreshMountedStores",
                                    &[wasm_bindgen::JsValue::FALSE],
                                )
                                .await;
                                if let Some(rf) = ref_d.borrow().as_ref() {
                                    rf();
                                }
                            }
                            Err(e) => tauri::oo_log(&format!("Create PST failed: {e}"), "err"),
                        }
                    }
                    Ok(None) => {}
                    Err(e) => tauri::oo_log(&format!("Create PST failed: {e}"), "err"),
                }
            });
        });
    }
    {
        let ref_d = Rc::clone(&refresh_as_modal_data);
        bind_click("as-df-add", move || {
            let ref_d = Rc::clone(&ref_d);
            spawn_local(async move {
                let _ = tauri::oo_call_async("openReadOnlyPst", &[]).await;
                if let Some(rf) = ref_d.borrow().as_ref() {
                    rf();
                }
            });
        });
    }
    {
        let ref_d = Rc::clone(&refresh_as_modal_data);
        bind_click("as-df-add-path", move || {
            let Some(raw) =
                tauri::prompt_dialog("Enter full path to an Outlook Data File (.pst or .ost):", "")
            else {
                return;
            };
            let path = raw.trim().to_string();
            if path.is_empty() {
                return;
            }
            let ref_d = Rc::clone(&ref_d);
            spawn_local(async move {
                match tauri::invoke::<_, PstSummaryDto>("open_pst_by_path", &PathArg { path }).await {
                    Ok(summary) => {
                        let _ = tauri::oo_call(
                            "uncollapseStore",
                            &[wasm_bindgen::JsValue::from_str(&summary.store_id)],
                        );
                        let _ = tauri::oo_call_async(
                            "refreshMountedStores",
                            &[wasm_bindgen::JsValue::FALSE],
                        )
                        .await;
                        if let Some(rf) = ref_d.borrow().as_ref() {
                            rf();
                        }
                        tauri::oo_log(
                            &format!("Mounted PST (Read-Only): {}", summary.display_name),
                            "ok",
                        );
                    }
                    Err(e) => tauri::oo_log(&format!("Add by path failed: {e}"), "err"),
                }
            });
        });
    }
    {
        let dfs_rc = Rc::clone(&as_data_files);
        let sel_rc = Rc::clone(&as_selected_store_id);
        let open_dfs = Rc::clone(&open_data_file_settings);
        bind_click("as-df-settings", move || {
            let sel = sel_rc.borrow().clone();
            if let Some(row) = sel
                .as_deref()
                .and_then(|sid| dfs_rc.borrow().iter().find(|r| r.store_id == sid).cloned())
            {
                open_dfs(row);
            }
        });
    }
    {
        let dfs_rc = Rc::clone(&as_data_files);
        let sel_rc = Rc::clone(&as_selected_store_id);
        let ref_d = Rc::clone(&refresh_as_modal_data);
        bind_click("as-df-default", move || {
            let sel = sel_rc.borrow().clone();
            let acct_id = sel
                .as_deref()
                .and_then(|sid| dfs_rc.borrow().iter().find(|r| r.store_id == sid).cloned())
                .and_then(|r| r.account_id);
            let Some(account_id) = acct_id else {
                return;
            };
            let ref_d = Rc::clone(&ref_d);
            spawn_local(async move {
                match tauri::invoke::<_, String>("set_default_account", &AccountIdArg { account_id }).await {
                    Ok(msg) => {
                        tauri::oo_log(&msg, "ok");
                        if let Some(rf) = ref_d.borrow().as_ref() {
                            rf();
                        }
                    }
                    Err(e) => tauri::oo_log(&format!("Set default failed: {e}"), "err"),
                }
            });
        });
    }
    {
        let dfs_rc = Rc::clone(&as_data_files);
        let sel_rc = Rc::clone(&as_selected_store_id);
        let ref_d = Rc::clone(&refresh_as_modal_data);
        bind_click("as-df-remove", move || {
            let sel = sel_rc.borrow().clone();
            let row = sel
                .as_deref()
                .and_then(|sid| dfs_rc.borrow().iter().find(|r| r.store_id == sid).cloned());
            let Some(row) = row else {
                return;
            };
            let ref_d = Rc::clone(&ref_d);
            spawn_local(async move {
                if !tauri::confirm_dialog(&format!(
                    "Close '{}' from OpenOutlook?\n\nThe file on disk will NOT be deleted.",
                    row.name
                ))
                .await
                {
                    return;
                }
                match tauri::invoke::<_, String>(
                    "detach_store",
                    &StoreIdArg {
                        store_id: row.store_id.clone(),
                    },
                )
                .await
                {
                    Ok(msg) => {
                        tauri::oo_log(&msg, "ok");
                        let _ = tauri::oo_call(
                            "clearActiveStoreIfMatches",
                            &[wasm_bindgen::JsValue::from_str(&row.store_id)],
                        );
                        let _ = tauri::oo_call_async(
                            "refreshMountedStores",
                            &[wasm_bindgen::JsValue::TRUE],
                        )
                        .await;
                        if let Some(rf) = ref_d.borrow().as_ref() {
                            rf();
                        }
                    }
                    Err(e) => tauri::oo_log(&format!("Remove data file failed: {e}"), "err"),
                }
            });
        });
    }
    {
        let dfs_rc = Rc::clone(&as_data_files);
        let sel_rc = Rc::clone(&as_selected_store_id);
        bind_click("as-df-open-loc", move || {
            let sel = sel_rc.borrow().clone();
            let loc = sel
                .as_deref()
                .and_then(|sid| dfs_rc.borrow().iter().find(|r| r.store_id == sid).map(|r| r.location.clone()));
            let Some(path) = loc else {
                return;
            };
            spawn_local(async move {
                match tauri::invoke::<_, String>("open_file_location", &PathArg { path }).await {
                    Ok(msg) => tauri::oo_log(&msg, "ok"),
                    Err(e) => tauri::oo_log(&format!("Open File Location failed: {e}"), "err"),
                }
            });
        });
    }

    // Tab 3 & 4 (Junk Cleaner / Inbox Cleaner inside Account Settings)
    {
        let cl = Rc::clone(&close_account_settings);
        let open_cj = Rc::clone(&open_clean_junk);
        bind_click("as-junk-clean-now", move || {
            cl();
            open_cj(get_shell_snapshot().active_store_id);
        });
    }
    {
        let open_jo = Rc::clone(&open_junk_options);
        bind_click("as-junk-options-btn", move || open_jo("options".to_string()));
    }
    {
        let ref_d = Rc::clone(&refresh_as_modal_data);
        bind_click("as-junk-import-oo", move || {
            let ref_d = Rc::clone(&ref_d);
            spawn_local(async move {
                match tauri::invoke_no_args::<String>("import_original_openoutlook_junk").await {
                    Ok(msg) => {
                        tauri::oo_log(&msg, "ok");
                        if let Some(rf) = ref_d.borrow().as_ref() {
                            rf();
                        }
                    }
                    Err(e) => tauri::oo_log(&format!("Import failed: {e}"), "err"),
                }
            });
        });
    }
    {
        let cl = Rc::clone(&close_account_settings);
        bind_click("as-junk-full-settings", move || {
            cl();
            let _ = tauri::oo_call(
                "openBackstage",
                &[wasm_bindgen::JsValue::from_str("security")],
            );
        });
    }
    {
        let sv = Rc::clone(&save_as_cleaner_draft);
        bind_click("as-junk-save-rules", move || sv());
    }
    {
        let sv = Rc::clone(&save_as_cleaner_draft);
        bind_click("as-inbox-save-rules", move || sv());
    }

    // Data File Settings sub-modal
    {
        let cl = Rc::clone(&close_data_file_settings);
        bind_click("btn-dfs-close", move || cl());
    }
    {
        let cl = Rc::clone(&close_data_file_settings);
        bind_click("btn-dfs-x", move || cl());
    }
    {
        let cl = Rc::clone(&close_data_file_settings);
        bind_backdrop_close("datafile-settings-modal", move || cl());
    }
    {
        let dfs_rc = Rc::clone(&dfs_current_row);
        let ref_d = Rc::clone(&refresh_as_modal_data);
        let open_dfs = Rc::clone(&open_data_file_settings);
        bind_click("btn-dfs-apply-edit", move || {
            let Some(row) = dfs_rc.borrow().clone() else {
                return;
            };
            let allow_editing = is_checked("dfs-allow-editing");
            let create_backup = is_checked("dfs-create-bak");
            let ref_d = Rc::clone(&ref_d);
            let open_dfs = Rc::clone(&open_dfs);
            spawn_local(async move {
                match tauri::invoke::<_, String>(
                    "set_pst_editable_mode",
                    &SetEditableArgs {
                        store_id: row.store_id.clone(),
                        allow_editing,
                        create_backup,
                    },
                )
                .await
                {
                    Ok(msg) => {
                        tauri::oo_log(&msg, "ok");
                        let _ = tauri::oo_call_async(
                            "refreshMountedStores",
                            &[wasm_bindgen::JsValue::FALSE],
                        )
                        .await;
                        if let Some(rf) = ref_d.borrow().as_ref() {
                            rf();
                        }
                        if let Ok(dfs) = tauri::invoke_no_args::<Vec<DataFileRowDto>>("list_data_files").await {
                            if let Some(updated) = dfs.into_iter().find(|r| r.store_id == row.store_id) {
                                open_dfs(updated);
                            }
                        }
                    }
                    Err(e) => tauri::oo_log(&format!("Toggle edit mode failed: {e}"), "err"),
                }
            });
        });
    }
    {
        let r = Rc::clone(&run_dfs_repair);
        bind_click("btn-dfs-scan", move || r(false));
    }
    {
        let r = Rc::clone(&run_dfs_repair);
        bind_click("btn-dfs-repair", move || r(true));
    }
    {
        let dfs_rc = Rc::clone(&dfs_current_row);
        bind_click("btn-dfs-open-loc", move || {
            let Some(path) = dfs_rc.borrow().as_ref().map(|r| r.location.clone()) else {
                return;
            };
            spawn_local(async move {
                match tauri::invoke::<_, String>("open_file_location", &PathArg { path }).await {
                    Ok(msg) => tauri::oo_log(&msg, "ok"),
                    Err(e) => tauri::oo_log(&format!("Open File Location failed: {e}"), "err"),
                }
            });
        });
    }

    AccountsDialogsApi {
        refresh_backstage_info_header,
        refresh_backstage_message_pages,
        refresh_office_account_page,
        open_account_settings,
        close_account_settings,
        close_data_file_settings,
    }
}
