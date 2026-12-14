//! Modular Rust-WASM controllers for the main window's dialogs and Backstage pages
//! (Phase 4.4A: Move/Copy, Junk Options/Clean Junk/Backstage Cleaner, Account Settings
//! & Data File Settings + Backstage Info/Office Account, and File -> Options + sub-dialogs).

pub mod accounts;
pub mod junk;
pub mod movecopy;
pub mod options;

use std::cell::RefCell;
use std::rc::Rc;

use js_sys::{Object, Reflect};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{
    Document, Element, Event, HtmlButtonElement, HtmlElement, HtmlInputElement, HtmlSelectElement,
    HtmlTextAreaElement, MouseEvent, PointerEvent,
};

use crate::tauri::{self, ClosureBag};

thread_local! {
    static DIALOG_POPUP_CLOSURES: RefCell<ClosureBag> = RefCell::new(ClosureBag::default());
}

// ==================== SHARED STATE ACROSS DIALOGS ====================

#[derive(Default)]
pub struct SharedDialogsState {
    pub cached_junk_bundle: Option<Value>,
}

pub type SharedState = Rc<RefCell<SharedDialogsState>>;
pub type DeferredFn = Rc<RefCell<Option<Rc<dyn Fn()>>>>;
pub type DeferredValFn = Rc<RefCell<Option<Rc<dyn Fn(&Value)>>>>;
type PointerClosureSlot = Rc<RefCell<Option<Closure<dyn FnMut(PointerEvent)>>>>;

// ==================== SHARED DOM HELPERS ====================

pub fn doc() -> Option<Document> {
    web_sys::window()?.document()
}

pub fn get_el<T: JsCast>(id: &str) -> Option<T> {
    doc()?.get_element_by_id(id)?.dyn_into::<T>().ok()
}

pub fn set_text(id: &str, text: &str) {
    if let Some(el) = get_el::<Element>(id) {
        el.set_text_content(Some(text));
    }
}

pub fn set_hidden(id: &str, hidden: bool) {
    if let Some(el) = get_el::<Element>(id) {
        let cl = el.class_list();
        if hidden {
            let _ = cl.add_1("hidden");
        } else {
            let _ = cl.remove_1("hidden");
        }
    }
}

pub fn is_hidden(id: &str) -> bool {
    get_el::<Element>(id)
        .map(|el| el.class_list().contains("hidden"))
        .unwrap_or(true)
}

pub fn set_disabled(id: &str, disabled: bool) {
    if let Some(el) = get_el::<HtmlButtonElement>(id) {
        el.set_disabled(disabled);
    } else if let Some(el) = get_el::<HtmlInputElement>(id) {
        el.set_disabled(disabled);
    } else if let Some(el) = get_el::<HtmlSelectElement>(id) {
        el.set_disabled(disabled);
    }
}

pub fn input_val(id: &str) -> String {
    if let Some(el) = get_el::<HtmlInputElement>(id) {
        return el.value();
    }
    if let Some(el) = get_el::<HtmlTextAreaElement>(id) {
        return el.value();
    }
    if let Some(el) = get_el::<HtmlSelectElement>(id) {
        return el.value();
    }
    String::new()
}

pub fn set_input_val(id: &str, val: &str) {
    if let Some(el) = get_el::<HtmlInputElement>(id) {
        el.set_value(val);
    } else if let Some(el) = get_el::<HtmlTextAreaElement>(id) {
        el.set_value(val);
    } else if let Some(el) = get_el::<HtmlSelectElement>(id) {
        el.set_value(val);
    }
}

pub fn is_checked(id: &str) -> bool {
    get_el::<HtmlInputElement>(id)
        .map(|el| el.checked())
        .unwrap_or(false)
}

pub fn set_checked(id: &str, checked: bool) {
    if let Some(el) = get_el::<HtmlInputElement>(id) {
        el.set_checked(checked);
    }
}

