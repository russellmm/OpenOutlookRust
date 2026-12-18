//! Shared, typed Rust-WASM bindings to Tauri v2's global `window.__TAURI__` API,
//! browser DOM helpers, email iframe link interception, and `window.OO` shell hooks.

use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;

use js_sys::{Function, Object, Promise, Reflect};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{spawn_local, JsFuture};
use web_sys::{Element, Event, HtmlIFrameElement, MouseEvent, Node};

/// Owns dynamically attached `wasm_bindgen::Closure` handles for a DOM container and frees
/// them on the next microtask when the container is re-rendered or cleared.
///
/// Deferring the drop via `spawn_local` guarantees safety even when a closure triggers a
/// synchronous re-render of its own container during execution, while eliminating the
/// unbounded WASM heap / externref leaks caused by `Closure::forget()` in render loops.
#[derive(Default)]
pub struct ClosureBag(Vec<Box<dyn Any>>);

impl ClosureBag {
    pub fn push<T: 'static>(&mut self, closure: T) {
        self.0.push(Box::new(closure));
    }

    pub fn clear_deferred(&mut self) {
        if self.0.is_empty() {
            return;
        }
        let old = std::mem::take(&mut self.0);
        spawn_local(async move {
            drop(old);
        });
    }
}

fn tauri_root() -> Result<JsValue, String> {
    let win = web_sys::window().ok_or_else(|| "Missing browser window".to_string())?;
    let tauri = Reflect::get(&win, &JsValue::from_str("__TAURI__"))
        .map_err(|e| format!("Failed reading __TAURI__: {e:?}"))?;
    if tauri.is_undefined() || tauri.is_null() {
        return Err("window.__TAURI__ is not available".to_string());
    }
    Ok(tauri)
}

fn format_js_err(e: JsValue) -> String {
    if let Some(s) = e.as_string() {
        return s;
    }
    if let Ok(msg) = Reflect::get(&e, &JsValue::from_str("message")) {
        if let Some(s) = msg.as_string() {
            return s;
        }
    }
    format!("{e:?}")
}

/// Invoke a Tauri command with no arguments.
pub async fn invoke_no_args<R: DeserializeOwned>(cmd: &str) -> Result<R, String> {
    let core = Reflect::get(&tauri_root()?, &JsValue::from_str("core"))
        .map_err(|e| format!("Missing __TAURI__.core: {}", format_js_err(e)))?;
    let invoke_fn = Reflect::get(&core, &JsValue::from_str("invoke"))
        .map_err(|e| format!("Missing __TAURI__.core.invoke: {}", format_js_err(e)))?
        .dyn_into::<Function>()
        .map_err(|_| "__TAURI__.core.invoke is not a function".to_string())?;

    let promise = invoke_fn
        .call1(&core, &JsValue::from_str(cmd))
        .map_err(format_js_err)?
        .dyn_into::<Promise>()
        .map_err(|_| format!("invoke({cmd}) did not return a Promise"))?;

    let val = JsFuture::from(promise).await.map_err(format_js_err)?;
    serde_wasm_bindgen::from_value(val).map_err(|e| format!("invoke({cmd}) decode error: {e}"))
}

/// Invoke a Tauri command with no arguments and discard its return value.
pub async fn invoke_unit_no_args(cmd: &str) -> Result<(), String> {
    let core = Reflect::get(&tauri_root()?, &JsValue::from_str("core"))
        .map_err(|e| format!("Missing __TAURI__.core: {}", format_js_err(e)))?;
    let invoke_fn = Reflect::get(&core, &JsValue::from_str("invoke"))
        .map_err(|e| format!("Missing __TAURI__.core.invoke: {}", format_js_err(e)))?
        .dyn_into::<Function>()
        .map_err(|_| "__TAURI__.core.invoke is not a function".to_string())?;

    let promise = invoke_fn
        .call1(&core, &JsValue::from_str(cmd))
        .map_err(format_js_err)?
        .dyn_into::<Promise>()
        .map_err(|_| format!("invoke({cmd}) did not return a Promise"))?;

    JsFuture::from(promise).await.map_err(format_js_err)?;
    Ok(())
}

