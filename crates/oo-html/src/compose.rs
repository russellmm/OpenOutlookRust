//! Compose editor HTML/Plain-Text conversion, inline `data:` -> `cid:` extraction,
//! signature/table HTML builders, and missing-attachment detection (moved from `compose.js`).

use std::sync::OnceLock;

use kuchikiki::traits::TendrilSink;
use kuchikiki::{NodeData, NodeRef};
use regex::Regex;
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExtractedInlineImage {
    pub filename: String,
    pub cid: String,
    pub base64_data: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PreparedComposeBody {
    pub html: String,
    pub plain_text: String,
    pub inline_images: Vec<ExtractedInlineImage>,
}

fn data_img_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^data:(image/[a-zA-Z0-9.+-]+);base64,(.+)$").unwrap())
}

fn missing_attachment_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\b(?:attach(?:ed|ing|ment|ments)?|enclosed)\b").unwrap())
}

fn escape_html_basic(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Converts composed HTML into clean plain text by walking the HTML5 DOM tree.
pub fn html_to_plain_text(html: &str) -> String {
    if html.trim().is_empty() {
        return String::new();
    }
    let wrapped = format!("<!doctype html><html><body>{html}</body></html>");
    let doc = kuchikiki::parse_html().one(wrapped);
    let root = doc
        .select_first("body")
        .map(|n| n.as_node().clone())
        .unwrap_or(doc);
    let mut out = String::new();
    collect_plain_text(&root, &mut out);

    // Collapse runs of 3+ newlines into double newlines, matching compose.js behavior
    let mut collapsed = String::with_capacity(out.len());
    let mut nl_run = 0usize;
    for ch in out.chars() {
        if ch == '\r' {
            continue;
        }
        if ch == '\n' {
            nl_run += 1;
            if nl_run <= 2 {
                collapsed.push('\n');
            }
        } else {
            nl_run = 0;
            collapsed.push(ch);
        }
    }
    collapsed.trim().to_string()
}

fn collect_plain_text(node: &NodeRef, out: &mut String) {
    match node.data() {
        NodeData::Text(t) => {
            out.push_str(&t.borrow());
        }
        NodeData::Element(el) => {
            let tag = el.name.local.as_ref().to_ascii_lowercase();
            if matches!(tag.as_str(), "script" | "style" | "noscript") {
                return;
            }
            if tag == "br" {
                out.push('\n');
                return;
            }
            for child in node.children() {
                collect_plain_text(&child, out);
            }
            if matches!(
                tag.as_str(),
                "p" | "div" | "li" | "tr" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "blockquote"
            ) && !out.ends_with('\n')
            {
                out.push('\n');
            }
        }
        _ => {
            for child in node.children() {
                collect_plain_text(&child, out);
            }
        }
    }
}

/// Converts plain text into single-spaced `<div>` lines for the HTML compose editor.
pub fn plain_text_to_compose_html(plain: &str) -> String {
    if plain.is_empty() {
        return "<div><br></div>".to_string();
    }
    let mut out = String::new();
    for line in plain.split('\n') {
        let clean = line.trim_end_matches('\r');
        if clean.is_empty() {
            out.push_str("<div><br></div>");
        } else {
            out.push_str("<div>");
            out.push_str(&escape_html_basic(clean));
            out.push_str("</div>");
        }
    }
    if out.is_empty() {
        "<div><br></div>".to_string()
    } else {
        out
    }
}

/// Builds the HTML fragment for inserting the user's default signature.
pub fn build_signature_html(sig_text: &str) -> String {
    let clean = sig_text.trim();
    if clean.is_empty() {
        return String::new();
    }
    let body = escape_html_basic(clean).replace('\n', "<br>");
    format!(
        r#"<div><br></div><div class="oo-signature" style="color:#444;">{body}</div>"#
    )
}

/// Builds an Outlook-styled HTML table fragment clamped to `1..=20` rows and `1..=10` columns.
pub fn build_table_html(rows: u32, cols: u32, with_header: bool) -> String {
    let rows = rows.clamp(1, 20);
    let cols = cols.clamp(1, 10);
    let mut html = String::from(
        r#"<table style="border-collapse:collapse;width:100%;margin:8px 0;font-size:13px;" border="1" cellpadding="6">"#,
    );
    for r in 0..rows {
        html.push_str("<tr>");
        for c in 0..cols {
            if with_header && r == 0 {
                html.push_str(&format!(
                    r#"<th style="border:1px solid #c8c6c4;background:#f3f2f1;text-align:left;padding:6px 8px;">Header {}</th>"#,
                    c + 1
                ));
            } else {
                html.push_str(
                    r#"<td style="border:1px solid #c8c6c4;padding:6px 8px;">&nbsp;</td>"#,
                );
            }
        }
        html.push_str("</tr>");
    }
    html.push_str("</table><p><br></p>");
    html
}

/// Returns `true` if `subject` or `body_plain` mentions an attachment/enclosure.
pub fn mentions_missing_attachment(subject: &str, body_plain: &str) -> bool {
    missing_attachment_re().is_match(subject) || missing_attachment_re().is_match(body_plain)
}

/// Normalizes `<p>` margins to single-spaced (`margin:0`), extracts inline `data:image/...;base64,...`
/// `<img>` elements into `cid:` references, and derives the matching plain-text body.
pub fn prepare_outgoing_compose_html(raw_html: &str, seed_ms: u64) -> PreparedComposeBody {
    let wrapped = format!("<!doctype html><html><body>{raw_html}</body></html>");
    let doc = kuchikiki::parse_html().one(wrapped);
    let Some(body_match) = doc.select_first("body").ok() else {
        return PreparedComposeBody {
            html: raw_html.to_string(),
            plain_text: html_to_plain_text(raw_html),
            inline_images: Vec::new(),
        };
    };
    let body = body_match.as_node().clone();

    // Ensure <p> elements without explicit margin style render single-spaced in remote mail clients
    if let Ok(ps) = body.select("p") {
        for p_node in ps {
            let mut attrs = p_node.attributes.borrow_mut();
            let style = attrs.get("style").unwrap_or("").to_string();
            let lower = style.to_ascii_lowercase();
            let has_margin = lower.contains("margin:")
                || lower.contains("margin-top:")
                || lower.contains("margin-bottom:");
            if !has_margin {
                let next_style = if style.trim().is_empty() {
                    "margin:0;".to_string()
                } else if style.trim_end().ends_with(';') {
                    format!("{style}margin:0;")
                } else {
                    format!("{style};margin:0;")
                };
                attrs.insert("style", next_style);
            }
        }
    }

    // Restore proxied remote images and rewrite inline data:image/...;base64,... images into cid: references
    let mut inline_images = Vec::new();
    let mut idx = 0usize;
    if let Ok(imgs) = body.select("img") {
        for img_node in imgs {
            let mut attrs = img_node.attributes.borrow_mut();
            if let Some(remote) = attrs.remove("data-oo-remote-src") {
                let trimmed = remote.value.trim();
                let lower = trimmed.to_ascii_lowercase();
                if lower.starts_with("https://") || lower.starts_with("http://") {
                    attrs.insert("src", trimmed.to_string());
                    continue;
                }
            }
            let src = attrs.get("src").unwrap_or("").trim().to_string();
            let Some(caps) = data_img_re().captures(&src) else {
                continue;
            };
            idx += 1;
            let mime = caps.get(1).map(|m| m.as_str()).unwrap_or("image/png");
            let b64 = caps.get(2).map(|m| m.as_str()).unwrap_or("").to_string();
            let ext = mime
                .split('/')
                .nth(1)
                .map(|e| if e == "jpeg" { "jpg" } else { e })
                .unwrap_or("png");
            let cid = format!("compose-img-{seed_ms}-{idx}@openoutlook.local");
            let filename = attrs
                .get("data-filename")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("inline-{idx}.{ext}"));

            inline_images.push(ExtractedInlineImage {
                filename,
                cid: cid.clone(),
                base64_data: b64,
            });
            attrs.insert("src", format!("cid:{cid}"));
        }
    }

    let mut html_out = String::new();
    for child in body.children() {
        let mut buf = Vec::new();
        if child.serialize(&mut buf).is_ok() {
            html_out.push_str(&String::from_utf8_lossy(&buf));
        }
    }
    let plain_text = html_to_plain_text(&html_out);

    PreparedComposeBody {
        html: html_out,
        plain_text,
        inline_images,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_and_plain_roundtrip() {
        let html = "<div>Hello <b>world</b></div><div><br></div><p>Line 2</p><script>bad()</script>";
        assert_eq!(html_to_plain_text(html), "Hello world\n\nLine 2");
        assert_eq!(
            plain_text_to_compose_html("Hi & <you>\n\nBye"),
            "<div>Hi &amp; &lt;you&gt;</div><div><br></div><div>Bye</div>"
        );
    }

    #[test]
    fn extracts_data_images_and_normalizes_p_margins() {
        let raw = r#"<p>See screenshot:</p><p style="margin-top:4px">Keep</p><img src="data:image/png;base64,iVBORw0KGgo=" data-filename="shot.png">"#;
        let prep = prepare_outgoing_compose_html(raw, 12345);
        assert_eq!(prep.inline_images.len(), 1);
        assert_eq!(prep.inline_images[0].filename, "shot.png");
        assert_eq!(prep.inline_images[0].cid, "compose-img-12345-1@openoutlook.local");
        assert!(prep.html.contains("cid:compose-img-12345-1@openoutlook.local"));
        assert!(prep.html.contains(r#"style="margin:0;""#));
        assert!(prep.html.contains(r#"style="margin-top:4px""#));
        assert_eq!(prep.plain_text, "See screenshot:\nKeep");
    }

    #[test]
    fn missing_attachment_and_builders() {
        assert!(mentions_missing_attachment("See attached invoice", "Hi"));
        assert!(mentions_missing_attachment("Hi", "Please find enclosed report."));
        assert!(!mentions_missing_attachment("Lunch", "See you at noon"));
        assert!(build_signature_html("Best,\nAlex").contains("oo-signature"));
        let tbl = build_table_html(2, 2, true);
        assert!(tbl.contains("Header 1"));
        assert!(tbl.contains("Header 2"));
    }
}
