//! Rust-WASM controller & reactive Leptos views for the Classic Outlook 4-tab Compose window.
//!
//! Replaces `apps/desktop/frontend/compose.js` (1,710 lines) with 100% compiled Rust/WASM.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use js_sys::Date;
use leptos::ev;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::{Deserialize, Serialize};
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use web_sys::{
    ClipboardEvent, DragEvent, Element, Event, HtmlButtonElement, HtmlElement, HtmlImageElement,
    HtmlInputElement, HtmlSelectElement, HtmlTextAreaElement, KeyboardEvent, MouseEvent, Range,
};

use crate::compose_dom;
use crate::tauri;

const FONT_SIZES: [u32; 12] = [8, 9, 10, 11, 12, 14, 16, 18, 20, 24, 28, 36];
const TOOLBAR_CMDS: [&str; 12] = [
    "bold",
    "italic",
    "underline",
    "strikeThrough",
    "subscript",
    "superscript",
    "insertUnorderedList",
    "insertOrderedList",
    "justifyLeft",
    "justifyCenter",
    "justifyRight",
    "justifyFull",
];

// ==================== DTOs ====================

#[derive(Debug, Clone, Default, Deserialize)]
struct ComposeAppOptions {
    #[serde(default)]
    always_use_default_account: bool,
    #[serde(default)]
    default_importance: String,
    #[serde(default)]
    default_signature: String,
    #[serde(default)]
    when_forwarding: String,
    #[serde(default)]
    when_replying: String,
    #[serde(default)]
    compose_format: String,
    #[serde(default = "default_true")]
    use_auto_complete_list: bool,
    #[serde(default = "default_true")]
    ctrl_enter_sends: bool,
    #[serde(default = "default_true")]
    check_spelling_before_sending: bool,
    #[serde(default = "default_true")]
    ignore_original_in_reply: bool,
    #[serde(default = "default_true")]
    spell_check_as_you_type: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Default, Deserialize)]