/// Invoke a Tauri command with a serializable argument struct and deserialize its return value.
pub async fn invoke<A: Serialize, R: DeserializeOwned>(cmd: &str, args: &A) -> Result<R, String> {
    let core = Reflect::get(&tauri_root()?, &JsValue::from_str("core"))
        .map_err(|e| format!("Missing __TAURI__.core: {}", format_js_err(e)))?;
    let invoke_fn = Reflect::get(&core, &JsValue::from_str("invoke"))
        .map_err(|e| format!("Missing __TAURI__.core.invoke: {}", format_js_err(e)))?
        .dyn_into::<Function>()
        .map_err(|_| "__TAURI__.core.invoke is not a function".to_string())?;

    let js_args = args
        .serialize(&serde_wasm_bindgen::Serializer::json_compatible())
        .map_err(|e| format!("invoke({cmd}) encode error: {e}"))?;
    let promise = invoke_fn
        .call2(&core, &JsValue::from_str(cmd), &js_args)
        .map_err(format_js_err)?
        .dyn_into::<Promise>()
        .map_err(|_| format!("invoke({cmd}) did not return a Promise"))?;

    let val = JsFuture::from(promise).await.map_err(format_js_err)?;
    serde_wasm_bindgen::from_value(val).map_err(|e| format!("invoke({cmd}) decode error: {e}"))
}

/// Invoke a Tauri command whose return value is ignored.
pub async fn invoke_unit<A: Serialize>(cmd: &str, args: &A) -> Result<(), String> {
    let core = Reflect::get(&tauri_root()?, &JsValue::from_str("core"))
        .map_err(|e| format!("Missing __TAURI__.core: {}", format_js_err(e)))?;
    let invoke_fn = Reflect::get(&core, &JsValue::from_str("invoke"))
        .map_err(|e| format!("Missing __TAURI__.core.invoke: {}", format_js_err(e)))?
        .dyn_into::<Function>()
        .map_err(|_| "__TAURI__.core.invoke is not a function".to_string())?;

    let js_args = args
        .serialize(&serde_wasm_bindgen::Serializer::json_compatible())
        .map_err(|e| format!("invoke({cmd}) encode error: {e}"))?;
    let promise = invoke_fn
        .call2(&core, &JsValue::from_str(cmd), &js_args)
        .map_err(format_js_err)?
        .dyn_into::<Promise>()
        .map_err(|_| format!("invoke({cmd}) did not return a Promise"))?;

    JsFuture::from(promise).await.map_err(format_js_err)?;
    Ok(())
}

/// Open a native Save File dialog via `window.__TAURI__.dialog.save`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveDialogOptions<'a> {
    pub default_path: &'a str,
    pub title: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filters: Option<Vec<SaveDialogFilter<'a>>>,
}

#[derive(Debug, Serialize)]
pub struct SaveDialogFilter<'a> {
    pub name: &'a str,
    pub extensions: Vec<&'a str>,
}

pub async fn dialog_save(opts: &SaveDialogOptions<'_>) -> Result<Option<String>, String> {
    let dialog = Reflect::get(&tauri_root()?, &JsValue::from_str("dialog"))
        .map_err(|e| format!("Missing __TAURI__.dialog: {}", format_js_err(e)))?;
    let save_fn = Reflect::get(&dialog, &JsValue::from_str("save"))
        .map_err(|e| format!("Missing __TAURI__.dialog.save: {}", format_js_err(e)))?
        .dyn_into::<Function>()
        .map_err(|_| "__TAURI__.dialog.save is not a function".to_string())?;

    let js_opts = opts
        .serialize(&serde_wasm_bindgen::Serializer::json_compatible())
        .map_err(|e| format!("dialog.save encode: {e}"))?;
    let promise = save_fn
        .call1(&dialog, &js_opts)
        .map_err(format_js_err)?
        .dyn_into::<Promise>()
        .map_err(|_| "dialog.save did not return a Promise".to_string())?;

    let val = JsFuture::from(promise).await.map_err(format_js_err)?;
    if val.is_null() || val.is_undefined() {
        return Ok(None);
    }
    Ok(val.as_string())
}

