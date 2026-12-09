//! Leptos (CSR) Rust-WASM UI for the OpenOutlookRust popout Message Reader window.
//!
//! Replaces `apps/desktop/frontend/reader.js` (208 lines) and `email-links.js`
//! inside `reader.html` with compiled Rust/WASM.

use leptos::ev;
use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::{Deserialize, Serialize};
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;

use crate::tauri;

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct AttachmentInfo {
    #[serde(default)]
    index: u32,
    #[serde(default)]
    filename: String,
    #[serde(default)]
    hidden: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
struct SanitizeStats {
    #[serde(default)]
    remote_images_blocked: usize,
    #[serde(default)]
    phishing_warning: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct RenderedMessage {
    #[serde(default)]
    subject: String,
    #[serde(default)]
    from_display: String,
    #[serde(default)]
    avatar_initials: String,
    #[serde(default)]
    avatar_color: String,
    #[serde(default)]
    formatted_date: String,
    #[serde(default)]
    to: String,
    #[serde(default)]
    sent_iso: Option<String>,
    #[serde(default)]
    received_iso: Option<String>,
    #[serde(default)]
    attachments: Vec<AttachmentInfo>,
    #[serde(default)]
    attachment_size_texts: Vec<String>,
    #[serde(default)]
    safe_html: String,
    #[serde(default)]
    plain_text: String,
    #[serde(default)]
    stats: SanitizeStats,
    #[serde(default)]
    remote_loaded: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ReadMessageArgs {
    store_id: Option<String>,
    msg_nid: u32,
    load_external: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct OpenComposeArgs {
    store_id: Option<String>,
    draft_nid: Option<u32>,
    mode: Option<String>,
    source_nid: Option<u32>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DeleteMessagesArgs {
    store_id: Option<String>,
    msg_nids: Vec<u32>,
    permanent: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SaveAttachmentArgs {
    store_id: Option<String>,
    msg_nid: u32,
    att_index: u32,
    dest_path: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct OpenAttachmentArgs {
    store_id: Option<String>,
    msg_nid: u32,
    att_index: u32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ExportEmlArgs {
    store_id: Option<String>,
    msg_nid: u32,
    dest_path: String,
}

#[derive(Debug, Clone)]
struct AttPopupState {
    att_index: u32,
    filename: String,
    left: f64,
    top: f64,
}

fn parse_query_params() -> (Option<String>, Option<u32>) {
    let search = web_sys::window()
        .and_then(|w| w.location().search().ok())
        .unwrap_or_default();
    let Ok(params) = web_sys::UrlSearchParams::new_with_str(&search) else {
        return (None, None);
    };
    let store = params.get("store").filter(|s| !s.is_empty());
    let nid = params.get("nid").and_then(|s| s.parse::<u32>().ok());
    (store, nid)
}

fn sanitize_eml_filename(subject: &str) -> String {
    let base = if subject.trim().is_empty() {
        "message"
    } else {
        subject
    };
    let mut out = String::with_capacity(base.len().min(60));
    let mut prev_underscore = false;
    for ch in base.chars() {
        if out.len() >= 60 {
            break;
        }
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
            out.push(ch);
            prev_underscore = false;
        } else if !prev_underscore {
            out.push('_');
            prev_underscore = true;
        }
    }
    if out.is_empty() {
        "message.eml".to_string()
    } else {
        format!("{out}.eml")
    }
}

#[component]
fn ReaderApp() -> impl IntoView {
    let (store_id, msg_nid) = parse_query_params();
    let store_id_stored = StoredValue::new(store_id.clone());

    let (msg, set_msg) = signal(Option::<RenderedMessage>::None);
    let (show_plain, set_show_plain) = signal(false);
    let (status_text, set_status_text) = signal("Loading message…".to_string());
    let (popup, set_popup) = signal(Option::<AttPopupState>::None);

    let frame_ref = NodeRef::<html::Iframe>::new();

    tauri::init_theme_sync();

    // Wire Escape to close window & document click to dismiss attachment popup.
    if let Some(doc) = web_sys::window().and_then(|w| w.document()) {
        let on_keydown = Closure::<dyn FnMut(web_sys::KeyboardEvent)>::new(
            move |ev: web_sys::KeyboardEvent| {
                let key = ev.key();
                let lower = key.to_ascii_lowercase();
                let ctrl = ev.ctrl_key() || ev.meta_key();
                let shift = ev.shift_key();
                // Each shortcut clicks the matching ribbon button so both paths stay identical.
                let target = if key == "Escape" {
                    tauri::close_window_graceful();
                    return;
                } else if ctrl && lower == "r" {
                    Some(if shift { "r-reply-all" } else { "r-reply" })
                } else if ctrl && !shift && lower == "f" {
                    Some("r-forward")
                } else if (key == "Delete" && !shift) || (ctrl && !shift && lower == "d") {
                    Some("r-delete")
                } else if key == "F12" {
                    Some("r-export-eml")
                } else if ctrl && !shift && lower == "p" {
                    ev.prevent_default();
                    if let Some(w) = web_sys::window() {
                        let _ = w.print();
                    }
                    return;
                } else {
                    None
                };
                if let Some(id) = target {
                    ev.prevent_default();
                    if let Some(el) = web_sys::window()
                        .and_then(|w| w.document())
                        .and_then(|d| d.get_element_by_id(id))
                        .and_then(|el| el.dyn_into::<web_sys::HtmlElement>().ok())
                    {
                        el.click();
                    }
                }
            },
        );
        let _ = doc.add_event_listener_with_callback("keydown", on_keydown.as_ref().unchecked_ref());
        on_keydown.forget();

        let on_doc_click = Closure::<dyn FnMut(web_sys::MouseEvent)>::new(
            move |_ev: web_sys::MouseEvent| {
                if popup.get_untracked().is_some() {
                    set_popup.set(None);
                }
            },
        );
        let _ = doc.add_event_listener_with_callback("click", on_doc_click.as_ref().unchecked_ref());
        on_doc_click.forget();
    }

    // Wire sandboxed iframe link click bridge once mounted.
    Effect::new(move |_| {
        if let Some(iframe) = frame_ref.get() {
            let sid = store_id_stored.get_value();
            tauri::wire_email_frame_links(&iframe, sid);
        }
    });

    // Keep iframe srcdoc updated whenever message or plain-text mode changes.
    Effect::new(move |_| {
        let m = msg.get();
        let plain = show_plain.get();
        if let (Some(rendered), Some(iframe)) = (m, frame_ref.get()) {
            if !plain {
                iframe.set_srcdoc(&rendered.safe_html);
            }
        }
    });

    let load_message = move |load_external: bool| {
        let Some(nid) = msg_nid else {
            set_status_text.set("Invalid message ID.".to_string());
            return;
        };
        let sid = store_id_stored.get_value();
        spawn_local(async move {
            match tauri::invoke::<_, RenderedMessage>(
                "read_message",
                &ReadMessageArgs {
                    store_id: sid,
                    msg_nid: nid,
                    load_external,
                },
            )
            .await
            {
                Ok(rendered) => {
                    let title_subj = if rendered.subject.is_empty() {
                        "Message"
                    } else {
                        rendered.subject.as_str()
                    };
                    tauri::set_document_title(&format!("{title_subj} — OpenOutlook"));
                    set_msg.set(Some(rendered));
                    set_status_text.set("Ready".to_string());
                }
                Err(e) => {
                    set_status_text.set(format!("Failed loading message: {e}"));
                }
            }
        });
    };

    load_message(false);

    let open_compose_mode = move |mode: &'static str| {
        let Some(nid) = msg_nid else {
            return;
        };
        let sid = store_id_stored.get_value();
        spawn_local(async move {
            let _ = tauri::invoke_unit(
                "open_compose_window",
                &OpenComposeArgs {
                    store_id: sid,
                    draft_nid: None,
                    mode: Some(mode.to_string()),
                    source_nid: Some(nid),
                },
            )
            .await;
        });
    };

    let on_delete = move |_| {
        let Some(nid) = msg_nid else {
            return;
        };
        let sid = store_id_stored.get_value();
        spawn_local(async move {
            match tauri::invoke_unit(
                "delete_messages",
                &DeleteMessagesArgs {
                    store_id: sid,
                    msg_nids: vec![nid],
                    permanent: false,
                },
            )
            .await
            {
                Ok(()) => tauri::close_window_graceful(),
                Err(e) => set_status_text.set(format!("Delete failed: {e}")),
            }
        });
    };

    let on_export_eml = move |_| {
        let Some(nid) = msg_nid else {
            return;
        };
        let sid = store_id_stored.get_value();
        let default_name = sanitize_eml_filename(
            msg.get_untracked()
                .as_ref()
                .map(|m| m.subject.as_str())
                .unwrap_or("message"),
        );
        spawn_local(async move {
            let opts = tauri::SaveDialogOptions {
                default_path: &default_name,
                title: "Export Message as EML",
                filters: Some(vec![tauri::SaveDialogFilter {
                    name: "Email Message",
                    extensions: vec!["eml"],
                }]),
            };
            match tauri::dialog_save(&opts).await {
                Ok(Some(dest)) => {
                    match tauri::invoke::<_, String>(
                        "export_message_eml",
                        &ExportEmlArgs {
                            store_id: sid,
                            msg_nid: nid,
                            dest_path: dest,
                        },
                    )
                    .await
                    {
                        Ok(res) => set_status_text.set(res),
                        Err(e) => set_status_text.set(format!("Export failed: {e}")),
                    }
                }
                Ok(None) => {}
                Err(e) => set_status_text.set(format!("Export failed: {e}")),
            }
        });
    };

    let on_save_attachment = move |att_index: u32, filename: String| {
        let Some(nid) = msg_nid else {
            return;
        };
        let sid = store_id_stored.get_value();
        set_popup.set(None);
        spawn_local(async move {
            let opts = tauri::SaveDialogOptions {
                default_path: &filename,
                title: "Save Attachment",
                filters: None,
            };
            match tauri::dialog_save(&opts).await {
                Ok(Some(dest)) => {
                    match tauri::invoke::<_, String>(
                        "save_attachment",
                        &SaveAttachmentArgs {
                            store_id: sid,
                            msg_nid: nid,
                            att_index,
                            dest_path: dest,
                        },
                    )
                    .await
                    {
                        Ok(res) => set_status_text.set(res),
                        Err(e) => set_status_text.set(e),
                    }
                }
                Ok(None) => {}
                Err(e) => set_status_text.set(e),
            }
        });
    };

    let on_open_attachment = move |att_index: u32| {
        let Some(nid) = msg_nid else {
            return;
        };
        let sid = store_id_stored.get_value();
        set_popup.set(None);
        spawn_local(async move {
            match tauri::invoke::<_, String>(
                "open_attachment",
                &OpenAttachmentArgs {
                    store_id: sid,
                    msg_nid: nid,
                    att_index,
                },
            )
            .await
            {
                Ok(res) => set_status_text.set(res),
                Err(e) => set_status_text.set(e),
            }
        });
    };

    let visible_attachments = Memo::new(move |_| {
        let Some(m) = msg.get() else {
            return Vec::new();
        };
        m.attachments
            .into_iter()
            .enumerate()
            .filter(|(_, a)| !a.hidden)
            .map(|(idx, a)| {
                let sz = m
                    .attachment_size_texts
                    .get(idx)
                    .cloned()
                    .unwrap_or_default();
                (a, sz)
            })
            .collect::<Vec<_>>()
    });

    let phish_warning = Memo::new(move |_| {
        msg.get()
            .and_then(|m| m.stats.phishing_warning)
            .filter(|s| !s.is_empty())
    });

    let blocked_images_text = Memo::new(move |_| {
        let m = msg.get()?;
        if m.stats.remote_images_blocked > 0 && !m.remote_loaded {
            Some(format!(
                "To help protect your privacy, {} external image(s) were blocked.",
                m.stats.remote_images_blocked
            ))
        } else {
            None
        }
    });

    view! {
        <section class="ribbon-shell" aria-label="Message Ribbon" style="padding-top:4px;">
            <div class="ribbon-tabs">
                <button class="ribbon-tab active" type="button">"Message"</button>
            </div>

            <div class="ribbon-card">
                <div class="ribbon-panel">
                    <div class="ribbon-group">
                        <div class="ribbon-group-body">
                            <button id="r-reply" class="rib-lg" type="button" title="Reply (Ctrl+R)" on:click=move |_| open_compose_mode("reply")>
                                <svg class="ic ic-lg ic-purple" viewBox="0 0 24 24"><polyline points="9 17 4 12 9 7"/><path d="M20 18v-2a4 4 0 0 0-4-4H4"/></svg>
                                <span>"Reply"</span>
                            </button>
                            <button id="r-reply-all" class="rib-lg" type="button" title="Reply All (Ctrl+Shift+R)" on:click=move |_| open_compose_mode("reply_all")>
                                <svg class="ic ic-lg ic-purple" viewBox="0 0 24 24"><polyline points="7 17 2 12 7 7"/><polyline points="13 17 8 12 13 7"/><path d="M22 18v-2a4 4 0 0 0-4-4H8"/></svg>
                                <span>"Reply All"</span>
                            </button>
                            <button id="r-forward" class="rib-lg" type="button" title="Forward (Ctrl+F)" on:click=move |_| open_compose_mode("forward")>
                                <svg class="ic ic-lg ic-blue" viewBox="0 0 24 24"><polyline points="15 17 20 12 15 7"/><path d="M4 18v-2a4 4 0 0 1 4-4h12"/></svg>
                                <span>"Forward"</span>
                            </button>
                        </div>
                        <div class="ribbon-group-label">"Respond"</div>
                    </div>

                    <div class="ribbon-group">
                        <div class="ribbon-group-body">
                            <button id="r-delete" class="rib-lg" type="button" title="Delete message (Delete)" on:click=on_delete>
                                <svg class="ic ic-lg ic-red" viewBox="0 0 24 24"><polyline points="3 6 5 6 21 6"/><path d="M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6"/></svg>
                                <span>"Delete"</span>
                            </button>
                            <button id="r-export-eml" class="rib-lg" type="button" title="Export message as .eml (F12)" on:click=on_export_eml>
                                <svg class="ic ic-lg ic-blue" viewBox="0 0 24 24"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="7 10 12 15 17 10"/><line x1="12" y1="15" x2="12" y2="3"/></svg>
                                <span>"Export"<br/>"EML"</span>
                            </button>
                        </div>
                        <div class="ribbon-group-label">"Actions"</div>
                    </div>

                    <div class="ribbon-group">
                        <div class="ribbon-group-body">
                            <button
                                id="r-plaintext"
                                class="rib-lg"
                                class:active-toggle=move || show_plain.get()
                                type="button"
                                title="Toggle Plain Text / HTML"
                                on:click=move |_| set_show_plain.update(|p| *p = !*p)
                            >
                                <svg class="ic ic-lg" viewBox="0 0 24 24"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><line x1="8" y1="13" x2="16" y2="13"/><line x1="8" y1="17" x2="13" y2="17"/></svg>
                                <span>"Plain"<br/>"Text"</span>
                            </button>
                            <button id="r-close" class="rib-lg" type="button" title="Close window (Esc)" on:click=move |_| tauri::close_window_graceful()>
                                <svg class="ic ic-lg" viewBox="0 0 24 24"><line x1="18" y1="6" x2="6" y2="18"/><line x1="6" y1="6" x2="18" y2="18"/></svg>
                                <span>"Close"</span>
                            </button>
                        </div>
                        <div class="ribbon-group-label">"View"</div>
                    </div>
                </div>
            </div>
        </section>

        <div class="reader-header" style="border-top:1px solid var(--border);">
            <div class="reader-subject-row">
                <div class="reader-subject" id="r-subject">
                    {move || match msg.get() {
                        Some(m) if !m.subject.is_empty() => m.subject,
                        Some(_) => "(No subject)".to_string(),
                        None => "Loading…".to_string(),
                    }}
                </div>
            </div>
            <div class="reader-sender-row">
                <div class="sender-identity">
                    <div
                        id="r-avatar"
                        class="sender-avatar"
                        style:background=move || msg.get().map(|m| m.avatar_color).filter(|c| !c.is_empty()).unwrap_or_default()
                    >
                        {move || msg.get().map(|m| if m.avatar_initials.is_empty() { "?".to_string() } else { m.avatar_initials }).unwrap_or_else(|| "?".to_string())}
                    </div>
                    <div class="sender-lines">
                        <div id="r-from" class="sender-name-line">
                            {move || msg.get().map(|m| if m.from_display.is_empty() { "(Unknown)".to_string() } else { m.from_display }).unwrap_or_default()}
                        </div>
                        <div class="sender-to-line">
                            "To: "
                            <span id="r-to">
                                {move || msg.get().map(|m| if m.to.is_empty() { "(Undisclosed recipients)".to_string() } else { m.to }).unwrap_or_default()}
                            </span>
                        </div>
                    </div>
                </div>
                <div id="r-date" class="reader-date-right">
                    {move || msg.get().map(|m| {
                        if !m.formatted_date.is_empty() {
                            m.formatted_date
                        } else {
                            m.received_iso.or(m.sent_iso).unwrap_or_default()
                        }
                    }).unwrap_or_default()}
                </div>
            </div>

            <div
                id="r-attachments"
                class="reader-attachments"
                class:hidden=move || visible_attachments.get().is_empty()
            >
                <For
                    each=move || visible_attachments.get()
                    key=|(att, _)| att.index
                    children=move |(att, size_text)| {
                        let label = if size_text.is_empty() {
                            format!("📎 {}", att.filename)
                        } else {
                            format!("📎 {} ({size_text})", att.filename)
                        };
                        let att_idx = att.index;
                        let att_name = att.filename.clone();
                        view! {
                            <button
                                type="button"
                                class="att-chip"
                                style="cursor:pointer;"
                                on:click=move |ev: ev::MouseEvent| {
                                    ev.stop_propagation();
                                    let (win_w, win_h) = web_sys::window()
                                        .map(|w| (
                                            w.inner_width().ok().and_then(|v| v.as_f64()).unwrap_or(900.0),
                                            w.inner_height().ok().and_then(|v| v.as_f64()).unwrap_or(700.0),
                                        ))
                                        .unwrap_or((900.0, 700.0));
                                    let (left, top) = ev
                                        .current_target()
                                        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                                        .map(|el| {
                                            let r = el.get_bounding_client_rect();
                                            (
                                                (win_w - 200.0).min(r.left().max(6.0)),
                                                (win_h - 120.0).min(r.bottom() + 4.0),
                                            )
                                        })
                                        .unwrap_or((24.0, 120.0));
                                    set_popup.set(Some(AttPopupState {
                                        att_index: att_idx,
                                        filename: att_name.clone(),
                                        left,
                                        top,
                                    }));
                                }
                            >
                                {label}
                            </button>
                        }
                    }
                />
            </div>

            <div
                id="r-phish-bar"
                class="infobar infobar-danger"
                class:hidden=move || phish_warning.get().is_none()
                role="alert"
            >
                <span id="r-phish-text">{move || phish_warning.get().unwrap_or_default()}</span>
            </div>

            <div
                id="r-trust-banner"
                class="infobar infobar-warn"
                class:hidden=move || blocked_images_text.get().is_none()
            >
                <span id="r-trust-text">{move || blocked_images_text.get().unwrap_or_default()}</span>
                <div class="infobar-actions">
                    <button
                        id="r-load-ext"
                        class="btn btn-small"
                        type="button"
                        on:click=move |_| load_message(true)
                    >
                        "Download Pictures"
                    </button>
                </div>
            </div>
        </div>

        <div class="reader-body-wrap">
            <iframe
                id="r-frame"
                node_ref=frame_ref
                class="reader-frame"
                class:hidden=move || show_plain.get()
                sandbox="allow-same-origin"
                referrerpolicy="no-referrer"
                title="Popout message body"
            ></iframe>
            <pre
                id="r-plain"
                class="reader-plaintext"
                class:hidden=move || !show_plain.get()
            >
                {move || msg.get().map(|m| if m.plain_text.is_empty() { "(No plain-text content)".to_string() } else { m.plain_text }).unwrap_or_default()}
            </pre>
        </div>

        <footer class="status-bar">
            <div id="r-status" class="status-left">{move || status_text.get()}</div>
            <div class="status-right">"OpenOutlook Reader"</div>
        </footer>

        <div
            id="popup-menu"
            class="popup-menu"
            class:hidden=move || popup.get().is_none()
            style:left=move || popup.get().map(|p| format!("{}px", p.left)).unwrap_or_default()
            style:top=move || popup.get().map(|p| format!("{}px", p.top)).unwrap_or_default()
            role="menu"
            on:click=move |ev: ev::MouseEvent| ev.stop_propagation()
        >
            {move || popup.get().map(|p| {
                let idx_save = p.att_index;
                let name_save = p.filename.clone();
                let idx_open = p.att_index;
                view! {
                    <button
                        type="button"
                        class="popup-menu-item"
                        on:click=move |ev: ev::MouseEvent| {
                            ev.stop_propagation();
                            on_save_attachment(idx_save, name_save.clone());
                        }
                    >
                        "Save As…"
                    </button>
                    <button
                        type="button"
                        class="popup-menu-item"
                        on:click=move |ev: ev::MouseEvent| {
                            ev.stop_propagation();
                            on_open_attachment(idx_open);
                        }
                    >
                        "Open"
                    </button>
                }
            })}
        </div>
    }
}

pub fn mount_reader() {
    leptos::mount::mount_to_body(ReaderApp);
}