pub fn bind_click(id: &str, cb: impl FnMut() + 'static) {
    let Some(el) = get_el::<Element>(id) else {
        return;
    };
    let mut cb = cb;
    let closure = Closure::<dyn FnMut(MouseEvent)>::new(move |_e: MouseEvent| cb());
    let _ = el.add_event_listener_with_callback("click", closure.as_ref().unchecked_ref());
    closure.forget();
}

pub fn bind_click_event(id: &str, cb: impl FnMut(MouseEvent) + 'static) {
    let Some(el) = get_el::<Element>(id) else {
        return;
    };
    let closure = Closure::<dyn FnMut(MouseEvent)>::new(cb);
    let _ = el.add_event_listener_with_callback("click", closure.as_ref().unchecked_ref());
    closure.forget();
}

pub fn bind_backdrop_close(id: &str, mut close_fn: impl FnMut() + 'static) {
    let Some(el) = get_el::<Element>(id) else {
        return;
    };
    let el_target = el.clone();
    let closure = Closure::<dyn FnMut(MouseEvent)>::new(move |e: MouseEvent| {
        if let Some(t) = e.target().and_then(|t| t.dyn_into::<Element>().ok()) {
            if t == el_target {
                close_fn();
            }
        }
    });
    let _ = el.add_event_listener_with_callback("click", closure.as_ref().unchecked_ref());
    closure.forget();
}

pub fn bind_event(id: &str, event_name: &str, cb: impl FnMut(Event) + 'static) {
    let Some(el) = get_el::<Element>(id) else {
        return;
    };
    let closure = Closure::<dyn FnMut(Event)>::new(cb);
    let _ = el.add_event_listener_with_callback(event_name, closure.as_ref().unchecked_ref());
    closure.forget();
}

pub fn format_bytes(n: u64) -> String {
    if n == 0 {
        return String::new();
    }
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KB", n as f64 / 1024.0)
    } else {
        format!("{:.1} MB", n as f64 / (1024.0 * 1024.0))
    }
}

pub fn avatar_color(s: &str) -> &'static str {
    const COLORS: &[&str] = &[
        "#0078d4", "#0b6a0b", "#8e562e", "#744da9", "#c239b3", "#008272", "#d13438", "#ca5010",
    ];
    let mut h: i32 = 0;
    for b in s.bytes() {
        h = h.wrapping_mul(31).wrapping_add(b as i32);
    }
    COLORS[(h.unsigned_abs() as usize) % COLORS.len()]
}

pub fn initials_from(name: &str, email: &str) -> String {
    let src = if !name.trim().is_empty() {
        name.trim()
    } else if !email.trim().is_empty() {
        email.trim()
    } else {
        "?"
    };
    let parts: Vec<&str> = src
        .split(|c: char| c.is_whitespace() || c == '@' || c == '.')
        .filter(|p| !p.is_empty())
        .collect();
    if parts.len() >= 2 {
        let a = parts[0].chars().next().unwrap_or('?');
        let b = parts[1].chars().next().unwrap_or('?');
        format!("{a}{b}").to_uppercase()
    } else {
        src.chars().take(2).collect::<String>().to_uppercase()
    }
}

pub fn format_reader_date(iso: &str) -> String {
    if iso.is_empty() {
        return String::new();
    }
    let dt = js_sys::Date::new(&JsValue::from_str(iso));
    if dt.get_time().is_nan() {
        return iso.to_string();
    }
    let opts = Object::new();
    let _ = Reflect::set(&opts, &JsValue::from_str("weekday"), &JsValue::from_str("short"));
    let _ = Reflect::set(&opts, &JsValue::from_str("year"), &JsValue::from_str("numeric"));
    let _ = Reflect::set(&opts, &JsValue::from_str("month"), &JsValue::from_str("numeric"));
    let _ = Reflect::set(&opts, &JsValue::from_str("day"), &JsValue::from_str("numeric"));
    let _ = Reflect::set(&opts, &JsValue::from_str("hour"), &JsValue::from_str("numeric"));
    let _ = Reflect::set(&opts, &JsValue::from_str("minute"), &JsValue::from_str("2-digit"));
    dt.to_locale_string("en-US", &opts)
        .as_string()
        .unwrap_or_else(|| iso.to_string())
}