/// Open a native single-file picker dialog via `window.__TAURI__.dialog.open`.
#[derive(Debug, Serialize)]
pub struct OpenDialogOptions<'a> {
    pub title: &'a str,
    pub multiple: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filters: Option<Vec<SaveDialogFilter<'a>>>,
}

pub async fn dialog_open_file(opts: &OpenDialogOptions<'_>) -> Result<Option<String>, String> {
    let dialog = Reflect::get(&tauri_root()?, &JsValue::from_str("dialog"))
        .map_err(|e| format!("Missing __TAURI__.dialog: {}", format_js_err(e)))?;
    let open_fn = Reflect::get(&dialog, &JsValue::from_str("open"))
        .map_err(|e| format!("Missing __TAURI__.dialog.open: {}", format_js_err(e)))?
        .dyn_into::<Function>()
        .map_err(|_| "__TAURI__.dialog.open is not a function".to_string())?;

    let js_opts = opts
        .serialize(&serde_wasm_bindgen::Serializer::json_compatible())
        .map_err(|e| format!("dialog.open encode: {e}"))?;
    let promise = open_fn
        .call1(&dialog, &js_opts)
        .map_err(format_js_err)?
        .dyn_into::<Promise>()
        .map_err(|_| "dialog.open did not return a Promise".to_string())?;

    let val = JsFuture::from(promise).await.map_err(format_js_err)?;
    if val.is_null() || val.is_undefined() {
        return Ok(None);
    }
    Ok(val.as_string())
}

/// Open a native multi-file picker dialog via `window.__TAURI__.dialog.open`.
pub async fn dialog_open_files(opts: &OpenDialogOptions<'_>) -> Result<Vec<String>, String> {
    let dialog = Reflect::get(&tauri_root()?, &JsValue::from_str("dialog"))
        .map_err(|e| format!("Missing __TAURI__.dialog: {}", format_js_err(e)))?;
    let open_fn = Reflect::get(&dialog, &JsValue::from_str("open"))
        .map_err(|e| format!("Missing __TAURI__.dialog.open: {}", format_js_err(e)))?
        .dyn_into::<Function>()
        .map_err(|_| "__TAURI__.dialog.open is not a function".to_string())?;

    let js_opts = opts
        .serialize(&serde_wasm_bindgen::Serializer::json_compatible())
        .map_err(|e| format!("dialog.open encode: {e}"))?;
    let promise = open_fn
        .call1(&dialog, &js_opts)
        .map_err(format_js_err)?
        .dyn_into::<Promise>()
        .map_err(|_| "dialog.open did not return a Promise".to_string())?;

    let val = JsFuture::from(promise).await.map_err(format_js_err)?;
    if val.is_null() || val.is_undefined() {
        return Ok(Vec::new());
    }
    if let Some(single) = val.as_string() {
        return Ok(vec![single]);
    }
    if js_sys::Array::is_array(&val) {
        let arr = js_sys::Array::from(&val);
        let mut out = Vec::new();
        for item in arr.iter() {
            if let Some(s) = item.as_string() {
                out.push(s);
            }
        }
        return Ok(out);
    }
    Ok(Vec::new())
}

pub fn prompt_dialog(message: &str, default_val: &str) -> Option<String> {
    web_sys::window()
        .and_then(|w| w.prompt_with_message_and_default(message, default_val).ok())
        .flatten()
}

