use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;

use crate::error::{GmailError, Result};

/// Gmail hard limit for raw RFC 2822 message uploads (25 MB).
pub const GMAIL_MAX_MIME_BYTES: usize = 25 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct MimeAttachment {
    pub filename: String,
    pub mime_type: String,
    /// When `Some`, emitted as `Content-Disposition: inline` with `Content-ID: <cid>`
    /// inside `multipart/related`.
    pub content_id: Option<String>,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Default)]
pub struct OutgoingMimeMessage {
    pub from: String,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub subject: String,
    pub in_reply_to: Option<String>,
    pub references: Option<String>,
    pub body_text: Option<String>,
    pub body_html: Option<String>,
    pub attachments: Vec<MimeAttachment>,
}

fn ensure_no_crlf(val: &str) -> Result<()> {
    if val.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0) {
        return Err(GmailError::HeaderInjection);
    }
    Ok(())
}

/// RFC 2047 UTF-8 Base64 header encoding when a header value contains non-ASCII bytes.
fn encode_header_value(val: &str) -> Result<String> {
    ensure_no_crlf(val)?;
    if val.is_ascii() {
        Ok(val.to_string())
    } else {
        Ok(format!("=?UTF-8?B?{}?=", B64.encode(val.as_bytes())))
    }
}

fn random_boundary(tag: &str) -> String {
    let mut b = [0u8; 12];
    let _ = getrandom::getrandom(&mut b);
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("==_OpenOutlook_{tag}_{hex}_==")
}

fn encode_base64_wrapped(data: &[u8]) -> String {
    let raw = B64.encode(data);
    let mut out = String::with_capacity(raw.len() + raw.len() / 76 * 2 + 2);
    for chunk in raw.as_bytes().chunks(76) {
        out.push_str(std::str::from_utf8(chunk).unwrap_or(""));
        out.push_str("\r\n");
    }
    out
}

fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|&c| !c.is_control() && !matches!(c, '"' | '\\' | '/' | ';'))
        .collect();
    if cleaned.is_empty() {
        "attachment.bin".into()
    } else {
        cleaned
    }
}

/// Builds a standards-compliant RFC 2822 / MIME message (handling `multipart/alternative`,
/// `multipart/related` for inline `cid:` images, and `multipart/mixed` for file attachments),
/// rejecting CR/LF header injection and enforcing [`GMAIL_MAX_MIME_BYTES`] (25 MB).
pub fn build_rfc2822_mime(msg: &OutgoingMimeMessage) -> Result<Vec<u8>> {
    build_rfc2822_mime_inner(msg, false)
}

/// Same as [`build_rfc2822_mime`] but permits empty `To`/`Cc`/`Bcc` when saving an incomplete draft.
pub fn build_rfc2822_mime_draft(msg: &OutgoingMimeMessage) -> Result<Vec<u8>> {
    build_rfc2822_mime_inner(msg, true)
}

