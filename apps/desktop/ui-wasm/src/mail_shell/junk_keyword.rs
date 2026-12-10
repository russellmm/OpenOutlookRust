//! Message list right-click → "Junk: Add Junk Keyword…".
//!
//! Opens a small dialog prefilled with the selected sender's display name, address and
//! @domain (one keyword per line). The user edits the lines and clicks Add; the phrases
//! join the shared From-line junk keyword list (`add_junk_keywords`).

use std::rc::Rc;

use wasm_bindgen_futures::spawn_local;
use serde::Deserialize;
use serde_json::json;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;
use web_sys::{HtmlTextAreaElement, MouseEvent};

use crate::main_dialogs::{get_el, reset_modal_position_by_id, set_hidden, set_text};
use crate::tauri;

use super::state::{set_status, MessageRow, ShellCtx};

/// Domains shared by millions of people: suggesting `@gmail.com` as a junk keyword
/// would junk every Gmail sender, so only the full address is offered for these.
const SHARED_MAIL_DOMAINS: &[&str] = &[
    "gmail.com",
    "googlemail.com",
    "hotmail.com",
    "outlook.com",
    "live.com",
    "msn.com",
    "yahoo.com",
    "ymail.com",
    "aol.com",
    "icloud.com",
    "me.com",
    "mac.com",
    "proton.me",
    "protonmail.com",
    "gmx.com",
    "gmx.net",
    "mail.com",
    "yandex.com",
    "zoho.com",
];

/// Keyword suggestions for these rows: display name, address, and @domain for each
/// sender (deduplicated, in order).
pub fn suggested_keywords(rows: &[MessageRow]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |s: String| {
        let t = s.trim().to_string();
        if t.len() >= 3 && !out.iter().any(|o| o.eq_ignore_ascii_case(&t)) {
            out.push(t);
        }
    };
    for r in rows {
        let email = r
            .sender_email
            .clone()
            .filter(|e| e.contains('@'))
            .or_else(|| r.sender.contains('@').then(|| r.sender.clone()))
            .unwrap_or_default()
            .trim()
            .trim_matches(|c| c == '<' || c == '>')
            .to_ascii_lowercase();
        let name = r
            .sender_name
            .clone()
            .unwrap_or_else(|| r.sender.clone())
            .trim()
            .trim_matches('"')
            .to_string();
        if !name.is_empty() && !name.contains('@') {
            push(name);
        }
        if !email.is_empty() {
            push(email.clone());
            if let Some((_, dom)) = email.rsplit_once('@') {
                if !dom.is_empty() && !SHARED_MAIL_DOMAINS.contains(&dom) {
                    push(format!("@{dom}"));
                }
            }
        }
    }
    out
}

fn phrases_box() -> Option<HtmlTextAreaElement> {
    get_el::<HtmlTextAreaElement>("ajk-phrases")
}

/// Open the dialog for the given message NIDs (the right-clicked row, or the checked rows).
pub fn open_add_junk_keyword(ctx: &ShellCtx, fallback: &MessageRow, nids: &[u32]) {
    let rows: Vec<MessageRow> = {
        let g = ctx.borrow();
        let found: Vec<MessageRow> = nids
            .iter()
            .filter_map(|n| g.active_messages.iter().find(|r| r.nid == *n).cloned())
            .collect();
        if found.is_empty() {
            vec![fallback.clone()]
        } else {
            found
        }
    };
    let lines = suggested_keywords(&rows);
    if let Some(t) = phrases_box() {
        t.set_value(&lines.join("\n"));
    }
    set_text("ajk-status", "");
    reset_modal_position_by_id("add-junk-keyword-modal");
    set_hidden("add-junk-keyword-modal", false);
    if let Some(t) = phrases_box() {
        let _ = t.focus();
    }
}

pub fn close_add_junk_keyword() {
    set_hidden("add-junk-keyword-modal", true);
}

#[derive(Deserialize, Default)]
struct AddResult {
    #[serde(default)]
    message: String,
}

fn submit() {
    let phrases: Vec<String> = phrases_box()
        .map(|t| t.value())
        .unwrap_or_default()
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();
    if phrases.is_empty() {
        set_text("ajk-status", "Enter at least one keyword.");
        return;
    }
    spawn_local(async move {
        match tauri::invoke::<_, AddResult>("add_junk_keywords", &json!({ "phrases": phrases })).await {
            Ok(r) => {
                close_add_junk_keyword();
                set_status(&r.message);
                tauri::oo_log(&r.message, "ok");
            }
            Err(e) => set_text("ajk-status", &format!("Could not add keywords: {e}")),
        }
    });
}

/// Wire the dialog's buttons (once, at shell start).
pub fn init_add_junk_keyword(_ctx: &ShellCtx) {
    let on = |id: &str, f: Rc<dyn Fn()>| {
        if let Some(el) = get_el::<web_sys::Element>(id) {
            let cl = Closure::<dyn FnMut(MouseEvent)>::new(move |_| f());
            let _ = el.add_event_listener_with_callback("click", cl.as_ref().unchecked_ref());
            cl.forget();
        }
    };
    on("btn-ajk-x", Rc::new(close_add_junk_keyword));
    on("btn-ajk-cancel", Rc::new(close_add_junk_keyword));
    on("btn-ajk-add", Rc::new(submit));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, email: &str) -> MessageRow {
        MessageRow {
            sender: name.to_string(),
            sender_name: Some(name.to_string()),
            sender_email: Some(email.to_string()),
            ..Default::default()
        }
    }

    #[test]
    fn suggests_name_address_and_domain() {
        let s = suggested_keywords(&[row("West Capital Lending", "reply@PremierMortgageOptions.com")]);
        assert_eq!(
            s,
            vec!["West Capital Lending", "reply@premiermortgageoptions.com", "@premiermortgageoptions.com"]
        );
    }

    #[test]
    fn skips_shared_domains_and_duplicates() {
        let s = suggested_keywords(&[
            row("Al", "al.smith@gmail.com"),
            row("Home Coverage", "reply@premiermortgageoptions.com"),
            row("Coverage Rate Alert", "reply@premiermortgageoptions.com"),
        ]);
        assert!(!s.iter().any(|k| k == "@gmail.com"));
        assert!(s.contains(&"al.smith@gmail.com".to_string()));
        assert_eq!(s.iter().filter(|k| k.contains("premiermortgageoptions")).count(), 2);
        assert!(!s.contains(&"Al".to_string()), "names under 3 chars are too broad");
    }
}