/// Subscribe to a Tauri backend event for the lifetime of this window.
pub async fn listen_forever<F>(event_name: &str, mut handler: F) -> Result<(), String>
where
    F: FnMut(JsValue) + 'static,
{
    let event_ns = Reflect::get(&tauri_root()?, &JsValue::from_str("event"))
        .map_err(|e| format!("Missing __TAURI__.event: {}", format_js_err(e)))?;
    let listen_fn = Reflect::get(&event_ns, &JsValue::from_str("listen"))
        .map_err(|e| format!("Missing __TAURI__.event.listen: {}", format_js_err(e)))?
        .dyn_into::<Function>()
        .map_err(|_| "__TAURI__.event.listen is not a function".to_string())?;

    let cb = Closure::<dyn FnMut(JsValue)>::new(move |ev: JsValue| {
        handler(ev);
    });
    let promise = listen_fn
        .call2(
            &event_ns,
            &JsValue::from_str(event_name),
            cb.as_ref().unchecked_ref(),
        )
        .map_err(format_js_err)?
        .dyn_into::<Promise>()
        .map_err(|_| format!("listen({event_name}) did not return a Promise"))?;

    JsFuture::from(promise).await.map_err(format_js_err)?;
    cb.forget();
    Ok(())
}

/// Extract `.payload` from a Tauri event JS object and deserialize it.
pub fn decode_event_payload<T: DeserializeOwned>(event_obj: &JsValue) -> Option<T> {
    let payload = Reflect::get(event_obj, &JsValue::from_str("payload")).ok()?;
    serde_wasm_bindgen::from_value(payload).ok()
}

// ==================== SHARED WINDOW / THEME / DIALOG HELPERS ====================

#[derive(Debug, Clone, Deserialize)]
struct UiStateTheme {
    #[serde(default)]
    theme: String,
}

pub fn apply_window_theme(theme: &str) {
    if let Some(root) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.document_element())
    {
        if theme == "dark" {
            let _ = root.set_attribute("data-theme", "dark");
        } else {
            let _ = root.remove_attribute("data-theme");
        }
    }
}

pub fn init_theme_sync() {
    spawn_local(async move {
        if let Ok(st) = invoke_no_args::<UiStateTheme>("get_ui_state").await {
            apply_window_theme(&st.theme);
        }
        let _ = listen_forever("ui-state-updated", |ev| {
            if let Some(st) = decode_event_payload::<UiStateTheme>(&ev) {
                apply_window_theme(&st.theme);
            }
        })
        .await;
    });
}

pub fn set_document_title(title: &str) {
    if let Some(doc) = web_sys::window().and_then(|w| w.document()) {
        doc.set_title(title);
    }
}

/// Show a confirmation dialog via Tauri's native dialog plugin (`__TAURI__.dialog.confirm`),
/// falling back to `window.confirm` (supporting both synchronous mocks and async Promise overrides).
///
/// NOTE: `tauri-plugin-dialog` replaces `window.confirm` with an `async` function returning a
/// `Promise`, so calling `web_sys::Window::confirm_with_message` synchronously always coerces
/// the returned Promise to `false`. Always await this helper instead.
pub async fn confirm_dialog(message: &str) -> bool {
    if let Ok(root) = tauri_root() {
        if let Ok(dialog) = Reflect::get(&root, &JsValue::from_str("dialog")) {
            if let Ok(confirm_fn) = Reflect::get(&dialog, &JsValue::from_str("confirm"))
                .and_then(|v| v.dyn_into::<Function>())
            {
                let opts = Object::new();
                let _ = Reflect::set(
                    &opts,
                    &JsValue::from_str("title"),
                    &JsValue::from_str("OpenOutlook"),
                );
                if let Ok(ret) = confirm_fn.call2(&dialog, &JsValue::from_str(message), &opts) {
                    if let Ok(prom) = ret.dyn_into::<Promise>() {
                        if let Ok(val) = JsFuture::from(prom).await {
                            return val.as_bool().unwrap_or(false);
                        }
                        return false;
                    }
                }
            }
        }
    }
    let Some(win) = web_sys::window() else {
        return false;
    };
    if let Ok(confirm_fn) =
        Reflect::get(&win, &JsValue::from_str("confirm")).and_then(|v| v.dyn_into::<Function>())
    {
        if let Ok(ret) = confirm_fn.call1(&win, &JsValue::from_str(message)) {
            if let Some(b) = ret.as_bool() {
                return b;
            }
            if let Ok(prom) = ret.dyn_into::<Promise>() {
                return JsFuture::from(prom)
                    .await
                    .ok()
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
            }
        }
    }
    false
}