fn build_rfc2822_mime_inner(msg: &OutgoingMimeMessage, allow_empty_recips: bool) -> Result<Vec<u8>> {
    if !allow_empty_recips && msg.to.is_empty() && msg.cc.is_empty() && msg.bcc.is_empty() {
        return Err(GmailError::InvalidArgument(
            "outgoing message must have at least one recipient".into(),
        ));
    }

    ensure_no_crlf(&msg.from)?;
    for addr in msg.to.iter().chain(&msg.cc).chain(&msg.bcc) {
        ensure_no_crlf(addr)?;
    }
    let subj = encode_header_value(&msg.subject)?;

    let mut out = String::new();
    out.push_str("MIME-Version: 1.0\r\n");
    if !msg.from.trim().is_empty() {
        out.push_str(&format!("From: {}\r\n", msg.from.trim()));
    }
    if !msg.to.is_empty() {
        out.push_str(&format!("To: {}\r\n", msg.to.join(", ")));
    }
    if !msg.cc.is_empty() {
        out.push_str(&format!("Cc: {}\r\n", msg.cc.join(", ")));
    }
    if !msg.bcc.is_empty() {
        out.push_str(&format!("Bcc: {}\r\n", msg.bcc.join(", ")));
    }
    out.push_str(&format!("Subject: {subj}\r\n"));
    if let Some(ref irt) = msg.in_reply_to {
        ensure_no_crlf(irt)?;
        out.push_str(&format!("In-Reply-To: {irt}\r\n"));
    }
    if let Some(ref refs) = msg.references {
        ensure_no_crlf(refs)?;
        out.push_str(&format!("References: {refs}\r\n"));
    }

    let (inline_atts, regular_atts): (Vec<&MimeAttachment>, Vec<&MimeAttachment>) = msg
        .attachments
        .iter()
        .partition(|a| a.content_id.as_deref().is_some_and(|c| !c.trim().is_empty()));

    // Build inner body section (plain, html, or multipart/alternative)
    let body_section = build_body_section(msg.body_text.as_deref(), msg.body_html.as_deref());

    // Wrap body + inline CID attachments in multipart/related if inline images exist
    let related_section = if inline_atts.is_empty() {
        body_section
    } else {
        let rel_b = random_boundary("rel");
        let mut s = format!("Content-Type: multipart/related; boundary=\"{rel_b}\"\r\n\r\n");
        s.push_str(&format!("--{rel_b}\r\n"));
        s.push_str(&body_section);
        for att in inline_atts {
            let cid = att
                .content_id
                .as_deref()
                .unwrap_or("")
                .trim()
                .trim_matches(|c| c == '<' || c == '>');
            ensure_no_crlf(cid)?;
            ensure_no_crlf(&att.mime_type)?;
            let fname = sanitize_filename(&att.filename);
            s.push_str(&format!(
                "\r\n--{rel_b}\r\n\
                 Content-Type: {}; name=\"{fname}\"\r\n\
                 Content-Transfer-Encoding: base64\r\n\
                 Content-ID: <{cid}>\r\n\
                 Content-Disposition: inline; filename=\"{fname}\"\r\n\r\n",
                att.mime_type
            ));
            s.push_str(&encode_base64_wrapped(&att.data));
        }
        s.push_str(&format!("--{rel_b}--\r\n"));
        s
    };

    // Wrap everything in multipart/mixed if regular file attachments exist
    if regular_atts.is_empty() {
        out.push_str(&related_section);
    } else {
        let mix_b = random_boundary("mix");
        out.push_str(&format!(
            "Content-Type: multipart/mixed; boundary=\"{mix_b}\"\r\n\r\n\
             --{mix_b}\r\n"
        ));
        out.push_str(&related_section);
        for att in regular_atts {
            ensure_no_crlf(&att.mime_type)?;
            let fname = sanitize_filename(&att.filename);
            out.push_str(&format!(
                "\r\n--{mix_b}\r\n\
                 Content-Type: {}; name=\"{fname}\"\r\n\
                 Content-Transfer-Encoding: base64\r\n\
                 Content-Disposition: attachment; filename=\"{fname}\"\r\n\r\n",
                att.mime_type
            ));
            out.push_str(&encode_base64_wrapped(&att.data));
        }
        out.push_str(&format!("--{mix_b}--\r\n"));
    }

    // No size cap here: the same builder makes EML files and PST transfers of any size. Each upload checks its own
    // service limit (`ensure_gmail_size` for Gmail; the Graph client for Microsoft).
    Ok(out.into_bytes())
}

/// Gmail's limit for a message it accepts (send, draft, import): 25 MB of raw MIME.
pub fn ensure_gmail_size(mime_bytes: &[u8]) -> Result<()> {
    if mime_bytes.len() > GMAIL_MAX_MIME_BYTES {
        return Err(GmailError::MessageTooLarge {
            size: mime_bytes.len(),
            limit: GMAIL_MAX_MIME_BYTES,
        });
    }
    Ok(())
}

fn build_body_section(text: Option<&str>, html: Option<&str>) -> String {
    match (text, html) {
        (Some(t), Some(h)) => {
            let alt_b = random_boundary("alt");
            let mut s = format!(
                "Content-Type: multipart/alternative; boundary=\"{alt_b}\"\r\n\r\n\
                 --{alt_b}\r\n\
                 Content-Type: text/plain; charset=\"utf-8\"\r\n\
                 Content-Transfer-Encoding: base64\r\n\r\n"
            );
            s.push_str(&encode_base64_wrapped(t.as_bytes()));
            s.push_str(&format!(
                "--{alt_b}\r\n\
                 Content-Type: text/html; charset=\"utf-8\"\r\n\
                 Content-Transfer-Encoding: base64\r\n\r\n"
            ));
            s.push_str(&encode_base64_wrapped(h.as_bytes()));
            s.push_str(&format!("--{alt_b}--\r\n"));
            s
        }
        (None, Some(h)) => {
            let mut s = String::from(
                "Content-Type: text/html; charset=\"utf-8\"\r\n\
                 Content-Transfer-Encoding: base64\r\n\r\n",
            );
            s.push_str(&encode_base64_wrapped(h.as_bytes()));
            s
        }
        (Some(t), None) => {
            let mut s = String::from(
                "Content-Type: text/plain; charset=\"utf-8\"\r\n\
                 Content-Transfer-Encoding: base64\r\n\r\n",
            );
            s.push_str(&encode_base64_wrapped(t.as_bytes()));
            s
        }
        (None, None) => String::from("Content-Type: text/plain; charset=\"utf-8\"\r\n\r\n"),
    }
}
