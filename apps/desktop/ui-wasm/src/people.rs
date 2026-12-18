//! Leptos (CSR) Rust-WASM UI for the Classic Outlook People (Contacts) workspace
//! and Contact Editor modal inside `index.html`.
//!
//! Replaces `apps/desktop/frontend/people.js` (669 lines) with compiled Rust/WASM.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use js_sys::{Object, Reflect};
use leptos::ev;
use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::{Deserialize, Serialize};
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;

use crate::tauri::{self, ConnectedAccountSummary};

struct PeopleHandles {
    on_activate: Rc<dyn Fn()>,
    is_editor_open: Rc<dyn Fn() -> bool>,
    close_editor: Rc<dyn Fn()>,
}

thread_local! {
    static PEOPLE_HANDLES: RefCell<Option<PeopleHandles>> = const { RefCell::new(None) };
}

pub fn on_activate() {
    let f = PEOPLE_HANDLES.with(|slot| slot.borrow().as_ref().map(|h| Rc::clone(&h.on_activate)));
    if let Some(f) = f {
        f();
    }
}

pub fn is_editor_open() -> bool {
    let f = PEOPLE_HANDLES.with(|slot| slot.borrow().as_ref().map(|h| Rc::clone(&h.is_editor_open)));
    f.map(|cb| cb()).unwrap_or(false)
}

pub fn close_editor() {
    let f = PEOPLE_HANDLES.with(|slot| slot.borrow().as_ref().map(|h| Rc::clone(&h.close_editor)));
    if let Some(f) = f {
        f();
    }
}