pub fn close_window_graceful() {
    spawn_local(async move {
        if invoke_unit_no_args("close_compose_window").await.is_err() {
            if let Some(w) = web_sys::window() {
                let _ = w.close();
            }
        }
    });
}

// ==================== SANDBOXED EMAIL IFRAME LINK BRIDGE ====================

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct OpenComposeLinkArgs {
    store_id: Option<String>,
    draft_nid: Option<u32>,
    mode: Option<String>,
    source_nid: Option<u32>,
    to_email: Option<String>,
}

#[derive(Debug, Serialize)]
struct OpenExternalUrlArgs {
    url: String,
}

fn follow_email_anchor(anchor: &Element, store_id: Option<String>) {
    let url = anchor.get_attribute("href").unwrap_or_default();
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("mailto:") {
        let raw_to = url[7..].split('?').next().unwrap_or("");
        let decoded = js_sys::decode_uri_component(raw_to)
            .ok()
            .and_then(|s| s.as_string())
            .unwrap_or_else(|| raw_to.to_string());
        let to_email = if decoded.is_empty() {
            None
        } else {
            Some(decoded)
        };
        spawn_local(async move {
            let _ = invoke_unit(
                "open_compose_window",
                &OpenComposeLinkArgs {
                    store_id,
                    draft_nid: None,
                    mode: None,
                    source_nid: None,
                    to_email,
                },
            )
            .await;
        });
    } else if lower.starts_with("http:") || lower.starts_with("https:") {
        spawn_local(async move {
            let _ = invoke_unit("open_external_url", &OpenExternalUrlArgs { url }).await;
        });
    }
}

/// Wire a sandboxed (`allow-same-origin`, no scripts) email `<iframe>` so link clicks
/// open `http(s):` URLs in the OS browser and `mailto:` links in a Compose window.
pub fn wire_email_frame_links(frame: &HtmlIFrameElement, store_id: Option<String>) {
    wire_email_frame_links_dyn(frame, move || store_id.clone());
}

/// Dynamic variant of `wire_email_frame_links` where `get_store_id` is evaluated on click.
pub fn wire_email_frame_links_dyn(
    frame: &HtmlIFrameElement,
    get_store_id: impl Fn() -> Option<String> + 'static,
) {
    let get_store_id = Rc::new(get_store_id);
    let frame_clone = frame.clone();
    let click_bag: Rc<RefCell<ClosureBag>> = Rc::new(RefCell::new(ClosureBag::default()));
    let on_load = Closure::<dyn FnMut(Event)>::new(move |_ev: Event| {
        click_bag.borrow_mut().clear_deferred();
        let Some(doc) = frame_clone.content_document() else {
            return;
        };
        if let Ok(nodes) = doc.query_selector_all("a[href]") {
            for i in 0..nodes.length() {
                // `dyn_into` is an `instanceof` test against this window's `Element`, which is
                // always false for nodes of the iframe's document, so cast unchecked.
                if let Some(el) = nodes.item(i).map(|n| n.unchecked_into::<Element>()) {
                    if el.get_attribute("title").unwrap_or_default().is_empty() {
                        let url = el.get_attribute("href").unwrap_or_default();
                        let tip = if url.to_ascii_lowercase().starts_with("mailto:") {
                            url[7..].to_string()
                        } else {
                            format!("{url}\nClick to follow link")
                        };
                        let _ = el.set_attribute("title", &tip);
                    }
                }
            }
        }
        let get_sid = std::rc::Rc::clone(&get_store_id);
        let on_click = Closure::<dyn FnMut(MouseEvent)>::new(move |ev: MouseEvent| {
            let Some(target) = ev.target() else {
                return;
            };
            // Nodes inside the iframe belong to its own window, so `dyn_ref` (an `instanceof`
            // test against this window's `Node` / `Element`) is always false for them. Every
            // target of a click on the frame's document is a Node: cast unchecked and use
            // `node_type` instead.
            let n = target.unchecked_ref::<Node>();
            let anchor = if n.node_type() == Node::ELEMENT_NODE {
                n.unchecked_ref::<Element>().closest("a[href]").ok().flatten()
            } else {
                n.parent_element()
                    .and_then(|p| p.closest("a[href]").ok().flatten())
            };
            let Some(a) = anchor else {
                return;
            };
            ev.prevent_default();
            if ev.type_() == "click" || ev.button() == 1 {
                follow_email_anchor(&a, get_sid());
            }
        });
        let _ = doc.add_event_listener_with_callback_and_bool(
            "click",
            on_click.as_ref().unchecked_ref(),
            true,
        );
        let _ = doc.add_event_listener_with_callback_and_bool(
            "auxclick",
            on_click.as_ref().unchecked_ref(),
            true,
        );
        click_bag.borrow_mut().push(on_click);
    });
    let _ = frame.add_event_listener_with_callback("load", on_load.as_ref().unchecked_ref());
    on_load.forget();
}