struct ComposeAppSettings {
    #[serde(default)]
    default_account_id: Option<String>,
    #[serde(default)]
    options: ComposeAppOptions,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct AccountSummary {
    #[serde(default)]
    id: String,
    #[serde(default)]
    provider: String,
    #[serde(default)]
    email: String,
    #[serde(default)]
    display_name: String,
}

use oo_ipc::{
    ActionResult, ComposeAttachmentDto, DraftComposeData, SaveDraftResult, SpellCheckResult,
    SpellIssue, SpellIssueKind, SpellTextSegment,
};

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct RecipientDisplayEntry {
    #[serde(default)]
    name: String,
    #[serde(default)]
    address: String,
    #[serde(default)]
    source: String,
    #[serde(default)]
    shown: String,
    #[serde(default)]
    initials: String,
    #[serde(default)]
    avatar_color: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct RecipientDirectoryDto {
    #[serde(default)]
    account_label: String,
    #[serde(default)]
    contacts: Vec<serde_json::Value>,
    #[serde(default)]
    recent: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct SuggestResponse {
    #[serde(default)]
    token: String,
    #[serde(default)]
    items: Vec<RecipientDisplayEntry>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct CandidateEntry {
    #[serde(default)]
    name: String,
    #[serde(default)]
    address: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct UnresolvedRecipient {
    #[serde(default)]
    token: String,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    candidates: Vec<CandidateEntry>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct FieldCheckResult {
    #[serde(default)]
    resolved_text: String,
    #[serde(default)]
    unresolved: Vec<UnresolvedRecipient>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct CheckNamesAllResult {
    #[serde(default)]
    to: FieldCheckResult,
    #[serde(default)]
    cc: FieldCheckResult,
    #[serde(default)]
    bcc: FieldCheckResult,
    #[serde(default)]
    total_resolved: usize,
    #[serde(default)]
    total_unresolved: usize,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct PreflightResult {
    #[serde(default)]
    missing_attachment_warning: bool,
    #[serde(default)]
    size_warning: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct DragDropPayload {
    #[serde(default)]
    paths: Vec<String>,
}

// Command argument structs
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AccountIdOptArgs {
    account_id: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ConvertBodyArgs {
    to_html: bool,
    content: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct BuildSigArgs {
    sig_text: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct BuildTableArgs {
    rows: u32,
    cols: u32,
    with_header: bool,
}

#[derive(Debug, Serialize)]
struct PathArg {
    path: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SuggestArgs {
    account_id: Option<String>,
    raw_input: String,
    max: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RemoveRecentArgs {
    account_id: Option<String>,
    address: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct EditFieldArgs {
    raw: String,
    action: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    value: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    values: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    old_token: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct FilterBookArgs {
    account_id: Option<String>,
    book: String,
    query: String,
    name_only: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct CheckNamesArgs {
    account_id: Option<String>,
    to: String,
    cc: String,
    bcc: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LoadDraftArgs {
    store_id: Option<String>,
    msg_nid: u32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LoadReplyForwardArgs {
    store_id: Option<String>,
    msg_nid: u32,
    mode: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct CheckSpellingArgs {
    segments: Vec<SpellTextSegment>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AddCustomWordArgs {
    word: String,
}

#[derive(Default)]
struct SpellSession {
    issues: Vec<SpellIssue>,
    nodes: Vec<Option<web_sys::Node>>,
    idx: usize,
    language: String,
    resume_send: bool,
    is_html: bool,
    session_ignored: std::collections::HashSet<String>,
}

fn apply_spellcheck_attr(enabled: bool) {
    let val = if enabled { "true" } else { "false" };
    for id in ["f-subject", "editor", "plain-editor"] {
        if let Some(el) = get_el::<Element>(id) {
            let _ = el.set_attribute("spellcheck", val);
        }
    }
}

fn render_spell_context(container: &Element, context: &str, flagged_word: &str) {
    container.set_text_content(Some(""));
    let d = doc();
    if flagged_word.is_empty() {
        container.set_text_content(Some(context));
        return;
    }
    if let Some(pos) = context.find(flagged_word) {
        let before = &context[..pos];
        let after = &context[pos + flagged_word.len()..];
        if !before.is_empty() {
            let _ = container.append_child(&d.create_text_node(before));
        }
        if let Ok(span) = d.create_element("span") {
            span.set_class_name("sp-flag-word");
            span.set_text_content(Some(flagged_word));
            let _ = container.append_child(&span);
        }
        if !after.is_empty() {
            let _ = container.append_child(&d.create_text_node(after));
        }
    } else {
        container.set_text_content(Some(context));
    }
}

fn apply_spell_replacement(
    sess: &mut SpellSession,
    issue_idx: usize,
    replacement: &str,
    delete_leading_space: bool,
) {
    let Some(issue) = sess.issues.get(issue_idx).cloned() else {
        return;
    };
    let delta: i32 = if issue.field == "subject" {
        if let Some(inp) = get_el::<HtmlInputElement>("f-subject") {
            let cur = inp.value();
            let (next, d) = compose_dom::replace_utf16_range(
                &cur,
                issue.start_utf16,
                issue.end_utf16,
                replacement,
                delete_leading_space,
            );
            inp.set_value(&next);
            d
        } else {
            0
        }
    } else if !sess.is_html {
        if let Some(ta) = get_el::<HtmlTextAreaElement>("plain-editor") {
            let cur = ta.value();
            let (next, d) = compose_dom::replace_utf16_range(
                &cur,
                issue.start_utf16,
                issue.end_utf16,
                replacement,
                delete_leading_space,
            );
            ta.set_value(&next);
            d
        } else {
            0
        }
    } else if let Some(Some(node)) = sess.nodes.get(issue.segment_id as usize) {
        let cur = node.text_content().unwrap_or_default();
        let (next, d) = compose_dom::replace_utf16_range(
            &cur,
            issue.start_utf16,
            issue.end_utf16,
            replacement,
            delete_leading_space,
        );
        node.set_text_content(Some(&next));
        d
    } else {
        0
    };

    if delta != 0 {
        for later in sess.issues.iter_mut().skip(issue_idx + 1) {
            if later.segment_id == issue.segment_id {
                later.start_utf16 = (later.start_utf16 as i32 + delta).max(0) as u32;
                later.end_utf16 = (later.end_utf16 as i32 + delta).max(0) as u32;
            }
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PreflightArgs {
    account_id: Option<String>,
    subject: String,
    body: String,
    is_html: bool,
    attachment_sizes: Vec<u64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SaveComposeDraftArgs {
    account_id: Option<String>,
    store_id: Option<String>,
    to: String,
    cc: String,
    bcc: String,
    subject: String,
    html: String,
    plain_text: Option<String>,
    is_html: bool,
    importance: String,
    inline_images: Vec<serde_json::Value>,
    attachments: Vec<ComposeAttachmentDto>,
    replace_draft_nid: Option<u32>,
    server_draft_id: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SendComposeArgs {
    account_id: Option<String>,
    to: String,
    cc: String,
    bcc: String,
    subject: String,
    html: String,
    plain_text: Option<String>,
    is_html: bool,
    importance: String,
    in_reply_to: Option<String>,
    references: Option<String>,
    inline_images: Vec<serde_json::Value>,
    attachments: Vec<ComposeAttachmentDto>,
    replace_draft_nid: Option<u32>,
    server_draft_id: Option<String>,
}

// ==================== SMALL HELPERS ====================

fn format_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

fn doc() -> web_sys::Document {
    web_sys::window().unwrap().document().unwrap()
}

fn get_el<T: JsCast>(id: &str) -> Option<T> {
    doc().get_element_by_id(id)?.dyn_into::<T>().ok()
}

fn input_val(id: &str) -> String {
    get_el::<HtmlInputElement>(id)
        .map(|i| i.value())
        .unwrap_or_default()
}

fn set_input_val(id: &str, v: &str) {
    if let Some(i) = get_el::<HtmlInputElement>(id) {
        i.set_value(v);
    }
}

fn select_val(id: &str) -> String {
    get_el::<HtmlSelectElement>(id)
        .map(|s| s.value())
        .unwrap_or_default()
}

fn set_select_val(id: &str, v: &str) {
    if let Some(s) = get_el::<HtmlSelectElement>(id) {
        s.set_value(v);
    }
}

fn selected_account_id() -> Option<String> {
    let v = select_val("f-account");
    if v.trim().is_empty() { None } else { Some(v) }
}

fn set_status(msg: &str) {
    if let Some(el) = get_el::<Element>("status-left") {
        el.set_text_content(Some(msg));
    }
}

fn set_hidden(id: &str, hidden: bool) {
    if let Some(el) = get_el::<Element>(id) {
        let _ = el.class_list().toggle_with_force("hidden", hidden);
    }
}

fn is_hidden(id: &str) -> bool {
    get_el::<Element>(id)
        .map(|el| el.class_list().contains("hidden"))
        .unwrap_or(true)
}

fn set_pressed(id: &str, pressed: bool) {
    if let Some(el) = get_el::<Element>(id) {
        let _ = el.class_list().toggle_with_force("pressed", pressed);
    }
}

fn update_html_preview() {
    if !is_hidden("html-preview") {
        if let (Some(ed), Some(pre)) = (get_el::<HtmlElement>("editor"), get_el::<Element>("html-preview")) {
            pre.set_text_content(Some(&ed.inner_html()));
        }
    }
}

fn sync_toolbar_state(is_html: bool) {
    if !is_html {
        return;
    }
    let d = doc();
    for cmd in TOOLBAR_CMDS {
        let active = compose_dom::query_cmd_state(cmd);
        let sel = format!(".compose-toolbar [data-cmd=\"{cmd}\"]");
        if let Ok(nodes) = d.query_selector_all(&sel) {
            for i in 0..nodes.length() {
                if let Some(el) = nodes.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                    let _ = el.class_list().toggle_with_force("pressed", active);
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RecipField {
    To,
    Cc,
    Bcc,
}

impl RecipField {
    fn input_id(self) -> &'static str {
        match self {
            Self::To => "f-to",
            Self::Cc => "f-cc",
            Self::Bcc => "f-bcc",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::To => "To",
            Self::Cc => "Cc",
            Self::Bcc => "Bcc",
        }
    }
}

#[derive(Debug, Clone)]
struct SuggestPopupState {
    field: RecipField,
    items: Vec<RecipientDisplayEntry>,
    active_index: i32,
    left: f64,
    top: f64,
    width: f64,
}

#[derive(Debug, Clone, PartialEq)]
struct CheckNamesSectionItem {
    field: RecipField,
    unresolved: UnresolvedRecipient,
}

#[derive(Debug, Clone)]
struct ResizerBox {
    left: f64,
    top: f64,
    width: f64,
    height: f64,
}

// ==================== COMPOSE CONTROLLER & REACTIVE ISLANDS ====================

pub fn mount_compose() {
    tauri::init_theme_sync();
    compose_dom::init_draggable_modals();
    let _ = compose_dom::exec_cmd("defaultParagraphSeparator", Some("div"));

    // Shared reactive state (owned inside a persistent Leptos root mounted onto a tiny overlay host).
    let d = doc();
    let overlay_host = d
        .create_element("div")
        .unwrap()
        .dyn_into::<HtmlElement>()
        .unwrap();
    let _ = d.body().unwrap().append_child(&overlay_host);

    leptos::mount::mount_to(overlay_host, ComposeController).forget();
}

#[component]
fn ComposeController() -> impl IntoView {
    let (is_html, set_is_html) = signal(true);
    let (importance, set_importance) = signal("normal".to_string());
    let (attachments, set_attachments) = signal(Vec::<ComposeAttachmentDto>::new());
    let (app_settings, set_app_settings) = signal(ComposeAppSettings::default());
    let (recipient_dir, set_recipient_dir) = signal(RecipientDirectoryDto::default());
    let (editing_draft_nid, set_editing_draft_nid) = signal(Option::<u32>::None);
    let (server_draft_id, set_server_draft_id) = signal(Option::<String>::None);
    let (compose_store_id, set_compose_store_id) = signal(Option::<String>::None);
    let (in_reply_to, set_in_reply_to) = signal(Option::<String>::None);
    let (references, set_references) = signal(Option::<String>::None);
    let (is_saving_draft, set_is_saving_draft) = signal(false);
    let (is_sending, set_is_sending) = signal(false);

    // Autocomplete popup state
    let (suggest, set_suggest) = signal(Option::<SuggestPopupState>::None);
    let (suggest_seq, set_suggest_seq) = signal(0u64);

    // Select Names modal state
    let (sn_opened_for, set_sn_opened_for) = signal(RecipField::To);
    let (sn_filtered, set_sn_filtered) = signal(Vec::<RecipientDisplayEntry>::new());
    let (sn_selected, set_sn_selected) = signal(BTreeSet::<String>::new());
    let (sn_last_clicked, set_sn_last_clicked) = signal(-1i32);
    let (sn_filter_seq, set_sn_filter_seq) = signal(0u64);

    // Check Names modal state
    let (cn_items, set_cn_items) = signal(Vec::<CheckNamesSectionItem>::new());

    // Inline image resizer state
    let selected_img: Rc<RefCell<Option<HtmlImageElement>>> = Rc::new(RefCell::new(None));
    let (resizer_box, set_resizer_box) = signal(Option::<ResizerBox>::None);

    // Saved contenteditable selection range
    let saved_range: Rc<RefCell<Option<Range>>> = Rc::new(RefCell::new(None));

    // Keep right status bar synchronized
    Effect::new(move |_| {
        let fmt = if is_html.get() { "HTML Format" } else { "Plain Text" };
        let atts = attachments.get();
        let att_info = if atts.is_empty() {
            String::new()
        } else {
            let total: u64 = atts.iter().map(|a| a.size_bytes).sum();
            format!(
                " · {} attachment{} ({})",
                atts.len(),
                if atts.len() == 1 { "" } else { "s" },
                format_size(total)
            )
        };
        let imp = importance.get();
        let imp_info = match imp.as_str() {
            "high" => " · High Importance",
            "low" => " · Low Importance",
            _ => "",
        };
        if let Some(el) = get_el::<Element>("status-right") {
            el.set_text_content(Some(&format!("{fmt}{att_info}{imp_info}")));
        }
        set_hidden("row-attachments", atts.is_empty());
    });

    // Helper closures for selection & resizer
    let destroy_resizer = {
        let selected_img = Rc::clone(&selected_img);
        move || {
            *selected_img.borrow_mut() = None;
            set_resizer_box.set(None);
        }
    };

    let position_resizer = {
        let selected_img = Rc::clone(&selected_img);
        move || {
            let img_opt = selected_img.borrow().clone();
            let Some(img) = img_opt else {
                set_resizer_box.set(None);
                return;
            };
            let in_editor = get_el::<HtmlElement>("editor")
                .map(|ed| ed.contains(Some(img.as_ref())))
                .unwrap_or(false);
            if !in_editor {
                *selected_img.borrow_mut() = None;
                set_resizer_box.set(None);
                return;
            }
            let r = img.get_bounding_client_rect();
            set_resizer_box.set(Some(ResizerBox {
                left: r.left(),
                top: r.top(),
                width: r.width(),
                height: r.height(),
            }));
        }
    };

    let select_img_for_resize = {
        let selected_img = Rc::clone(&selected_img);
        let position_resizer = position_resizer.clone();
        move |img: HtmlImageElement| {
            *selected_img.borrow_mut() = Some(img);
            position_resizer();
        }
    };

    let apply_image_width = {
        let position_resizer = position_resizer.clone();
        move |img: &HtmlImageElement, px: f64| {
            let clamped = (px.round() as i32).clamp(32, 1600);
            let _ = img.set_attribute("width", &clamped.to_string());
            let _ = web_sys::HtmlElement::style(img).set_property("width", &format!("{clamped}px"));
            let _ = web_sys::HtmlElement::style(img).set_property("height", "auto");
            position_resizer();
            update_html_preview();
            set_status(&format!("Resized inline image to {clamped}px wide"));
        }
    };

    let save_sel = {
        let saved_range = Rc::clone(&saved_range);
        move || {
            if let Some(ed) = get_el::<HtmlElement>("editor") {
                if let Some(r) = compose_dom::save_selection_in(ed.as_ref()) {
                    *saved_range.borrow_mut() = Some(r);
                }
            }
        }
    };

    let restore_sel = {
        let saved_range = Rc::clone(&saved_range);
        move || {
            if let Some(ed) = get_el::<HtmlElement>("editor") {
                compose_dom::restore_selection_in(&ed, &saved_range.borrow());
            }
        }
    };

    // ==================== BCC & IMPORTANCE ====================
    let set_bcc_visible = move |visible: bool, focus_field: bool| {
        set_hidden("row-bcc", !visible);
        set_pressed("btn-toggle-bcc", visible);
        set_pressed("btn-quick-bcc", visible);
        if visible && focus_field {
            if let Some(inp) = get_el::<HtmlInputElement>("f-bcc") {
                let _ = inp.focus();
            }
        }
    };

    let toggle_bcc = move || {
        let next = is_hidden("row-bcc");
        set_bcc_visible(next, next);
    };

    let apply_importance = move |level: &str| {
        let next = if importance.get_untracked() == level {
            "normal".to_string()
        } else {
            level.to_string()
        };
        set_pressed("btn-imp-high", next == "high");
        set_pressed("btn-imp-low", next == "low");
        if let Some(badge) = get_el::<Element>("imp-badge") {
            match next.as_str() {
                "high" => {
                    badge.set_text_content(Some("! High Importance"));
                    badge.set_class_name("compose-imp-badge imp-high");
                }
                "low" => {
                    badge.set_text_content(Some("↓ Low Importance"));
                    badge.set_class_name("compose-imp-badge imp-low");
                }
                _ => {
                    badge.set_text_content(Some(""));
                    badge.set_class_name("compose-imp-badge hidden");
                }
            }
        }
        set_importance.set(next);
    };

    // ==================== HTML / PLAIN TEXT SWITCHING ====================
    let set_body_format = {
        let destroy_resizer = destroy_resizer.clone();
        move |want_html: bool| {
            let destroy_resizer = destroy_resizer.clone();
            spawn_local(async move {
                if want_html == is_html.get_untracked() {
                    return;
                }
                if !want_html {
                    let Some(ed) = get_el::<HtmlElement>("editor") else {
                        return;
                    };
                    let Ok(plain) = tauri::invoke::<_, String>(
                        "convert_compose_body",
                        &ConvertBodyArgs {
                            to_html: false,
                            content: ed.inner_html(),
                        },
                    )
                    .await
                    else {
                        return;
                    };
                    let has_rich = ed
                        .query_selector("img, table, strong, b, em, i, u, h1, h2, h3, a")
                        .ok()
                        .flatten()
                        .is_some();
                    if !plain.is_empty()
                        && has_rich
                        && !tauri::confirm_dialog(
                            "Switching to Plain Text will remove fonts, colors, lists, tables, and inline pictures. Continue?",
                        )
                        .await
                    {
                        return;
                    }
                    destroy_resizer();
                    if let Some(pe) = get_el::<HtmlTextAreaElement>("plain-editor") {
                        pe.set_value(&plain);
                    }
                    set_is_html.set(false);
                    set_hidden("editor", true);
                    set_hidden("html-preview", true);
                    set_hidden("plain-editor", false);
                    if let Some(pe) = get_el::<HtmlTextAreaElement>("plain-editor") {
                        let _ = pe.focus();
                    }
                } else {
                    let plain_val = get_el::<HtmlTextAreaElement>("plain-editor")
                        .map(|p| p.value())
                        .unwrap_or_default();
                    let Ok(html) = tauri::invoke::<_, String>(
                        "convert_compose_body",
                        &ConvertBodyArgs {
                            to_html: true,
                            content: plain_val,
                        },
                    )
                    .await
                    else {
                        return;
                    };
                    if let Some(ed) = get_el::<HtmlElement>("editor") {
                        ed.set_inner_html(&html);
                    }
                    set_is_html.set(true);
                    set_hidden("plain-editor", true);
                    set_hidden("editor", false);
                    if let Some(ed) = get_el::<HtmlElement>("editor") {
                        let _ = ed.focus();
                    }
                }
                let html_now = is_html.get_untracked();
                set_pressed("btn-fmt-html", html_now);
                set_pressed("btn-fmt-plain", !html_now);
                if let Ok(nodes) = doc().query_selector_all(".compose-toolbar .html-only") {
                    for i in 0..nodes.length() {
                        if let Some(el) = nodes.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                            if el.tag_name() == "LABEL" {
                                let _ = el.class_list().toggle_with_force("is-disabled", !html_now);
                            } else if let Ok(btn) = el.clone().dyn_into::<HtmlButtonElement>() {
                                btn.set_disabled(!html_now);
                            } else if let Ok(sel) = el.clone().dyn_into::<HtmlSelectElement>() {
                                sel.set_disabled(!html_now);
                            } else if let Ok(inp) = el.dyn_into::<HtmlInputElement>() {
                                inp.set_disabled(!html_now);
                            }
                        }
                    }
                }
                set_status(if html_now {
                    "Switched to HTML format"
                } else {
                    "Switched to Plain Text format"
                });
            });
        }
    };

    // ==================== ATTACHMENTS ====================
    let attach_file_paths = move |paths: Vec<String>| {
        if paths.is_empty() {
            return;
        }
        spawn_local(async move {
            let mut added = 0usize;
            for p in paths {
                if p.trim().is_empty() {
                    continue;
                }
                match tauri::invoke::<_, ComposeAttachmentDto>(
                    "inspect_attach_file",
                    &PathArg { path: p },
                )
                .await
                {
                    Ok(meta) => {
                        set_attachments.update(|list| list.push(meta));
                        added += 1;
                    }
                    Err(e) => set_status(&format!("Attach failed: {e}")),
                }
            }
            if added > 0 {
                set_status(&format!(
                    "Attached {added} file{}",
                    if added == 1 { "" } else { "s" }
                ));
            }
        });
    };

    let attach_web_files = move |files: Vec<web_sys::File>| {
        if files.is_empty() {
            return;
        }
        spawn_local(async move {
            let mut added = 0usize;
            for (idx, file) in files.into_iter().enumerate() {
                if file.size() > (35 * 1024 * 1024) as f64 {
                    set_status(&format!(
                        "File '{}' exceeds the 35 MB attachment limit.",
                        file.name()
                    ));
                    continue;
                }
                if let Ok(data_url) = compose_dom::blob_to_data_url(file.as_ref()).await {
                    let b64 = data_url
                        .find(',')
                        .map(|i| data_url[i + 1..].to_string())
                        .unwrap_or_default();
                    let now_ms = Date::now() as u64;
                    let fname = file.name();
                    let mime = file.type_();
                    set_attachments.update(|list| {
                        list.push(ComposeAttachmentDto {
                            id: format!("web-{now_ms}-{idx}"),
                            filename: if fname.is_empty() {
                                "attachment.bin".to_string()
                            } else {
                                fname
                            },
                            mime_type: if mime.is_empty() {
                                "application/octet-stream".to_string()
                            } else {
                                mime
                            },
                            size_bytes: file.size() as u64,
                            path: None,
                            base64_data: Some(b64),
                            source_store_id: None,
                            source_msg_nid: None,
                            source_att_index: None,
                        });
                    });
                    added += 1;
                }
            }
            if added > 0 {
                set_status(&format!(
                    "Attached {added} file{}",
                    if added == 1 { "" } else { "s" }
                ));
            }
        });
    };

    let pick_attachments = move || {
        spawn_local(async move {
            let opts = tauri::OpenDialogOptions {
                title: "Attach File(s)",
                multiple: true,
                filters: None,
            };
            match tauri::dialog_open_files(&opts).await {
                Ok(paths) if !paths.is_empty() => attach_file_paths(paths),
                Ok(_) => {}
                Err(e) => set_status(&format!("File dialog error: {e}")),
            }
        });
    };

    // ==================== INLINE IMAGE INSERTION ====================
    let insert_image_blob = {
        let restore_sel = restore_sel.clone();
        let select_img_for_resize = select_img_for_resize.clone();
        let saved_range = Rc::clone(&saved_range);
        move |blob: web_sys::Blob, label: String| {
            if !is_html.get_untracked() {
                set_status("Switch to HTML format to insert inline images (or use Attach File).");
                return;
            }
            let restore_sel = restore_sel.clone();
            let select_img_for_resize = select_img_for_resize.clone();
            let saved_clone = saved_range.borrow().clone();
            let b_type = blob.type_();
            let b_size = blob.size() as u64;
            spawn_local(async move {
                if let Ok(data_url) = compose_dom::blob_to_data_url(&blob).await {
                    restore_sel();
                    if let Some(ed) = get_el::<HtmlElement>("editor") {
                        if let Some(img) =
                            compose_dom::insert_image_data_url(&ed, &saved_clone, &data_url, &label)
                        {
                            let img_onload = img.clone();
                            let sel_cb = select_img_for_resize.clone();
                            let cb = Closure::once(move |_ev: Event| {
                                sel_cb(img_onload);
                            });
                            img.set_onload(Some(cb.as_ref().unchecked_ref()));
                            cb.forget();
                            if img.complete() && img.natural_width() > 0 {
                                select_img_for_resize(img);
                            }
                        }
                    }
                    set_status(&format!(
                        "Inserted inline image ({}, {}) — drag corner handle or click % presets to resize",
                        if b_type.is_empty() { "image" } else { b_type.as_str() },
                        format_size(b_size)
                    ));
                    update_html_preview();
                }
            });
        }
    };

    // ==================== RECIPIENT DIRECTORY & AUTOCOMPLETE ====================
    let refresh_recipient_directory = move || {
        let acct = selected_account_id();
        spawn_local(async move {
            if let Ok(dir) = tauri::invoke::<_, RecipientDirectoryDto>(
                "get_recipient_directory",
                &AccountIdOptArgs { account_id: acct },
            )
            .await
            {
                set_recipient_dir.set(dir);
            }
        });
    };

    let accept_suggest_item = move |field: RecipField, address: String| {
        let raw = input_val(field.input_id());
        spawn_local(async move {
            if let Ok(updated) = tauri::invoke::<_, String>(
                "edit_recipient_field",
                &EditFieldArgs {
                    raw,
                    action: "accept",
                    value: Some(address),
                    values: None,
                    old_token: None,
                },
            )
            .await
            {
                if let Some(inp) = get_el::<HtmlInputElement>(field.input_id()) {
                    inp.set_value(&updated);
                    let _ = inp.focus();
                    let len = updated.len() as u32;
                    let _ = inp.set_selection_range(len, len);
                }
                set_suggest.set(None);
            }
        });
    };

    let open_suggest_for = move |field: RecipField| {
        if !app_settings.get_untracked().options.use_auto_complete_list {
            set_suggest.set(None);
            return;
        }
        let next_seq = suggest_seq.get_untracked().wrapping_add(1);
        set_suggest_seq.set(next_seq);
        let acct = selected_account_id();
        let raw_input = input_val(field.input_id());
        spawn_local(async move {
            let Ok(res) = tauri::invoke::<_, SuggestResponse>(
                "suggest_recipient_input",
                &SuggestArgs {
                    account_id: acct,
                    raw_input,
                    max: 8,
                },
            )
            .await
            else {
                return;
            };
            if suggest_seq.get_untracked() != next_seq {
                return;
            }
            let Some(inp) = get_el::<HtmlInputElement>(field.input_id()) else {
                return;
            };
            let is_focused = doc()
                .active_element()
                .map(|a| a == *inp.as_ref())
                .unwrap_or(false);
            if !is_focused || res.items.is_empty() {
                set_suggest.set(None);
                return;
            }
            let rect = inp.get_bounding_client_rect();
            let win_w = web_sys::window()
                .and_then(|w| w.inner_width().ok())
                .and_then(|v| v.as_f64())
                .unwrap_or(900.0);
            let left = (win_w - 380.0).min(rect.left()).max(8.0);
            let top = rect.bottom() + 2.0;
            let width = rect.width().clamp(360.0, 540.0);
            let active_index = if res.token.is_empty() { -1 } else { 0 };
            set_suggest.set(Some(SuggestPopupState {
                field,
                items: res.items,
                active_index,
                left,
                top,
                width,
            }));
        });
    };

    // ==================== SELECT NAMES MODAL ====================
    let render_sn_list = move || {
        let book = select_val("sn-book");
        let query = input_val("sn-search").trim().to_string();
        let name_only = doc()
            .query_selector("input[name=\"sn-mode\"]:checked")
            .ok()
            .flatten()
            .and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
            .map(|i| i.value() == "name")
            .unwrap_or(false);
        let next_seq = sn_filter_seq.get_untracked().wrapping_add(1);
        set_sn_filter_seq.set(next_seq);
        let acct = selected_account_id();

        spawn_local(async move {
            let Ok(filtered) = tauri::invoke::<_, Vec<RecipientDisplayEntry>>(
                "filter_recipient_book",
                &FilterBookArgs {
                    account_id: acct,
                    book,
                    query,
                    name_only,
                },
            )
            .await
            else {
                return;
            };
            if sn_filter_seq.get_untracked() != next_seq {
                return;
            }
            set_sn_filtered.set(filtered);
        });
    };

    Effect::new(move |_| {
        let len = sn_filtered.get().len();
        let sel = sn_selected.get().len();
        if let Some(el) = get_el::<Element>("sn-count") {
            el.set_text_content(Some(&format!(
                "{len} entr{} · {sel} selected",
                if len == 1 { "y" } else { "ies" }
            )));
        }
    });

    let add_selected_names_to = move |target: RecipField| {
        let sel = sn_selected.get_untracked();
        let chosen: Vec<String> = sn_filtered
            .get_untracked()
            .into_iter()
            .filter(|e| sel.contains(&e.address.to_ascii_lowercase()))
            .map(|e| e.address)
            .collect();
        if chosen.is_empty() {
            return;
        }
        let target_id = match target {
            RecipField::To => "sn-to",
            RecipField::Cc => "sn-cc",
            RecipField::Bcc => "sn-bcc",
        };
        let raw = input_val(target_id);
        spawn_local(async move {
            if let Ok(updated) = tauri::invoke::<_, String>(
                "edit_recipient_field",
                &EditFieldArgs {
                    raw,
                    action: "append",
                    value: None,
                    values: Some(chosen),
                    old_token: None,
                },
            )
            .await
            {
                set_input_val(target_id, &updated);
            }
        });
    };

    let open_select_names = move |target: RecipField| {
        set_suggest.set(None);
        set_sn_opened_for.set(target);
        set_input_val("sn-to", &input_val("f-to"));
        set_input_val("sn-cc", &input_val("f-cc"));
        set_input_val("sn-bcc", &input_val("f-bcc"));
        set_input_val("sn-search", "");
        set_sn_selected.set(BTreeSet::new());
        set_sn_last_clicked.set(-1);

        let dir = recipient_dir.get_untracked();
        let acct_label = if dir.account_label.is_empty() {
            "Mailbox"
        } else {
            dir.account_label.as_str()
        };
        if let Some(sel) = get_el::<HtmlSelectElement>("sn-book") {
            if let Ok(opts) = sel.query_selector_all("option") {
                if let Some(o0) = opts.item(0) {
                    o0.set_text_content(Some(&format!("Contacts - {acct_label}")));
                }
                if let Some(o1) = opts.item(1) {
                    o1.set_text_content(Some(&format!("Recent recipients - {acct_label}")));
                }
                if let Some(o2) = opts.item(2) {
                    o2.set_text_content(Some(&format!("All Contacts & Recent - {acct_label}")));
                }
            }
            let def = if !dir.contacts.is_empty() {
                "contacts"
            } else if !dir.recent.is_empty() {
                "recent"
            } else {
                "all"
            };
            sel.set_value(def);
        }
        render_sn_list();
        set_hidden("select-names-modal", false);
        if let Some(inp) = get_el::<HtmlInputElement>("sn-search") {
            let _ = inp.focus();
        }
    };

    // ==================== CHECK NAMES ====================
    let run_check_names_async = move |show_modal: bool| async move {
        set_suggest.set(None);
        let to_raw = input_val("f-to");
        let cc_raw = input_val("f-cc");
        let bcc_raw = input_val("f-bcc");
        match tauri::invoke::<_, CheckNamesAllResult>(
            "check_recipient_names",
            &CheckNamesArgs {
                account_id: selected_account_id(),
                to: to_raw.clone(),
                cc: cc_raw.clone(),
                bcc: bcc_raw.clone(),
            },
        )
        .await
        {
            Ok(res) => {
                if !to_raw.trim().is_empty() {
                    set_input_val("f-to", &res.to.resolved_text);
                }
                if !cc_raw.trim().is_empty() {
                    set_input_val("f-cc", &res.cc.resolved_text);
                }
                if !bcc_raw.trim().is_empty() {
                    set_input_val("f-bcc", &res.bcc.resolved_text);
                }
                if res.total_unresolved > 0 {
                    set_status(&format!(
                        "Check Names: resolved {}, {} unresolved recipient(s).",
                        res.total_resolved, res.total_unresolved
                    ));
                    if show_modal {
                        let mut items = Vec::new();
                        for u in res.to.unresolved {
                            items.push(CheckNamesSectionItem {
                                field: RecipField::To,
                                unresolved: u,
                            });
                        }
                        for u in res.cc.unresolved {
                            items.push(CheckNamesSectionItem {
                                field: RecipField::Cc,
                                unresolved: u,
                            });
                        }
                        for u in res.bcc.unresolved {
                            items.push(CheckNamesSectionItem {
                                field: RecipField::Bcc,
                                unresolved: u,
                            });
                        }
                        let has = !items.is_empty();
                        set_cn_items.set(items);
                        set_hidden("check-names-modal", !has);
                    }
                    false
                } else {
                    set_cn_items.set(Vec::new());
                    set_hidden("check-names-modal", true);
                    set_status(&if res.total_resolved > 0 {
                        format!(
                            "Check Names: resolved {} recipient name(s).",
                            res.total_resolved
                        )
                    } else {
                        "Check Names: all recipients are valid email addresses.".to_string()
                    });
                    true
                }
            }
            Err(e) => {
                set_status(&format!("Check Names error: {e}"));
                false
            }
        }
    };

    // ==================== SAVE DRAFT & SEND ====================
    let save_draft_action = {
        let destroy_resizer = destroy_resizer.clone();
        move || {
            if is_saving_draft.get_untracked() {
                return;
            }
            let destroy_resizer = destroy_resizer.clone();
            set_is_saving_draft.set(true);
            set_status("Saving draft…");
            spawn_local(async move {
                destroy_resizer();
                let html_mode = is_html.get_untracked();
                let (html, plain_text) = if !html_mode {
                    let pt = get_el::<HtmlTextAreaElement>("plain-editor")
                        .map(|p| p.value())
                        .unwrap_or_default();
                    (String::new(), Some(pt))
                } else {
                    if let Some(ed) = get_el::<HtmlElement>("editor") {
                        let _ = compose_dom::normalize_blob_images_in_editor(&ed).await;
                        (ed.inner_html(), None)
                    } else {
                        (String::new(), None)
                    }
                };
                match tauri::invoke::<_, SaveDraftResult>(
                    "save_compose_draft",
                    &SaveComposeDraftArgs {
                        account_id: selected_account_id(),
                        store_id: compose_store_id.get_untracked(),
                        to: input_val("f-to"),
                        cc: input_val("f-cc"),
                        bcc: input_val("f-bcc"),
                        subject: input_val("f-subject"),
                        html,
                        plain_text,
                        is_html: html_mode,
                        importance: importance.get_untracked(),
                        inline_images: Vec::new(),
                        attachments: attachments.get_untracked(),
                        replace_draft_nid: editing_draft_nid.get_untracked(),
                        server_draft_id: server_draft_id.get_untracked(),
                    },
                )
                .await
                {
                    Ok(res) => {
                        if res.saved {
                            if let Some(nid) = res.nid {
                                set_editing_draft_nid.set(Some(nid));
                            }
                        }
                        if let Some(sd) = res.server_draft_id {
                            if !sd.is_empty() {
                                set_server_draft_id.set(Some(sd));
                            }
                        }
                        set_status(&res.message);
                    }
                    Err(e) => set_status(&format!("Save draft failed: {e}")),
                }
                set_is_saving_draft.set(false);
            });
        }
    };

    let finalize_send: Rc<dyn Fn()> = {
        let destroy_resizer = destroy_resizer.clone();
        Rc::new(move || {
            if is_sending.get_untracked() {
                return;
            }
            let destroy_resizer = destroy_resizer.clone();
            spawn_local(async move {
                let html_mode = is_html.get_untracked();
                let att_list = attachments.get_untracked();
                set_is_sending.set(true);
                if let Some(btn) = get_el::<HtmlButtonElement>("btn-send") {
                    btn.set_disabled(true);
                    if let Ok(Some(sp)) = btn.query_selector("span") {
                        sp.set_text_content(Some("Sending…"));
                    }
                }
                let has_large = att_list.iter().any(|a| a.size_bytes > 3 * 1024 * 1024);
                set_status(if has_large {
                    "Uploading large attachment(s) & sending message…"
                } else {
                    "Sending message…"
                });

                destroy_resizer();
                let (html, plain_text) = if !html_mode {
                    let pt = get_el::<HtmlTextAreaElement>("plain-editor")
                        .map(|p| p.value())
                        .unwrap_or_default();
                    (String::new(), Some(pt))
                } else if let Some(ed) = get_el::<HtmlElement>("editor") {
                    let _ = compose_dom::normalize_blob_images_in_editor(&ed).await;
                    (ed.inner_html(), None)
                } else {
                    (String::new(), None)
                };

                match tauri::invoke::<_, ActionResult>(
                    "send_compose_message",
                    &SendComposeArgs {
                        account_id: selected_account_id(),
                        to: input_val("f-to"),
                        cc: input_val("f-cc"),
                        bcc: input_val("f-bcc"),
                        subject: input_val("f-subject"),
                        html,
                        plain_text,
                        is_html: html_mode,
                        importance: importance.get_untracked(),
                        in_reply_to: in_reply_to.get_untracked(),
                        references: references.get_untracked(),
                        inline_images: Vec::new(),
                        attachments: att_list,
                        replace_draft_nid: editing_draft_nid.get_untracked(),
                        server_draft_id: server_draft_id.get_untracked(),
                    },
                )
                .await
                {
                    Ok(res) => {
                        set_status(&res.message);
                        if res.ok {
                            tauri::close_window_graceful();
                            return;
                        }
                    }
                    Err(e) => set_status(&format!("Send failed: {e}")),
                }

                set_is_sending.set(false);
                if let Some(btn) = get_el::<HtmlButtonElement>("btn-send") {
                    btn.set_disabled(false);
                    if let Ok(Some(sp)) = btn.query_selector("span") {
                        sp.set_text_content(Some("Send"));
                    }
                }
            });
        })
    };

    let spell_session: Rc<RefCell<SpellSession>> = Rc::new(RefCell::new(SpellSession::default()));

    let render_spell_modal: Rc<dyn Fn()> = {
        let sess_rc = Rc::clone(&spell_session);
        let fin_send = Rc::clone(&finalize_send);
        Rc::new(move || {
            let done_info = {
                let mut s = sess_rc.borrow_mut();
                if s.idx >= s.issues.len() {
                    let resume = s.resume_send;
                    s.issues.clear();
                    s.nodes.clear();
                    s.idx = 0;
                    s.resume_send = false;
                    Some(resume)
                } else {
                    None
                }
            };
            if let Some(resume_send) = done_info {
                set_hidden("spelling-modal", true);
                update_html_preview();
                if resume_send {
                    fin_send();
                } else {
                    set_status("Spelling check complete.");
                }
                return;
            }

            let (issue, idx, total, lang, resume_send) = {
                let s = sess_rc.borrow();
                (
                    s.issues[s.idx].clone(),
                    s.idx,
                    s.issues.len(),
                    s.language.clone(),
                    s.resume_send,
                )
            };

            if let Some(title_el) = get_el::<Element>("sp-title") {
                let title = if !lang.is_empty() && lang != "unavailable" {
                    format!("Spelling ({lang})")
                } else {
                    "Spelling".to_string()
                };
                title_el.set_text_content(Some(&title));
            }
            if let Some(prog) = get_el::<Element>("sp-progress") {
                prog.set_text_content(Some(&format!("{} of {}", idx + 1, total)));
            }
            if let Some(badge) = get_el::<Element>("sp-field-badge") {
                badge.set_text_content(Some(if issue.field == "subject" {
                    "Location: Subject"
                } else {
                    "Location: Message Body"
                }));
            }
            set_hidden("btn-sp-send-anyway", !resume_send);
            if let Some(ctx_el) = get_el::<Element>("sp-context") {
                render_spell_context(&ctx_el, &issue.context, &issue.word);
            }

            let is_repeat = issue.kind == SpellIssueKind::RepeatedWord;
            if let Some(lbl) = get_el::<Element>("sp-issue-label") {
                lbl.set_text_content(Some(if is_repeat {
                    "Repeated Word:"
                } else {
                    "Not in Dictionary:"
                }));
            }
            if let Some(chg_btn) = get_el::<Element>("btn-sp-change") {
                chg_btn.set_text_content(Some(if is_repeat { "Delete" } else { "Change" }));
            }
            set_hidden("btn-sp-change-all", is_repeat);
            set_hidden("btn-sp-add", is_repeat);

            if let Some(inp) = get_el::<HtmlInputElement>("sp-change-to") {
                inp.set_disabled(is_repeat);
                if is_repeat {
                    inp.set_value("");
                } else {
                    let first = issue
                        .suggestions
                        .first()
                        .cloned()
                        .unwrap_or_else(|| issue.word.clone());
                    inp.set_value(&first);
                }
            }
            if let Some(sel) = get_el::<HtmlSelectElement>("sp-suggestions") {
                sel.set_inner_html("");
                sel.set_disabled(is_repeat);
                let d = doc();
                if !is_repeat {
                    if issue.suggestions.is_empty() {
                        if let Ok(opt) = d.create_element("option") {
                            let _ = opt.set_attribute("disabled", "true");
                            opt.set_text_content(Some("(no suggestions)"));
                            let _ = sel.append_child(&opt);
                        }
                    } else {
                        for (i, sug) in issue.suggestions.iter().enumerate() {
                            if let Ok(opt) = d.create_element("option") {
                                let _ = opt.set_attribute("value", sug);
                                opt.set_text_content(Some(sug));
                                if i == 0 {
                                    let _ = opt.set_attribute("selected", "selected");
                                }
                                let _ = sel.append_child(&opt);
                            }
                        }
                        sel.set_selected_index(0);
                    }
                }
            }

            set_hidden("spelling-modal", false);
        })
    };

    let run_spell_check: Rc<dyn Fn(bool)> = {
        let sess_rc = Rc::clone(&spell_session);
        let render_sp = Rc::clone(&render_spell_modal);
        let fin_send = Rc::clone(&finalize_send);
        Rc::new(move |from_send: bool| {
            let sess_rc = Rc::clone(&sess_rc);
            let render_sp = Rc::clone(&render_sp);
            let fin_send = Rc::clone(&fin_send);
            spawn_local(async move {
                let html_mode = is_html.get_untracked();
                let ignore_quoted = app_settings.get_untracked().options.ignore_original_in_reply;
                let (segments, nodes) =
                    compose_dom::extract_compose_spell_segments(html_mode, ignore_quoted);
                if segments.is_empty() {
                    if from_send {
                        fin_send();
                    } else {
                        set_status("Spelling check complete — nothing to check.");
                    }
                    return;
                }
                set_status("Checking spelling…");
                let res = match tauri::invoke::<_, SpellCheckResult>(
                    "check_compose_spelling",
                    &CheckSpellingArgs { segments },
                )
                .await
                {
                    Ok(r) => r,
                    Err(e) => {
                        set_status(&format!("Spell check unavailable: {e}"));
                        if from_send {
                            fin_send();
                        }
                        return;
                    }
                };

                let filtered: Vec<SpellIssue> = {
                    let s = sess_rc.borrow();
                    res.issues
                        .into_iter()
                        .filter(|iss| {
                            iss.kind == SpellIssueKind::RepeatedWord
                                || !s.session_ignored.contains(&iss.word.to_lowercase())
                        })
                        .collect()
                };

                if filtered.is_empty() {
                    if from_send {
                        fin_send();
                    } else if !res.dictionary_available {
                        set_status(
                            "No system spelling dictionary installed (repeated-word check complete).",
                        );
                    } else {
                        set_status("Spelling check complete — no issues found.");
                    }
                    return;
                }

                {
                    let mut s = sess_rc.borrow_mut();
                    s.issues = filtered;
                    s.nodes = nodes;
                    s.idx = 0;
                    s.language = res.language;
                    s.resume_send = from_send;
                    s.is_html = html_mode;
                }
                render_sp();
            });
        })
    };

    let send_action = {
        let fin_send = Rc::clone(&finalize_send);
        let run_sp = Rc::clone(&run_spell_check);
        move || {
            if is_sending.get_untracked() {
                return;
            }
            let fin_send = Rc::clone(&fin_send);
            let run_sp = Rc::clone(&run_sp);
            spawn_local(async move {
                let to_v = input_val("f-to");
                let cc_v = input_val("f-cc");
                let bcc_v = input_val("f-bcc");
                if to_v.trim().is_empty() && cc_v.trim().is_empty() && bcc_v.trim().is_empty() {
                    set_status("Enter at least one recipient in To, Cc, or Bcc before sending.");
                    if let Some(inp) = get_el::<HtmlInputElement>("f-to") {
                        let _ = inp.focus();
                    }
                    return;
                }
                if !run_check_names_async(true).await {
                    set_status("Resolve highlighted recipient names before sending.");
                    return;
                }

                let html_mode = is_html.get_untracked();
                let body_for_check = if html_mode {
                    get_el::<HtmlElement>("editor")
                        .map(|e| e.inner_html())
                        .unwrap_or_default()
                } else {
                    get_el::<HtmlTextAreaElement>("plain-editor")
                        .map(|p| p.value())
                        .unwrap_or_default()
                };
                let att_list = attachments.get_untracked();
                let preflight = tauri::invoke::<_, PreflightResult>(
                    "preflight_compose_send",
                    &PreflightArgs {
                        account_id: selected_account_id(),
                        subject: input_val("f-subject"),
                        body: body_for_check,
                        is_html: html_mode,
                        attachment_sizes: att_list.iter().map(|a| a.size_bytes).collect(),
                    },
                )
                .await
                .unwrap_or_default();

                if preflight.missing_attachment_warning
                    && !tauri::confirm_dialog(
                        "Your message mentions an attachment, but no files are attached. Send anyway?",
                    )
                    .await
                {
                    return;
                }
                if let Some(warn) = preflight.size_warning {
                    set_status(&warn);
                }

                if app_settings.get_untracked().options.check_spelling_before_sending {
                    run_sp(true);
                } else {
                    fin_send();
                }
            });
        }
    };

    // ==================== MOUNT REACTIVE ISLANDS INTO EXISTING CONTAINERS ====================
    // 1) Attachment chips inside `#compose-att-list`
    if let Some(att_host) = get_el::<HtmlElement>("compose-att-list") {
        att_host.set_inner_html("");
        leptos::mount::mount_to(att_host, move || {
            view! {
                <For
                    each=move || attachments.get()
                    key=|a| a.id.clone()
                    children=move |att| {
                        let id_rm = att.id.clone();
                        let fname_rm = att.filename.clone();
                        let sz = format_size(att.size_bytes);
                        let tip = format!("{} ({sz})", att.filename);
                        view! {
                            <span class="compose-att-chip" title=tip>
                                <span>"📎"</span>
                                <span class="compose-att-chip-name">{att.filename}</span>
                                <span class="compose-att-chip-size">{format!("({sz})")}</span>
                                <button
                                    type="button"
                                    class="compose-att-chip-rm"
                                    title="Remove attachment"
                                    on:click=move |_| {
                                        set_attachments.update(|list| list.retain(|a| a.id != id_rm));
                                        set_status(&format!("Removed attachment {fname_rm}"));
                                    }
                                >"×"</button>
                            </span>
                        }
                    }
                />
            }
        })
        .forget();
    }

    // 2) Recipient autocomplete popup inside `#recip-suggest-popup`
    if let Some(pop_host) = get_el::<HtmlElement>("recip-suggest-popup") {
        pop_host.set_inner_html("");
        Effect::new(move |_| {
            let st = suggest.get();
            if let Some(el) = get_el::<HtmlElement>("recip-suggest-popup") {
                match st {
                    None => {
                        let _ = el.class_list().add_1("hidden");
                    }
                    Some(s) => {
                        let _ = el.style().set_property("left", &format!("{}px", s.left));
                        let _ = el.style().set_property("top", &format!("{}px", s.top));
                        let _ = el.style().set_property("width", &format!("{}px", s.width));
                        let _ = el.class_list().remove_1("hidden");
                    }
                }
            }
        });
        leptos::mount::mount_to(pop_host, move || {
            move || {
                let Some(s) = suggest.get() else {
                    return ().into_any();
                };
                let field = s.field;
                let active_idx = s.active_index;
                s.items
                    .into_iter()
                    .enumerate()
                    .map(|(idx, entry)| {
                        let addr_accept = entry.address.clone();
                        let addr_rm = entry.address.clone();
                        let shown = if entry.shown.is_empty() {
                            entry.address.clone()
                        } else {
                            entry.shown.clone()
                        };
                        let has_name = !entry.name.trim().is_empty();
                        let is_recent = entry.source == "recent";
                        let is_contact = entry.source == "contact";
                        view! {
                            <div
                                class="recip-suggest-row"
                                class:active=(idx as i32 == active_idx)
                                role="option"
                                on:mousedown=move |ev: ev::MouseEvent| ev.prevent_default()
                                on:click=move |_| accept_suggest_item(field, addr_accept.clone())
                                on:mouseenter=move |_| {
                                    set_suggest.update(|st| {
                                        if let Some(p) = st.as_mut() {
                                            p.active_index = idx as i32;
                                        }
                                    });
                                }
                            >
                                <span class="recip-avatar" style:background=entry.avatar_color>{entry.initials}</span>
                                <div class="recip-meta">
                                    <span class="recip-name">{shown}</span>
                                    {has_name.then(|| view! { <span class="recip-addr">{entry.address.clone()}</span> })}
                                </div>
                                <span class="recip-source-tag">{if is_contact { "Contact" } else { "Recent" }}</span>
                                {is_recent.then(|| view! {
                                    <button
                                        type="button"
                                        class="recip-rm-btn"
                                        title="Remove from Auto-Complete list"
                                        on:mousedown=move |ev: ev::MouseEvent| {
                                            ev.prevent_default();
                                            ev.stop_propagation();
                                        }
                                        on:click=move |ev: ev::MouseEvent| {
                                            ev.stop_propagation();
                                            let a = addr_rm.clone();
                                            spawn_local(async move {
                                                let _ = tauri::invoke_unit(
                                                    "remove_recent_recipient",
                                                    &RemoveRecentArgs {
                                                        account_id: selected_account_id(),
                                                        address: a,
                                                    },
                                                )
                                                .await;
                                                refresh_recipient_directory();
                                                open_suggest_for(field);
                                            });
                                        }
                                    >"✕"</button>
                                })}
                            </div>
                        }
                    })
                    .collect_view()
                    .into_any()
            }
        })
        .forget();
    }

    // 3) Select Names list inside `#sn-list`
    if let Some(sn_host) = get_el::<HtmlElement>("sn-list") {
        sn_host.set_inner_html("");
        leptos::mount::mount_to(sn_host, move || {
            move || {
                let items = sn_filtered.get();
                if items.is_empty() {
                    let book = select_val("sn-book");
                    let msg = if book == "contacts" {
                        "No synced contacts yet — switch Address Book to Recent recipients or sync a Microsoft account."
                    } else {
                        "No matching recipients found."
                    };
                    return view! {
                        <div class="muted" style="padding:18px;text-align:center;">{msg}</div>
                    }
                    .into_any();
                }
                let sel_set = sn_selected.get();
                items
                    .into_iter()
                    .enumerate()
                    .map(|(idx, entry)| {
                        let key = entry.address.to_ascii_lowercase();
                        let key_click = key.clone();
                        let key_dbl = key.clone();
                        let is_sel = sel_set.contains(&key);
                        let shown = if entry.shown.is_empty() {
                            entry.address.clone()
                        } else {
                            entry.shown.clone()
                        };
                        view! {
                            <div
                                class="sn-row"
                                class:selected=is_sel
                                on:click=move |ev: ev::MouseEvent| {
                                    let last = sn_last_clicked.get_untracked();
                                    if ev.shift_key() && last >= 0 {
                                        let lo = (last as usize).min(idx);
                                        let hi = (last as usize).max(idx);
                                        let all = sn_filtered.get_untracked();
                                        set_sn_selected.update(|s| {
                                            for row in all.iter().take(hi + 1).skip(lo) {
                                                s.insert(row.address.to_ascii_lowercase());
                                            }
                                        });
                                    } else if ev.ctrl_key() || ev.meta_key() {
                                        set_sn_selected.update(|s| {
                                            if !s.remove(&key_click) {
                                                s.insert(key_click.clone());
                                            }
                                        });
                                    } else {
                                        let mut next = BTreeSet::new();
                                        next.insert(key_click.clone());
                                        set_sn_selected.set(next);
                                    }
                                    set_sn_last_clicked.set(idx as i32);
                                }
                                on:dblclick=move |_| {
                                    let mut next = BTreeSet::new();
                                    next.insert(key_dbl.clone());
                                    set_sn_selected.set(next);
                                    add_selected_names_to(sn_opened_for.get_untracked());
                                }
                            >
                                <span>{shown.clone()}</span>
                                <span>{shown}</span>
                                <span>{entry.address}</span>
                            </div>
                        }
                    })
                    .collect_view()
                    .into_any()
            }
        })
        .forget();
    }

    // 4) Check Names modal body inside `#cn-body`
    if let Some(cn_host) = get_el::<HtmlElement>("cn-body") {
        cn_host.set_inner_html("");
        leptos::mount::mount_to(cn_host, move || {
            move || {
                cn_items
                    .get()
                    .into_iter()
                    .map(|item| {
                        let hdr = format!("{}: {}", item.field.label(), item.unresolved.reason);
                        let field = item.field;
                        let old_tok = item.unresolved.token.clone();
                        let cands = item.unresolved.candidates;
                        view! {
                            <div class="cn-item">
                                <div class="cn-item-header">{hdr}</div>
                                {if cands.is_empty() {
                                    view! {
                                        <div class="muted" style="font-size:12px;">
                                            "Edit this entry into a full email address or select one from the Address Book."
                                        </div>
                                    }.into_any()
                                } else {
                                    view! {
                                        <div class="cn-cand-list">
                                            {cands.into_iter().map(|c| {
                                                let lbl = if c.name.is_empty() { c.address.clone() } else { c.name.clone() };
                                                let new_addr = c.address.clone();
                                                let tok = old_tok.clone();
                                                view! {
                                                    <button
                                                        type="button"
                                                        class="cn-cand-btn"
                                                        on:click=move |_| {
                                                            let raw = input_val(field.input_id());
                                                            let t = tok.clone();
                                                            let addr = new_addr.clone();
                                                            spawn_local(async move {
                                                                if let Ok(updated) = tauri::invoke::<_, String>(
                                                                    "edit_recipient_field",
                                                                    &EditFieldArgs {
                                                                        raw,
                                                                        action: "replace",
                                                                        value: Some(addr),
                                                                        values: None,
                                                                        old_token: Some(t),
                                                                    },
                                                                )
                                                                .await
                                                                {
                                                                    set_input_val(field.input_id(), &updated);
                                                                    let _ = run_check_names_async(true).await;
                                                                }
                                                            });
                                                        }
                                                    >
                                                        <strong>{lbl}</strong>
                                                        <span class="muted">{c.address}</span>
                                                    </button>
                                                }
                                            }).collect_view()}
                                        </div>
                                    }.into_any()
                                }}
                            </div>
                        }
                    })
                    .collect_view()
            }
        })
        .forget();
    }

    // ==================== DOM EVENT WIRING ====================
    let d = doc();

    // 4-tab ribbon switching
    if let Ok(tabs) = d.query_selector_all("[data-compose-tab]") {
        for i in 0..tabs.length() {
            if let Some(tab) = tabs.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                let key = tab.get_attribute("data-compose-tab").unwrap_or_default();
                let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_| {
                    let doc_now = doc();
                    if let Ok(all_tabs) = doc_now.query_selector_all("[data-compose-tab]") {
                        for j in 0..all_tabs.length() {
                            if let Some(t) = all_tabs.item(j).and_then(|n| n.dyn_into::<Element>().ok()) {
                                let on = t.get_attribute("data-compose-tab").as_deref() == Some(key.as_str());
                                let _ = t.class_list().toggle_with_force("active", on);
                                let _ = t.set_attribute("aria-selected", if on { "true" } else { "false" });
                            }
                        }
                    }
                    for panel_key in ["message", "insert", "format", "options"] {
                        set_hidden(&format!("cr-{panel_key}"), panel_key != key);
                    }
                });
                let _ = tab.add_event_listener_with_callback("click", cb.as_ref().unchecked_ref());
                cb.forget();
            }
        }
    }

    let bind_click = |id: &str, mut f: Box<dyn FnMut()>| {
        if let Some(el) = get_el::<Element>(id) {
            let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_| f());
            let _ = el.add_event_listener_with_callback("click", cb.as_ref().unchecked_ref());
            cb.forget();
        }
    };

    bind_click("btn-toggle-bcc", Box::new(toggle_bcc));
    bind_click("btn-quick-bcc", Box::new(toggle_bcc));
    bind_click("btn-imp-high", Box::new(move || apply_importance("high")));
    bind_click("btn-imp-low", Box::new(move || apply_importance("low")));
    {
        let f1 = set_body_format.clone();
        let f2 = set_body_format.clone();
        bind_click("btn-fmt-html", Box::new(move || f1(true)));
        bind_click("btn-fmt-plain", Box::new(move || f2(false)));
    }
    bind_click("btn-save-draft", Box::new(save_draft_action.clone()));
    bind_click("btn-send", Box::new(send_action.clone()));
    bind_click("btn-discard", Box::new(tauri::close_window_graceful));
    bind_click(
        "btn-toggle-html",
        Box::new(move || {
            if !is_html.get_untracked() {
                return;
            }
            let next_hidden = !is_hidden("html-preview");
            set_hidden("html-preview", next_hidden);
            set_pressed("btn-toggle-html", !next_hidden);
            update_html_preview();
        }),
    );

    // Editor selection & toolbar sync
    if let Some(ed) = get_el::<HtmlElement>("editor") {
        let s1 = save_sel.clone();
        let cb_ku = Closure::<dyn FnMut(KeyboardEvent)>::new(move |_| {
            s1();
            sync_toolbar_state(is_html.get_untracked());
        });
        let _ = ed.add_event_listener_with_callback("keyup", cb_ku.as_ref().unchecked_ref());
        cb_ku.forget();

        let s2 = save_sel.clone();
        let cb_mu = Closure::<dyn FnMut(MouseEvent)>::new(move |_| {
            s2();
            sync_toolbar_state(is_html.get_untracked());
        });
        let _ = ed.add_event_listener_with_callback("mouseup", cb_mu.as_ref().unchecked_ref());
        cb_mu.forget();

        let p_in = position_resizer.clone();
        let cb_in = Closure::<dyn FnMut(Event)>::new(move |_| {
            p_in();
            update_html_preview();
        });
        let _ = ed.add_event_listener_with_callback("input", cb_in.as_ref().unchecked_ref());
        cb_in.forget();

        let p_sc = position_resizer.clone();
        let cb_sc = Closure::<dyn FnMut(Event)>::new(move |_| p_sc());
        let _ = ed.add_event_listener_with_callback("scroll", cb_sc.as_ref().unchecked_ref());
        cb_sc.forget();

        let sel_img_cb = select_img_for_resize.clone();
        let des_img_cb = destroy_resizer.clone();
        let cb_click = Closure::<dyn FnMut(MouseEvent)>::new(move |e: MouseEvent| {
            if let Some(img) = e.target().and_then(|t| t.dyn_into::<HtmlImageElement>().ok()) {
                sel_img_cb(img);
            } else {
                des_img_cb();
            }
        });
        let _ = ed.add_event_listener_with_callback("click", cb_click.as_ref().unchecked_ref());
        cb_click.forget();

        // Paste inline image handling
        let ins_blob_cb = insert_image_blob.clone();
        let sel_after_paste = select_img_for_resize.clone();
        let cb_paste = Closure::<dyn FnMut(ClipboardEvent)>::new(move |e: ClipboardEvent| {
            let Some(dt) = e.clipboard_data() else {
                return;
            };
            let items = dt.items();
            for i in 0..items.length() {
                if let Some(item) = items.get(i) {
                    if item.type_().starts_with("image/") {
                        if let Ok(Some(file)) = item.get_as_file() {
                            e.prevent_default();
                            let name = file.name();
                            ins_blob_cb(
                                file.into(),
                                if name.is_empty() {
                                    "clipboard-image.png".to_string()
                                } else {
                                    name
                                },
                            );
                            return;
                        }
                    }
                }
            }
            if let Some(files) = dt.files() {
                for i in 0..files.length() {
                    if let Some(file) = files.get(i) {
                        if file.type_().starts_with("image/") {
                            e.prevent_default();
                            let name = file.name();
                            ins_blob_cb(
                                file.into(),
                                if name.is_empty() {
                                    "clipboard-image.png".to_string()
                                } else {
                                    name
                                },
                            );
                            return;
                        }
                    }
                }
            }
            let sel_after = sel_after_paste.clone();
            set_timeout(
                move || {
                    spawn_local(async move {
                        if let Some(ed_now) = get_el::<HtmlElement>("editor") {
                            let n = compose_dom::normalize_blob_images_in_editor(&ed_now).await;
                            if n > 0 {
                                if let Ok(imgs) = ed_now.query_selector_all("img") {
                                    if imgs.length() > 0 {
                                        if let Some(last) = imgs
                                            .item(imgs.length() - 1)
                                            .and_then(|node| node.dyn_into::<HtmlImageElement>().ok())
                                        {
                                            sel_after(last);
                                        }
                                    }
                                }
                                set_status(&format!(
                                    "Converted {n} pasted inline image(s) to data URI"
                                ));
                            }
                            update_html_preview();
                        }
                    });
                },
                std::time::Duration::from_millis(30),
            );
        });
        let _ = ed.add_event_listener_with_callback("paste", cb_paste.as_ref().unchecked_ref());
        cb_paste.forget();
    }

    // Inline picture file input
    if let Some(img_inp) = get_el::<HtmlInputElement>("input-img") {
        let ins_cb = insert_image_blob.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |e: Event| {
            if let Some(inp) = e.target().and_then(|t| t.dyn_into::<HtmlInputElement>().ok()) {
                if let Some(file) = inp.files().and_then(|fl| fl.get(0)) {
                    let name = file.name();
                    ins_cb(file.into(), name);
                }
                inp.set_value("");
            }
        });
        let _ = img_inp.add_event_listener_with_callback("change", cb.as_ref().unchecked_ref());
        cb.forget();
    }

    // Font family / size / step / color / highlight / data-cmd / data-style controls
    for id in ["fmt-font", "fmt-font-2"] {
        if let Some(sel) = get_el::<HtmlSelectElement>(id) {
            let rs = restore_sel.clone();
            let ss = save_sel.clone();
            let cb = Closure::<dyn FnMut(Event)>::new(move |e: Event| {
                if !is_html.get_untracked() {
                    return;
                }
                let val = e
                    .target()
                    .and_then(|t| t.dyn_into::<HtmlSelectElement>().ok())
                    .map(|s| s.value())
                    .unwrap_or_default();
                set_select_val("fmt-font", &val);
                set_select_val("fmt-font-2", &val);
                rs();
                let _ = compose_dom::exec_cmd("fontName", Some(&val));
                ss();
                update_html_preview();
                set_status(&format!("Applied font {val}"));
            });
            let _ = sel.add_event_listener_with_callback("change", cb.as_ref().unchecked_ref());
            cb.forget();
        }
    }

    let apply_pt = {
        let saved_range = Rc::clone(&saved_range);
        let ss = save_sel.clone();
        move |pt: u32| {
            if !is_html.get_untracked() {
                return;
            }
            if let Some(ed) = get_el::<HtmlElement>("editor") {
                let saved_clone = saved_range.borrow().clone();
                let clamped = compose_dom::apply_font_size_pt(&ed, &saved_clone, pt);
                ss();
                let s = clamped.to_string();
                set_select_val("fmt-size", &s);
                set_select_val("fmt-size-2", &s);
                update_html_preview();
                set_status(&format!("Applied font size {clamped}pt"));
            }
        }
    };

    for id in ["fmt-size", "fmt-size-2"] {
        if let Some(sel) = get_el::<HtmlSelectElement>(id) {
            let ap = apply_pt.clone();
            let cb = Closure::<dyn FnMut(Event)>::new(move |e: Event| {
                let pt = e
                    .target()
                    .and_then(|t| t.dyn_into::<HtmlSelectElement>().ok())
                    .and_then(|s| s.value().parse::<u32>().ok())
                    .unwrap_or(11);
                ap(pt);
            });
            let _ = sel.add_event_listener_with_callback("change", cb.as_ref().unchecked_ref());
            cb.forget();
        }
    }

    if let Ok(btns) = d.query_selector_all("[data-font-step]") {
        for i in 0..btns.length() {
            if let Some(btn) = btns.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                let step: i32 = btn
                    .get_attribute("data-font-step")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
                let md = Closure::<dyn FnMut(MouseEvent)>::new(|e: MouseEvent| e.prevent_default());
                let _ = btn.add_event_listener_with_callback("mousedown", md.as_ref().unchecked_ref());
                md.forget();

                let ap = apply_pt.clone();
                let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_| {
                    let cur = select_val("fmt-size").parse::<u32>().unwrap_or(11);
                    let idx = FONT_SIZES.iter().position(|&n| n >= cur).unwrap_or(3) as i32;
                    let next = (idx + step).clamp(0, (FONT_SIZES.len() - 1) as i32) as usize;
                    ap(FONT_SIZES[next]);
                });
                let _ = btn.add_event_listener_with_callback("click", cb.as_ref().unchecked_ref());
                cb.forget();
            }
        }
    }

    if let Ok(btns) = d.query_selector_all(".compose-toolbar [data-cmd]") {
        for i in 0..btns.length() {
            if let Some(btn) = btns.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                let cmd = btn.get_attribute("data-cmd").unwrap_or_default();
                let val = btn.get_attribute("data-val");
                let md = Closure::<dyn FnMut(MouseEvent)>::new(|e: MouseEvent| e.prevent_default());
                let _ = btn.add_event_listener_with_callback("mousedown", md.as_ref().unchecked_ref());
                md.forget();

                let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_| {
                    if !is_html.get_untracked() {
                        return;
                    }
                    if let Some(ed) = get_el::<HtmlElement>("editor") {
                        let _ = ed.focus();
                    }
                    let _ = compose_dom::exec_cmd(&cmd, val.as_deref());
                    sync_toolbar_state(true);
                    update_html_preview();
                });
                let _ = btn.add_event_listener_with_callback("click", cb.as_ref().unchecked_ref());
                cb.forget();
            }
        }
    }

    if let Ok(btns) = d.query_selector_all(".compose-toolbar [data-style]") {
        for i in 0..btns.length() {
            if let Some(btn) = btns.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                let tag = btn.get_attribute("data-style").unwrap_or_default();
                let md = Closure::<dyn FnMut(MouseEvent)>::new(|e: MouseEvent| e.prevent_default());
                let _ = btn.add_event_listener_with_callback("mousedown", md.as_ref().unchecked_ref());
                md.forget();

                let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_| {
                    if !is_html.get_untracked() {
                        return;
                    }
                    if let Some(ed) = get_el::<HtmlElement>("editor") {
                        let _ = ed.focus();
                    }
                    let _ = compose_dom::exec_cmd("formatBlock", Some(&format!("<{tag}>")));
                    sync_toolbar_state(true);
                    update_html_preview();
                    set_status(&format!("Applied style: {}", tag.to_ascii_uppercase()));
                });
                let _ = btn.add_event_listener_with_callback("click", cb.as_ref().unchecked_ref());
                cb.forget();
            }
        }
    }

    for id in ["color-picker", "color-picker-2"] {
        if let Some(inp) = get_el::<HtmlInputElement>(id) {
            let rs = restore_sel.clone();
            let cb = Closure::<dyn FnMut(Event)>::new(move |e: Event| {
                if !is_html.get_untracked() {
                    return;
                }
                let v = e
                    .target()
                    .and_then(|t| t.dyn_into::<HtmlInputElement>().ok())
                    .map(|i| i.value())
                    .unwrap_or_default();
                set_input_val("color-picker", &v);
                set_input_val("color-picker-2", &v);
                rs();
                let _ = compose_dom::exec_cmd("foreColor", Some(&v));
                update_html_preview();
                set_status(&format!("Applied font color {v}"));
            });
            let _ = inp.add_event_listener_with_callback("input", cb.as_ref().unchecked_ref());
            cb.forget();
        }
    }

    for id in ["hl-picker", "hl-picker-2"] {
        if let Some(inp) = get_el::<HtmlInputElement>(id) {
            let rs = restore_sel.clone();
            let cb = Closure::<dyn FnMut(Event)>::new(move |e: Event| {
                if !is_html.get_untracked() {
                    return;
                }
                let v = e
                    .target()
                    .and_then(|t| t.dyn_into::<HtmlInputElement>().ok())
                    .map(|i| i.value())
                    .unwrap_or_default();
                set_input_val("hl-picker", &v);
                set_input_val("hl-picker-2", &v);
                rs();
                if !compose_dom::exec_cmd("hiliteColor", Some(&v)) {
                    let _ = compose_dom::exec_cmd("backColor", Some(&v));
                }
                update_html_preview();
                set_status(&format!("Applied highlight {v}"));
            });
            let _ = inp.add_event_listener_with_callback("input", cb.as_ref().unchecked_ref());
            cb.forget();
        }
    }

    // Insert Link, HR, Date/Time, Table, Signature, and `[data-action]` buttons
    {
        let ss = save_sel.clone();
        let rs = restore_sel.clone();
        bind_click(
            "btn-link",
            Box::new(move || {
                if !is_html.get_untracked() {
                    return;
                }
                ss();
                let Some(raw) =
                    tauri::prompt_dialog("Enter URL (https://, http://, or mailto:):", "https://")
                else {
                    return;
                };
                let url = raw.trim();
                let low = url.to_ascii_lowercase();
                if !(low.starts_with("https://")
                    || low.starts_with("http://")
                    || low.starts_with("mailto:"))
                {
                    set_status("Rejected link: only http://, https://, or mailto: allowed.");
                    return;
                }
                rs();
                let _ = compose_dom::exec_cmd("createLink", Some(url));
                set_status(&format!("Inserted link: {url}"));
                update_html_preview();
            }),
        );
    }

    {
        let rs = restore_sel.clone();
        bind_click(
            "btn-insert-hr",
            Box::new(move || {
                if !is_html.get_untracked() {
                    return;
                }
                rs();
                let _ = compose_dom::exec_cmd(
                    "insertHTML",
                    Some(
                        "<hr style=\"border:none;border-top:1px solid #c8c6c4;margin:12px 0;\"><p><br></p>",
                    ),
                );
                update_html_preview();
                set_status("Inserted horizontal line");
            }),
        );
    }

    {
        let rs = restore_sel.clone();
        bind_click(
            "btn-insert-datetime",
            Box::new(move || {
                let stamp = Date::new_0()
                    .to_locale_string("default", &JsValue::UNDEFINED)
                    .as_string()
                    .unwrap_or_default();
                if is_html.get_untracked() {
                    rs();
                    let _ = compose_dom::exec_cmd("insertText", Some(&stamp));
                    update_html_preview();
                } else if let Some(pe) = get_el::<HtmlTextAreaElement>("plain-editor") {
                    let start = pe.selection_start().ok().flatten().unwrap_or(0);
                    let end = pe.selection_end().ok().flatten().unwrap_or(start);
                    let _ = pe.set_range_text_with_start_and_end(&stamp, start, end);
                }
                set_status(&format!("Inserted date/time: {stamp}"));
            }),
        );
    }

    let insert_signature_now = {
        let rs = restore_sel.clone();
        move || {
            let sig = app_settings
                .get_untracked()
                .options
                .default_signature
                .trim()
                .to_string();
            if sig.is_empty() {
                set_status(
                    "No default signature configured — set one in File → Options → Mail → Signatures…",
                );
                return;
            }
            let rs = rs.clone();
            spawn_local(async move {
                if is_html.get_untracked() {
                    if let Ok(html) = tauri::invoke::<_, String>(
                        "build_compose_signature_html",
                        &BuildSigArgs { sig_text: sig },
                    )
                    .await
                    {
                        rs();
                        let _ = compose_dom::exec_cmd("insertHTML", Some(&html));
                        update_html_preview();
                    }
                } else if let Some(pe) = get_el::<HtmlTextAreaElement>("plain-editor") {
                    pe.set_value(&format!("{}\n\n{sig}", pe.value()));
                }
                set_status("Inserted default signature");
            });
        }
    };

    // Insert Table modal
    {
        let ss = save_sel.clone();
        bind_click(
            "btn-insert-table",
            Box::new(move || {
                if !is_html.get_untracked() {
                    return;
                }
                ss();
                set_hidden("insert-table-modal", false);
                if let Some(inp) = get_el::<HtmlInputElement>("it-cols") {
                    let _ = inp.focus();
                }
            }),
        );
    }
    bind_click("btn-it-close", Box::new(|| set_hidden("insert-table-modal", true)));
    bind_click("btn-it-cancel", Box::new(|| set_hidden("insert-table-modal", true)));
    {
        let rs = restore_sel.clone();
        bind_click(
            "btn-it-ok",
            Box::new(move || {
                let cols = input_val("it-cols").parse::<u32>().unwrap_or(3);
                let rows = input_val("it-rows").parse::<u32>().unwrap_or(3);
                let with_header = get_el::<HtmlInputElement>("it-header")
                    .map(|c| c.checked())
                    .unwrap_or(true);
                let rs = rs.clone();
                spawn_local(async move {
                    if let Ok(html) = tauri::invoke::<_, String>(
                        "build_compose_table_html",
                        &BuildTableArgs {
                            rows,
                            cols,
                            with_header,
                        },
                    )
                    .await
                    {
                        set_hidden("insert-table-modal", true);
                        rs();
                        let _ = compose_dom::exec_cmd("insertHTML", Some(&html));
                        update_html_preview();
                        set_status(&format!(
                            "Inserted {}×{} table",
                            rows.clamp(1, 20),
                            cols.clamp(1, 10)
                        ));
                    }
                });
            }),
        );
    }

    // Spelling modal buttons & interactions
    {
        let close_sp = {
            let sess_rc = Rc::clone(&spell_session);
            move || {
                {
                    let mut s = sess_rc.borrow_mut();
                    s.issues.clear();
                    s.nodes.clear();
                    s.idx = 0;
                    s.resume_send = false;
                }
                set_hidden("spelling-modal", true);
            }
        };
        bind_click("btn-sp-close", Box::new(close_sp.clone()));
        bind_click("btn-sp-cancel", Box::new(close_sp));
    }
    {
        let sess_rc = Rc::clone(&spell_session);
        let render_sp = Rc::clone(&render_spell_modal);
        bind_click(
            "btn-sp-ignore",
            Box::new(move || {
                sess_rc.borrow_mut().idx += 1;
                render_sp();
            }),
        );
    }
    {
        let sess_rc = Rc::clone(&spell_session);
        let render_sp = Rc::clone(&render_spell_modal);
        bind_click(
            "btn-sp-ignore-all",
            Box::new(move || {
                {
                    let mut s = sess_rc.borrow_mut();
                    if let Some(cur) = s.issues.get(s.idx).cloned() {
                        let key = cur.word.to_lowercase();
                        let cur_idx = s.idx;
                        if cur.kind == SpellIssueKind::Misspelling {
                            s.session_ignored.insert(key.clone());
                        }
                        let mut i = cur_idx;
                        while i < s.issues.len() {
                            if s.issues[i].kind == cur.kind
                                && s.issues[i].word.to_lowercase() == key
                            {
                                s.issues.remove(i);
                            } else {
                                i += 1;
                            }
                        }
                    }
                }
                render_sp();
            }),
        );
    }
    {
        let sess_rc = Rc::clone(&spell_session);
        let render_sp = Rc::clone(&render_spell_modal);
        bind_click(
            "btn-sp-add",
            Box::new(move || {
                let word_opt = {
                    let mut s = sess_rc.borrow_mut();
                    if let Some(cur) = s.issues.get(s.idx).cloned() {
                        let key = cur.word.to_lowercase();
                        let cur_idx = s.idx;
                        s.session_ignored.insert(key.clone());
                        let mut i = cur_idx;
                        while i < s.issues.len() {
                            if s.issues[i].kind == SpellIssueKind::Misspelling
                                && s.issues[i].word.to_lowercase() == key
                            {
                                s.issues.remove(i);
                            } else {
                                i += 1;
                            }
                        }
                        Some(cur.word)
                    } else {
                        None
                    }
                };
                if let Some(word) = word_opt {
                    let render_sp_c = Rc::clone(&render_sp);
                    spawn_local(async move {
                        match tauri::invoke::<_, bool>(
                            "add_word_to_custom_dictionary",
                            &AddCustomWordArgs { word: word.clone() },
                        )
                        .await
                        {
                            Ok(_) => set_status(&format!("Added \"{word}\" to custom dictionary.")),
                            Err(e) => set_status(&format!("Add to dictionary failed: {e}")),
                        }
                        render_sp_c();
                    });
                }
            }),
        );
    }
    {
        let sess_rc = Rc::clone(&spell_session);
        let render_sp = Rc::clone(&render_spell_modal);
        bind_click(
            "btn-sp-change",
            Box::new(move || {
                {
                    let mut s = sess_rc.borrow_mut();
                    let cur_idx = s.idx;
                    if let Some(cur) = s.issues.get(cur_idx).cloned() {
                        if cur.kind == SpellIssueKind::RepeatedWord {
                            apply_spell_replacement(&mut s, cur_idx, "", true);
                        } else {
                            let rep = input_val("sp-change-to");
                            apply_spell_replacement(&mut s, cur_idx, &rep, false);
                        }
                        s.idx += 1;
                    }
                }
                update_html_preview();
                render_sp();
            }),
        );
    }
    {
        let sess_rc = Rc::clone(&spell_session);
        let render_sp = Rc::clone(&render_spell_modal);
        bind_click(
            "btn-sp-change-all",
            Box::new(move || {
                {
                    let mut s = sess_rc.borrow_mut();
                    let cur_idx = s.idx;
                    if let Some(cur) = s.issues.get(cur_idx).cloned() {
                        let key = cur.word.to_lowercase();
                        let rep = input_val("sp-change-to");
                        let mut i = cur_idx;
                        while i < s.issues.len() {
                            if s.issues[i].kind == SpellIssueKind::Misspelling
                                && s.issues[i].word.to_lowercase() == key
                            {
                                apply_spell_replacement(&mut s, i, &rep, false);
                                s.issues.remove(i);
                            } else {
                                i += 1;
                            }
                        }
                    }
                }
                update_html_preview();
                render_sp();
            }),
        );
    }
    {
        let sess_rc = Rc::clone(&spell_session);
        let fin_send = Rc::clone(&finalize_send);
        bind_click(
            "btn-sp-send-anyway",
            Box::new(move || {
                {
                    let mut s = sess_rc.borrow_mut();
                    s.issues.clear();
                    s.nodes.clear();
                    s.idx = 0;
                    s.resume_send = false;
                }
                set_hidden("spelling-modal", true);
                fin_send();
            }),
        );
    }
    if let Some(sel) = get_el::<HtmlSelectElement>("sp-suggestions") {
        let cb_chg = Closure::<dyn FnMut(Event)>::new(move |_| {
            let v = select_val("sp-suggestions");
            if !v.is_empty() {
                set_input_val("sp-change-to", &v);
            }
        });
        let cb_dbl = Closure::<dyn FnMut(MouseEvent)>::new(move |_| {
            let v = select_val("sp-suggestions");
            if !v.is_empty() {
                set_input_val("sp-change-to", &v);
                if let Some(btn) = get_el::<HtmlElement>("btn-sp-change") {
                    btn.click();
                }
            }
        });
        let _ = sel.add_event_listener_with_callback("change", cb_chg.as_ref().unchecked_ref());
        let _ = sel.add_event_listener_with_callback("dblclick", cb_dbl.as_ref().unchecked_ref());
        cb_chg.forget();
        cb_dbl.forget();
    }

    // Shared `[data-action]` buttons
    if let Ok(btns) = d.query_selector_all("[data-action]") {
        for i in 0..btns.length() {
            if let Some(btn) = btns.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                let act = btn.get_attribute("data-action").unwrap_or_default();
                let ins_sig = insert_signature_now.clone();
                let run_sp = Rc::clone(&run_spell_check);
                let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_| match act.as_str() {
                    "attach-file" => pick_attachments(),
                    "inline-img" => {
                        if let Some(inp) = get_el::<HtmlElement>("input-img") {
                            inp.click();
                        }
                    }
                    "insert-sig" => ins_sig(),
                    "address-book" => open_select_names(RecipField::To),
                    "check-names" => {
                        spawn_local(async move {
                            let _ = run_check_names_async(true).await;
                        });
                    }
                    "spelling" => run_sp(false),
                    _ => {}
                });
                let _ = btn.add_event_listener_with_callback("click", cb.as_ref().unchecked_ref());
                cb.forget();
            }
        }
    }

    // Account change refreshes recipient directory
    if let Some(acct_sel) = get_el::<HtmlSelectElement>("f-account") {
        let cb = Closure::<dyn FnMut(Event)>::new(move |_| refresh_recipient_directory());
        let _ = acct_sel.add_event_listener_with_callback("change", cb.as_ref().unchecked_ref());
        cb.forget();
    }

    // Recipient autocomplete binding on To, Cc, Bcc
    for field in [RecipField::To, RecipField::Cc, RecipField::Bcc] {
        if let Some(inp) = get_el::<HtmlInputElement>(field.input_id()) {
            let cb_click = Closure::<dyn FnMut(MouseEvent)>::new(move |_| open_suggest_for(field));
            let _ = inp.add_event_listener_with_callback("click", cb_click.as_ref().unchecked_ref());
            cb_click.forget();

            let cb_in = Closure::<dyn FnMut(Event)>::new(move |_| open_suggest_for(field));
            let _ = inp.add_event_listener_with_callback("input", cb_in.as_ref().unchecked_ref());
            cb_in.forget();

            let cb_blur = Closure::<dyn FnMut(Event)>::new(move |_| {
                set_timeout(
                    move || {
                        if suggest.get_untracked().map(|s| s.field == field).unwrap_or(false) {
                            set_suggest.set(None);
                        }
                    },
                    std::time::Duration::from_millis(120),
                );
            });
            let _ = inp.add_event_listener_with_callback("blur", cb_blur.as_ref().unchecked_ref());
            cb_blur.forget();

            let cb_kd = Closure::<dyn FnMut(KeyboardEvent)>::new(move |e: KeyboardEvent| {
                let st_opt = suggest.get_untracked();
                let is_open = st_opt.as_ref().map(|s| s.field == field).unwrap_or(false);
                if !is_open {
                    if e.key() == "ArrowDown" {
                        open_suggest_for(field);
                    }
                    return;
                }
                let st = st_opt.unwrap();
                match e.key().as_str() {
                    "ArrowDown" => {
                        e.prevent_default();
                        let max_i = (st.items.len() as i32) - 1;
                        set_suggest.update(|s| {
                            if let Some(p) = s.as_mut() {
                                p.active_index = (p.active_index + 1).min(max_i);
                            }
                        });
                    }
                    "ArrowUp" => {
                        e.prevent_default();
                        set_suggest.update(|s| {
                            if let Some(p) = s.as_mut() {
                                p.active_index = (p.active_index - 1).max(0);
                            }
                        });
                    }
                    "Escape" => {
                        e.prevent_default();
                        set_suggest.set(None);
                    }
                    "Enter" | "Tab" if st.active_index >= 0 => {
                        if let Some(entry) = st.items.get(st.active_index as usize) {
                            e.prevent_default();
                            accept_suggest_item(field, entry.address.clone());
                        }
                    }
                    _ => {}
                }
            });
            let _ = inp.add_event_listener_with_callback("keydown", cb_kd.as_ref().unchecked_ref());
            cb_kd.forget();
        }
    }

    // Select Names & Check Names modal controls
    bind_click("btn-pick-to", Box::new(move || open_select_names(RecipField::To)));
    bind_click("btn-pick-cc", Box::new(move || open_select_names(RecipField::Cc)));
    bind_click("btn-pick-bcc", Box::new(move || open_select_names(RecipField::Bcc)));
    bind_click(
        "btn-sn-clear",
        Box::new(move || {
            set_input_val("sn-search", "");
            render_sn_list();
            if let Some(inp) = get_el::<HtmlInputElement>("sn-search") {
                let _ = inp.focus();
            }
        }),
    );
    if let Some(sn_s) = get_el::<HtmlInputElement>("sn-search") {
        let cb = Closure::<dyn FnMut(Event)>::new(move |_| render_sn_list());
        let _ = sn_s.add_event_listener_with_callback("input", cb.as_ref().unchecked_ref());
        cb.forget();
    }
    if let Some(sn_b) = get_el::<HtmlSelectElement>("sn-book") {
        let cb = Closure::<dyn FnMut(Event)>::new(move |_| render_sn_list());
        let _ = sn_b.add_event_listener_with_callback("change", cb.as_ref().unchecked_ref());
        cb.forget();
    }
    if let Ok(radios) = d.query_selector_all("input[name=\"sn-mode\"]") {
        for i in 0..radios.length() {
            if let Some(r) = radios.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                let cb = Closure::<dyn FnMut(Event)>::new(move |_| render_sn_list());
                let _ = r.add_event_listener_with_callback("change", cb.as_ref().unchecked_ref());
                cb.forget();
            }
        }
    }
    if let Ok(add_btns) = d.query_selector_all(".sn-add-btn") {
        for i in 0..add_btns.length() {
            if let Some(b) = add_btns.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                let target = match b.get_attribute("data-sn-target").as_deref() {
                    Some("cc") => RecipField::Cc,
                    Some("bcc") => RecipField::Bcc,
                    _ => RecipField::To,
                };
                let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_| add_selected_names_to(target));
                let _ = b.add_event_listener_with_callback("click", cb.as_ref().unchecked_ref());
                cb.forget();
            }
        }
    }
    if let Some(sn_l) = get_el::<Element>("sn-list") {
        let cb = Closure::<dyn FnMut(KeyboardEvent)>::new(move |e: KeyboardEvent| {
            if e.key() == "Enter" {
                e.prevent_default();
                add_selected_names_to(sn_opened_for.get_untracked());
            }
        });
        let _ = sn_l.add_event_listener_with_callback("keydown", cb.as_ref().unchecked_ref());
        cb.forget();
    }
    bind_click("btn-sn-close", Box::new(|| set_hidden("select-names-modal", true)));
    bind_click("btn-sn-cancel", Box::new(|| set_hidden("select-names-modal", true)));
    bind_click(
        "btn-sn-ok",
        Box::new(move || {
            let bcc_v = input_val("sn-bcc");
            set_input_val("f-to", &input_val("sn-to"));
            set_input_val("f-cc", &input_val("sn-cc"));
            set_input_val("f-bcc", &bcc_v);
            if !bcc_v.trim().is_empty() {
                set_bcc_visible(true, false);
            }
            set_hidden("select-names-modal", true);
            set_status("Updated recipients from Address Book");
        }),
    );
    bind_click("btn-cn-close", Box::new(|| set_hidden("check-names-modal", true)));
    bind_click("btn-cn-done", Box::new(|| set_hidden("check-names-modal", true)));
    bind_click(
        "btn-cn-addrbook",
        Box::new(move || {
            set_hidden("check-names-modal", true);
            open_select_names(RecipField::To);
        }),
    );

    // Document selectionchange & global keyboard shortcuts (Esc, Ctrl+K, Ctrl+S, Ctrl+Enter)
    {
        let ss = save_sel.clone();
        let cb_sc = Closure::<dyn FnMut(Event)>::new(move |_| {
            if let (Some(active), Some(ed)) = (doc().active_element(), get_el::<Element>("editor")) {
                if active == ed {
                    ss();
                    sync_toolbar_state(is_html.get_untracked());
                }
            }
        });
        let _ = d.add_event_listener_with_callback("selectionchange", cb_sc.as_ref().unchecked_ref());
        cb_sc.forget();

        let dr = destroy_resizer.clone();
        let sv = save_draft_action.clone();
        let sn = send_action.clone();
        let sn_alt = send_action.clone();
        let ap_kd = apply_pt.clone();
        let sp_kd = Rc::clone(&run_spell_check);
        let sp_sess_esc = Rc::clone(&spell_session);
        let cb_kd = Closure::<dyn FnMut(KeyboardEvent)>::new(move |e: KeyboardEvent| {
            let key = e.key();
            let no_modal = is_hidden("select-names-modal")
                && is_hidden("check-names-modal")
                && is_hidden("insert-table-modal")
                && is_hidden("spelling-modal");
            // F7: Check Spelling (Classic Outlook).
            if key == "F7" && !e.ctrl_key() && !e.alt_key() && !e.meta_key() && no_modal {
                e.prevent_default();
                sp_kd(false);
                return;
            }
            // Alt+S: Send (Outlook). Works from any field, like the Send button.
            if e.alt_key() && !e.ctrl_key() && key.eq_ignore_ascii_case("s") && no_modal {
                e.prevent_default();
                sn_alt();
                return;
            }
            if (e.ctrl_key() || e.meta_key()) && e.shift_key() {
                // Ctrl+Shift+B: Address Book (Select Names) for To.
                if key.eq_ignore_ascii_case("b") {
                    e.prevent_default();
                    if let Some(el) = get_el::<HtmlElement>("btn-pick-to") {
                        el.click();
                    }
                    return;
                }
                // Ctrl+Shift+> / Ctrl+Shift+<: grow / shrink font to the next standard size.
                if matches!(key.as_str(), ">" | "<" | "." | ",") {
                    e.prevent_default();
                    let step: i32 = if matches!(key.as_str(), ">" | ".") { 1 } else { -1 };
                    let cur = select_val("fmt-size").parse::<u32>().unwrap_or(11);
                    let idx = FONT_SIZES.iter().position(|&n| n >= cur).unwrap_or(3) as i32;
                    let next = FONT_SIZES[(idx + step).clamp(0, (FONT_SIZES.len() - 1) as i32) as usize];
                    ap_kd(next);
                    return;
                }
            }
            if key == "Escape" {
                dr();
                if suggest.get_untracked().is_some() {
                    set_suggest.set(None);
                    return;
                }
                set_hidden("select-names-modal", true);
                set_hidden("check-names-modal", true);
                set_hidden("insert-table-modal", true);
                if !is_hidden("spelling-modal") {
                    {
                        let mut s = sp_sess_esc.borrow_mut();
                        s.issues.clear();
                        s.nodes.clear();
                        s.idx = 0;
                        s.resume_send = false;
                    }
                    set_hidden("spelling-modal", true);
                }
                return;
            }
            if e.ctrl_key() || e.meta_key() {
                let low = key.to_ascii_lowercase();
                if low == "k" {
                    e.prevent_default();
                    spawn_local(async move {
                        let _ = run_check_names_async(true).await;
                    });
                } else if low == "s" {
                    e.prevent_default();
                    sv();
                } else if key == "Enter"
                    && app_settings.get_untracked().options.ctrl_enter_sends
                    && no_modal
                {
                    e.prevent_default();
                    sn();
                }
            }
        });
        let _ = d.add_event_listener_with_callback("keydown", cb_kd.as_ref().unchecked_ref());
        cb_kd.forget();
    }

    // Window resize + drag-and-drop file attachments (DOM + Tauri native drop)
    if let Some(win) = web_sys::window() {
        let pr = position_resizer.clone();
        let cb_rs = Closure::<dyn FnMut(Event)>::new(move |_| {
            pr();
            set_suggest.set(None);
        });
        let _ = win.add_event_listener_with_callback("resize", cb_rs.as_ref().unchecked_ref());
        cb_rs.forget();

        let drag_depth = Rc::new(RefCell::new(0i32));
        let dd1 = Rc::clone(&drag_depth);
        let on_de = Closure::<dyn FnMut(DragEvent)>::new(move |e: DragEvent| {
            let has_files = e
                .data_transfer()
                .map(|dt| dt.types().iter().any(|v| v.as_string().as_deref() == Some("Files")))
                .unwrap_or(false);
            if has_files {
                *dd1.borrow_mut() += 1;
                set_hidden("compose-drop-overlay", false);
            }
        });
        let on_do = Closure::<dyn FnMut(DragEvent)>::new(|e: DragEvent| {
            if let Some(dt) = e.data_transfer() {
                let has_files = dt
                    .types()
                    .iter()
                    .any(|v| v.as_string().as_deref() == Some("Files"));
                if has_files {
                    e.prevent_default();
                    dt.set_drop_effect("copy");
                }
            }
        });
        let dd2 = Rc::clone(&drag_depth);
        let on_dl = Closure::<dyn FnMut(DragEvent)>::new(move |_| {
            let mut d_ref = dd2.borrow_mut();
            *d_ref = (*d_ref - 1).max(0);
            if *d_ref == 0 {
                set_hidden("compose-drop-overlay", true);
            }
        });
        let dd3 = Rc::clone(&drag_depth);
        let on_drop = Closure::<dyn FnMut(DragEvent)>::new(move |e: DragEvent| {
            *dd3.borrow_mut() = 0;
            set_hidden("compose-drop-overlay", true);
            if let Some(fl) = e.data_transfer().and_then(|dt| dt.files()) {
                let mut files = Vec::new();
                for i in 0..fl.length() {
                    if let Some(f) = fl.get(i) {
                        files.push(f);
                    }
                }
                if !files.is_empty() {
                    e.prevent_default();
                    attach_web_files(files);
                }
            }
        });
        let _ = win.add_event_listener_with_callback("dragenter", on_de.as_ref().unchecked_ref());
        let _ = win.add_event_listener_with_callback("dragover", on_do.as_ref().unchecked_ref());
        let _ = win.add_event_listener_with_callback("dragleave", on_dl.as_ref().unchecked_ref());
        let _ = win.add_event_listener_with_callback("drop", on_drop.as_ref().unchecked_ref());
        on_de.forget();
        on_do.forget();
        on_dl.forget();
        on_drop.forget();
    }

    // Tauri native drag-and-drop listeners
    spawn_local(async move {
        let _ = tauri::listen_forever("tauri://drag-enter", |_| {
            set_hidden("compose-drop-overlay", false);
        })
        .await;
        let _ = tauri::listen_forever("tauri://drag-leave", |_| {
            set_hidden("compose-drop-overlay", true);
        })
        .await;
        let _ = tauri::listen_forever("tauri://drag-drop", move |ev| {
            set_hidden("compose-drop-overlay", true);
            if let Some(paths) = tauri::decode_event_payload::<Vec<String>>(&ev) {
                attach_file_paths(paths);
            } else if let Some(obj) = tauri::decode_event_payload::<DragDropPayload>(&ev) {
                attach_file_paths(obj.paths);
            }
        })
        .await;
    });

    // ==================== INITIAL BOOT (ACCOUNTS, SETTINGS, DRAFT / REPLY / FORWARD) ====================
    {
        let set_body_format = set_body_format.clone();
        spawn_local(async move {
            let search = web_sys::window()
                .and_then(|w| w.location().search().ok())
                .unwrap_or_default();
            let params = web_sys::UrlSearchParams::new_with_str(&search).ok();
            let store_param = params
                .as_ref()
                .and_then(|p| p.get("store"))
                .filter(|s| !s.is_empty());
            set_compose_store_id.set(store_param.clone());

            let settings = tauri::invoke_no_args::<ComposeAppSettings>("get_settings")
                .await
                .unwrap_or_default();
            apply_spellcheck_attr(settings.options.spell_check_as_you_type);
            set_app_settings.set(settings.clone());

            // Populate From accounts dropdown
            if let Ok(accounts) = tauri::invoke_no_args::<Vec<AccountSummary>>("list_accounts").await {
                if let Some(sel) = get_el::<HtmlSelectElement>("f-account") {
                    for acct in &accounts {
                        if let Ok(opt) = doc().create_element("option") {
                            let _ = opt.set_attribute("value", &acct.id);
                            let prov = match acct.provider.as_str() {
                                "google" => "Gmail",
                                "microsoft" => "Microsoft",
                                other => other,
                            };
                            let name = acct.display_name.trim();
                            let email = acct.email.trim();
                            let label = if !name.is_empty() && !name.eq_ignore_ascii_case(email) {
                                format!("{name} <{email}> ({prov})")
                            } else {
                                format!("{email} ({prov})")
                            };
                            opt.set_text_content(Some(&label));
                            let _ = sel.append_child(&opt);
                        }
                    }
                    let mut chosen: Option<String> = None;
                    if let Some(pref) = store_param.as_deref().and_then(|s| s.strip_prefix("acct:")) {
                        if accounts.iter().any(|a| a.id == pref) {
                            chosen = Some(pref.to_string());
                        }
                    }
                    if chosen.is_none() && !accounts.is_empty() {
                        chosen = Some(accounts[0].id.clone());
                    }
                    if settings.options.always_use_default_account {
                        if let Some(def_id) = settings.default_account_id.as_deref() {
                            if accounts.iter().any(|a| a.id == def_id) {
                                chosen = Some(def_id.to_string());
                            }
                        }
                    }
                    if let Some(id) = chosen {
                        sel.set_value(&id);
                    }
                }
            }

            // Default importance
            if settings.options.default_importance == "High" {
                apply_importance("high");
            } else if settings.options.default_importance == "Low" {
                apply_importance("low");
            }

            refresh_recipient_directory();

            let sig_html = if !settings.options.default_signature.trim().is_empty() {
                tauri::invoke::<_, String>(
                    "build_compose_signature_html",
                    &BuildSigArgs {
                        sig_text: settings.options.default_signature.clone(),
                    },
                )
                .await
                .unwrap_or_default()
            } else {
                String::new()
            };

            if let Some(draft_nid) = params
                .as_ref()
                .and_then(|p| p.get("draft"))
                .and_then(|s| s.parse::<u32>().ok())
            {
                match tauri::invoke::<_, DraftComposeData>(
                    "load_draft_for_compose",
                    &LoadDraftArgs {
                        store_id: store_param,
                        msg_nid: draft_nid,
                    },
                )
                .await
                {
                    Ok(draft) => {
                        set_editing_draft_nid.set(draft.nid);
                        set_server_draft_id.set(draft.server_draft_id);
                        set_input_val("f-to", &draft.to);
                        set_input_val("f-cc", &draft.cc);
                        set_input_val("f-bcc", &draft.bcc);
                        if !draft.bcc.trim().is_empty() {
                            set_bcc_visible(true, false);
                        }
                        set_input_val("f-subject", &draft.subject);
                        if let Some(ed) = get_el::<HtmlElement>("editor") {
                            ed.set_inner_html(if draft.html.is_empty() {
                                "<p><br></p>"
                            } else {
                                &draft.html
                            });
                        }
                        let n_atts = draft.attachments.len();
                        set_attachments.set(draft.attachments);
                        set_status(&format!(
                            "Loaded draft ({n_atts} attachment{}) — click any inline image to resize.",
                            if n_atts == 1 { "" } else { "s" }
                        ));
                        update_html_preview();
                    }
                    Err(e) => set_status(&format!("Failed loading draft: {e}")),
                }
                return;
            }

            if let (Some(mode), Some(src_nid)) = (
                params.as_ref().and_then(|p| p.get("mode")),
                params
                    .as_ref()
                    .and_then(|p| p.get("source"))
                    .and_then(|s| s.parse::<u32>().ok()),
            ) {
                match tauri::invoke::<_, DraftComposeData>(
                    "load_reply_forward_data",
                    &LoadReplyForwardArgs {
                        store_id: store_param,
                        msg_nid: src_nid,
                        mode: mode.clone(),
                    },
                )
                .await
                {
                    Ok(prefill) => {
                        set_input_val("f-to", &prefill.to);
                        set_input_val("f-cc", &prefill.cc);
                        set_input_val("f-bcc", &prefill.bcc);
                        if !prefill.bcc.trim().is_empty() {
                            set_bcc_visible(true, false);
                        }
                        set_input_val("f-subject", &prefill.subject);
                        set_in_reply_to.set(prefill.in_reply_to);
                        set_references.set(prefill.references);
                        let n_atts = prefill.attachments.len();
                        set_attachments.set(prefill.attachments);

                        let policy = if mode == "forward" {
                            &settings.options.when_forwarding
                        } else {
                            &settings.options.when_replying
                        };
                        let body_html = if policy == "Don't include original message" {
                            format!("<div><br></div>{sig_html}")
                        } else {
                            let prefix = if sig_html.is_empty() {
                                String::new()
                            } else {
                                format!("<div><br></div>{sig_html}")
                            };
                            let quoted = if prefill.html.is_empty() {
                                "<div><br></div>"
                            } else {
                                prefill.html.as_str()
                            };
                            format!("{prefix}{quoted}")
                        };
                        if let Some(ed) = get_el::<HtmlElement>("editor") {
                            ed.set_inner_html(&body_html);
                        }
                        if mode == "forward" {
                            if let Some(inp) = get_el::<HtmlInputElement>("f-to") {
                                let _ = inp.focus();
                            }
                        } else if let Some(ed) = get_el::<HtmlElement>("editor") {
                            let _ = ed.focus();
                        }
                        let att_note = if n_atts > 0 {
                            format!(" with {n_atts} preserved attachment(s)")
                        } else {
                            String::new()
                        };
                        set_status(&format!("Prepared {mode}{att_note}."));
                        update_html_preview();
                    }
                    Err(e) => set_status(&format!("Failed loading {mode}: {e}")),
                }
                return;
            }

            if settings.options.compose_format == "Plain Text" {
                set_body_format(false);
                if !settings.options.default_signature.trim().is_empty() {
                    if let Some(pe) = get_el::<HtmlTextAreaElement>("plain-editor") {
                        pe.set_value(&format!("\n\n{}", settings.options.default_signature.trim()));
                    }
                }
            } else if !sig_html.is_empty() {
                if let Some(ed) = get_el::<HtmlElement>("editor") {
                    ed.set_inner_html(&format!("<div><br></div>{sig_html}"));
                    update_html_preview();
                }
            }

            if let Some(to_param) = params.as_ref().and_then(|p| p.get("to")) {
                if !to_param.trim().is_empty() {
                    set_input_val("f-to", to_param.trim());
                    if let Some(inp) = get_el::<HtmlInputElement>("f-subject") {
                        let _ = inp.focus();
                    }
                }
            }
        });
    }

    // Reactive Inline Image Resizer overlay rendered into `overlay_host`
    let selected_img_sv = StoredValue::new_local(Rc::clone(&selected_img));
    let apply_w_sv = StoredValue::new_local(apply_image_width.clone());

    view! {
        {move || resizer_box.get().map(|b| {
            let st = format!(
                "left:{}px;top:{}px;width:{}px;height:{}px;",
                b.left, b.top, b.width, b.height
            );
            let dim_label = format!("{}×{}px", b.width.round() as i32, b.height.round() as i32);

            view! {
                <div class="img-resizer" style=st>
                    <div class="img-resize-bar">
                        <span style="margin-right:4px;">{dim_label}</span>
                        {[25u32, 50, 75, 100].into_iter().map(|pct| {
                            view! {
                                <button
                                    type="button"
                                    on:mousedown=move |e: ev::MouseEvent| e.prevent_default()
                                    on:click=move |e: ev::MouseEvent| {
                                        e.stop_propagation();
                                        let img_opt = selected_img_sv.with_value(|rc| rc.borrow().clone());
                                        if let Some(img) = img_opt {
                                            let nat_w = img.natural_width() as f64;
                                            let base_w = if nat_w > 0.0 {
                                                nat_w
                                            } else {
                                                let r = img.get_bounding_client_rect().width();
                                                if r > 0.0 { r } else { 400.0 }
                                            };
                                            let max_ed_w = get_el::<HtmlElement>("editor")
                                                .map(|ed| (ed.client_width() as f64 - 40.0).max(120.0))
                                                .unwrap_or(600.0);
                                            let target = if pct == 100 {
                                                base_w.min(max_ed_w)
                                            } else {
                                                (base_w * (pct as f64)) / 100.0
                                            };
                                            apply_w_sv.with_value(|aw| aw(&img, target));
                                        }
                                    }
                                >
                                    {format!("{pct}%")}
                                </button>
                            }
                        }).collect_view()}
                    </div>
                    <div
                        class="img-resize-handle"
                        title="Drag to resize image"
                        on:pointerdown=move |e: ev::PointerEvent| {
                            e.prevent_default();
                            e.stop_propagation();
                            let Some(img) = selected_img_sv.with_value(|rc| rc.borrow().clone()) else {
                                return;
                            };
                            let start_x = e.client_x() as f64;
                            let start_w = img.get_bounding_client_rect().width();
                            let Some(win) = web_sys::window() else {
                                return;
                            };
                            let img_mv = img.clone();
                            let on_move = Rc::new(RefCell::new(None::<Closure<dyn FnMut(web_sys::PointerEvent)>>));
                            let on_up = Rc::new(RefCell::new(None::<Closure<dyn FnMut(web_sys::PointerEvent)>>));

                            let mv_cb = Closure::<dyn FnMut(web_sys::PointerEvent)>::new(move |me: web_sys::PointerEvent| {
                                apply_w_sv.with_value(|aw| aw(&img_mv, start_w + (me.client_x() as f64 - start_x)));
                            });
                            let win_up = win.clone();
                            let mv_ref = Rc::clone(&on_move);
                            let up_ref = Rc::clone(&on_up);
                            let up_cb = Closure::<dyn FnMut(web_sys::PointerEvent)>::new(move |_| {
                                if let Some(ref m) = *mv_ref.borrow() {
                                    let _ = win_up.remove_event_listener_with_callback("pointermove", m.as_ref().unchecked_ref());
                                }
                                if let Some(ref u) = *up_ref.borrow() {
                                    let _ = win_up.remove_event_listener_with_callback("pointerup", u.as_ref().unchecked_ref());
                                }
                                *mv_ref.borrow_mut() = None;
                                *up_ref.borrow_mut() = None;
                            });
                            let _ = win.add_event_listener_with_callback("pointermove", mv_cb.as_ref().unchecked_ref());
                            let _ = win.add_event_listener_with_callback("pointerup", up_cb.as_ref().unchecked_ref());
                            *on_move.borrow_mut() = Some(mv_cb);
                            *on_up.borrow_mut() = Some(up_cb);
                        }
                    ></div>
                </div>
            }
        })}
    }
}