// ==================== SHELL SNAPSHOT & BRIDGE HELPERS ====================

#[derive(Debug, Clone, Default, Deserialize)]
pub struct FolderInfoDto {
    #[serde(default)]
    pub nid: u32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub unread_count: u32,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct FolderNodeDto {
    #[serde(default)]
    pub info: FolderInfoDto,
    #[serde(default)]
    pub children: Vec<FolderNodeDto>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct MountedStoreDto {
    #[serde(default)]
    pub store_id: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub writable: bool,
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub folders: Vec<FolderNodeDto>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AccountSummaryDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub sync_months: Option<u32>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct AttachmentDto {
    #[serde(default)]
    pub index: usize,
    #[serde(default)]
    pub filename: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub hidden: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ActiveRenderedMsgDto {
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub attachments: Vec<AttachmentDto>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct EnvInfoDto {
    #[serde(default)]
    pub app_version: String,
    #[serde(default)]
    pub build_revision: String,
    #[serde(default)]
    pub build_timestamp: String,
    #[serde(default)]
    pub openpst_version: String,
    #[serde(default)]
    pub os: String,
    #[serde(default)]
    pub arch: String,
    #[serde(default, deserialize_with = "crate::tauri::null_as_default")]
    pub xdg_session_type: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ShellSnapshot {
    #[serde(default)]
    pub active_store_id: Option<String>,
    #[serde(default)]
    pub active_folder_nid: Option<u32>,
    #[serde(default)]
    pub active_folder_name: String,
    #[serde(default)]
    pub active_msg_store_id: Option<String>,
    #[serde(default)]
    pub active_msg_nid: Option<u32>,
    #[serde(default)]
    pub active_rendered_msg: Option<ActiveRenderedMsgDto>,
    #[serde(default)]
    pub connected_accounts: Vec<AccountSummaryDto>,
    #[serde(default)]
    pub auth_expired: std::collections::HashMap<String, String>,
    #[serde(default)]
    pub mounted_stores: Vec<MountedStoreDto>,
    #[serde(default)]
    pub ui_theme: String,
    #[serde(default)]
    pub cached_env_info: Option<EnvInfoDto>,
    #[serde(default)]
    pub cached_app_settings: Option<Value>,
}

pub fn get_shell_snapshot() -> ShellSnapshot {
    tauri::oo_call("getDialogSnapshot", &[])
        .and_then(|v| serde_wasm_bindgen::from_value(v).ok())
        .unwrap_or_default()
}

pub struct FlatFolder {
    pub nid: u32,
    pub name: String,
    pub unread_count: u32,
    pub depth: usize,
}

pub fn flatten_folders(nodes: &[FolderNodeDto], depth: usize, out: &mut Vec<FlatFolder>) {
    for n in nodes {
        out.push(FlatFolder {
            nid: n.info.nid,
            name: n.info.name.clone(),
            unread_count: n.info.unread_count,
            depth,
        });
        if !n.children.is_empty() {
            flatten_folders(&n.children, depth + 1, out);
        }
    }
}

pub fn open_popup_menu(anchor: &Element, items: Vec<PopupItem>) {
    DIALOG_POPUP_CLOSURES.with(|b| b.borrow_mut().clear_deferred());
    let arr = js_sys::Array::new();
    for item in items {
        let obj = Object::new();
        if item.sep {
            let _ = Reflect::set(&obj, &JsValue::from_str("sep"), &JsValue::TRUE);
        } else {
            let _ = Reflect::set(
                &obj,
                &JsValue::from_str("label"),
                &JsValue::from_str(&item.label),
            );
            if let Some(cb) = item.on_click {
                let mut cb_opt = Some(cb);
                let cl = Closure::<dyn FnMut()>::new(move || {
                    if let Some(f) = cb_opt.as_mut() {
                        f();
                    }
                });
                let _ = Reflect::set(&obj, &JsValue::from_str("onClick"), cl.as_ref());
                DIALOG_POPUP_CLOSURES.with(|b| b.borrow_mut().push(cl));
            }
        }
        arr.push(&obj);
    }
    let _ = tauri::oo_call("openPopupMenu", &[anchor.clone().into(), arr.into()]);
}

pub struct PopupItem {
    pub sep: bool,
    pub label: String,
    pub on_click: Option<Box<dyn FnMut()>>,
}

impl PopupItem {
    pub fn action(label: impl Into<String>, on_click: impl FnMut() + 'static) -> Self {
        Self {
            sep: false,
            label: label.into(),
            on_click: Some(Box::new(on_click)),
        }
    }
    pub fn separator() -> Self {
        Self {
            sep: true,
            label: String::new(),
            on_click: None,
        }
    }
}

// ==================== DRAGGABLE MODAL POPUPS ====================

pub fn reset_modal_position_el(backdrop: &Element) {
    let Ok(Some(card_el)) = backdrop.query_selector(".modal-card") else {
        return;
    };
    let Ok(card) = card_el.dyn_into::<HtmlElement>() else {
        return;
    };
    let _ = card.set_attribute("data-drag-x", "0");
    let _ = card.set_attribute("data-drag-y", "0");
    let _ = card.style().set_property("transform", "");
}

pub fn reset_modal_position_by_id(id: &str) {
    if let Some(el) = get_el::<Element>(id) {
        reset_modal_position_el(&el);
    }
}

pub fn init_draggable_modals() {
    let Some(d) = doc() else {
        return;
    };
    let Ok(cards) = d.query_selector_all(".modal-backdrop .modal-card") else {
        return;
    };
    for i in 0..cards.length() {
        let Some(card) = cards.item(i).and_then(|n| n.dyn_into::<HtmlElement>().ok()) else {
            continue;
        };
        if card.get_attribute("data-oo-drag-wired").as_deref() == Some("1") {
            continue;
        }
        let Ok(Some(hdr_el)) = card.query_selector(".modal-header") else {
            continue;
        };
        let Ok(header) = hdr_el.dyn_into::<HtmlElement>() else {
            continue;
        };
        let _ = card.set_attribute("data-oo-drag-wired", "1");
        header.set_title("Drag to move window");

        let card_c = card.clone();
        let on_down = Closure::<dyn FnMut(PointerEvent)>::new(move |e: PointerEvent| {
            if e.button() != 0 {
                return;
            }
            if let Some(target_el) = e.target().and_then(|t| t.dyn_into::<Element>().ok()) {
                if target_el
                    .closest("button, input, select, a")
                    .ok()
                    .flatten()
                    .is_some()
                {
                    return;
                }
            }
            e.prevent_default();
            let Some(win) = web_sys::window() else {
                return;
            };
            let start_x = e.client_x() as f64;
            let start_y = e.client_y() as f64;
            let base_x: f64 = card_c
                .get_attribute("data-drag-x")
                .and_then(|s| s.parse().ok())
                .unwrap_or(0.0);
            let base_y: f64 = card_c
                .get_attribute("data-drag-y")
                .and_then(|s| s.parse().ok())
                .unwrap_or(0.0);
            let rect = card_c.get_bounding_client_rect();
            let win_w = win.inner_width().ok().and_then(|v| v.as_f64()).unwrap_or(1280.0);
            let win_h = win.inner_height().ok().and_then(|v| v.as_f64()).unwrap_or(800.0);
            let min_dx = -(rect.left() - 24.0);
            let max_dx = win_w - rect.right() - 24.0;
            let min_dy = -(rect.top() - 12.0);
            let max_dy = win_h - rect.top() - 52.0;

            let mv_holder: PointerClosureSlot = Rc::new(RefCell::new(None));
            let up_holder: PointerClosureSlot = Rc::new(RefCell::new(None));

            let card_mv = card_c.clone();
            let on_move = Closure::<dyn FnMut(PointerEvent)>::new(move |ev: PointerEvent| {
                let dx = (ev.client_x() as f64 - start_x).clamp(min_dx, max_dx);
                let dy = (ev.client_y() as f64 - start_y).clamp(min_dy, max_dy);
                let nx = (base_x + dx).round() as i32;
                let ny = (base_y + dy).round() as i32;
                let _ = card_mv.set_attribute("data-drag-x", &nx.to_string());
                let _ = card_mv.set_attribute("data-drag-y", &ny.to_string());
                let _ = card_mv
                    .style()
                    .set_property("transform", &format!("translate({nx}px, {ny}px)"));
            });

            let win_up = win.clone();
            let mv_ref = Rc::clone(&mv_holder);
            let up_ref = Rc::clone(&up_holder);
            let on_end = Closure::<dyn FnMut(PointerEvent)>::new(move |_ev: PointerEvent| {
                if let Some(ref m) = *mv_ref.borrow() {
                    let _ = win_up
                        .remove_event_listener_with_callback("pointermove", m.as_ref().unchecked_ref());
                }
                if let Some(ref u) = *up_ref.borrow() {
                    let _ = win_up
                        .remove_event_listener_with_callback("pointerup", u.as_ref().unchecked_ref());
                    let _ = win_up.remove_event_listener_with_callback(
                        "pointercancel",
                        u.as_ref().unchecked_ref(),
                    );
                }
                *mv_ref.borrow_mut() = None;
                *up_ref.borrow_mut() = None;
            });

            let _ = win.add_event_listener_with_callback("pointermove", on_move.as_ref().unchecked_ref());
            let _ = win.add_event_listener_with_callback("pointerup", on_end.as_ref().unchecked_ref());
            let _ = win.add_event_listener_with_callback("pointercancel", on_end.as_ref().unchecked_ref());
            *mv_holder.borrow_mut() = Some(on_move);
            *up_holder.borrow_mut() = Some(on_end);
        });
        let _ = header.add_event_listener_with_callback("pointerdown", on_down.as_ref().unchecked_ref());
        on_down.forget();
    }
}

// ==================== TYPED RUST HANDLES (ZERO-REFLECTION CROSS-MODULE CALLS) ====================

struct MainDialogsHandles {
    junk: junk::JunkDialogsApi,
    movecopy: movecopy::MoveCopyApi,
    accounts: accounts::AccountsDialogsApi,
    options: options::OptionsDialogsApi,
}

thread_local! {
    static MAIN_DIALOGS: RefCell<Option<MainDialogsHandles>> = const { RefCell::new(None) };
}

fn with_main_dialogs<R>(f: impl FnOnce(&MainDialogsHandles) -> R) -> Option<R> {
    MAIN_DIALOGS.with(|slot| slot.borrow().as_ref().map(f))
}

pub fn open_move_copy_modal(args: movecopy::OpenMoveCopyArgs) {
    let cb = with_main_dialogs(|h| Rc::clone(&h.movecopy.open_move_copy));
    if let Some(cb) = cb {
        cb(args);
    }
}

pub fn close_move_copy_modal() {
    let cb = with_main_dialogs(|h| Rc::clone(&h.movecopy.close_move_copy));
    if let Some(cb) = cb {
        cb();
    }
}

pub fn open_junk_options_modal(tab: &str) {
    let cb = with_main_dialogs(|h| Rc::clone(&h.junk.open_junk_options));
    if let Some(cb) = cb {
        cb(tab.to_string());
    }
}

pub fn close_junk_options_modal() {
    let cb = with_main_dialogs(|h| Rc::clone(&h.junk.close_junk_options));
    if let Some(cb) = cb {
        cb();
    }
}

pub fn open_clean_junk_modal(store_id: Option<String>) {
    let cb = with_main_dialogs(|h| Rc::clone(&h.junk.open_clean_junk));
    if let Some(cb) = cb {
        cb(store_id);
    }
}

pub fn close_clean_junk_modal() {
    let cb = with_main_dialogs(|h| Rc::clone(&h.junk.close_clean_junk));
    if let Some(cb) = cb {
        cb();
    }
}

pub fn refresh_junk_security_view() {
    let cb = with_main_dialogs(|h| Rc::clone(&h.junk.refresh_junk_security));
    if let Some(cb) = cb {
        cb();
    }
}

pub fn refresh_backstage_info_header() {
    let cb = with_main_dialogs(|h| Rc::clone(&h.accounts.refresh_backstage_info_header));
    if let Some(cb) = cb {
        cb();
    }
}

pub fn refresh_backstage_message_pages() {
    let cb = with_main_dialogs(|h| Rc::clone(&h.accounts.refresh_backstage_message_pages));
    if let Some(cb) = cb {
        cb();
    }
}

pub fn refresh_office_account_page() {
    let cb = with_main_dialogs(|h| Rc::clone(&h.accounts.refresh_office_account_page));
    if let Some(cb) = cb {
        cb();
    }
}

pub fn open_account_settings_modal(tab: &str) {
    let cb = with_main_dialogs(|h| Rc::clone(&h.accounts.open_account_settings));
    if let Some(cb) = cb {
        cb(tab.to_string());
    }
}

pub fn close_account_settings_modal() {
    let cb = with_main_dialogs(|h| Rc::clone(&h.accounts.close_account_settings));
    if let Some(cb) = cb {
        cb();
    }
}

pub fn close_data_file_settings_modal() {
    let cb = with_main_dialogs(|h| Rc::clone(&h.accounts.close_data_file_settings));
    if let Some(cb) = cb {
        cb();
    }
}

pub fn close_outlook_options_modal() {
    let cb = with_main_dialogs(|h| Rc::clone(&h.options.close_options));
    if let Some(cb) = cb {
        cb();
    }
}

pub fn open_reading_pane_options_modal(standalone: bool) {
    let cb = with_main_dialogs(|h| Rc::clone(&h.options.open_reading_pane));
    if let Some(cb) = cb {
        cb(standalone);
    }
}

pub fn close_reading_pane_options_modal() {
    let cb = with_main_dialogs(|h| Rc::clone(&h.options.close_reading_pane));
    if let Some(cb) = cb {
        cb();
    }
}

pub fn close_editor_options_modal() {
    let cb = with_main_dialogs(|h| Rc::clone(&h.options.close_editor_options));
    if let Some(cb) = cb {
        cb();
    }
}

pub fn close_signatures_modal() {
    let cb = with_main_dialogs(|h| Rc::clone(&h.options.close_signatures));
    if let Some(cb) = cb {
        cb();
    }
}

// ==================== ENTRYPOINT & `window.OOMainDialogs` BRIDGE ====================

pub fn mount_main_dialogs() {
    let shared: SharedState = Rc::new(RefCell::new(SharedDialogsState::default()));

    let junk_api = junk::init(Rc::clone(&shared));
    let mc_api = movecopy::init();
    let acct_api = accounts::init(
        Rc::clone(&shared),
        junk_api.open_junk_options.clone(),
        junk_api.open_clean_junk.clone(),
    );
    let opt_api = options::init(acct_api.open_account_settings.clone());

    init_draggable_modals();

    // Populate Backstage headers if `bootApp()` already loaded stores/accounts before WASM finished booting.
    (acct_api.refresh_backstage_info_header)();
    (acct_api.refresh_office_account_page)();

    MAIN_DIALOGS.with(|slot| {
        *slot.borrow_mut() = Some(MainDialogsHandles {
            junk: junk::JunkDialogsApi {
                open_junk_options: Rc::clone(&junk_api.open_junk_options),
                close_junk_options: Rc::clone(&junk_api.close_junk_options),
                open_clean_junk: Rc::clone(&junk_api.open_clean_junk),
                close_clean_junk: Rc::clone(&junk_api.close_clean_junk),
                refresh_junk_security: Rc::clone(&junk_api.refresh_junk_security),
            },
            movecopy: movecopy::MoveCopyApi {
                open_move_copy: Rc::clone(&mc_api.open_move_copy),
                close_move_copy: Rc::clone(&mc_api.close_move_copy),
            },
            accounts: accounts::AccountsDialogsApi {
                refresh_backstage_info_header: Rc::clone(&acct_api.refresh_backstage_info_header),
                refresh_backstage_message_pages: Rc::clone(&acct_api.refresh_backstage_message_pages),
                refresh_office_account_page: Rc::clone(&acct_api.refresh_office_account_page),
                open_account_settings: Rc::clone(&acct_api.open_account_settings),
                close_account_settings: Rc::clone(&acct_api.close_account_settings),
                close_data_file_settings: Rc::clone(&acct_api.close_data_file_settings),
            },
            options: options::OptionsDialogsApi {
                open_options: Rc::clone(&opt_api.open_options),
                close_options: Rc::clone(&opt_api.close_options),
                open_reading_pane: Rc::clone(&opt_api.open_reading_pane),
                close_reading_pane: Rc::clone(&opt_api.close_reading_pane),
                close_editor_options: Rc::clone(&opt_api.close_editor_options),
                close_signatures: Rc::clone(&opt_api.close_signatures),
            },
        });
    });

    let bridge = Object::new();

    // resetModalPosition(backdropEl)
    let f_reset = Closure::<dyn FnMut(JsValue)>::new(|val: JsValue| {
        if let Ok(el) = val.dyn_into::<Element>() {
            reset_modal_position_el(&el);
        }
    });
    let _ = Reflect::set(&bridge, &JsValue::from_str("resetModalPosition"), f_reset.as_ref());
    f_reset.forget();

    // initDraggableModals()
    let f_drag = Closure::<dyn FnMut()>::new(init_draggable_modals);
    let _ = Reflect::set(&bridge, &JsValue::from_str("initDraggableModals"), f_drag.as_ref());
    f_drag.forget();

    // Junk APIs
    {
        let open_jo = junk_api.open_junk_options.clone();
        let f = Closure::<dyn FnMut(JsValue)>::new(move |tab_val: JsValue| {
            let tab = tab_val.as_string().unwrap_or_else(|| "options".to_string());
            open_jo(tab);
        });
        let _ = Reflect::set(&bridge, &JsValue::from_str("openJunkOptionsModal"), f.as_ref());
        f.forget();
    }
    {
        let close_jo = junk_api.close_junk_options.clone();
        let f = Closure::<dyn FnMut()>::new(move || close_jo());
        let _ = Reflect::set(&bridge, &JsValue::from_str("closeJunkOptionsModal"), f.as_ref());
        f.forget();
    }
    {
        let open_cj = junk_api.open_clean_junk.clone();
        let f = Closure::<dyn FnMut(JsValue)>::new(move |sid_val: JsValue| {
            let sid = sid_val.as_string().filter(|s| !s.is_empty());
            open_cj(sid);
        });
        let _ = Reflect::set(&bridge, &JsValue::from_str("openCleanJunkModal"), f.as_ref());
        f.forget();
    }
    {
        let close_cj = junk_api.close_clean_junk.clone();
        let f = Closure::<dyn FnMut()>::new(move || close_cj());
        let _ = Reflect::set(&bridge, &JsValue::from_str("closeCleanJunkModal"), f.as_ref());
        f.forget();
    }
    {
        let ref_sec = junk_api.refresh_junk_security.clone();
        let f = Closure::<dyn FnMut()>::new(move || ref_sec());
        let _ = Reflect::set(&bridge, &JsValue::from_str("refreshJunkSecurityView"), f.as_ref());
        f.forget();
    }

    // Backstage & Account Settings APIs
    {
        let cb = acct_api.refresh_backstage_info_header.clone();
        let f = Closure::<dyn FnMut()>::new(move || cb());
        let _ = Reflect::set(
            &bridge,
            &JsValue::from_str("refreshBackstageInfoHeader"),
            f.as_ref(),
        );
        f.forget();
    }
    {
        let cb = acct_api.refresh_backstage_message_pages.clone();
        let f = Closure::<dyn FnMut()>::new(move || cb());
        let _ = Reflect::set(
            &bridge,
            &JsValue::from_str("refreshBackstageMessagePages"),
            f.as_ref(),
        );
        f.forget();
    }
    {
        let cb = acct_api.refresh_office_account_page.clone();
        let f = Closure::<dyn FnMut()>::new(move || cb());
        let _ = Reflect::set(
            &bridge,
            &JsValue::from_str("refreshOfficeAccountPage"),
            f.as_ref(),
        );
        f.forget();
    }
    {
        let cb = acct_api.open_account_settings.clone();
        let f = Closure::<dyn FnMut(JsValue)>::new(move |tab_val: JsValue| {
            let tab = tab_val.as_string().unwrap_or_else(|| "email".to_string());
            cb(tab);
        });
        let _ = Reflect::set(
            &bridge,
            &JsValue::from_str("openAccountSettingsModal"),
            f.as_ref(),
        );
        f.forget();
    }
    {
        let cb = acct_api.close_account_settings.clone();
        let f = Closure::<dyn FnMut()>::new(move || cb());
        let _ = Reflect::set(
            &bridge,
            &JsValue::from_str("closeAccountSettingsModal"),
            f.as_ref(),
        );
        f.forget();
    }
    {
        let cb = acct_api.close_data_file_settings.clone();
        let f = Closure::<dyn FnMut()>::new(move || cb());
        let _ = Reflect::set(
            &bridge,
            &JsValue::from_str("closeDataFileSettingsModal"),
            f.as_ref(),
        );
        f.forget();
    }

    // File -> Options & sub-dialog APIs
    {
        let cb = opt_api.open_options.clone();
        let f = Closure::<dyn FnMut(JsValue)>::new(move |cat_val: JsValue| {
            let cat = cat_val.as_string().unwrap_or_else(|| "general".to_string());
            cb(cat);
        });
        let _ = Reflect::set(
            &bridge,
            &JsValue::from_str("openOutlookOptionsModal"),
            f.as_ref(),
        );
        f.forget();
    }
    {
        let cb = opt_api.close_options.clone();
        let f = Closure::<dyn FnMut()>::new(move || cb());
        let _ = Reflect::set(
            &bridge,
            &JsValue::from_str("closeOutlookOptionsModal"),
            f.as_ref(),
        );
        f.forget();
    }
    {
        let cb = opt_api.open_reading_pane.clone();
        let f = Closure::<dyn FnMut(JsValue)>::new(move |standalone_val: JsValue| {
            cb(standalone_val.as_bool().unwrap_or(false));
        });
        let _ = Reflect::set(
            &bridge,
            &JsValue::from_str("openReadingPaneOptionsModal"),
            f.as_ref(),
        );
        f.forget();
    }
    {
        let cb = opt_api.close_reading_pane.clone();
        let f = Closure::<dyn FnMut()>::new(move || cb());
        let _ = Reflect::set(
            &bridge,
            &JsValue::from_str("closeReadingPaneOptionsModal"),
            f.as_ref(),
        );
        f.forget();
    }
    {
        let cb = opt_api.close_editor_options.clone();
        let f = Closure::<dyn FnMut()>::new(move || cb());
        let _ = Reflect::set(
            &bridge,
            &JsValue::from_str("closeEditorOptionsModal"),
            f.as_ref(),
        );
        f.forget();
    }
    {
        let cb = opt_api.close_signatures.clone();
        let f = Closure::<dyn FnMut()>::new(move || cb());
        let _ = Reflect::set(&bridge, &JsValue::from_str("closeSignaturesModal"), f.as_ref());
        f.forget();
    }

    // Move / Copy Items modal APIs
    {
        let cb = mc_api.open_move_copy.clone();
        let f = Closure::<dyn FnMut(JsValue)>::new(move |opts_val: JsValue| {
            if let Ok(opts) = serde_wasm_bindgen::from_value::<movecopy::OpenMoveCopyArgs>(opts_val) {
                cb(opts);
            }
        });
        let _ = Reflect::set(&bridge, &JsValue::from_str("openMoveCopyModal"), f.as_ref());
        f.forget();
    }
    {
        let cb = mc_api.close_move_copy.clone();
        let f = Closure::<dyn FnMut()>::new(move || cb());
        let _ = Reflect::set(&bridge, &JsValue::from_str("closeMoveCopyModal"), f.as_ref());
        f.forget();
    }

    tauri::register_window_object("OOMainDialogs", &bridge);
}