/// Copies `text` to the system clipboard via `navigator.clipboard.writeText`.
pub async fn copy_text_to_clipboard(text: &str) -> Result<(), String> {
    let win = web_sys::window().ok_or_else(|| "Missing window".to_string())?;
    let nav = Reflect::get(&win, &JsValue::from_str("navigator")).map_err(format_js_err)?;
    let clip = Reflect::get(&nav, &JsValue::from_str("clipboard")).map_err(format_js_err)?;
    let write_fn = Reflect::get(&clip, &JsValue::from_str("writeText"))
        .map_err(format_js_err)?
        .dyn_into::<Function>()
        .map_err(|_| "clipboard.writeText unavailable".to_string())?;
    let prom = write_fn
        .call1(&clip, &JsValue::from_str(text))
        .map_err(format_js_err)?
        .dyn_into::<Promise>()
        .map_err(|_| "writeText did not return Promise".to_string())?;
    JsFuture::from(prom).await.map_err(format_js_err)?;
    Ok(())
}

// ==================== MAIN SHELL (`window.OO`) INTEROP ====================

fn oo_obj() -> Option<JsValue> {
    let win = web_sys::window()?;
    let oo = Reflect::get(&win, &JsValue::from_str("OO")).ok()?;
    if oo.is_undefined() || oo.is_null() {
        None
    } else {
        Some(oo)
    }
}

pub fn oo_set_status(msg: &str) {
    if let Some(oo) = oo_obj() {
        if let Ok(f) = Reflect::get(&oo, &JsValue::from_str("setStatus")) {
            if let Ok(func) = f.dyn_into::<Function>() {
                let _ = func.call1(&oo, &JsValue::from_str(msg));
            }
        }
    }
}

pub fn oo_set_items_status(msg: &str) {
    if let Some(oo) = oo_obj() {
        if let Ok(f) = Reflect::get(&oo, &JsValue::from_str("setItemsStatus")) {
            if let Ok(func) = f.dyn_into::<Function>() {
                let _ = func.call1(&oo, &JsValue::from_str(msg));
            }
        }
    }
}

