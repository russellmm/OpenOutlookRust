pub mod compose;
pub mod image;

pub use compose::{
    ExtractedInlineImage, PreparedComposeBody, build_signature_html, build_table_html,
    html_to_plain_text, mentions_missing_attachment, plain_text_to_compose_html,
    prepare_outgoing_compose_html,
};

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use base64::Engine;
use kuchikiki::traits::TendrilSink;
use kuchikiki::{Attribute, ExpandedName, NodeData, NodeRef};
use markup5ever::{LocalName, QualName, namespace_url, ns};
use regex::Regex;
use serde::Serialize;
use url::Url;

pub use image::{
    DecodedPixelBudget, ImageError, ImageInfo, MAXIMUM_IMAGE_BYTES, MAXIMUM_IMAGE_DIMENSION,
    MAXIMUM_IMAGE_PIXELS, MAXIMUM_MESSAGE_PIXELS, is_public_ip, parse_safe_remote_image_url,
    validate_image,
};

/// Largest HTML the compose editor and outgoing drafts accept.
pub const MAXIMUM_HTML_LENGTH: usize = 512 * 1024;
/// Largest received HTML the reader renders; retail newsletters routinely run past 512 KiB. Bigger bodies are
/// shown as plain text by the reader instead.
pub const MAXIMUM_READ_HTML_LENGTH: usize = 8 * 1024 * 1024;
pub const MAXIMUM_IMAGE_SOURCES: usize = 64;
const MAX_CSS_NESTING_DEPTH: usize = 8;

/// Target context for [`sanitize_compose_html`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposeSanitizeMode {
    /// Sanitize an existing draft for editing inside the privileged Compose webview:
    /// strips scripts/iframes/styles/event handlers, rewrites validated `cid:` attachments to
    /// `data:` URIs, validates existing `data:` URIs, drops remote/untrusted `src`, and returns
    /// only the inner `<body>` HTML fragment.
    ForEditor,
    /// Sanitize composed HTML before persisting into a PST draft:
    /// strips scripts/iframes/styles/event handlers, retains validated `cid:` image references
    /// (against `cid_images`) and safe formatting/links, and returns a full HTML5 document.
    ForStorage,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ImageSourceKind {
    Cid,
    Data,
    Remote,
}

#[derive(Debug, Clone, Serialize)]
pub struct HtmlImageSource {
    pub key: String,
    pub value: String,
    pub kind: ImageSourceKind,
    pub contacts_external_site: bool,
    pub origin: String,
}

#[derive(Debug, Clone)]
pub struct ResolvedImage {
    pub key: String,
    pub mime_type: &'static str,
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Slot in a progressively sanitized message's custom-scheme image table.
#[derive(Debug, Clone)]
pub enum ServedImageSlot {
    /// Inline (`cid:` / `data:`) or pre-resolved image ready to serve immediately.
    Ready(ResolvedImage),
    /// Approved remote image URL to be fetched and validated asynchronously via `oo-img`.
    PendingRemote { key: String, url: String },
}

#[derive(Debug, Clone, Serialize)]
pub struct SanitizeStats {
    pub total_images_found: usize,
    pub inline_images_resolved: usize,
    pub remote_images_blocked: usize,
    pub remote_images_loaded: usize,
    pub tracking_pixels_filtered: usize,
    pub css_beacon_rules_filtered: usize,
    pub scripts_stripped: usize,
    /// Set when the message hides where its links go (a phishing sign): a sentence for the reader's warning bar.
    pub phishing_warning: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SanitizedDocument {
    pub html: String,
    pub csp: String,
    /// Ordered list of images served via the custom scheme URLs (`{image_url_prefix}{index}`).
    pub served_images: Vec<ResolvedImage>,
    /// External image sources discovered (excluding hidden/tracking/print-only/unmatched CSS beacons).
    pub external_sources: Vec<HtmlImageSource>,
    pub stats: SanitizeStats,
}

#[derive(Debug)]
pub struct ProgressiveSanitizedDocument {
    pub html: String,
    pub csp: String,
    /// Ordered slots corresponding to `{image_url_prefix}{index}`.
    pub slots: Vec<ServedImageSlot>,
    /// External image sources discovered (excluding hidden/tracking/print-only/unmatched CSS beacons).
    pub external_sources: Vec<HtmlImageSource>,
    pub stats: SanitizeStats,
    /// Pixel budget remaining after accounting for inline (`cid:` / `data:`) images.
    pub remaining_pixel_budget: DecodedPixelBudget,
}

#[derive(Debug, thiserror::Error)]
pub enum SanitizeError {
    #[error("HTML message is too large to display")]
    TooLarge,
}

fn css_url_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?is)url\(\s*(?:"([^"]*)"|'([^']*)'|([^)'"\s]+))\s*\)"#).unwrap())
}

fn font_face_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?is)@font-face\s*\{[^}]*\}"#).unwrap())
}

fn css_comment_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?s)/\*.*?\*/"#).unwrap())
}

fn hidden_style_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)(?:^|;)\s*(?:display\s*:\s*none|visibility\s*:\s*hidden)(?:\s*!important)?\s*(?:;|$)"#)
            .unwrap()
    })
}

fn can_show_bg_style_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)(?:^|[;\s])(?:min-)?(?:width|height)\s*:\s*[1-9]|(?:^|[;\s])padding[a-z-]*\s*:\s*[1-9]"#)
            .unwrap()
    })
}

fn pseudo_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"::?[a-zA-Z-]+(\([^)]*\))?"#).unwrap())
}

fn print_word_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?i)\bprint\b"#).unwrap())
}

fn screen_or_all_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?i)\b(screen|all)\b"#).unwrap())
}

fn dark_color_scheme_media_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?i)prefers-color-scheme\s*:\s*dark\b"#).unwrap())
}

fn allowed_tags() -> &'static HashSet<&'static str> {
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| {
        [
            "html", "head", "body", "a", "div", "span", "p", "br", "hr", "strong", "b", "em", "i",
            "u", "s", "small", "big", "font", "center", "blockquote", "pre", "code", "h1", "h2",
            "h3", "h4", "h5", "h6", "ul", "ol", "li", "table", "thead", "tbody", "tfoot", "tr",
            "td", "th", "col", "colgroup", "img", "style", "sup", "sub", "strike", "del", "ins",
            "mark", "abbr", "acronym", "address", "cite", "q", "tt", "kbd", "samp", "var", "wbr",
            "dl", "dt", "dd", "caption", "section", "article", "header", "footer", "main", "nav",
            "aside", "figure", "figcaption", "picture", "label", "time", "nobr",
        ]
        .into_iter()
        .collect()
    })
}

fn allowed_attrs() -> &'static HashSet<&'static str> {
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| {
        [
            "style",
            "class",
            "id",
            "align",
            "valign",
            "width",
            "height",
            "bgcolor",
            "color",
            "face",
            "size",
            "cellpadding",
            "cellspacing",
            "colspan",
            "rowspan",
            "border",
            "alt",
            "title",
            "dir",
            "lang",
            "nowrap",
            "rules",
            "frame",
            "summary",
            "start",
            "type",
            "reversed",
            "scope",
            "headers",
            "abbr",
            "bordercolor",
            "hspace",
            "vspace",
            "span",
            "role",
            "clear",
            "noshade",
        ]
        .into_iter()
        .collect()
    })
}

fn allowed_css_props() -> &'static HashSet<String> {
    static SET: OnceLock<HashSet<String>> = OnceLock::new();
    SET.get_or_init(|| {
        let mut props: HashSet<String> = [
            "background",
            "background-color",
            "background-image",
            "background-position",
            "background-position-x",
            "background-position-y",
            "background-size",
            "background-repeat",
            "background-repeat-x",
            "background-repeat-y",
            "background-origin",
            "background-clip",
            "background-attachment",
            "color",
            "display",
            "font",
            "font-family",
            "font-size",
            "font-weight",
            "font-style",
            "font-variant",
            "font-stretch",
            "line-height",
            "letter-spacing",
            "word-spacing",
            "text-align",
            "text-decoration",
            "text-decoration-line",
            "text-decoration-color",
            "text-decoration-style",
            "text-transform",
            "text-indent",
            "text-shadow",
            "text-overflow",
            "vertical-align",
            "white-space",
            "word-break",
            "word-wrap",
            "overflow-wrap",
            "direction",
            "width",
            "height",
            "max-width",
            "min-width",
            "max-height",
            "min-height",
            "margin",
            "padding",
            "border",
            "border-color",
            "border-width",
            "border-style",
            "border-radius",
            "box-shadow",
            "box-sizing",
            "float",
            "clear",
            "table-layout",
            "border-collapse",
            "border-spacing",
            "caption-side",
            "empty-cells",
            "opacity",
            "visibility",
            "overflow",
            "overflow-x",
            "overflow-y",
            "object-fit",
            "object-position",
            "list-style",
            "list-style-type",
            "list-style-position",
            "outline",
            "outline-color",
            "outline-style",
            "outline-width",
        ]
        .into_iter()
        .map(String::from)
        .collect();

        for side in ["top", "right", "bottom", "left"] {
            props.insert(format!("margin-{side}"));
            props.insert(format!("padding-{side}"));
            props.insert(format!("border-{side}"));
            props.insert(format!("border-{side}-width"));
            props.insert(format!("border-{side}-style"));
            props.insert(format!("border-{side}-color"));
        }
        for corner in ["top-left", "top-right", "bottom-right", "bottom-left"] {
            props.insert(format!("border-{corner}-radius"));
        }
        props
    })
}