const ALPHA_ITEMS: &[&str] = &[
    "123", "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q",
    "r", "s", "t", "u", "v", "w", "x", "y", "z",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct ContactFolderSummary {
    #[serde(default)]
    account_id: String,
    #[serde(default)]
    folder_id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    is_default: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct ContactItem {
    #[serde(default)]
    account_id: String,
    #[serde(default)]
    contact_id: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    given_name: Option<String>,
    #[serde(default)]
    surname: Option<String>,
    #[serde(default)]
    emails: Vec<String>,
    #[serde(default)]
    phones: Vec<String>,
    #[serde(default)]
    mobile_phone: Option<String>,
    #[serde(default)]
    business_phones: Vec<String>,
    #[serde(default)]
    home_phones: Vec<String>,
    #[serde(default)]
    company: Option<String>,
    #[serde(default)]
    job_title: Option<String>,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    folder_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct ContactViewRow {
    contact: ContactItem,
    #[serde(default)]
    primary_email: String,
    #[serde(default)]
    primary_phone: String,
    #[serde(default)]
    subtitle: String,
    #[serde(default)]
    list_subtitle: String,
    #[serde(default)]
    avatar_initials: String,
    #[serde(default)]
    avatar_color: String,
    #[serde(default)]
    photo_key: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct ContactsView {
    #[serde(default)]
    rows: Vec<ContactViewRow>,
    #[serde(default)]
    alpha_jump: HashMap<String, String>,
}

#[derive(Debug, Deserialize)]
struct UiStatePeople {
    #[serde(default)]
    people_mode: String,
}

#[derive(Debug, Serialize)]
struct UiStatePatchWrap {
    patch: PeopleModePatch,
}

#[derive(Debug, Serialize)]
struct PeopleModePatch {
    people_mode: String,
}

#[derive(Debug, Serialize)]
struct ArrangeOptsDto {
    query: String,
    sort_col: String,
    sort_dir: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ArrangeContactsArgs {
    account_id: Option<String>,
    contacts: Vec<ContactItem>,
    opts: ArrangeOptsDto,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AccountIdArgs {
    account_id: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct FetchContactsArgs {
    account_id: String,
    folder_id: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct FetchPhotosArgs {
    account_id: String,
    contact_ids: Vec<String>,
}

#[derive(Debug, Serialize)]
struct ContactInputDto {
    given_name: String,
    surname: String,
    display_name: String,
    company_name: String,
    job_title: String,
    emails: Vec<String>,
    mobile_phone: String,
    business_phones: Vec<String>,
    home_phones: Vec<String>,
    personal_notes: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SaveContactArgs {
    account_id: String,
    folder_id: Option<String>,
    contact_id: Option<String>,
    input: ContactInputDto,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DeleteContactArgs {
    account_id: String,
    contact_id: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct UploadContactPhotoArgs {
    account_id: String,
    contact_id: String,
    path: String,
}

#[derive(Debug, Clone, Default)]
struct EditorForm {
    open: bool,
    editing_contact: Option<ContactItem>,
    display_manually_edited: bool,
    given: String,
    surname: String,
    display: String,
    company: String,
    job_title: String,
    email1: String,
    email2: String,
    mobile: String,
    business: String,
    home: String,
    notes: String,
    error: String,
    saving: bool,
}

fn non_empty_vec(list: &[String]) -> Vec<String> {
    list.iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn contact_label(c: &ContactItem, primary_email: &str) -> String {
    if !c.display_name.is_empty() {
        c.display_name.clone()
    } else if !primary_email.is_empty() {
        primary_email.to_string()
    } else {
        "(Unnamed)".to_string()
    }
}

#[component]
fn ContactAvatar(
    photo_key: String,
    avatar_color: String,
    avatar_initials: String,
    size_class: &'static str,
    photos: ReadSignal<HashMap<String, Option<String>>>,
) -> impl IntoView {
    let class_str = format!("ppl-avatar {size_class}");
    let pk_for_img = photo_key.clone();
    view! {
        <div class=class_str style:background=avatar_color>
            {move || {
                match photos.get().get(&pk_for_img).and_then(|v| v.clone()) {
                    Some(url) => view! { <img src=url alt=""/> }.into_any(),
                    None => view! { <span>{avatar_initials.clone()}</span> }.into_any(),
                }
            }}
        </div>
    }
}

#[component]
fn PeopleWorkspace() -> impl IntoView {
    let (view_mode, set_view_mode) = signal("people".to_string());
    let (ms_accounts, set_ms_accounts) = signal(Vec::<ConnectedAccountSummary>::new());
    let (selected_account_id, set_selected_account_id) = signal(Option::<String>::None);
    let (folders, set_folders) = signal(Vec::<ContactFolderSummary>::new());
    let (selected_folder_id, set_selected_folder_id) = signal("default".to_string());
    let (contacts, set_contacts) = signal(Vec::<ContactItem>::new());
    let (arranged_rows, set_arranged_rows) = signal(Vec::<ContactViewRow>::new());
    let (alpha_jump, set_alpha_jump) = signal(HashMap::<String, String>::new());
    let (selected_contact_id, set_selected_contact_id) = signal(Option::<String>::None);
    let (search_query, set_search_query) = signal(String::new());
    let (sort_col, set_sort_col) = signal("name".to_string());
    let (sort_dir, set_sort_dir) = signal("asc".to_string());
    let (is_loading, set_is_loading) = signal(false);
    let (render_seq, set_render_seq) = signal(0u64);
    let (photos, set_photos) = signal(HashMap::<String, Option<String>>::new());
    let (editor, set_editor) = signal(EditorForm::default());

    let list_body_ref = NodeRef::<html::Div>::new();
    let given_input_ref = NodeRef::<html::Input>::new();
    let display_input_ref = NodeRef::<html::Input>::new();

    let selected_row = Memo::new(move |_| {
        let sel_id = selected_contact_id.get()?;
        arranged_rows
            .get()
            .into_iter()
            .find(|r| r.contact.contact_id == sel_id)
    });

    // Synchronize workspace class + existing People ribbon buttons in `index.html`.
    Effect::new(move |_| {
        let mode = view_mode.get();
        let sel = selected_row.get();
        let has_sel = sel.is_some();
        let has_email = sel
            .as_ref()
            .map(|r| !r.primary_email.is_empty())
            .unwrap_or(false);

        let Some(doc) = web_sys::window().and_then(|w| w.document()) else {
            return;
        };
        if let Some(ws) = doc.get_element_by_id("view-people") {
            let _ = ws
                .class_list()
                .toggle_with_force("is-list-mode", mode == "list");
        }
        if let Ok(btns) = doc.query_selector_all(".ppl-mode-rib") {
            for i in 0..btns.length() {
                if let Some(el) = btns.item(i).and_then(|n| n.dyn_into::<web_sys::Element>().ok()) {
                    let is_active = el.get_attribute("data-ppl-mode").as_deref() == Some(mode.as_str());
                    let _ = el.class_list().toggle_with_force("active", is_active);
                }
            }
        }
        let set_disabled = |id: &str, disabled: bool| {
            if let Some(btn) = doc
                .get_element_by_id(id)
                .and_then(|e| e.dyn_into::<web_sys::HtmlButtonElement>().ok())
            {
                btn.set_disabled(disabled);
            }
        };
        set_disabled("rib-ppl-email", !has_email);
        set_disabled("rib-ppl-meeting", !has_sel);
        set_disabled("rib-ppl-edit", !has_sel);
        set_disabled("rib-ppl-delete", !has_sel);
    });

    let load_photos_batch = move |acct_id: String, rows: Vec<ContactViewRow>| {
        let known = photos.get_untracked();
        let ids: Vec<String> = rows
            .into_iter()
            .filter(|r| !r.contact.contact_id.is_empty() && !known.contains_key(&r.photo_key))
            .take(40)
            .map(|r| r.contact.contact_id)
            .collect();
        if ids.is_empty() {
            return;
        }
        spawn_local(async move {
            if let Ok(map) = tauri::invoke::<_, HashMap<String, Option<String>>>(
                "fetch_contact_photos_batch",
                &FetchPhotosArgs {
                    account_id: acct_id,
                    contact_ids: ids,
                },
            )
            .await
            {
                if !map.is_empty() {
                    set_photos.update(|p| {
                        for (k, v) in map {
                            p.insert(k, v);
                        }
                    });
                }
            }
        });
    };

    let trigger_arrange = move || {
        let next_seq = render_seq.get_untracked().wrapping_add(1);
        set_render_seq.set(next_seq);
        let acct = selected_account_id.get_untracked();
        let list = contacts.get_untracked();
        let query = search_query.get_untracked();
        let scol = sort_col.get_untracked();
        let sdir = sort_dir.get_untracked();

        spawn_local(async move {
            match tauri::invoke::<_, ContactsView>(
                "arrange_contacts_view",
                &ArrangeContactsArgs {
                    account_id: acct.clone(),
                    contacts: list,
                    opts: ArrangeOptsDto {
                        query,
                        sort_col: scol,
                        sort_dir: sdir,
                    },
                },
            )
            .await
            {
                Ok(view) => {
                    if render_seq.get_untracked() != next_seq {
                        return;
                    }
                    let count = view.rows.len();
                    let cur_sel = selected_contact_id.get_untracked();
                    let still_exists = cur_sel
                        .as_deref()
                        .map(|id| view.rows.iter().any(|r| r.contact.contact_id == id))
                        .unwrap_or(false);
                    if !still_exists {
                        set_selected_contact_id
                            .set(view.rows.first().map(|r| r.contact.contact_id.clone()));
                    }
                    let rows_for_photos = view.rows.clone();
                    set_arranged_rows.set(view.rows);
                    set_alpha_jump.set(view.alpha_jump);
                    tauri::oo_set_items_status(&format!("Contacts: {count}"));
                    if let Some(acct_id) = acct {
                        load_photos_batch(acct_id, rows_for_photos);
                    }
                }
                Err(e) => {
                    tauri::oo_log(&format!("Contacts view failed: {e}"), "err");
                }
            }
        });
    };

    let refresh_contacts = move || {
        let Some(acct_id) = selected_account_id.get_untracked() else {
            set_contacts.set(Vec::new());
            trigger_arrange();
            return;
        };
        if is_loading.get_untracked() {
            return;
        }
        set_is_loading.set(true);
        tauri::oo_set_status("Loading contacts…");
        let folder_id = {
            let f = selected_folder_id.get_untracked();
            if f == "default" { None } else { Some(f) }
        };
        spawn_local(async move {
            match tauri::invoke::<_, Vec<ContactItem>>(
                "fetch_contacts",
                &FetchContactsArgs {
                    account_id: acct_id,
                    folder_id,
                },
            )
            .await
            {
                Ok(list) => {
                    let n = list.len();
                    set_contacts.set(list);
                    trigger_arrange();
                    tauri::oo_set_status(&format!(
                        "Loaded {n} contact{}.",
                        if n == 1 { "" } else { "s" }
                    ));
                }
                Err(e) => {
                    tauri::oo_log(&format!("Contacts refresh failed: {e}"), "err");
                    if let Ok(cached) = tauri::invoke_no_args::<Vec<ContactItem>>("get_contacts").await {
                        set_contacts.set(cached);
                        trigger_arrange();
                    }
                }
            }
            set_is_loading.set(false);
        });
    };

    let load_folders_and_refresh = move || {
        let Some(acct_id) = selected_account_id.get_untracked() else {
            set_folders.set(Vec::new());
            refresh_contacts();
            return;
        };
        spawn_local(async move {
            match tauri::invoke::<_, Vec<ContactFolderSummary>>(
                "list_contact_folders",
                &AccountIdArgs {
                    account_id: acct_id,
                },
            )
            .await
            {
                Ok(list) => {
                    let cur = selected_folder_id.get_untracked();
                    if !list.iter().any(|f| f.folder_id == cur) {
                        set_selected_folder_id.set(
                            list.first()
                                .map(|f| f.folder_id.clone())
                                .unwrap_or_else(|| "default".to_string()),
                        );
                    }
                    set_folders.set(list);
                }
                Err(e) => {
                    tauri::oo_log(&format!("Could not list contact folders: {e}"), "warn");
                    set_folders.set(vec![ContactFolderSummary {
                        account_id: String::new(),
                        folder_id: "default".to_string(),
                        name: "Contacts".to_string(),
                        is_default: true,
                    }]);
                    set_selected_folder_id.set("default".to_string());
                }
            }
            refresh_contacts();
        });
    };

    let populate_accounts = move || -> bool {
        let accts: Vec<ConnectedAccountSummary> = tauri::oo_get_connected_accounts()
            .into_iter()
            .filter(|a| a.provider == "microsoft")
            .collect();
        let next_acct = if accts.is_empty() {
            None
        } else {
            let cur = selected_account_id.get_untracked();
            if cur
                .as_deref()
                .map(|id| accts.iter().any(|a| a.id == id))
                .unwrap_or(false)
            {
                cur
            } else {
                Some(accts[0].id.clone())
            }
        };
        let has_acct = next_acct.is_some();
        set_ms_accounts.set(accts);
        set_selected_account_id.set(next_acct);
        has_acct
    };

    let open_new_contact = move || {
        if selected_account_id.get_untracked().is_none() {
            populate_accounts();
        }
        if selected_account_id.get_untracked().is_none() {
            tauri::oo_log(
                "Connect a Microsoft account in File → Account Information first.",
                "warn",
            );
            return;
        }
        set_editor.set(EditorForm {
            open: true,
            ..EditorForm::default()
        });
        if let Some(inp) = given_input_ref.get_untracked() {
            let _ = inp.focus();
        }
    };

    let open_edit_contact = move |row: ContactViewRow| {
        let c = row.contact;
        set_editor.set(EditorForm {
            open: true,
            display_manually_edited: true,
            given: c.given_name.clone().unwrap_or_default(),
            surname: c.surname.clone().unwrap_or_default(),
            display: c.display_name.clone(),
            company: c.company.clone().unwrap_or_default(),
            job_title: c.job_title.clone().unwrap_or_default(),
            email1: c.emails.first().cloned().unwrap_or_default(),
            email2: c.emails.get(1).cloned().unwrap_or_default(),
            mobile: c.mobile_phone.clone().unwrap_or_default(),
            business: c.business_phones.first().cloned().unwrap_or_default(),
            home: c.home_phones.first().cloned().unwrap_or_default(),
            notes: c.notes.clone().unwrap_or_default(),
            editing_contact: Some(c),
            error: String::new(),
            saving: false,
        });
        if let Some(inp) = display_input_ref.get_untracked() {
            let _ = inp.focus();
        }
    };

    let close_editor = move || {
        set_editor.update(|ed| {
            ed.open = false;
            ed.editing_contact = None;
        });
    };

    let pick_and_upload_photo = move |contact_id: String, photo_key: String, display_name: String| {
        let Some(acct_id) = selected_account_id.get_untracked() else {
            return;
        };
        spawn_local(async move {
            let opts = tauri::OpenDialogOptions {
                title: "Choose Contact Photo",
                multiple: false,
                filters: Some(vec![tauri::SaveDialogFilter {
                    name: "Images",
                    extensions: vec!["jpg", "jpeg", "png", "gif"],
                }]),
            };
            match tauri::dialog_open_file(&opts).await {
                Ok(Some(path)) => {
                    tauri::oo_set_status("Uploading contact photo…");
                    match tauri::invoke::<_, String>(
                        "upload_contact_photo",
                        &UploadContactPhotoArgs {
                            account_id: acct_id,
                            contact_id,
                            path,
                        },
                    )
                    .await
                    {
                        Ok(data_url) => {
                            set_photos.update(|map| {
                                map.insert(photo_key, Some(data_url));
                            });
                            tauri::oo_log(
                                &format!("Updated photo for \"{}\".", display_name),
                                "ok",
                            );
                            tauri::oo_set_status("Contact photo updated.");
                        }
                        Err(e) => {
                            tauri::oo_log(&format!("Photo upload failed: {e}"), "err");
                            tauri::oo_set_status(&format!("Photo upload failed: {e}"));
                            if editor.get_untracked().open {
                                set_editor.update(|ed| ed.error = e);
                            }
                        }
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    tauri::oo_log(&format!("Could not open file picker: {e}"), "err");
                }
            }
        });
    };

    let confirm_delete_contact = move |contact: ContactItem, primary_email: String| {
        let label = contact_label(&contact, &primary_email);
        let acct_id = if !contact.account_id.is_empty() {
            contact.account_id.clone()
        } else {
            match selected_account_id.get_untracked() {
                Some(id) => id,
                None => return,
            }
        };
        let cid = contact.contact_id.clone();
        let dname = contact.display_name.clone();
        spawn_local(async move {
            if !tauri::confirm_dialog(&format!("Delete contact \"{label}\"?")).await {
                return;
            }
            match tauri::invoke_unit(
                "delete_contact",
                &DeleteContactArgs {
                    account_id: acct_id,
                    contact_id: cid.clone(),
                },
            )
            .await
            {
                Ok(()) => {
                    tauri::oo_log(&format!("Deleted contact \"{dname}\"."), "warn");
                    if editor
                        .get_untracked()
                        .editing_contact
                        .as_ref()
                        .map(|c| c.contact_id == cid)
                        .unwrap_or(false)
                    {
                        close_editor();
                    }
                    refresh_contacts();
                }
                Err(e) => {
                    tauri::oo_log(&format!("Delete contact failed: {e}"), "err");
                    if editor.get_untracked().open {
                        set_editor.update(|ed| ed.error = e);
                    }
                }
            }
        });
    };

    let on_save_contact = move |_| {
        let ed = editor.get_untracked();
        if ed.saving {
            return;
        }
        let Some(acct_id) = selected_account_id.get_untracked() else {
            return;
        };
        let folder_id = {
            let f = selected_folder_id.get_untracked();
            if f == "default" { None } else { Some(f) }
        };
        let is_edit = ed.editing_contact.is_some();
        let contact_id = ed.editing_contact.as_ref().map(|c| c.contact_id.clone());
        let emails: Vec<String> = [ed.email1.trim(), ed.email2.trim()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .collect();
        let business_phones = if ed.business.trim().is_empty() {
            Vec::new()
        } else {
            vec![ed.business.trim().to_string()]
        };
        let home_phones = if ed.home.trim().is_empty() {
            Vec::new()
        } else {
            vec![ed.home.trim().to_string()]
        };

        set_editor.update(|form| {
            form.saving = true;
            form.error.clear();
        });

        spawn_local(async move {
            match tauri::invoke::<_, ContactItem>(
                "save_contact",
                &SaveContactArgs {
                    account_id: acct_id,
                    folder_id,
                    contact_id,
                    input: ContactInputDto {
                        given_name: ed.given.trim().to_string(),
                        surname: ed.surname.trim().to_string(),
                        display_name: ed.display.trim().to_string(),
                        company_name: ed.company.trim().to_string(),
                        job_title: ed.job_title.trim().to_string(),
                        emails,
                        mobile_phone: ed.mobile.trim().to_string(),
                        business_phones,
                        home_phones,
                        personal_notes: ed.notes,
                    },
                },
            )
            .await
            {
                Ok(saved) => {
                    if !saved.contact_id.is_empty() {
                        set_selected_contact_id.set(Some(saved.contact_id.clone()));
                    }
                    tauri::oo_log(
                        &if is_edit {
                            format!("Updated contact \"{}\".", saved.display_name)
                        } else {
                            format!("Created contact \"{}\".", saved.display_name)
                        },
                        "ok",
                    );
                    close_editor();
                    refresh_contacts();
                }
                Err(e) => {
                    set_editor.update(|form| form.error = e);
                }
            }
            set_editor.update(|form| form.saving = false);
        });
    };

    let on_activate = move || {
        populate_accounts();
        spawn_local(async move {
            if let Ok(ui) = tauri::invoke_no_args::<UiStatePeople>("get_ui_state").await {
                if !ui.people_mode.is_empty() {
                    set_view_mode.set(ui.people_mode);
                }
            }
            let has_acct = populate_accounts();
            trigger_arrange();
            if has_acct {
                load_folders_and_refresh();
            }
        });
    };

    // Wire People ribbon buttons that live outside `#view-people` in `index.html`.
    if let Some(doc) = web_sys::window().and_then(|w| w.document()) {
        if let Ok(btns) = doc.query_selector_all(".ppl-mode-rib") {
            for i in 0..btns.length() {
                if let Some(el) = btns.item(i).and_then(|n| n.dyn_into::<web_sys::Element>().ok()) {
                    let mode_attr = el
                        .get_attribute("data-ppl-mode")
                        .unwrap_or_else(|| "people".to_string());
                    let cb = Closure::<dyn FnMut(web_sys::MouseEvent)>::new(
                        move |_ev: web_sys::MouseEvent| {
                            set_view_mode.set(mode_attr.clone());
                            let m = mode_attr.clone();
                            spawn_local(async move {
                                let _ = tauri::invoke_unit(
                                    "update_ui_state",
                                    &UiStatePatchWrap {
                                        patch: PeopleModePatch { people_mode: m },
                                    },
                                )
                                .await;
                            });
                            trigger_arrange();
                        },
                    );
                    let _ = el.add_event_listener_with_callback("click", cb.as_ref().unchecked_ref());
                    cb.forget();
                }
            }
        }

        let bind_btn = |id: &str, mut f: Box<dyn FnMut()>| {
            if let Some(el) = doc.get_element_by_id(id) {
                let cb = Closure::<dyn FnMut(web_sys::MouseEvent)>::new(move |_| f());
                let _ = el.add_event_listener_with_callback("click", cb.as_ref().unchecked_ref());
                cb.forget();
            }
        };

        bind_btn("rib-ppl-new", Box::new(open_new_contact));
        bind_btn(
            "rib-ppl-email",
            Box::new(move || {
                if let Some(sel) = selected_row.get_untracked() {
                    if !sel.primary_email.is_empty() {
                        tauri::oo_open_compose_to(
                            &sel.primary_email,
                            selected_account_id.get_untracked().as_deref(),
                        );
                    }
                }
            }),
        );
        bind_btn(
            "rib-ppl-meeting",
            Box::new(move || {
                if let Some(sel) = selected_row.get_untracked() {
                    let lbl = contact_label(&sel.contact, &sel.primary_email);
                    tauri::oo_open_new_meeting_with(&sel.primary_email, &lbl);
                }
            }),
        );
        bind_btn(
            "rib-ppl-edit",
            Box::new(move || {
                if let Some(sel) = selected_row.get_untracked() {
                    open_edit_contact(sel);
                }
            }),
        );
        bind_btn(
            "rib-ppl-delete",
            Box::new(move || {
                if let Some(sel) = selected_row.get_untracked() {
                    confirm_delete_contact(sel.contact, sel.primary_email);
                }
            }),
        );
        bind_btn(
            "rib-ppl-refresh",
            Box::new(load_folders_and_refresh),
        );
    }

    // Register typed Rust handles for `mail_shell`, plus keep `window.OOPeople` for E2E readiness checks.
    PEOPLE_HANDLES.with(|slot| {
        *slot.borrow_mut() = Some(PeopleHandles {
            on_activate: Rc::new(on_activate),
            is_editor_open: Rc::new(move || editor.get_untracked().open),
            close_editor: Rc::new(close_editor),
        });
    });

    {
        let api = Object::new();
        let on_act_cb = Closure::<dyn FnMut()>::new(on_activate);
        let is_open_cb = Closure::<dyn Fn() -> bool>::new(move || editor.get_untracked().open);
        let close_ed_cb = Closure::<dyn FnMut()>::new(close_editor);
        let _ = Reflect::set(&api, &JsValue::from_str("onActivate"), on_act_cb.as_ref());
        let _ = Reflect::set(&api, &JsValue::from_str("isEditorOpen"), is_open_cb.as_ref());
        let _ = Reflect::set(&api, &JsValue::from_str("closeEditor"), close_ed_cb.as_ref());
        on_act_cb.forget();
        is_open_cb.forget();
        close_ed_cb.forget();
        tauri::register_window_object("OOPeople", &api);

        // If user already switched to People before WASM finished loading, activate immediately.
        if let Some(ws) = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.get_element_by_id("view-people"))
        {
            if !ws.class_list().contains("hidden") {
                on_activate();
            }
        }
    }

    let jump_to_letter = move |ch: &'static str| {
        let map = alpha_jump.get_untracked();
        let Some(target_id) = map.get(ch).cloned() else {
            return;
        };
        set_selected_contact_id.set(Some(target_id.clone()));
        if let Some(container) = list_body_ref.get_untracked() {
            if let Ok(nodes) = container.query_selector_all("[data-contact-id]") {
                for i in 0..nodes.length() {
                    if let Some(el) = nodes.item(i).and_then(|n| n.dyn_into::<web_sys::Element>().ok()) {
                        if el.get_attribute("data-contact-id").as_deref() == Some(target_id.as_str()) {
                            let opts = web_sys::ScrollIntoViewOptions::new();
                            opts.set_block(web_sys::ScrollLogicalPosition::Nearest);
                            el.scroll_into_view_with_scroll_into_view_options(&opts);
                            break;
                        }
                    }
                }
            }
        }
    };

    let toggle_sort = move |col: &'static str| {
        if sort_col.get_untracked() == col {
            let next_dir = if sort_dir.get_untracked() == "asc" {
                "desc"
            } else {
                "asc"
            };
            set_sort_dir.set(next_dir.to_string());
        } else {
            set_sort_col.set(col.to_string());
            set_sort_dir.set("asc".to_string());
        }
        trigger_arrange();
    };

    let sort_arrow = move |col: &'static str| {
        if sort_col.get() == col {
            if sort_dir.get() == "asc" {
                " ↑"
            } else {
                " ↓"
            }
        } else {
            ""
        }
    };

    let folder_list_display = Memo::new(move |_| {
        let list = folders.get();
        if list.is_empty() {
            vec![ContactFolderSummary {
                account_id: String::new(),
                folder_id: "default".to_string(),
                name: "Contacts".to_string(),
                is_default: true,
            }]
        } else {
            list
        }
    });

    view! {
        // 1. LEFT: MY CONTACTS FOLDERS
        <aside class="ppl-folder-pane">
            <div class="ppl-pane-header">"My Contacts"</div>
            <select
                id="ppl-account-select"
                class="cal-account-select"
                title="Select Microsoft account"
                disabled=move || ms_accounts.get().is_empty()
                prop:value=move || selected_account_id.get().unwrap_or_default()
                on:change=move |ev: ev::Event| {
                    let val = event_target_value(&ev);
                    set_selected_account_id.set(if val.is_empty() { None } else { Some(val) });
                    set_selected_folder_id.set("default".to_string());
                    load_folders_and_refresh();
                }
            >
                <Show
                    when=move || !ms_accounts.get().is_empty()
                    fallback=|| view! { <option value="">"No Microsoft account"</option> }
                >
                    <For
                        each=move || ms_accounts.get()
                        key=|a| a.id.clone()
                        children=move |acct| {
                            let label = if !acct.email.is_empty() {
                                acct.email.clone()
                            } else {
                                acct.display_name.clone()
                            };
                            view! { <option value=acct.id>{label}</option> }
                        }
                    />
                </Show>
            </select>
            <div id="ppl-folders-list" class="ppl-folders-list">
                <Show
                    when=move || selected_account_id.get().is_some()
                    fallback=|| view! {
                        <div class="cal-sidebar-empty">"No Microsoft account connected."</div>
                    }
                >
                    <For
                        each=move || folder_list_display.get()
                        key=|f| f.folder_id.clone()
                        children=move |f| {
                            let fid_active = f.folder_id.clone();
                            let fid_click = f.folder_id.clone();
                            view! {
                                <button
                                    type="button"
                                    class="ppl-folder-item"
                                    class:active=move || selected_folder_id.get() == fid_active
                                    on:click=move |_| {
                                        set_selected_folder_id.set(fid_click.clone());
                                        refresh_contacts();
                                    }
                                >
                                    <svg class="ic ic-sm" viewBox="0 0 24 24"><path d="M17 21v-2a4 4 0 0 0-4-4H5a4 4 0 0 0-4 4v2"/><circle cx="9" cy="7" r="4"/></svg>
                                    <span class="ppl-folder-name">{f.name}</span>
                                </button>
                            }
                        }
                    />
                </Show>
            </div>
        </aside>

        // 2. VERTICAL A-Z QUICK-JUMP BAR
        <div id="ppl-alpha-bar" class="ppl-alpha-bar" aria-label="Alphabetical quick jump">
            {ALPHA_ITEMS
                .iter()
                .map(|&ch| {
                    let tip = if ch == "123" {
                        "Jump to symbols/numbers".to_string()
                    } else {
                        format!("Jump to \"{}\"", ch.to_ascii_uppercase())
                    };
                    view! {
                        <button
                            type="button"
                            class="ppl-alpha-btn"
                            title=tip
                            on:click=move |_| jump_to_letter(ch)
                        >
                            {ch}
                        </button>
                    }
                })
                .collect_view()}
        </div>

        // 3. CONTACT LIST (PEOPLE VIEW) OR FULL SORTABLE TABLE (LIST VIEW)
        <section id="ppl-list-pane" class="ppl-list-pane">
            <div class="ppl-search-bar">
                <input
                    id="ppl-search"
                    type="search"
                    placeholder="Search People…"
                    autocomplete="off"
                    prop:value=move || search_query.get()
                    on:input=move |ev: ev::Event| {
                        set_search_query.set(event_target_value(&ev));
                        trigger_arrange();
                    }
                />
                <span id="ppl-count-badge" class="ppl-count-badge">
                    {move || arranged_rows.get().len().to_string()}
                </span>
            </div>
            <div id="ppl-list-body" node_ref=list_body_ref class="ppl-list-body">
                {move || {
                    if selected_account_id.get().is_none() {
                        return view! {
                            <div class="empty-state">
                                "Sign in to a Microsoft account in "<strong>"File → Account Information"</strong>" to view People."
                            </div>
                        }.into_any();
                    }
                    let rows = arranged_rows.get();
                    if rows.is_empty() {
                        let msg = if contacts.get().is_empty() {
                            "No contacts in this folder yet."
                        } else {
                            "No contacts match your search."
                        };
                        return view! { <div class="empty-state">{msg}</div> }.into_any();
                    }
                    if view_mode.get() == "list" {
                        view! {
                            <table class="ppl-table">
                                <thead>
                                    <tr>
                                        <th on:click=move |_| toggle_sort("name")>{move || format!("Full Name{}", sort_arrow("name"))}</th>
                                        <th on:click=move |_| toggle_sort("company")>{move || format!("Company{}", sort_arrow("company"))}</th>
                                        <th on:click=move |_| toggle_sort("title")>{move || format!("Job Title{}", sort_arrow("title"))}</th>
                                        <th on:click=move |_| toggle_sort("email")>{move || format!("E-mail{}", sort_arrow("email"))}</th>
                                        <th on:click=move |_| toggle_sort("phone")>{move || format!("Phone{}", sort_arrow("phone"))}</th>
                                    </tr>
                                </thead>
                                <tbody>
                                    <For
                                        each=move || arranged_rows.get()
                                        key=|r| r.contact.contact_id.clone()
                                        children=move |row| {
                                            let cid_sel = row.contact.contact_id.clone();
                                            let cid_click = row.contact.contact_id.clone();
                                            let cid_attr = row.contact.contact_id.clone();
                                            let row_dbl = row.clone();
                                            let name = contact_label(&row.contact, &row.primary_email);
                                            let company = row.contact.company.clone().unwrap_or_default();
                                            let title = row.contact.job_title.clone().unwrap_or_default();
                                            let email = row.primary_email.clone();
                                            let phone = row.primary_phone.clone();
                                            view! {
                                                <tr
                                                    attr:data-contact-id=cid_attr
                                                    class:selected=move || selected_contact_id.get().as_deref() == Some(cid_sel.as_str())
                                                    on:click=move |_| set_selected_contact_id.set(Some(cid_click.clone()))
                                                    on:dblclick=move |_| open_edit_contact(row_dbl.clone())
                                                >
                                                    <td class="ppl-td-name">
                                                        <ContactAvatar
                                                            photo_key=row.photo_key.clone()
                                                            avatar_color=row.avatar_color.clone()
                                                            avatar_initials=row.avatar_initials.clone()
                                                            size_class="ppl-avatar-sm"
                                                            photos=photos
                                                        />
                                                        <span>{name}</span>
                                                    </td>
                                                    <td>{company}</td>
                                                    <td>{title}</td>
                                                    <td>
                                                        {if !email.is_empty() {
                                                            view! { <span class="ppl-tbl-email">{email}</span> }.into_any()
                                                        } else {
                                                            ().into_any()
                                                        }}
                                                    </td>
                                                    <td>{phone}</td>
                                                </tr>
                                            }
                                        }
                                    />
                                </tbody>
                            </table>
                        }.into_any()
                    } else {
                        view! {
                            <For
                                each=move || arranged_rows.get()
                                key=|r| r.contact.contact_id.clone()
                                children=move |row| {
                                    let cid_sel = row.contact.contact_id.clone();
                                    let cid_click = row.contact.contact_id.clone();
                                    let cid_attr = row.contact.contact_id.clone();
                                    let row_dbl = row.clone();
                                    let name = contact_label(&row.contact, &row.primary_email);
                                    let sub = row.list_subtitle.clone();
                                    view! {
                                        <button
                                            type="button"
                                            class="ppl-row"
                                            attr:data-contact-id=cid_attr
                                            class:selected=move || selected_contact_id.get().as_deref() == Some(cid_sel.as_str())
                                            on:click=move |_| set_selected_contact_id.set(Some(cid_click.clone()))
                                            on:dblclick=move |_| open_edit_contact(row_dbl.clone())
                                        >
                                            <ContactAvatar
                                                photo_key=row.photo_key.clone()
                                                avatar_color=row.avatar_color.clone()
                                                avatar_initials=row.avatar_initials.clone()
                                                size_class="ppl-avatar-md"
                                                photos=photos
                                            />
                                            <div class="ppl-row-text">
                                                <div class="ppl-row-name">{name}</div>
                                                <div class="ppl-row-sub">{sub}</div>
                                            </div>
                                        </button>
                                    }
                                }
                            />
                        }.into_any()
                    }
                }}
            </div>
        </section>

        // 4. RIGHT: CLASSIC OUTLOOK CONTACT DETAILS CARD
        <section
            id="ppl-detail-pane"
            class="ppl-detail-pane"
            class:hidden=move || view_mode.get() == "list"
        >
            <div id="ppl-detail-body" class="ppl-detail-body">
                {move || match selected_row.get() {
                    None => view! {
                        <div class="ppl-detail-empty">
                            <svg class="ic" style="width:44px;height:44px;opacity:0.3;" viewBox="0 0 24 24"><path d="M20 21v-2a4 4 0 0 0-4-4H8a4 4 0 0 0-4 4v2"/><circle cx="12" cy="7" r="4"/></svg>
                            <div>"Select a contact to view details"</div>
                        </div>
                    }.into_any(),
                    Some(sel) => {
                        let c = sel.contact.clone();
                        let name = contact_label(&c, &sel.primary_email);
                        let email_primary = sel.primary_email.clone();
                        let email_for_send = email_primary.clone();
                        let email_for_meet = email_primary.clone();
                        let name_for_meet = name.clone();
                        let sel_for_edit = sel.clone();
                        let cid_for_photo = c.contact_id.clone();
                        let pk_for_photo = sel.photo_key.clone();
                        let name_for_photo = name.clone();
                        let c_for_del = c.clone();
                        let em_for_del = email_primary.clone();
                        let emails = non_empty_vec(&c.emails);
                        let biz_phones = non_empty_vec(&c.business_phones);
                        let home_phones = non_empty_vec(&c.home_phones);
                        let mobile = c.mobile_phone.clone().filter(|s| !s.trim().is_empty());
                        let fallback_phones = if mobile.is_none() && biz_phones.is_empty() && home_phones.is_empty() {
                            non_empty_vec(&c.phones)
                        } else {
                            Vec::new()
                        };
                        let company = c.company.clone().filter(|s| !s.trim().is_empty());
                        let job_title = c.job_title.clone().filter(|s| !s.trim().is_empty());
                        let notes = c.notes.clone().filter(|s| !s.trim().is_empty());
                        let has_any_detail = !emails.is_empty()
                            || mobile.is_some()
                            || !biz_phones.is_empty()
                            || !home_phones.is_empty()
                            || !fallback_phones.is_empty()
                            || company.is_some()
                            || job_title.is_some();

                        view! {
                            <div class="ppl-card-hero">
                                <ContactAvatar
                                    photo_key=sel.photo_key.clone()
                                    avatar_color=sel.avatar_color.clone()
                                    avatar_initials=sel.avatar_initials.clone()
                                    size_class="ppl-avatar-lg"
                                    photos=photos
                                />
                                <div class="ppl-hero-info">
                                    <h2 class="ppl-hero-name">{name}</h2>
                                    {if !sel.subtitle.is_empty() {
                                        view! { <div class="ppl-hero-sub">{sel.subtitle.clone()}</div> }.into_any()
                                    } else {
                                        ().into_any()
                                    }}
                                    <div class="ppl-hero-actions">
                                        <button
                                            type="button"
                                            id="ppl-act-email"
                                            class="btn btn-primary btn-small"
                                            disabled=email_primary.is_empty()
                                            on:click=move |_| {
                                                if !email_for_send.is_empty() {
                                                    tauri::oo_open_compose_to(
                                                        &email_for_send,
                                                        selected_account_id.get_untracked().as_deref(),
                                                    );
                                                }
                                            }
                                        >
                                            "✉ Send Email"
                                        </button>
                                        <button
                                            type="button"
                                            id="ppl-act-meeting"
                                            class="btn btn-small"
                                            on:click=move |_| {
                                                tauri::oo_open_new_meeting_with(
                                                    &email_for_meet,
                                                    &name_for_meet,
                                                );
                                            }
                                        >
                                            "📅 Meeting"
                                        </button>
                                        <button
                                            type="button"
                                            id="ppl-act-edit"
                                            class="btn btn-small"
                                            on:click=move |_| open_edit_contact(sel_for_edit.clone())
                                        >
                                            "✎ Edit"
                                        </button>
                                        <button
                                            type="button"
                                            id="ppl-act-photo"
                                            class="btn btn-small"
                                            title="Upload or replace contact photo"
                                            on:click=move |_| pick_and_upload_photo(
                                                cid_for_photo.clone(),
                                                pk_for_photo.clone(),
                                                name_for_photo.clone(),
                                            )
                                        >
                                            "📷 Photo"
                                        </button>
                                        <button
                                            type="button"
                                            id="ppl-act-delete"
                                            class="btn btn-small btn-danger"
                                            on:click=move |_| confirm_delete_contact(c_for_del.clone(), em_for_del.clone())
                                        >
                                            "Delete"
                                        </button>
                                    </div>
                                </div>
                            </div>

                            <div class="ppl-card-section">
                                <div class="ppl-card-section-title">"Contact"</div>
                                {if !has_any_detail {
                                    view! { <div class="muted" style="font-size:12.5px;">"No contact details recorded."</div> }.into_any()
                                } else {
                                    view! {
                                        <>
                                            {(!emails.is_empty()).then(|| {
                                                let em_list = emails.clone();
                                                view! {
                                                    <div class="ppl-kv-row">
                                                        <div class="ppl-kv-label">"Email"</div>
                                                        <div class="ppl-kv-val ppl-kv-stack">
                                                            {em_list.into_iter().map(|em| {
                                                                let em_click = em.clone();
                                                                let tip = format!("Send email to {em}");
                                                                view! {
                                                                    <button
                                                                        type="button"
                                                                        class="ppl-email-link"
                                                                        title=tip
                                                                        on:click=move |_| tauri::oo_open_compose_to(
                                                                            &em_click,
                                                                            selected_account_id.get_untracked().as_deref(),
                                                                        )
                                                                    >
                                                                        {em}
                                                                    </button>
                                                                }
                                                            }).collect_view()}
                                                        </div>
                                                    </div>
                                                }
                                            })}
                                            {mobile.map(|m| view! {
                                                <div class="ppl-kv-row">
                                                    <div class="ppl-kv-label">"Mobile"</div>
                                                    <div class="ppl-kv-val">{m}</div>
                                                </div>
                                            })}
                                            {(!biz_phones.is_empty()).then(|| view! {
                                                <div class="ppl-kv-row">
                                                    <div class="ppl-kv-label">"Work"</div>
                                                    <div class="ppl-kv-val ppl-kv-stack">
                                                        {biz_phones.into_iter().map(|p| view! { <div>{p}</div> }).collect_view()}
                                                    </div>
                                                </div>
                                            })}
                                            {(!home_phones.is_empty()).then(|| view! {
                                                <div class="ppl-kv-row">
                                                    <div class="ppl-kv-label">"Home"</div>
                                                    <div class="ppl-kv-val ppl-kv-stack">
                                                        {home_phones.into_iter().map(|p| view! { <div>{p}</div> }).collect_view()}
                                                    </div>
                                                </div>
                                            })}
                                            {(!fallback_phones.is_empty()).then(|| view! {
                                                <div class="ppl-kv-row">
                                                    <div class="ppl-kv-label">"Phone"</div>
                                                    <div class="ppl-kv-val ppl-kv-stack">
                                                        {fallback_phones.into_iter().map(|p| view! { <div>{p}</div> }).collect_view()}
                                                    </div>
                                                </div>
                                            })}
                                            {company.map(|co| view! {
                                                <div class="ppl-kv-row">
                                                    <div class="ppl-kv-label">"Company"</div>
                                                    <div class="ppl-kv-val">{co}</div>
                                                </div>
                                            })}
                                            {job_title.map(|jt| view! {
                                                <div class="ppl-kv-row">
                                                    <div class="ppl-kv-label">"Job title"</div>
                                                    <div class="ppl-kv-val">{jt}</div>
                                                </div>
                                            })}
                                        </>
                                    }.into_any()
                                }}
                            </div>

                            {notes.map(|n| view! {
                                <div class="ppl-card-section">
                                    <div class="ppl-card-section-title">"Notes"</div>
                                    <div class="ppl-notes-text">{n}</div>
                                </div>
                            })}
                        }.into_any()
                    }
                }}
            </div>
        </section>

        // 5. CONTACT EDITOR MODAL
        <div
            id="contact-editor-modal"
            class="modal-backdrop"
            class:hidden=move || !editor.get().open
            role="dialog"
            aria-modal="true"
            aria-labelledby="ppl-ed-title"
            on:click=move |ev: ev::MouseEvent| {
                if ev.target() == ev.current_target() {
                    close_editor();
                }
            }
        >
            <div class="modal-card ppl-ed-card">
                <div class="modal-header">
                    <div class="about-title" id="ppl-ed-title">
                        {move || {
                            let ed = editor.get();
                            match ed.editing_contact {
                                Some(c) => {
                                    let em = c.emails.first().map(String::as_str).unwrap_or("");
                                    format!("Contact — {}", if !c.display_name.is_empty() {
                                        c.display_name
                                    } else if !em.is_empty() {
                                        em.to_string()
                                    } else {
                                        "Edit".to_string()
                                    })
                                }
                                None => "New Contact".to_string(),
                            }
                        }}
                    </div>
                    <button id="btn-ppl-ed-x" class="search-icon-btn" type="button" title="Close (Esc)" on:click=move |_| close_editor()>"✕"</button>
                </div>
                <div class="modal-body cal-ed-body">
                    <div class="cal-ed-row cal-ed-two-col">
                        <div class="cal-ed-sub">
                            <label for="ppl-ed-given">"First name"</label>
                            <input
                                id="ppl-ed-given"
                                node_ref=given_input_ref
                                type="text"
                                placeholder="First name"
                                autocomplete="off"
                                prop:value=move || editor.get().given
                                on:input=move |ev: ev::Event| {
                                    let v = event_target_value(&ev);
                                    set_editor.update(|ed| {
                                        ed.given = v;
                                        if !ed.display_manually_edited {
                                            ed.display = format!("{} {}", ed.given.trim(), ed.surname.trim()).trim().to_string();
                                        }
                                    });
                                }
                            />
                        </div>
                        <div class="cal-ed-sub">
                            <label for="ppl-ed-surname">"Last name"</label>
                            <input
                                id="ppl-ed-surname"
                                type="text"
                                placeholder="Last name"
                                autocomplete="off"
                                prop:value=move || editor.get().surname
                                on:input=move |ev: ev::Event| {
                                    let v = event_target_value(&ev);
                                    set_editor.update(|ed| {
                                        ed.surname = v;
                                        if !ed.display_manually_edited {
                                            ed.display = format!("{} {}", ed.given.trim(), ed.surname.trim()).trim().to_string();
                                        }
                                    });
                                }
                            />
                        </div>
                    </div>
                    <div class="cal-ed-row">
                        <label for="ppl-ed-display">"Display as"</label>
                        <input
                            id="ppl-ed-display"
                            node_ref=display_input_ref
                            type="text"
                            placeholder="Full display name"
                            autocomplete="off"
                            prop:value=move || editor.get().display
                            on:input=move |ev: ev::Event| {
                                let v = event_target_value(&ev);
                                set_editor.update(|ed| {
                                    ed.display_manually_edited = !v.trim().is_empty();
                                    ed.display = v;
                                });
                            }
                        />
                    </div>
                    <div class="cal-ed-row cal-ed-two-col">
                        <div class="cal-ed-sub">
                            <label for="ppl-ed-company">"Company"</label>
                            <input
                                id="ppl-ed-company"
                                type="text"
                                placeholder="Company"
                                autocomplete="off"
                                prop:value=move || editor.get().company
                                on:input=move |ev: ev::Event| {
                                    let v = event_target_value(&ev);
                                    set_editor.update(|ed| ed.company = v);
                                }
                            />
                        </div>
                        <div class="cal-ed-sub">
                            <label for="ppl-ed-title-inp">"Job title"</label>
                            <input
                                id="ppl-ed-title-inp"
                                type="text"
                                placeholder="Job title"
                                autocomplete="off"
                                prop:value=move || editor.get().job_title
                                on:input=move |ev: ev::Event| {
                                    let v = event_target_value(&ev);
                                    set_editor.update(|ed| ed.job_title = v);
                                }
                            />
                        </div>
                    </div>
                    <div class="cal-ed-row">
                        <label for="ppl-ed-email1">"E-mail"</label>
                        <input
                            id="ppl-ed-email1"
                            type="email"
                            placeholder="name@example.com"
                            autocomplete="off"
                            prop:value=move || editor.get().email1
                            on:input=move |ev: ev::Event| {
                                let v = event_target_value(&ev);
                                set_editor.update(|ed| ed.email1 = v);
                            }
                        />
                    </div>
                    <div class="cal-ed-row">
                        <label for="ppl-ed-email2">"E-mail 2"</label>
                        <input
                            id="ppl-ed-email2"
                            type="email"
                            placeholder="Optional secondary email"
                            autocomplete="off"
                            prop:value=move || editor.get().email2
                            on:input=move |ev: ev::Event| {
                                let v = event_target_value(&ev);
                                set_editor.update(|ed| ed.email2 = v);
                            }
                        />
                    </div>
                    <div class="cal-ed-row cal-ed-three-col">
                        <div class="cal-ed-sub">
                            <label for="ppl-ed-mobile">"Mobile"</label>
                            <input
                                id="ppl-ed-mobile"
                                type="tel"
                                placeholder="Mobile phone"
                                autocomplete="off"
                                prop:value=move || editor.get().mobile
                                on:input=move |ev: ev::Event| {
                                    let v = event_target_value(&ev);
                                    set_editor.update(|ed| ed.mobile = v);
                                }
                            />
                        </div>
                        <div class="cal-ed-sub">
                            <label for="ppl-ed-business">"Business"</label>
                            <input
                                id="ppl-ed-business"
                                type="tel"
                                placeholder="Business phone"
                                autocomplete="off"
                                prop:value=move || editor.get().business
                                on:input=move |ev: ev::Event| {
                                    let v = event_target_value(&ev);
                                    set_editor.update(|ed| ed.business = v);
                                }
                            />
                        </div>
                        <div class="cal-ed-sub">
                            <label for="ppl-ed-home">"Home"</label>
                            <input
                                id="ppl-ed-home"
                                type="tel"
                                placeholder="Home phone"
                                autocomplete="off"
                                prop:value=move || editor.get().home
                                on:input=move |ev: ev::Event| {
                                    let v = event_target_value(&ev);
                                    set_editor.update(|ed| ed.home = v);
                                }
                            />
                        </div>
                    </div>
                    <div class="cal-ed-notes-wrap">
                        <label for="ppl-ed-notes">"Notes"</label>
                        <textarea
                            id="ppl-ed-notes"
                            rows="4"
                            placeholder="Contact notes…"
                            prop:value=move || editor.get().notes
                            on:input=move |ev: ev::Event| {
                                let v = event_target_value(&ev);
                                set_editor.update(|ed| ed.notes = v);
                            }
                        ></textarea>
                    </div>
                    <div
                        id="ppl-ed-error"
                        class="cal-ed-error"
                        class:hidden=move || editor.get().error.is_empty()
                    >
                        {move || editor.get().error}
                    </div>
                </div>
                <div class="modal-footer">
                    <button
                        id="btn-ppl-ed-delete"
                        class="btn btn-danger"
                        class:hidden=move || editor.get().editing_contact.is_none()
                        type="button"
                        on:click=move |_| {
                            if let Some(c) = editor.get_untracked().editing_contact {
                                let em = c.emails.first().cloned().unwrap_or_default();
                                confirm_delete_contact(c, em);
                            }
                        }
                    >
                        "Delete"
                    </button>
                    <button
                        id="btn-ppl-ed-photo"
                        class="btn"
                        class:hidden=move || editor.get().editing_contact.is_none()
                        type="button"
                        title="Upload or replace contact photo (JPEG, PNG, or GIF)"
                        on:click=move |_| {
                            if let Some(c) = editor.get_untracked().editing_contact {
                                let acct = if !c.account_id.is_empty() {
                                    c.account_id.clone()
                                } else {
                                    selected_account_id.get_untracked().unwrap_or_default()
                                };
                                let pk = format!("{acct}|{}", c.contact_id);
                                let lbl = if !c.display_name.is_empty() {
                                    c.display_name.clone()
                                } else {
                                    "contact".to_string()
                                };
                                pick_and_upload_photo(c.contact_id, pk, lbl);
                            }
                        }
                    >
                        "📷 Change Photo…"
                    </button>
                    <span style="flex:1;"></span>
                    <button
                        id="btn-ppl-ed-save"
                        class="btn btn-primary"
                        type="button"
                        style="min-width:110px;"
                        disabled=move || editor.get().saving
                        on:click=on_save_contact
                    >
                        "Save & Close"
                    </button>
                    <button
                        id="btn-ppl-ed-cancel"
                        class="btn"
                        type="button"
                        style="min-width:82px;"
                        on:click=move |_| close_editor()
                    >
                        "Cancel"
                    </button>
                </div>
            </div>
        </div>
    }
}

pub fn mount_people() {
    let Some(container) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.get_element_by_id("view-people"))
        .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok())
    else {
        return;
    };
    container.set_inner_html("");
    leptos::mount::mount_to(container, PeopleWorkspace).forget();
}