pub fn oo_log(msg: &str, level: &str) {
    if let Some(oo) = oo_obj() {
        if let Ok(f) = Reflect::get(&oo, &JsValue::from_str("log")) {
            if let Ok(func) = f.dyn_into::<Function>() {
                let _ = func.call2(&oo, &JsValue::from_str(msg), &JsValue::from_str(level));
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ConnectedAccountSummary {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub display_name: String,
}

pub fn oo_get_connected_accounts() -> Vec<ConnectedAccountSummary> {
    let Some(oo) = oo_obj() else {
        return Vec::new();
    };
    let Ok(f) = Reflect::get(&oo, &JsValue::from_str("getConnectedAccounts")) else {
        return Vec::new();
    };
    let Ok(func) = f.dyn_into::<Function>() else {
        return Vec::new();
    };
    let Ok(val) = func.call0(&oo) else {
        return Vec::new();
    };
    serde_wasm_bindgen::from_value(val).unwrap_or_default()
}

pub fn oo_open_compose_to(email: &str, account_id: Option<&str>) {
    if let Some(oo) = oo_obj() {
        if let Ok(f) = Reflect::get(&oo, &JsValue::from_str("openComposeTo")) {
            if let Ok(func) = f.dyn_into::<Function>() {
                let acct_js = account_id
                    .map(JsValue::from_str)
                    .unwrap_or(JsValue::NULL);
                let _ = func.call2(&oo, &JsValue::from_str(email), &acct_js);
            }
        }
    }
}

pub fn oo_open_new_meeting_with(email: &str, contact_name: &str) {
    crate::calendar::open_new_meeting_with(email.to_string(), contact_name.to_string());
}

pub fn oo_switch_main_view(view: &str) {
    if let Some(oo) = oo_obj() {
        if let Ok(f) = Reflect::get(&oo, &JsValue::from_str("switchMainView")) {
            if let Ok(func) = f.dyn_into::<Function>() {
                let _ = func.call1(&oo, &JsValue::from_str(view));
            }
        }
    }
}

pub fn oo_default_calendar_reminder_mins() -> u32 {
    let Some(oo) = oo_obj() else {
        return 15;
    };
    let Ok(f) = Reflect::get(&oo, &JsValue::from_str("getAppSettings")) else {
        return 15;
    };
    let Ok(func) = f.dyn_into::<Function>() else {
        return 15;
    };
    let Ok(settings) = func.call0(&oo) else {
        return 15;
    };
    let Ok(opts) = Reflect::get(&settings, &JsValue::from_str("options")) else {
        return 15;
    };
    let Ok(val) = Reflect::get(&opts, &JsValue::from_str("calendar_default_reminder_mins")) else {
        return 15;
    };
    val.as_f64().map(|n| n.max(0.0) as u32).unwrap_or(15)
}

pub fn register_window_object(name: &str, obj: &Object) {
    if let Some(win) = web_sys::window() {
        let _ = Reflect::set(&win, &JsValue::from_str(name), obj);
    }
}

/// Calls an arbitrary synchronous method on `window.OO` with `args`.
pub fn oo_call(method: &str, args: &[JsValue]) -> Option<JsValue> {
    let oo = oo_obj()?;
    let f = Reflect::get(&oo, &JsValue::from_str(method)).ok()?;
    let func = f.dyn_into::<Function>().ok()?;
    let arr = js_sys::Array::new();
    for a in args {
        arr.push(a);
    }
    func.apply(&oo, &arr).ok()
}

/// Calls an async method on `window.OO` and awaits its Promise if it returns one.
pub async fn oo_call_async(method: &str, args: &[JsValue]) -> Result<JsValue, String> {
    let Some(res) = oo_call(method, args) else {
        return Ok(JsValue::UNDEFINED);
    };
    if let Ok(p) = res.clone().dyn_into::<Promise>() {
        JsFuture::from(p).await.map_err(format_js_err)
    } else {
        Ok(res)
    }
}

/// Converts any Serialize value into a JSON-compatible JS value (plain objects, never ES6 Maps).
pub fn to_json_js<T: Serialize>(v: &T) -> JsValue {
    v.serialize(&serde_wasm_bindgen::Serializer::json_compatible())
        .unwrap_or(JsValue::NULL)
}

/// Serde helper: treat a JSON `null` as the type's default. The backend sends
/// `Option<String>` fields (for example `xdg_session_type` on Windows) as
/// `null`, which a plain `#[serde(default)] String` field rejects, failing the
/// whole struct.
pub fn null_as_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + serde::Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}