/// Host of an http(s) link, lower-case, without a leading `www.`.
fn link_host(url: &str) -> Option<String> {
    let u = Url::parse(url).ok()?;
    if !matches!(u.scheme(), "http" | "https") {
        return None;
    }
    let h = u.host_str()?.to_ascii_lowercase();
    Some(h.strip_prefix("www.").map(str::to_string).unwrap_or(h))
}

/// Host a link's visible text claims, when the text is itself a web address (`https://…`, `www.…`).
fn shown_link_host(text: &str) -> Option<String> {
    let t = text.trim();
    if t.contains(char::is_whitespace) {
        return None;
    }
    let lower = t.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        link_host(t)
    } else if lower.starts_with("www.") {
        link_host(&format!("https://{t}"))
    } else {
        None
    }
}

/// Same site: equal hosts, or one a subdomain of the other (`mail.example.com` / `example.com`).
fn same_site(a: &str, b: &str) -> bool {
    a == b || a.ends_with(&format!(".{b}")) || b.ends_with(&format!(".{a}"))
}

pub fn try_parse_link(value: &str) -> Option<String> {
    // Browsers drop ASCII tab, LF and CR anywhere in a URL (WHATWG URL parsing), and bulk
    // mailers often wrap long tracking links across lines inside the href. Do the same
    // before rejecting other control characters, or those links vanish from the reading pane.
    let unwrapped: String;
    let value = if value.contains(['\t', '\n', '\r']) {
        unwrapped = value.chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect();
        unwrapped.as_str()
    } else {
        value
    };
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > 2048 || trimmed.chars().any(|c| c.is_control()) {
        return None;
    }
    let candidate = if trimmed.starts_with("//") {
        format!("https:{trimmed}")
    } else {
        trimmed.to_string()
    };
    let parsed = Url::parse(&candidate).ok()?;
    match parsed.scheme() {
        "https" | "http" => {
            if !parsed.username().is_empty() || parsed.password().is_some() {
                return None;
            }
            Some(parsed.to_string())
        }
        "mailto" => Some(parsed.to_string()),
        _ => None,
    }
}

pub fn try_parse_image_source(value: &str, origin: &str) -> Option<HtmlImageSource> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("data:image/")
        && lower.contains(";base64,")
        && trimmed.len() <= MAXIMUM_HTML_LENGTH
    {
        return Some(HtmlImageSource {
            key: format!("data:{trimmed}"),
            value: trimmed.to_string(),
            kind: ImageSourceKind::Data,
            contacts_external_site: false,
            origin: origin.to_string(),
        });
    }
    if trimmed.len() > 2048 {
        return None;
    }
    if lower.starts_with("cid:") {
        let cid = trimmed[4..]
            .trim()
            .trim_matches(|c| c == '<' || c == '>');
        if cid.is_empty() || cid.len() > 255 || cid.chars().any(|c| c.is_control()) {
            return None;
        }
        return Some(HtmlImageSource {
            key: format!("cid:{}", cid.to_ascii_lowercase()),
            value: cid.to_string(),
            kind: ImageSourceKind::Cid,
            contacts_external_site: false,
            origin: origin.to_string(),
        });
    }
    if let Some(url) = parse_safe_remote_image_url(trimmed) {
        let abs = url.to_string();
        return Some(HtmlImageSource {
            key: format!("remote:{abs}"),
            value: abs,
            kind: ImageSourceKind::Remote,
            contacts_external_site: true,
            origin: origin.to_string(),
        });
    }
    None
}

pub fn decode_data_image(source: &HtmlImageSource) -> Option<(Vec<u8>, ImageInfo)> {
    if source.kind != ImageSourceKind::Data {
        return None;
    }
    let comma = source.value.find(',')?;
    let b64 = source.value[comma + 1..].trim();
    let cleaned: String = b64.chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(cleaned)
        .ok()?;
    let info = validate_image(&bytes).ok()?;
    Some((bytes, info))
}

fn is_font_file(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or("");
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".woff")
        || lower.ends_with(".woff2")
        || lower.ends_with(".ttf")
        || lower.ends_with(".otf")
        || lower.ends_with(".eot")
}

fn parse_px_size(val: Option<&str>) -> Option<f64> {
    let v = val?.trim();
    let stripped = v.trim_end_matches(['p', 'P', 'x', 'X']).trim();
    stripped.parse::<f64>().ok()
}

fn style_px_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)(?:^|[;\s])(width|height)\s*:\s*([0-9.]+)\s*px"#).unwrap()
    })
}

fn style_px_value<'a>(style: &'a str, prop: &str) -> Option<&'a str> {
    for caps in style_px_re().captures_iter(style) {
        if let (Some(name), Some(val)) = (caps.get(1), caps.get(2)) {
            if name.as_str().eq_ignore_ascii_case(prop) {
                return Some(val.as_str());
            }
        }
    }
    None
}

fn truncate_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut idx = max_bytes;
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    &s[..idx]
}

fn is_safe_css_prelude(prelude: &str) -> bool {
    !prelude.is_empty()
        && !prelude
            .chars()
            .any(|c| matches!(c, '{' | '}' | ';' | '<' | '>') || c.is_control())
}

/// Splits CSS declarations on top-level `;` outside quotes and `(...)` so embedded
/// `url("data:image/png;base64,...")` values are preserved intact.
fn split_css_declarations(style: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let bytes = style.as_bytes();
    let mut start = 0usize;
    let mut paren_depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut i = 0usize;

    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
        } else {
            match b {
                b'\'' | b'"' => quote = Some(b),
                b'(' => paren_depth += 1,
                b')' => paren_depth = paren_depth.saturating_sub(1),
                b';' if paren_depth == 0 => {
                    parts.push(&style[start..i]);
                    start = i + 1;
                }
                _ => {}
            }
        }
        i += 1;
    }
    if start < style.len() {
        parts.push(&style[start..]);
    }
    parts
}

fn is_tracking_pixel(el: &kuchikiki::ElementData) -> bool {
    let attrs = el.attributes.borrow();
    let style = attrs.get("style");
    let w_str = style
        .and_then(|s| style_px_value(s, "width"))
        .or_else(|| attrs.get("width"));
    let h_str = style
        .and_then(|s| style_px_value(s, "height"))
        .or_else(|| attrs.get("height"));
    let (Some(w), Some(h)) = (parse_px_size(w_str), parse_px_size(h_str)) else {
        return false;
    };
    w.min(h) <= 2.0 && w.max(h) <= 8.0
}

fn is_hidden_image(el: &kuchikiki::ElementData) -> bool {
    let attrs = el.attributes.borrow();
    if attrs.get("hidden").is_some()
        || attrs.get("width").map(str::trim) == Some("0")
        || attrs.get("height").map(str::trim) == Some("0")
    {
        return true;
    }
    if let Some(style) = attrs.get("style") {
        if hidden_style_re().is_match(style) {
            return true;
        }
    }
    drop(attrs);
    is_tracking_pixel(el)
}

fn can_show_background(node: &NodeRef) -> bool {
    // Has child elements or non-whitespace text?
    for child in node.children() {
        match child.data() {
            NodeData::Element(_) => return true,
            NodeData::Text(t) if !t.borrow().trim().is_empty() => return true,
            _ => {}
        }
    }
    if let Some(el) = node.as_element() {
        let attrs = el.attributes.borrow();
        if attrs.get("width").is_some() || attrs.get("height").is_some() {
            return true;
        }
        if let Some(style) = attrs.get("style") {
            return can_show_bg_style_re().is_match(style);
        }
    }
    false
}

fn matching_brace(text: &str, open: usize, end: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut i = open;
    while i < end {
        match bytes[i] {
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn is_print_only_media(media: &str) -> bool {
    print_word_re().is_match(media) && !screen_or_all_re().is_match(media)
}

/// Drops `@media (prefers-color-scheme: dark)` blocks because the email canvas is rendered
/// on light paper (`#fff`), matching Classic Outlook & preventing white-on-white text when
/// the host OS is in Dark Mode.
fn is_dark_color_scheme_media(media: &str) -> bool {
    dark_color_scheme_media_re().is_match(media)
}

fn any_selector_matches_visible(doc: &NodeRef, selectors: &str) -> bool {
    for sel in selectors.split(',') {
        let plain = pseudo_re().replace_all(sel, "").trim().to_string();
        if plain.is_empty() {
            return true;
        }
        match doc.select(&plain) {
            Ok(iter) => {
                for m in iter {
                    if can_show_background(m.as_node()) {
                        return true;
                    }
                }
            }
            // Selector that cannot be evaluated counts as matching (matching SafeHtmlDocument.cs).
            Err(_) => return true,
        }
    }
    false
}

/// Filters a `<style>` block into safe CSS:
/// - Drops `@media print`-only blocks and non-`@media` at-rules (`@import`, `@font-face`, `@keyframes`, etc.)
/// - Drops rules whose selectors match no background-capable element when the rule has `url()` (tracking beacons)
/// - Keeps only allowed CSS properties and rewrites `url(...)` via `rewrite_url`
fn sanitize_stylesheet(
    doc: &NodeRef,
    css: &str,
    rewrite_url: &mut impl FnMut(&str, &str) -> String,
    beacon_filtered_count: &mut usize,
) -> String {
    let cleaned = css_comment_re()
        .replace_all(css, " ")
        .replace("<!--", " ")
        .replace("-->", " ");
    let mut out = String::new();
    scan_css_block(
        doc,
        &cleaned,
        0,
        cleaned.len(),
        0,
        &mut out,
        rewrite_url,
        beacon_filtered_count,
    );
    out
}

#[allow(clippy::too_many_arguments)]
fn scan_css_block(
    doc: &NodeRef,
    text: &str,
    start: usize,
    end: usize,
    depth: usize,
    out: &mut String,
    rewrite_url: &mut impl FnMut(&str, &str) -> String,
    beacon_filtered_count: &mut usize,
) {
    if depth > MAX_CSS_NESTING_DEPTH {
        return;
    }
    let mut i = start;
    while i < end {
        let Some(rel_open) = text[i..end].find('{') else {
            return;
        };
        let open = i + rel_open;
        let mut prelude = text[i..open].trim();
        if let Some(semi) = prelude.rfind(';') {
            prelude = prelude[semi + 1..].trim();
        }
        let Some(close) = matching_brace(text, open, end) else {
            return;
        };

        if prelude.starts_with('@') {
            let lower = prelude.to_ascii_lowercase();
            if lower.starts_with("@media") && is_safe_css_prelude(prelude) {
                if is_print_only_media(prelude) || is_dark_color_scheme_media(prelude) {
                    if text[open + 1..close].to_ascii_lowercase().contains("url(") {
                        *beacon_filtered_count += 1;
                    }
                } else {
                    let mut inner = String::new();
                    scan_css_block(
                        doc,
                        text,
                        open + 1,
                        close,
                        depth + 1,
                        &mut inner,
                        rewrite_url,
                        beacon_filtered_count,
                    );
                    if !inner.trim().is_empty() {
                        out.push_str(prelude);
                        out.push('{');
                        out.push_str(&inner);
                        out.push('}');
                    }
                }
            }
            // @import, @font-face, @keyframes, @page dropped.
        } else if is_safe_css_prelude(prelude) {
            let body = &text[open + 1..close];
            let has_url = body.to_ascii_lowercase().contains("url(");
            if has_url && !any_selector_matches_visible(doc, prelude) {
                *beacon_filtered_count += 1;
            } else {
                let origin = format!("style rule {}", truncate_utf8(prelude, 80));
                let safe_decls = sanitize_inline_style(body, &origin, rewrite_url);
                if !safe_decls.is_empty() {
                    out.push_str(prelude);
                    out.push('{');
                    out.push_str(&safe_decls);
                    out.push('}');
                }
            }
        }
        i = close + 1;
    }
}

/// Sanitizes CSS declarations (from a `style` attribute or rule body) against OpenOutlook's
/// allowlisted CSS property set, rewriting every `url(...)` through `rewrite_url`.
fn sanitize_inline_style(
    style: &str,
    origin: &str,
    rewrite_url: &mut impl FnMut(&str, &str) -> String,
) -> String {
    let cleaned = css_comment_re().replace_all(style, " ");
    let cleaned = font_face_re().replace_all(&cleaned, "");
    let allowed = allowed_css_props();
    let mut kept = Vec::new();

    for decl in split_css_declarations(&cleaned) {
        let decl = decl.trim();
        if decl.is_empty() {
            continue;
        }
        let Some(colon) = decl.find(':') else {
            continue;
        };
        let prop = decl[..colon].trim().to_ascii_lowercase();
        if !allowed.contains(&prop) {
            continue;
        }
        let raw_val = decl[colon + 1..].trim();
        if raw_val.is_empty() {
            continue;
        }
        let lower_val = raw_val.to_ascii_lowercase();
        // Block legacy IE/Mozilla CSS script vectors
        if lower_val.contains("expression(")
            || lower_val.contains("javascript:")
            || lower_val.contains("vbscript:")
            || lower_val.contains("-moz-binding")
            || lower_val.contains("@import")
        {
            continue;
        }

        let rewritten = css_url_re()
            .replace_all(raw_val, |caps: &regex::Captures<'_>| {
                let raw_u = caps
                    .get(1)
                    .or_else(|| caps.get(2))
                    .or_else(|| caps.get(3))
                    .map(|m| m.as_str())
                    .unwrap_or("");
                if is_font_file(raw_u) {
                    "none".to_string()
                } else {
                    rewrite_url(raw_u, origin)
                }
            })
            .into_owned();

        kept.push(format!("{prop}:{rewritten}"));
    }

    kept.join(";")
}

enum RemoteImagePolicy<'a> {
    Prefetched(&'a HashMap<String, Vec<u8>>),
    Lazy { allow_remote: bool },
}

struct ImageTable<'a> {
    url_prefix: &'a str,
    cid_images: &'a HashMap<String, Vec<u8>>,
    remote_policy: RemoteImagePolicy<'a>,
    budget: DecodedPixelBudget,
    slots: Vec<ServedImageSlot>,
    key_to_url: HashMap<String, String>,
    seen_sources: HashMap<String, HtmlImageSource>,
    stats: SanitizeStats,
}

impl<'a> ImageTable<'a> {
    fn new(
        url_prefix: &'a str,
        cid_images: &'a HashMap<String, Vec<u8>>,
        remote_policy: RemoteImagePolicy<'a>,
    ) -> Self {
        Self {
            url_prefix,
            cid_images,
            remote_policy,
            budget: DecodedPixelBudget::new(MAXIMUM_MESSAGE_PIXELS),
            slots: Vec::new(),
            key_to_url: HashMap::new(),
            seen_sources: HashMap::new(),
            stats: SanitizeStats {
                total_images_found: 0,
                inline_images_resolved: 0,
                remote_images_blocked: 0,
                remote_images_loaded: 0,
                tracking_pixels_filtered: 0,
                css_beacon_rules_filtered: 0,
                scripts_stripped: 0,
                phishing_warning: None,
            },
        }
    }

    fn resolve(&mut self, raw_value: &str, origin: &str) -> Option<String> {
        let source = try_parse_image_source(raw_value, origin)?;
        if let Some(existing) = self.key_to_url.get(&source.key) {
            return Some(existing.clone());
        }
        if !self.seen_sources.contains_key(&source.key) {
            if self.seen_sources.len() >= MAXIMUM_IMAGE_SOURCES {
                return None;
            }
            self.stats.total_images_found += 1;
            self.seen_sources.insert(source.key.clone(), source.clone());
        }

        let (slot, is_remote) = match source.kind {
            ImageSourceKind::Cid => {
                let cid_key = source.value.to_ascii_lowercase();
                let bytes = self.cid_images.get(&cid_key)?.clone();
                let info = validate_image(&bytes).ok()?;
                if !self.budget.try_reserve(info.preview_pixels()) {
                    return None;
                }
                (
                    ServedImageSlot::Ready(ResolvedImage {
                        key: source.key.clone(),
                        mime_type: info.mime_type,
                        bytes,
                        width: info.width,
                        height: info.height,
                    }),
                    false,
                )
            }
            ImageSourceKind::Data => {
                let (bytes, info) = decode_data_image(&source)?;
                if !self.budget.try_reserve(info.preview_pixels()) {
                    return None;
                }
                (
                    ServedImageSlot::Ready(ResolvedImage {
                        key: source.key.clone(),
                        mime_type: info.mime_type,
                        bytes,
                        width: info.width,
                        height: info.height,
                    }),
                    false,
                )
            }
            ImageSourceKind::Remote => match self.remote_policy {
                RemoteImagePolicy::Prefetched(remote_images) => {
                    let bytes = remote_images.get(&source.value)?;
                    let info = validate_image(bytes).ok()?;
                    if !self.budget.try_reserve(info.preview_pixels()) {
                        return None;
                    }
                    (
                        ServedImageSlot::Ready(ResolvedImage {
                            key: source.key.clone(),
                            mime_type: info.mime_type,
                            bytes: bytes.clone(),
                            width: info.width,
                            height: info.height,
                        }),
                        true,
                    )
                }
                RemoteImagePolicy::Lazy { allow_remote } => {
                    if !allow_remote {
                        return None;
                    }
                    (
                        ServedImageSlot::PendingRemote {
                            key: source.key.clone(),
                            url: source.value.clone(),
                        },
                        true,
                    )
                }
            },
        };

        let idx = self.slots.len();
        self.slots.push(slot);
        let url = format!("{}{idx}", self.url_prefix);
        self.key_to_url.insert(source.key, url.clone());
        if is_remote {
            self.stats.remote_images_loaded += 1;
        } else {
            self.stats.inline_images_resolved += 1;
        }
        Some(url)
    }
}

/// Sanitizes email HTML into a bounded, script-free HTML5 document with a strict CSP and
/// all approved inline (`cid:` / `data:`) and opt-in remote images rewritten to custom-scheme URLs.
///
/// - `cid_images`: map of lowercase Content-ID (without angle brackets) -> raw image bytes.
/// - `remote_images`: map of absolute URL -> raw image bytes (only populated when user allows external images).
/// - `image_url_prefix`: e.g. `"http://oo-img.localhost/msg/abc/"` on Windows or `"oo-img://localhost/msg/abc/"` on Linux.
/// - `csp_img_origin`: e.g. `"http://oo-img.localhost"` on Windows or `"oo-img://localhost"` on Linux.
pub fn sanitize_email_html(
    html: &str,
    cid_images: &HashMap<String, Vec<u8>>,
    remote_images: &HashMap<String, Vec<u8>>,
    image_url_prefix: &str,
    csp_img_origin: &str,
) -> Result<SanitizedDocument, SanitizeError> {
    let prog = sanitize_email_html_inner(
        html,
        cid_images,
        RemoteImagePolicy::Prefetched(remote_images),
        image_url_prefix,
        csp_img_origin,
    )?;
    let served_images = prog
        .slots
        .into_iter()
        .filter_map(|slot| match slot {
            ServedImageSlot::Ready(img) => Some(img),
            ServedImageSlot::PendingRemote { .. } => None,
        })
        .collect();
    Ok(SanitizedDocument {
        html: prog.html,
        csp: prog.csp,
        served_images,
        external_sources: prog.external_sources,
        stats: prog.stats,
    })
}

/// Single-pass progressive email HTML sanitizer: resolves inline (`cid:` / `data:`) images
/// immediately and, when `allow_remote_images` is `true`, assigns approved remote image URLs
/// to `PendingRemote` custom-scheme slots so the reading pane paints immediately without
/// blocking on network I/O.
pub fn sanitize_email_html_progressive(
    html: &str,
    cid_images: &HashMap<String, Vec<u8>>,
    allow_remote_images: bool,
    image_url_prefix: &str,
    csp_img_origin: &str,
) -> Result<ProgressiveSanitizedDocument, SanitizeError> {
    sanitize_email_html_inner(
        html,
        cid_images,
        RemoteImagePolicy::Lazy {
            allow_remote: allow_remote_images,
        },
        image_url_prefix,
        csp_img_origin,
    )
}

fn sanitize_email_html_inner(
    html: &str,
    cid_images: &HashMap<String, Vec<u8>>,
    remote_policy: RemoteImagePolicy<'_>,
    image_url_prefix: &str,
    csp_img_origin: &str,
) -> Result<ProgressiveSanitizedDocument, SanitizeError> {
    if html.len() > MAXIMUM_READ_HTML_LENGTH {
        return Err(SanitizeError::TooLarge);
    }

    let doc = kuchikiki::parse_html().one(html);
    let mut table = ImageTable::new(image_url_prefix, cid_images, remote_policy);
    // A <base> address silently completes relative links; senders use it to hide where links go.
    // (shown as its host, or as the cleaned-up text when it isn't a valid address, as in real phishing mail)
    let base_host = doc
        .select_first("base[href]")
        .ok()
        .and_then(|b| b.attributes.borrow().get("href").map(str::to_string))
        .and_then(|raw| {
            try_parse_link(&raw).and_then(|u| link_host(&u)).or_else(|| {
                let clean: String = raw
                    .trim()
                    .chars()
                    .filter(|c| !c.is_control() && *c != '\u{FFFD}')
                    .take(80)
                    .collect();
                (!clean.is_empty()).then_some(clean)
            })
        });
    let mut hidden_links = 0usize;
    let mut deceptive: Option<(String, String)> = None;

    // Collect all nodes first so we can mutate/remove safely.
    let nodes: Vec<NodeRef> = doc.descendants().collect();
    let tags = allowed_tags();
    let attrs_ok = allowed_attrs();

    for node in nodes {
        // Strip comments (can hide IE conditional comments / tracking hacks)
        if matches!(node.data(), NodeData::Comment(_)) {
            node.detach();
            continue;
        }

        let Some(el) = node.as_element() else {
            continue;
        };
        let tag_name = el.name.local.as_ref().to_ascii_lowercase();

        // Completely drop active/dangerous subtrees
        if matches!(
            tag_name.as_str(),
            "script"
                | "noscript"
                | "iframe"
                | "frame"
                | "frameset"
                | "object"
                | "embed"
                | "applet"
                | "svg"
                | "math"
                | "form"
                | "input"
                | "button"
                | "select"
                | "textarea"
                | "audio"
                | "video"
                | "source"
                | "track"
                | "canvas"
                | "template"
                | "link"
                | "base"
                | "meta"
                | "title"
        ) {
            if tag_name == "script" {
                table.stats.scripts_stripped += 1;
            }
            node.detach();
            continue;
        }

        // Unwrap unknown tags (preserve their children, drop the wrapper)
        if !tags.contains(tag_name.as_str()) {
            let children: Vec<NodeRef> = node.children().collect();
            for child in children {
                node.insert_before(child);
            }
            node.detach();
            continue;
        }

        if tag_name == "style" {
            let css_text = node.text_contents();
            let mut beacons = 0usize;
            let safe_css = sanitize_stylesheet(
                &doc,
                &css_text,
                &mut |raw_url, origin| match table.resolve(raw_url, origin) {
                    Some(u) => format!("url('{u}')"),
                    None => "none".to_string(),
                },
                &mut beacons,
            );
            table.stats.css_beacon_rules_filtered += beacons;
            // Replace children of <style>
            for c in node.children().collect::<Vec<_>>() {
                c.detach();
            }
            if safe_css.trim().is_empty() {
                node.detach();
            } else {
                node.append(NodeRef::new_text(safe_css));
            }
            continue;
        }

        // Handle element attributes
        let approved_link = if tag_name == "a" {
            el.attributes
                .borrow()
                .get("href")
                .and_then(try_parse_link)
        } else {
            None
        };
        if tag_name == "a" {
            let raw = el.attributes.borrow().get("href").map(|h| h.trim().to_string()).unwrap_or_default();
            if approved_link.is_none() && base_host.is_some() && !raw.is_empty() && !raw.starts_with('#') {
                hidden_links += 1;
            }
            if let (Some(actual), None) = (approved_link.as_deref().and_then(link_host), &deceptive) {
                if let Some(shown) = shown_link_host(&node.text_contents()) {
                    if !same_site(&shown, &actual) {
                        deceptive = Some((shown, actual));
                    }
                }
            }
        }

        let img_hidden = if tag_name == "img" {
            is_hidden_image(el)
        } else {
            false
        };
        let raw_img_src = if tag_name == "img" {
            el.attributes.borrow().get("src").map(str::to_string)
        } else {
            None
        };
        let raw_bg = el.attributes.borrow().get("background").map(str::to_string);
        let raw_style = el.attributes.borrow().get("style").map(str::to_string);

        // Filter attributes to strict allowlist
        {
            let mut attrs = el.attributes.borrow_mut();
            let keys_to_remove: Vec<ExpandedName> = attrs
                .map
                .keys()
                .filter(|k| {
                    let name = k.local.as_ref().to_ascii_lowercase();
                    name.starts_with("on") || !attrs_ok.contains(name.as_str())
                })
                .cloned()
                .collect();
            for k in keys_to_remove {
                attrs.map.remove(&k);
            }
        }

        if tag_name == "a" {
            if let Some(url) = approved_link {
                let mut attrs = el.attributes.borrow_mut();
                attrs.insert("href", url.clone());
                attrs.insert("data-openoutlook-url", url);
                attrs.insert("target", "_blank".to_string());
                attrs.insert("rel", "noopener noreferrer".to_string());
            }
        }

        if tag_name == "img" {
            if img_hidden {
                table.stats.tracking_pixels_filtered += 1;
                node.detach();
                continue;
            }
            if let Some(src) = raw_img_src {
                if let Some(resolved_url) = table.resolve(&src, "img[src]") {
                    el.attributes.borrow_mut().insert("src", resolved_url);
                } else {
                    let mut attrs = el.attributes.borrow_mut();
                    if attrs.get("alt").is_none() {
                        attrs.insert("alt", "Image blocked or unavailable".to_string());
                    }
                    attrs.insert("data-oo-blocked-img", "1".to_string());
                }
            }
        }

        let mut final_style = raw_style
            .as_deref()
            .map(|s| {
                sanitize_inline_style(s, &format!("style attr on {tag_name}"), &mut |raw_u, org| {
                    match table.resolve(raw_u, org) {
                        Some(u) => format!("url('{u}')"),
                        None => "none".to_string(),
                    }
                })
            })
            .unwrap_or_default();

        if let Some(bg) = raw_bg {
            if let Some(resolved) = table.resolve(&bg, &format!("background attr on {tag_name}")) {
                if !final_style.is_empty() && !final_style.ends_with(';') {
                    final_style.push(';');
                }
                final_style.push_str(&format!("background-image:url('{resolved}')"));
            }
        }

        {
            let mut attrs = el.attributes.borrow_mut();
            if final_style.is_empty() {
                attrs.remove("style");
            } else {
                attrs.insert("style", final_style);
            }
        }
    }

    let csp = format!(
        "default-src 'none'; img-src {csp_img_origin}; style-src 'unsafe-inline'; \
         font-src 'none'; connect-src 'none'; media-src 'none'; object-src 'none'; \
         frame-src 'none'; form-action 'none'; base-uri 'none'; script-src 'none'"
    );

    // Ensure <head> exists and prepend base style + CSP meta + viewport meta
    if let Ok(mut head_iter) = doc.select("head") {
        if let Some(head) = head_iter.next() {
            let head_node = head.as_node();

            let base_style = NodeRef::new_element(
                QualName::new(None, ns!(html), LocalName::from("style")),
                Vec::<(ExpandedName, Attribute)>::new(),
            );
            base_style.append(NodeRef::new_text(
                ":root,html{background:#fff;color:#000;color-scheme:light only;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;} \
                 body{margin:16px;word-wrap:break-word;background:#fff;color:#000;} \
                 img[data-oo-blocked-img]{display:inline-block;padding:4px 8px;border:1px dashed #c8c6c4;background:#faf9f8;color:#605e5c;font-size:12px;border-radius:3px;}",
            ));

            let cs_meta = NodeRef::new_element(
                QualName::new(None, ns!(html), LocalName::from("meta")),
                vec![
                    (
                        ExpandedName::new("", "name"),
                        Attribute {
                            prefix: None,
                            value: "color-scheme".to_string(),
                        },
                    ),
                    (
                        ExpandedName::new("", "content"),
                        Attribute {
                            prefix: None,
                            value: "light only".to_string(),
                        },
                    ),
                ],
            );

            let csp_meta = NodeRef::new_element(
                QualName::new(None, ns!(html), LocalName::from("meta")),
                vec![
                    (
                        ExpandedName::new("", "http-equiv"),
                        Attribute {
                            prefix: None,
                            value: "Content-Security-Policy".to_string(),
                        },
                    ),
                    (
                        ExpandedName::new("", "content"),
                        Attribute {
                            prefix: None,
                            value: csp.clone(),
                        },
                    ),
                ],
            );

            let vp_meta = NodeRef::new_element(
                QualName::new(None, ns!(html), LocalName::from("meta")),
                vec![
                    (
                        ExpandedName::new("", "name"),
                        Attribute {
                            prefix: None,
                            value: "viewport".to_string(),
                        },
                    ),
                    (
                        ExpandedName::new("", "content"),
                        Attribute {
                            prefix: None,
                            value: "width=device-width, initial-scale=1".to_string(),
                        },
                    ),
                ],
            );

            head_node.prepend(base_style);
            head_node.prepend(cs_meta);
            head_node.prepend(csp_meta);
            head_node.append(vp_meta);
        }
    }

    let external_sources: Vec<HtmlImageSource> = table
        .seen_sources
        .values()
        .filter(|s| s.contacts_external_site)
        .cloned()
        .collect();
    table.stats.remote_images_blocked = external_sources
        .iter()
        .filter(|s| !table.key_to_url.contains_key(&s.key))
        .count();

    let mut out_bytes = Vec::new();
    doc.serialize(&mut out_bytes).expect("serialize HTML5");
    let serialized = String::from_utf8_lossy(&out_bytes).into_owned();
    let final_html = if serialized.to_ascii_lowercase().starts_with("<!doctype") {
        serialized
    } else {
        format!("<!doctype html>{serialized}")
    };

    table.stats.phishing_warning = if let (Some(host), true) = (&base_host, hidden_links > 0) {
        Some(format!(
            "This message hides where its links go ({hidden_links} link(s) would lead to {host}). It may be a phishing              message: don't click its links or open its attachments unless you trust the sender."
        ))
    } else {
        deceptive.map(|(shown, actual)| {
            format!(
                "A link in this message shows {shown} but leads to {actual}. It may be a phishing message: don't click                  its links unless you trust the sender."
            )
        })
    };

    Ok(ProgressiveSanitizedDocument {
        html: final_html,
        csp,
        slots: table.slots,
        external_sources,
        stats: table.stats,
        remaining_pixel_budget: table.budget,
    })
}

/// Sanitizes draft/compose HTML safely for either the privileged Compose webview
/// ([`ComposeSanitizeMode::ForEditor`]) or persistent PST storage ([`ComposeSanitizeMode::ForStorage`]).
///
/// - Drops all active/dangerous subtrees (`script`, `iframe`, `style`, `svg`, `object`, `embed`,
///   `form`, `link`, `meta`, `base`, etc.) and all `on*` event attributes.
/// - Rewrites `<a>` links only through [`try_parse_link`] (`http`/`https`/`mailto`).
/// - For `<img>`, allows only validated raster images (`cid:` present in `cid_images` and passing
///   [`validate_image`], or `data:image/...;base64,...` passing [`validate_image`]).
///   - In `ForEditor` mode: `cid:` references are converted to validated `data:` URIs for in-place
///     editing, and only the sanitized inner `<body>` fragment is returned.
///   - In `ForStorage` mode: validated `cid:` references are preserved as `cid:<id>`, raw `blob:` /
///     untrusted `src` attributes are stripped, and a full `<!doctype html><html><body>...</body></html>`
///     document is returned.
#[derive(Debug, Clone)]
pub struct SanitizedComposeEditorHtml {
    pub html: String,
    pub remote_urls: Vec<String>,
}

/// Sanitizes HTML for the Compose editor (`ForEditor` fragment) or for storage/sending
/// (`ForStorage` full HTML document). Preserves safe inline `cid:` / `data:image/` images
/// and (in `ForStorage`) safe `http(s):` remote image URLs while stripping tracking pixels.
pub fn sanitize_compose_html(
    html: &str,
    cid_images: &HashMap<String, Vec<u8>>,
    mode: ComposeSanitizeMode,
) -> Result<String, SanitizeError> {
    let (out, _) = sanitize_compose_html_inner(html, cid_images, mode, None)?;
    Ok(out)
}

/// Sanitizes HTML for the Compose editor, proxying safe remote `http(s):` image URLs
/// through `{remote_url_prefix}{index}` (preserving the original URL in `data-oo-remote-src`
/// so sending restores it) while keeping strict CSP and filtering tracking pixels.
pub fn sanitize_compose_html_for_editor(
    html: &str,
    cid_images: &HashMap<String, Vec<u8>>,
    remote_url_prefix: &str,
) -> Result<SanitizedComposeEditorHtml, SanitizeError> {
    let (html, remote_urls) = sanitize_compose_html_inner(
        html,
        cid_images,
        ComposeSanitizeMode::ForEditor,
        Some(remote_url_prefix),
    )?;
    Ok(SanitizedComposeEditorHtml { html, remote_urls })
}

fn sanitize_compose_html_inner(
    html: &str,
    cid_images: &HashMap<String, Vec<u8>>,
    mode: ComposeSanitizeMode,
    remote_url_prefix: Option<&str>,
) -> Result<(String, Vec<String>), SanitizeError> {
    if html.len() > MAXIMUM_HTML_LENGTH {
        return Err(SanitizeError::TooLarge);
    }

    let doc = kuchikiki::parse_html().one(html);
    let nodes: Vec<NodeRef> = doc.descendants().collect();
    let tags = allowed_tags();
    let attrs_ok = allowed_attrs();
    let mut img_count = 0usize;
    let mut remote_urls: Vec<String> = Vec::new();

    for node in nodes {
        if matches!(node.data(), NodeData::Comment(_)) {
            node.detach();
            continue;
        }
        let Some(el) = node.as_element() else {
            continue;
        };
        let tag_name = el.name.local.as_ref().to_ascii_lowercase();

        // Drop all active/dangerous elements AND <style> blocks (so drafts cannot inject
        // global stylesheets into the privileged compose window).
        if matches!(
            tag_name.as_str(),
            "script"
                | "noscript"
                | "style"
                | "iframe"
                | "frame"
                | "frameset"
                | "object"
                | "embed"
                | "applet"
                | "svg"
                | "math"
                | "form"
                | "input"
                | "button"
                | "select"
                | "textarea"
                | "audio"
                | "video"
                | "source"
                | "track"
                | "canvas"
                | "template"
                | "link"
                | "base"
                | "meta"
                | "title"
        ) {
            node.detach();
            continue;
        }

        if !tags.contains(tag_name.as_str()) {
            let children: Vec<NodeRef> = node.children().collect();
            for child in children {
                node.insert_before(child);
            }
            node.detach();
            continue;
        }

        let approved_link = if tag_name == "a" {
            el.attributes
                .borrow()
                .get("href")
                .and_then(try_parse_link)
        } else {
            None
        };
        let raw_img_src = if tag_name == "img" {
            let attrs = el.attributes.borrow();
            attrs
                .get("data-oo-remote-src")
                .filter(|s| !s.trim().is_empty())
                .or_else(|| attrs.get("src"))
                .map(str::to_string)
        } else {
            None
        };
        let img_is_tracker_or_hidden =
            tag_name == "img" && (is_tracking_pixel(el) || is_hidden_image(el));
        let raw_style = el.attributes.borrow().get("style").map(str::to_string);

        // Apply strict attribute allowlist (strips src, href, background, all on* handlers, etc.)
        {
            let mut attrs = el.attributes.borrow_mut();
            let keys_to_remove: Vec<ExpandedName> = attrs
                .map
                .keys()
                .filter(|k| {
                    let name = k.local.as_ref().to_ascii_lowercase();
                    name.starts_with("on") || !attrs_ok.contains(name.as_str())
                })
                .cloned()
                .collect();
            for k in keys_to_remove {
                attrs.map.remove(&k);
            }
        }

        if tag_name == "a" {
            if let Some(url) = approved_link {
                let mut attrs = el.attributes.borrow_mut();
                attrs.insert("href", url);
                attrs.insert("rel", "noopener noreferrer".to_string());
            }
        }

        if tag_name == "img" {
            if let Some(src) = raw_img_src {
                if img_count < MAXIMUM_IMAGE_SOURCES {
                    let trimmed = src.trim();
                    let lower = trimmed.to_ascii_lowercase();
                    if lower.starts_with("cid:") {
                        let cid = trimmed[4..]
                            .trim()
                            .trim_matches(|c| c == '<' || c == '>');
                        let cid_key = cid.to_ascii_lowercase();
                        if let Some(bytes) = cid_images.get(&cid_key) {
                            if let Ok(info) = validate_image(bytes) {
                                img_count += 1;
                                let final_src = match mode {
                                    ComposeSanitizeMode::ForEditor => {
                                        let b64 =
                                            base64::engine::general_purpose::STANDARD.encode(bytes);
                                        format!("data:{};base64,{b64}", info.mime_type)
                                    }
                                    ComposeSanitizeMode::ForStorage => format!("cid:{cid}"),
                                };
                                el.attributes.borrow_mut().insert("src", final_src);
                            }
                        }
                    } else if lower.starts_with("data:image/") && lower.contains(";base64,") {
                        if let Some(source) = try_parse_image_source(trimmed, "compose img") {
                            if let Some((bytes, info)) = decode_data_image(&source) {
                                img_count += 1;
                                let b64 =
                                    base64::engine::general_purpose::STANDARD.encode(&bytes);
                                el.attributes
                                    .borrow_mut()
                                    .insert("src", format!("data:{};base64,{b64}", info.mime_type));
                            }
                        }
                    } else if !img_is_tracker_or_hidden
                        && (lower.starts_with("https://") || lower.starts_with("http://"))
                    {
                        if let Some(source) = try_parse_image_source(trimmed, "compose img") {
                            if source.kind == ImageSourceKind::Remote {
                                img_count += 1;
                                match (mode, remote_url_prefix) {
                                    (ComposeSanitizeMode::ForEditor, Some(prefix)) => {
                                        let slot_idx = remote_urls.len();
                                        remote_urls.push(source.value.clone());
                                        let mut attrs = el.attributes.borrow_mut();
                                        attrs.insert("src", format!("{prefix}{slot_idx}"));
                                        attrs.insert("data-oo-remote-src", source.value);
                                    }
                                    (ComposeSanitizeMode::ForStorage, _) => {
                                        el.attributes.borrow_mut().insert("src", source.value);
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                }
            }
        }

        let final_style = raw_style
            .as_deref()
            .map(|s| sanitize_inline_style(s, "compose style", &mut |_, _| "none".to_string()))
            .unwrap_or_default();
        {
            let mut attrs = el.attributes.borrow_mut();
            if final_style.is_empty() {
                attrs.remove("style");
            } else {
                attrs.insert("style", final_style);
            }
        }
    }

    match mode {
        ComposeSanitizeMode::ForEditor => {
            let mut out_bytes = Vec::new();
            if let Ok(mut body_iter) = doc.select("body") {
                if let Some(body) = body_iter.next() {
                    for child in body.as_node().children() {
                        child.serialize(&mut out_bytes).expect("serialize fragment");
                    }
                }
            }
            Ok((String::from_utf8_lossy(&out_bytes).into_owned(), remote_urls))
        }
        ComposeSanitizeMode::ForStorage => {
            let mut out_bytes = Vec::new();
            doc.serialize(&mut out_bytes).expect("serialize HTML5");
            let serialized = String::from_utf8_lossy(&out_bytes).into_owned();
            let final_html = if serialized.to_ascii_lowercase().starts_with("<!doctype") {
                serialized
            } else {
                format!("<!doctype html>{serialized}")
            };
            Ok((final_html, remote_urls))
        }
    }
}

/// Turns plain text into a safe HTML document for messages without an HTML body.
pub fn plain_text_to_safe_html(text: &str) -> String {
    let escaped = text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        "<!doctype html><html><head>\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; script-src 'none'\">\
         <style>html{{background:#fff;color:#000;color-scheme:light}}body{{margin:16px;font:14px/1.5 -apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif}}pre{{white-space:pre-wrap;word-break:break-word;margin:0;font-family:inherit}}</style>\
         </head><body><pre>{escaped}</pre></body></html>"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG_1X1: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8,
        0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00,
        0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    #[test]
    fn strips_scripts_beacons_and_rewrites_cid() {
        let html = r#"
        <html><head><style>
            @media print { body { background: url(https://tracker.example/print.png); } }
            #_two50 { background-image: url(https://tracker.example/amex.png); }
            .card { border: 1px solid #ddd; border-radius: 8px; padding: 12px; }
        </style></head>
        <body onload="alert(1)">
            <script>alert('xss')</script>
            <div id="_two50"></div>
            <div class="card">
                <img src="cid:Hero@Spike" width="200" height="80">
                <img src="https://tracker.example/pixel.gif" width="1" height="1">
                <img src="https://cdn.example.com/photo.jpg" width="400" height="300">
                <a href="https://example.com/ok" onclick="evil()">Safe Link</a>
                <a href="javascript:alert(2)">Bad Link</a>
            </div>
        </body></html>
        "#;

        let mut cids = HashMap::new();
        cids.insert("hero@spike".to_string(), PNG_1X1.to_vec());
        let remotes = HashMap::new();

        let doc = sanitize_email_html(
            html,
            &cids,
            &remotes,
            "http://oo-img.localhost/msg/1/",
            "http://oo-img.localhost",
        )
        .expect("sanitize");

        assert!(!doc.html.contains("<script"));
        assert!(!doc.html.contains("onload"));
        assert!(!doc.html.contains("onclick"));
        assert!(!doc.html.contains("javascript:"));
        assert!(doc.html.contains("http://oo-img.localhost/msg/1/0"));
        assert!(doc.html.contains("border:1px solid #ddd"));
        assert!(doc.html.contains("border-radius:8px"));
        assert!(doc.html.contains("Content-Security-Policy"));
        assert!(!doc.csp.contains("img-src data:"));
        assert_eq!(doc.served_images.len(), 1);
        assert_eq!(doc.stats.scripts_stripped, 1);
        assert_eq!(doc.stats.tracking_pixels_filtered, 1);
        assert_eq!(doc.stats.css_beacon_rules_filtered, 2);
        // Only the real 400x300 remote photo counts as a blocked external image; tracking pixel & beacons do not!
        assert_eq!(doc.external_sources.len(), 1);
        assert_eq!(doc.external_sources[0].value, "https://cdn.example.com/photo.jpg");
    }

    /// Bulk mailers (seen in a real Taj Hotels message) wrap long tracking links across lines
    /// inside the href. Browsers drop the line breaks; the sanitizer used to drop the link.
    #[test]
    fn links_wrapped_across_lines_are_kept() {
        assert_eq!(
            try_parse_link("https://lnk.example.com/vtrack?clientid=1&ul=\r\nAV0ABQ\tUEB&ml=A1").as_deref(),
            Some("https://lnk.example.com/vtrack?clientid=1&ul=AV0ABQUEB&ml=A1")
        );
        assert_eq!(try_parse_link(" \nhttps://example.com/a\n ").as_deref(), Some("https://example.com/a"));
        // Other control characters and disallowed schemes are still refused.
        assert_eq!(try_parse_link("https://example.com/\u{0}x"), None);
        assert_eq!(try_parse_link("java\nscript:alert(1)"), None);

        let html = "<html><body><a href=\"https://lnk.example.com/vtrack?clientid=190515&amp;ul=\nAV0ABQ&amp;ml=A1\">Book now</a></body></html>";
        let doc = sanitize_email_html(html, &HashMap::new(), &HashMap::new(), "http://oo-img.localhost/msg/t/", "http://oo-img.localhost").unwrap();
        assert!(
            doc.html.contains(r#"href="https://lnk.example.com/vtrack?clientid=190515&amp;ul=AV0ABQ&amp;ml=A1""#),
            "{}",
            doc.html
        );
    }

    #[test]
    fn hidden_and_deceptive_links_raise_a_phishing_warning() {
        let run = |html: &str| {
            sanitize_email_html(html, &HashMap::new(), &HashMap::new(), "oo-img://localhost/msg/1/", "oo-img://localhost")
                .expect("sanitize")
                .stats
                .phishing_warning
        };
        // the trick seen in a real phishing mail: a broken <base> address completes random relative links
        let w = run(
            "<html><head><base href=\" http://\u{FFFD}_otq_giqzswn.ms-teams.us.com/\"></head><body>\
             <a href=\"adijkepdxxuqfgbb\"><img src=\"https://cdn.example.com/a.png\"></a>\
             <a href=\"https://www.easycanvasprints.com/privacy\">Privacy</a></body></html>",
        )
        .expect("base trick flagged");
        assert!(w.contains("1 link(s) would lead to http://_otq_giqzswn.ms-teams.us.com/"), "{w}");
        // valid <base>: shown as its host
        let w = run("<base href=\"https://evil.example.net/x/\"><a href=\"go\">Go</a>").unwrap();
        assert!(w.contains("lead to evil.example.net"), "{w}");
        // the text shows one address, the link goes elsewhere
        let w = run("<a href=\"https://login.evil.example.net/\">https://www.paypal.com/signin</a>").unwrap();
        assert!(w.contains("shows paypal.com but leads to login.evil.example.net"), "{w}");
        // ordinary mail stays quiet: same site, subdomains, plain words, in-page anchors
        assert_eq!(
            run("<a href=\"https://mail.example.com/x\">www.example.com</a> <a href=\"https://a.com\">Click here</a> \
                 <a href=\"#top\">Top</a>"),
            None
        );
    }

    #[test]
    fn non_ascii_css_selector_over_80_bytes_does_not_panic() {
        // Multi-byte UTF-8 char (3 bytes) deliberately straddling byte offset 80.
        let selector = format!(".{}日本語クラス", "a".repeat(78));
        let html = format!(
            "<html><head><style>{selector} {{ color: #123456; }}</style></head><body><p>ok</p></body></html>"
        );
        let doc = sanitize_email_html(
            &html,
            &HashMap::new(),
            &HashMap::new(),
            "oo-img://localhost/msg/1/",
            "oo-img://localhost",
        )
        .expect("sanitize non-ascii selector");
        assert!(doc.html.contains("color:#123456"));
    }

    #[test]
    fn deeply_nested_media_rules_do_not_overflow_stack() {
        let open = "@media screen {".repeat(2000);
        let close = "}".repeat(2000);
        let html = format!(
            "<html><head><style>{open}p{{color:red}}{close}</style></head><body><p>ok</p></body></html>"
        );
        let doc = sanitize_email_html(
            &html,
            &HashMap::new(),
            &HashMap::new(),
            "oo-img://localhost/msg/1/",
            "oo-img://localhost",
        )
        .expect("sanitize deep media");
        assert!(doc.html.contains("<p>ok</p>"));
    }

    #[test]
    fn css_data_url_is_preserved_across_semicolon_split() {
        let b64 = base64::engine::general_purpose::STANDARD.encode(PNG_1X1);
        let html = format!(
            r#"<html><body><div style="background-image:url('data:image/png;base64,{b64}');color:#111;">hi</div></body></html>"#
        );
        let doc = sanitize_email_html(
            &html,
            &HashMap::new(),
            &HashMap::new(),
            "oo-img://localhost/msg/abc/",
            "oo-img://localhost",
        )
        .expect("sanitize data url in css");
        assert_eq!(doc.served_images.len(), 1);
        assert!(doc.html.contains("background-image:url('oo-img://localhost/msg/abc/0')"));
        assert!(doc.html.contains("color:#111"));
    }

    #[test]
    fn malformed_css_prelude_is_rejected() {
        let html = r#"<html><head><style>x}y{color:red} .good{color:#0078d4}</style></head><body><p class="good">hi</p></body></html>"#;
        let doc = sanitize_email_html(
            html,
            &HashMap::new(),
            &HashMap::new(),
            "oo-img://localhost/msg/1/",
            "oo-img://localhost",
        )
        .expect("sanitize");
        assert!(!doc.html.contains("color:red"));
        assert!(doc.html.contains(".good{color:#0078d4}"));
    }

    #[test]
    fn enforces_maximum_image_sources_and_html_size_caps() {
        // Received HTML over the compose cap still renders (large retail newsletters)
        let newsletter = format!("<p>sale</p>{}", "<div>item</div>".repeat(MAXIMUM_HTML_LENGTH / 15 + 1));
        assert!(newsletter.len() > MAXIMUM_HTML_LENGTH);
        let doc = sanitize_email_html(
            &newsletter,
            &HashMap::new(),
            &HashMap::new(),
            "oo-img://localhost/msg/1/",
            "oo-img://localhost",
        )
        .expect("HTML over the compose cap must still be readable");
        assert!(doc.html.contains("sale"));

        // Oversized HTML
        let huge = "a".repeat(MAXIMUM_READ_HTML_LENGTH + 1);
        assert!(matches!(
            sanitize_email_html(
                &huge,
                &HashMap::new(),
                &HashMap::new(),
                "oo-img://localhost/msg/1/",
                "oo-img://localhost",
            ),
            Err(SanitizeError::TooLarge)
        ));

        // > 64 unique CID images: resolve() must stop at MAXIMUM_IMAGE_SOURCES
        let mut cids = HashMap::new();
        let mut imgs = String::new();
        for i in 0..80 {
            let key = format!("img{i}@test");
            cids.insert(key.clone(), PNG_1X1.to_vec());
            imgs.push_str(&format!(r#"<img src="cid:{key}" width="10" height="10">"#));
        }
        let html = format!("<html><body>{imgs}</body></html>");
        let doc = sanitize_email_html(
            &html,
            &cids,
            &HashMap::new(),
            "oo-img://localhost/msg/1/",
            "oo-img://localhost",
        )
        .expect("sanitize 80 imgs");
        assert_eq!(doc.served_images.len(), MAXIMUM_IMAGE_SOURCES);
        assert_eq!(doc.stats.total_images_found, MAXIMUM_IMAGE_SOURCES);
    }

    #[test]
    fn compose_sanitizer_strips_xss_iframes_and_preserves_valid_inline_images() {
        let mut cids = HashMap::new();
        cids.insert("clip1@openoutlook".to_string(), PNG_1X1.to_vec());
        let hostile_draft = r#"<!doctype html><html><head><style>body{display:none}</style></head>
        <body onload="evil()">
          <p><strong>Hello</strong> <a href="https://example.com" onclick="bad()">link</a> <a href="javascript:alert(1)">bad</a></p>
          <script>window.__TAURI__.core.invoke('pwn')</script>
          <iframe src="data:text/html,<script>alert(1)</script>"></iframe>
          <img src="cid:clip1@openoutlook" width="320" style="width:320px;height:auto;background:url(https://evil.test/x)">
          <img src="blob:tauri://localhost/dead-blob">
          <img src="https://evil.test/remote.png">
        </body></html>"#;

        let for_editor =
            sanitize_compose_html(hostile_draft, &cids, ComposeSanitizeMode::ForEditor)
                .expect("editor sanitize");
        assert!(!for_editor.contains("<script"));
        assert!(!for_editor.contains("<iframe"));
        assert!(!for_editor.contains("<style"));
        assert!(!for_editor.contains("onload"));
        assert!(!for_editor.contains("onclick"));
        assert!(!for_editor.contains("javascript:"));
        assert!(!for_editor.contains("blob:"));
        assert!(!for_editor.contains("https://evil.test"));
        assert!(for_editor.contains("data:image/png;base64,"));
        assert!(for_editor.contains("https://example.com"));
        assert!(for_editor.contains("width:320px"));

        let for_storage =
            sanitize_compose_html(hostile_draft, &cids, ComposeSanitizeMode::ForStorage)
                .expect("storage sanitize");
        assert!(for_storage.to_ascii_lowercase().starts_with("<!doctype html>"));
        assert!(!for_storage.contains("<script"));
        assert!(!for_storage.contains("<iframe"));
        assert!(!for_storage.contains("blob:"));
        assert!(for_storage.contains("cid:clip1@openoutlook"));
    }

    #[test]
    fn strips_dark_color_scheme_media_queries_to_prevent_white_on_white() {
        let html = r#"<!doctype html><html><head><style>
            .headline { color: #111111; }
            @media (prefers-color-scheme: dark) {
                .headline { color: #f5f5f5 !important; }
                .header { background-color: #333333 !important; }
            }
            @media screen and (max-width: 600px) {
                .headline { font-size: 18px; }
            }
        </style></head><body><div class="header"><h1 class="headline">Deals</h1></div></body></html>"#;

        let doc = sanitize_email_html(
            html,
            &HashMap::new(),
            &HashMap::new(),
            "oo-img://localhost/msg/1/",
            "oo-img://localhost",
        )
        .expect("sanitize dark media");
        assert!(!doc.html.contains("prefers-color-scheme"));
        assert!(!doc.html.contains("#f5f5f5"));
        assert!(!doc.html.contains("#333333"));
        assert!(doc.html.contains("#111111"));
        assert!(doc.html.contains("max-width: 600px"));
        assert!(doc.html.contains("light only"));
    }

    #[test]
    fn progressive_sanitize_creates_pending_remote_slots_only_when_allowed() {
        let html = r#"<html><body>
            <img src="https://cdn.example.com/hero.png" width="400" height="200">
            <img src="https://tracker.example.com/px.gif" width="1" height="1">
            <img src="cid:logo@openoutlook">
        </body></html>"#;
        let mut cids = HashMap::new();
        cids.insert("logo@openoutlook".to_string(), PNG_1X1.to_vec());

        // Blocked remote images
        let blocked = sanitize_email_html_progressive(
            html,
            &cids,
            false,
            "http://oo-img.localhost/msg/tok/",
            "http://oo-img.localhost",
        )
        .expect("progressive blocked");
        assert_eq!(blocked.stats.inline_images_resolved, 1);
        assert_eq!(blocked.stats.remote_images_blocked, 1);
        assert_eq!(blocked.stats.remote_images_loaded, 0);
        assert_eq!(blocked.stats.tracking_pixels_filtered, 1);
        assert_eq!(blocked.slots.len(), 1);
        assert!(matches!(blocked.slots[0], ServedImageSlot::Ready(_)));
        assert!(blocked.html.contains("data-oo-blocked-img"));
        assert!(!blocked.html.contains("https://cdn.example.com"));

        // Allowed remote images (single-pass PendingRemote)
        let allowed = sanitize_email_html_progressive(
            html,
            &cids,
            true,
            "http://oo-img.localhost/msg/tok/",
            "http://oo-img.localhost",
        )
        .expect("progressive allowed");
        assert_eq!(allowed.stats.inline_images_resolved, 1);
        assert_eq!(allowed.stats.remote_images_blocked, 0);
        assert_eq!(allowed.stats.remote_images_loaded, 1);
        assert_eq!(allowed.stats.tracking_pixels_filtered, 1);
        assert_eq!(allowed.slots.len(), 2);
        assert!(matches!(
            &allowed.slots[0],
            ServedImageSlot::PendingRemote { url, .. } if url == "https://cdn.example.com/hero.png"
        ));
        assert!(matches!(&allowed.slots[1], ServedImageSlot::Ready(_)));
        assert!(allowed.html.contains("http://oo-img.localhost/msg/tok/0"));
        assert!(allowed.html.contains("http://oo-img.localhost/msg/tok/1"));
        assert!(!allowed.html.contains("https://cdn.example.com"));
        assert!(!allowed.html.contains("https://tracker.example.com"));
    }

    #[test]
    fn compose_forward_preserves_remote_images_via_proxy_and_restores_on_send() {
        let html = r#"<html><body>
            <p>Newsletter</p>
            <img src="https://cdn.example.com/hero.jpg" width="600" height="300">
            <img src="https://tracker.example.com/px.gif" width="1" height="1">
        </body></html>"#;

        let ed = sanitize_compose_html_for_editor(
            html,
            &HashMap::new(),
            "http://oo-img.localhost/msg/abc/",
        )
        .expect("editor sanitize");
        assert_eq!(ed.remote_urls, vec!["https://cdn.example.com/hero.jpg"]);
        assert!(ed.html.contains("http://oo-img.localhost/msg/abc/0"));
        assert!(ed.html.contains("data-oo-remote-src=\"https://cdn.example.com/hero.jpg\""));
        assert!(!ed.html.contains("tracker.example.com"));

        let prepared = prepare_outgoing_compose_html(&ed.html, 12345);
        assert!(prepared.html.contains("src=\"https://cdn.example.com/hero.jpg\""));
        assert!(!prepared.html.contains("data-oo-remote-src"));
        assert!(!prepared.html.contains("oo-img.localhost"));

        let stored = sanitize_compose_html(
            &prepared.html,
            &HashMap::new(),
            ComposeSanitizeMode::ForStorage,
        )
        .expect("storage sanitize");
        assert!(stored.contains("src=\"https://cdn.example.com/hero.jpg\""));
    }
}
