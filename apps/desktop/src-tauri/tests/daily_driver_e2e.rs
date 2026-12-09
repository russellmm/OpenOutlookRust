//! Full-Stack Daily-Driver End-to-End Integration Suite for OpenOutlookRust.
//!
//! Exercises the real Rust application stack in an isolated temp directory (never touching real
//! user accounts, PSTs, credentials, or config files) as a daily-driver email, calendar,
//! reminders, contacts, and PST archive user:
//!
//! 1. Creating Unicode-512 `.pst` archives on disk, read-only vs writable safety guards,
//!    nested folder CRUD (create, rename, move, special-folder protection, soft/hard delete),
//!    and full `opst_check` + `opst_verify` + `validate` integrity verification.
//! 2. Live loopback HTTP Mock Microsoft Graph v1.0 & Google Gmail v1 cloud servers driven by
//!    real `GraphClient::with_base_url` and `GmailClient::with_base_url` + real `AccountMirror`
//!    PST + SQLite WAL mirrors: receiving mail, composing with inline `data:`->`cid:` images and
//!    attachments, sending Hotmail -> Gmail, self-sending (keeping BOTH Sent Items & Inbox),
//!    Reply / Reply-All / Forward with remote `https://` image preservation, Draft save & send,
//!    and full PST verification of both cloud mirrors.
//! 3. Simultaneous 4-store daily triage: cross-PST Copy & Move between Hotmail Mirror, Gmail
//!    Mirror, writable `Archive_2026.pst`, and read-only `Legacy_RO.pst`; Read/Unread & Flag
//!    mutations queued in SQLite WAL outbox and pushed via Graph `$batch`; Soft Delete,
//!    Permanent Delete with tombstone non-resurrection, Empty Deleted Items; and full
//!    `opst_check` + `opst_verify` across ALL 4 PST files on disk.
//! 4. Sandboxed Reading Pane security pipeline (`oo-html`): progressive sanitization, blocked vs
//!    trusted remote images, 1x1 tracker & CSS beacon stripping, dark-mode CSS neutralization,
//!    phishing mismatched-link detection, attachment byte fidelity, and safe link parsing.
//! 5. 19-Rule Junk Cleaner & Inbox Cleaner (`oo-junk`) running on real PST-extracted messages:
//!    Safe Sender bypass, Blocked Sender/TLD, Brand Impersonation, Hidden Unicode, From-line
//!    keywords, tab mutual-exclusion mutations, and Outlook `.txt` export/import round-trip.
//! 6. Accent-folded PST search (`openpst-rs`), message-list arrangement & neighbor selection
//!    (`oo-domain::message_view`), live Graph Calendar CRUD + overlap layout, live Graph
//!    Reminders snooze/dismiss + persistent `RemindersStateStore`, live Graph Contacts CRUD +
//!    Contact Photo upload/download + A-Z jump map, recipient autocomplete/Check Names, and
//!    atomic `UiState` / `AppSettings` / `FolderOrderStore` / `RecentRecipientsStore` persistence.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::{STANDARD as B64, URL_SAFE_NO_PAD as B64URL};
use oo_domain::message_view::{
    ArrangeOptions, ListFilter, ListRow, SortDir, SortField, arrange_messages_local,
    compute_neighbor_after_removal,
};
use oo_domain::{
    AppSettings, CalendarEvent, CalendarViewMode, ContactsViewOptions, FlagStatus,
    FolderOrderStore, FolderRole, RecentRecipientsStore, RecipientEntry, RecipientSource,
    RemindersStateStore, UiState, UiStatePatch, accept_recipient_token, arrange_contacts,
    build_calendar_view_local, current_recipient_token, filter_recipients_for_book,
    suggest_for_field_input,
};
use oo_gmail::{
    GmailClient, MimeAttachment, OutgoingMimeMessage, build_rfc2822_mime,
};
use oo_graph::{
    GraphCalendarEventUpsert, GraphClient, GraphContactUpsert, GraphOutgoingAttachment,
    GraphOutgoingMail, PermanentDeleteGuard,
};
use oo_html::{
    build_signature_html, build_table_html, html_to_plain_text, mentions_missing_attachment,
    plain_text_to_compose_html, prepare_outgoing_compose_html, sanitize_compose_html_for_editor,
    sanitize_email_html_progressive, try_parse_link, ServedImageSlot,
};
use oo_junk::{
    JunkEngine, JunkKeywords, JunkLists, JunkRuleOptions, MessageInspectInput, JunkAction,
};
use oo_mirror::{
    AccountMirror, DEFAULT_SYNC_WINDOW_MONTHS, RemoteMirrorAttachment, RemoteMirrorMessage,
    RemoteMirrorRecipient, unix_to_filetime,
};
use openpst_rs::{ImportAttachment, ImportMessage, Pst, SearchOptions};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

// ==================== ISOLATED TEMP WORKSPACE & FIXTURES ====================

struct TestWorkspace(PathBuf);

impl TestWorkspace {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "openoutlook_daily_driver_{tag}_{}_{}_{}",
            std::process::id(),
            n,
            nanos
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create isolated test workspace");
        Self(dir)
    }
}

impl Drop for TestWorkspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

/// Valid 2x2 RGBA PNG (real image header & pixel dimensions, passes `oo_html::validate_image`).
fn sample_png_2x2() -> Vec<u8> {
    // Minimal valid 2x2 red PNG
    let b64 = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAEklEQVR42mP8z8DwHwyZGBgAAA8BAQ/uV2nSAAAAAElFTkSuQmCC";
    B64.decode(b64).expect("decode 2x2 png")
}

/// Valid 1x1 transparent tracking-pixel PNG.
fn sample_png_1x1() -> Vec<u8> {
    let b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    B64.decode(b64).expect("decode 1x1 png")
}

/// Runs full `opst_check` + `opst_verify` on a PST and asserts zero structural/CRC problems.
fn assert_pst_healthy(pst: &Pst, label: &str) {
    let (chk, chk_txt) = pst.check().unwrap_or_else(|e| panic!("{label}: check failed: {e}"));
    let ver = pst.verify().unwrap_or_else(|e| panic!("{label}: verify failed: {e}"));
    assert_eq!(
        chk.problems, 0,
        "{label}: opst_check found {} problem(s):\n{chk_txt}",
        chk.problems
    );
    assert_eq!(
        ver.crc_errors, 0,
        "{label}: opst_verify found {} CRC error(s)",
        ver.crc_errors
    );
    assert_eq!(
        ver.problems, 0,
        "{label}: opst_verify found {} structural problem(s)",
        ver.problems
    );
    assert!(ver.blocks > 0, "{label}: expected >0 verified blocks");
}

// ==================== IN-PROCESS MOCK CLOUD SERVER (GRAPH + GMAIL) ====================

type MockAttachment = (String, String, Vec<u8>, bool, Option<String>);

#[derive(Clone, Debug)]
struct MockCloudMessage {
    id: String,
    folder_id: String,
    internet_message_id: String,
    subject: String,
    from_name: String,
    from_email: String,
    to: Vec<String>,
    cc: Vec<String>,
    html_body: String,
    is_read: bool,
    flagged: bool,
    received_iso: String,
    attachments: Vec<MockAttachment>,
}

#[derive(Default)]
struct MockCloudState {
    next_id: u64,
    graph_messages: Vec<MockCloudMessage>,
    gmail_messages: Vec<MockCloudMessage>,
    gmail_drafts: HashMap<String, MockCloudMessage>,
    graph_drafts: HashMap<String, MockCloudMessage>,
    graph_events: Vec<Value>,
    graph_reminders: Vec<Value>,
    graph_contacts: Vec<Value>,
    contact_photos: HashMap<String, Vec<u8>>,
    batch_ops_received: Vec<(String, String)>,
    permanent_deletes: Vec<String>,
}

impl MockCloudState {
    fn new_seeded() -> Self {
        let mut st = Self {
            next_id: 100,
            ..Default::default()
        };
        let pdf_bytes = b"%PDF-1.4\n%OpenOutlook Daily Driver Q4 Report\n%%EOF\n".to_vec();
        let png = sample_png_2x2();

        // Seed 2 Graph Inbox messages (1 newsletter with remote images + 1x1 pixel + PDF attachment,
        // 1 normal unread team message)
        st.graph_messages.push(MockCloudMessage {
            id: "g-msg-1".into(),
            folder_id: "inbox".into(),
            internet_message_id: "<newsletter-1@partner.example>".into(),
            subject: "Q4 Architecture Review & Newsletter".into(),
            from_name: "Carol Designer".into(),
            from_email: "carol@partner.example".into(),
            to: vec!["alice@hotmail.com".into()],
            cc: vec!["team@partner.example".into()],
            html_body: concat!(
                "<html><body>",
                "<p>Hi Alice, here is the Q4 deck and banner:</p>",
                "<img src=\"https://cdn.partner.example/hero-banner.png\" width=\"600\" height=\"200\">",
                "<img src=\"https://track.partner.example/open.gif\" width=\"1\" height=\"1\">",
                "<img src=\"cid:logo-inline\" width=\"32\" height=\"32\">",
                "</body></html>"
            )
            .into(),
            is_read: false,
            flagged: false,
            received_iso: "2026-12-09T08:00:00Z".into(),
            attachments: vec![
                ("q4-deck.pdf".into(), "application/pdf".into(), pdf_bytes, false, None),
                ("logo.png".into(), "image/png".into(), png, true, Some("logo-inline".into())),
            ],
        });
        st.graph_messages.push(MockCloudMessage {
            id: "g-msg-2".into(),
            folder_id: "inbox".into(),
            internet_message_id: "<standup-2@partner.example>".into(),
            subject: "Café Sync Notes".into(),
            from_name: "Bob Engineer".into(),
            from_email: "bob@partner.example".into(),
            to: vec!["alice@hotmail.com".into()],
            cc: vec![],
            html_body: "<p>Let's meet at the café tomorrow to finalize the PST export.</p>".into(),
            is_read: false,
            flagged: true,
            received_iso: "2026-12-09T07:15:00Z".into(),
            attachments: vec![],
        });

        // Seed 1 Gmail Inbox message
        st.gmail_messages.push(MockCloudMessage {
            id: "gm-msg-1".into(),
            folder_id: "INBOX".into(),
            internet_message_id: "<gmail-welcome@work.example>".into(),
            subject: "Welcome to Q4 Sprint".into(),
            from_name: "Dana PM".into(),
            from_email: "dana@work.example".into(),
            to: vec!["alice.work@gmail.com".into()],
            cc: vec![],
            html_body: "<p>Sprint kicks off Monday — please review attached timeline.</p>".into(),
            is_read: false,
            flagged: false,
            received_iso: "2026-12-09T06:45:00Z".into(),
            attachments: vec![(
                "timeline.txt".into(),
                "text/plain".into(),
                b"Week 1: Core\nWeek 2: Verify\n".to_vec(),
                false,
                None,
            )],
        });

        // Seed 1 Calendar event & 2 active Reminders
        st.graph_events.push(json!({
            "id": "ev-seed-1",
            "subject": "Daily Engineering Standup",
            "bodyPreview": "Quick 15m sync",
            "start": { "dateTime": "2026-12-09T17:00:00.0000000", "timeZone": "UTC" },
            "end": { "dateTime": "2026-12-09T17:30:00.0000000", "timeZone": "UTC" },
            "isAllDay": false,
            "showAs": "busy",
            "isReminderOn": true,
            "reminderMinutesBeforeStart": 15,
            "location": { "displayName": "Teams Room A" },
            "attendees": [
                { "emailAddress": { "name": "Carol", "address": "carol@partner.example" } }
            ]
        }));
        st.graph_reminders.push(json!({
            "eventId": "ev-seed-1",
            "eventSubject": "Daily Engineering Standup",
            "eventStartTime": { "dateTime": "2026-12-09T17:00:00", "timeZone": "UTC" },
            "eventEndTime": { "dateTime": "2026-12-09T17:30:00", "timeZone": "UTC" },
            "eventLocation": { "displayName": "Teams Room A" }
        }));
        st.graph_reminders.push(json!({
            "eventId": "ev-seed-2",
            "eventSubject": "Submit Expense Report",
            "eventStartTime": { "dateTime": "2026-12-09T18:00:00", "timeZone": "UTC" },
            "eventEndTime": { "dateTime": "2026-12-09T18:30:00", "timeZone": "UTC" },
            "eventLocation": { "displayName": "" }
        }));

        // Seed 2 Contacts (1 with email, 1 phone-only)
        st.graph_contacts.push(json!({
            "id": "ct-1",
            "displayName": "Carol Designer",
            "givenName": "Carol",
            "surname": "Designer",
            "companyName": "Acme Studio",
            "jobTitle": "Lead Designer",
            "emailAddresses": [{ "address": "carol@partner.example", "name": "Carol Designer" }],
            "mobilePhone": "+1-555-0101",
            "businessPhones": ["+1-555-0199"],
            "homePhones": [],
            "personalNotes": "Prefers afternoon meetings"
        }));
        st.graph_contacts.push(json!({
            "id": "ct-2",
            "displayName": "Bob PhoneOnly",
            "givenName": "Bob",
            "surname": "PhoneOnly",
            "companyName": "Field Ops",
            "jobTitle": "Technician",
            "emailAddresses": [],
            "mobilePhone": "+1-555-0202",
            "businessPhones": [],
            "homePhones": [],
            "personalNotes": "No email stored"
        }));
        st
    }

    fn alloc_id(&mut self, prefix: &str) -> String {
        self.next_id += 1;
        format!("{prefix}-{}", self.next_id)
    }
}

fn graph_msg_to_json(m: &MockCloudMessage) -> Value {
    json!({
        "id": m.id,
        "internetMessageId": m.internet_message_id,
        "subject": m.subject,
        "receivedDateTime": m.received_iso,
        "sentDateTime": m.received_iso,
        "isRead": m.is_read,
        "hasAttachments": !m.attachments.is_empty(),
        "importance": "normal",
        "flag": { "flagStatus": if m.flagged { "flagged" } else { "notFlagged" } },
        "from": { "emailAddress": { "name": m.from_name, "address": m.from_email } },
        "toRecipients": m.to.iter().map(|a| json!({ "emailAddress": { "name": a, "address": a } })).collect::<Vec<_>>(),
        "ccRecipients": m.cc.iter().map(|a| json!({ "emailAddress": { "name": a, "address": a } })).collect::<Vec<_>>(),
        "body": { "contentType": "html", "content": m.html_body }
    })
}

fn gmail_msg_to_json(m: &MockCloudMessage) -> Value {
    let mut labels = vec![m.folder_id.clone()];
    if !m.is_read {
        labels.push("UNREAD".into());
    }
    if m.flagged {
        labels.push("STARRED".into());
    }
    let mut parts = vec![json!({
        "partId": "0",
        "mimeType": "text/html",
        "filename": "",
        "headers": [],
        "body": { "size": m.html_body.len(), "data": B64URL.encode(m.html_body.as_bytes()) }
    })];
    for (idx, (fname, mime, bytes, inline, cid)) in m.attachments.iter().enumerate() {
        let mut hdrs = Vec::new();
        if let Some(c) = cid {
            hdrs.push(json!({ "name": "Content-ID", "value": format!("<{c}>") }));
        }
        hdrs.push(json!({
            "name": "Content-Disposition",
            "value": if *inline { "inline" } else { "attachment" }
        }));
        parts.push(json!({
            "partId": format!("{}", idx + 1),
            "mimeType": mime,
            "filename": fname,
            "headers": hdrs,
            "body": { "size": bytes.len(), "data": B64URL.encode(bytes) }
        }));
    }
    json!({
        "id": m.id,
        "threadId": format!("th-{}", m.id),
        "labelIds": labels,
        "snippet": m.subject,
        "historyId": "9001",
        "internalDate": format!("{}", now_unix() * 1000),
        "sizeEstimate": 4096,
        "payload": {
            "mimeType": "multipart/mixed",
            "headers": [
                { "name": "From", "value": format!("{} <{}>", m.from_name, m.from_email) },
                { "name": "To", "value": m.to.join(", ") },
                { "name": "Subject", "value": m.subject },
                { "name": "Message-ID", "value": m.internet_message_id },
            ],
            "parts": parts
        }
    })
}

async fn read_http_request(stream: &mut tokio::net::TcpStream) -> Option<(String, String, HashMap<String, String>, Vec<u8>)> {
    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];
    let header_end;
    loop {
        let n = stream.read(&mut tmp).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
    }
    let head_str = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = head_str.lines();
    let req_line = lines.next()?;
    let mut parts = req_line.split_whitespace();
    let method = parts.next()?.to_string();
    let path = parts.next()?.to_string();
    let mut headers = HashMap::new();
    let mut content_len = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let kl = k.trim().to_ascii_lowercase();
            let vv = v.trim().to_string();
            if kl == "content-length" {
                content_len = vv.parse().unwrap_or(0);
            }
            headers.insert(kl, vv);
        }
    }
    let mut body = buf[header_end..].to_vec();
    while body.len() < content_len {
        let n = stream.read(&mut tmp).await.ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&tmp[..n]);
    }
    body.truncate(content_len);
    Some((method, path, headers, body))
}

async fn write_http_response(
    stream: &mut tokio::net::TcpStream,
    status: u16,
    content_type: &str,
    body: &[u8],
) {
    let reason = match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        404 => "Not Found",
        _ => "Error",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes()).await;
    if !body.is_empty() {
        let _ = stream.write_all(body).await;
    }
    let _ = stream.shutdown().await;
}

fn handle_mock_request(
    state: &Arc<Mutex<MockCloudState>>,
    method: &str,
    full_path: &str,
    body: &[u8],
) -> (u16, String, Vec<u8>) {
    let path = full_path.split('?').next().unwrap_or(full_path);
    let mut st = state.lock().unwrap();
    let json_body: Value = serde_json::from_slice(body).unwrap_or(Value::Null);

    // -------------------- MICROSOFT GRAPH ROUTES (/graph/...) --------------------
    if let Some(gp) = path.strip_prefix("/graph") {
        // Mail folders
        if method == "GET" && gp == "/me/mailFolders" {
            return (
                200,
                "application/json".into(),
                serde_json::to_vec(&json!({
                    "value": [
                        { "id": "inbox", "displayName": "Inbox", "unreadItemCount": 2, "totalItemCount": 2 },
                        { "id": "sentitems", "displayName": "Sent Items", "unreadItemCount": 0, "totalItemCount": 0 },
                        { "id": "drafts", "displayName": "Drafts", "unreadItemCount": 0, "totalItemCount": 0 },
                        { "id": "archive", "displayName": "Archive", "unreadItemCount": 0, "totalItemCount": 0 },
                        { "id": "deleteditems", "displayName": "Deleted Items", "unreadItemCount": 0, "totalItemCount": 0 },
                        { "id": "junkemail", "displayName": "Junk Email", "unreadItemCount": 0, "totalItemCount": 0 },
                    ]
                }))
                .unwrap(),
            );
        }
        // Folder delta / messages list
        if method == "GET" && gp.starts_with("/me/mailFolders/") && (gp.ends_with("/messages/delta") || gp.ends_with("/messages")) {
            let folder_id = gp
                .trim_start_matches("/me/mailFolders/")
                .split('/')
                .next()
                .unwrap_or("inbox");
            let vals: Vec<Value> = st
                .graph_messages
                .iter()
                .filter(|m| m.folder_id == folder_id)
                .map(graph_msg_to_json)
                .collect();
            return (
                200,
                "application/json".into(),
                serde_json::to_vec(&json!({
                    "value": vals,
                    "@odata.deltaLink": format!("http://mock-delta/{folder_id}/token-1")
                }))
                .unwrap(),
            );
        }
        // Message attachments list
        if method == "GET" && gp.starts_with("/me/messages/") && gp.ends_with("/attachments") {
            let mid = gp.trim_start_matches("/me/messages/").trim_end_matches("/attachments");
            let atts: Vec<Value> = st
                .graph_messages
                .iter()
                .find(|m| m.id == mid)
                .map(|m| {
                    m.attachments
                        .iter()
                        .enumerate()
                        .map(|(i, (fname, mime, bytes, inline, cid))| {
                            json!({
                                "id": format!("att-{i}"),
                                "name": fname,
                                "contentType": mime,
                                "size": bytes.len(),
                                "isInline": inline,
                                "contentId": cid,
                                "contentBytes": B64.encode(bytes)
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            return (200, "application/json".into(), serde_json::to_vec(&json!({ "value": atts })).unwrap());
        }
        // Create draft message
        if method == "POST" && gp == "/me/messages" {
            let id = st.alloc_id("g-draft");
            let subject = json_body["subject"].as_str().unwrap_or("").to_string();
            let html = json_body["body"]["content"].as_str().unwrap_or("").to_string();
            let to: Vec<String> = json_body["toRecipients"]
                .as_array()
                .map(|a| a.iter().filter_map(|x| x["emailAddress"]["address"].as_str().map(String::from)).collect())
                .unwrap_or_default();
            let cc: Vec<String> = json_body["ccRecipients"]
                .as_array()
                .map(|a| a.iter().filter_map(|x| x["emailAddress"]["address"].as_str().map(String::from)).collect())
                .unwrap_or_default();
            let imsg = format!("<{id}@hotmail.com>");
            let msg = MockCloudMessage {
                id: id.clone(),
                folder_id: "drafts".into(),
                internet_message_id: imsg,
                subject,
                from_name: "Alice Hotmail".into(),
                from_email: "alice@hotmail.com".into(),
                to,
                cc,
                html_body: html,
                is_read: true,
                flagged: false,
                received_iso: "2026-12-09T09:00:00Z".into(),
                attachments: vec![],
            };
            st.graph_drafts.insert(id.clone(), msg);
            return (201, "application/json".into(), serde_json::to_vec(&json!({ "id": id })).unwrap());
        }
        // Add attachment to draft
        if method == "POST" && gp.starts_with("/me/messages/") && gp.ends_with("/attachments") {
            let mid = gp.trim_start_matches("/me/messages/").trim_end_matches("/attachments");
            if let Some(d) = st.graph_drafts.get_mut(mid) {
                let name = json_body["name"].as_str().unwrap_or("file.bin").to_string();
                let mime = json_body["contentType"].as_str().unwrap_or("application/octet-stream").to_string();
                let bytes = json_body["contentBytes"]
                    .as_str()
                    .and_then(|b| B64.decode(b).ok())
                    .unwrap_or_default();
                let inline = json_body["isInline"].as_bool().unwrap_or(false);
                let cid = json_body["contentId"].as_str().map(String::from);
                d.attachments.push((name, mime, bytes, inline, cid));
            }
            return (201, "application/json".into(), serde_json::to_vec(&json!({ "id": "att-new" })).unwrap());
        }
        // Direct sendMail endpoint (when GraphClient::send_mail posts without draft)
        if method == "POST" && gp == "/me/sendMail" {
            let msg_obj = &json_body["message"];
            let sent_id = st.alloc_id("g-sent");
            let subject = msg_obj["subject"].as_str().unwrap_or("").to_string();
            let html = msg_obj["body"]["content"].as_str().unwrap_or("").to_string();
            let to: Vec<String> = msg_obj["toRecipients"]
                .as_array()
                .map(|a| a.iter().filter_map(|x| x["emailAddress"]["address"].as_str().map(String::from)).collect())
                .unwrap_or_default();
            let cc: Vec<String> = msg_obj["ccRecipients"]
                .as_array()
                .map(|a| a.iter().filter_map(|x| x["emailAddress"]["address"].as_str().map(String::from)).collect())
                .unwrap_or_default();
            let atts: Vec<MockAttachment> = msg_obj["attachments"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .map(|a| {
                            (
                                a["name"].as_str().unwrap_or("file.bin").to_string(),
                                a["contentType"].as_str().unwrap_or("application/octet-stream").to_string(),
                                a["contentBytes"].as_str().and_then(|b| B64.decode(b).ok()).unwrap_or_default(),
                                a["isInline"].as_bool().unwrap_or(false),
                                a["contentId"].as_str().map(String::from),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default();
            let sent = MockCloudMessage {
                id: sent_id.clone(),
                folder_id: "sentitems".into(),
                internet_message_id: format!("<{sent_id}@hotmail.com>"),
                subject,
                from_name: "Alice Hotmail".into(),
                from_email: "alice@hotmail.com".into(),
                to: to.clone(),
                cc,
                html_body: html,
                is_read: true,
                flagged: false,
                received_iso: "2026-12-09T09:05:00Z".into(),
                attachments: atts,
            };
            st.graph_messages.push(sent.clone());
            for rcpt in to {
                let rl = rcpt.to_ascii_lowercase();
                if rl.contains("alice@hotmail.com") {
                    let mut inbox_copy = sent.clone();
                    inbox_copy.id = st.alloc_id("g-self-inbox");
                    inbox_copy.folder_id = "inbox".into();
                    inbox_copy.is_read = false;
                    st.graph_messages.push(inbox_copy);
                } else if rl.contains("alice.work@gmail.com") {
                    let mut gm_copy = sent.clone();
                    gm_copy.id = st.alloc_id("gm-rcvd");
                    gm_copy.folder_id = "INBOX".into();
                    gm_copy.is_read = false;
                    st.gmail_messages.push(gm_copy);
                }
            }
            return (202, "application/json".into(), vec![]);
        }
        // Send draft -> delivers to Sent Items AND recipient Inbox (Hotmail self-send or Gmail!)
        if method == "POST" && gp.starts_with("/me/messages/") && gp.ends_with("/send") {
            let mid = gp.trim_start_matches("/me/messages/").trim_end_matches("/send");
            if let Some(mut sent) = st.graph_drafts.remove(mid) {
                let sent_id = st.alloc_id("g-sent");
                sent.id = sent_id;
                sent.folder_id = "sentitems".into();
                let to_list = sent.to.clone();
                st.graph_messages.push(sent.clone());
                for rcpt in to_list {
                    let rl = rcpt.to_ascii_lowercase();
                    if rl.contains("alice@hotmail.com") {
                        // Self-sent delivery: SAME internetMessageId, new Graph ID in Inbox!
                        let mut inbox_copy = sent.clone();
                        inbox_copy.id = st.alloc_id("g-self-inbox");
                        inbox_copy.folder_id = "inbox".into();
                        inbox_copy.is_read = false;
                        st.graph_messages.push(inbox_copy);
                    } else if rl.contains("alice.work@gmail.com") {
                        let mut gm_copy = sent.clone();
                        gm_copy.id = st.alloc_id("gm-rcvd");
                        gm_copy.folder_id = "INBOX".into();
                        gm_copy.is_read = false;
                        st.gmail_messages.push(gm_copy);
                    }
                }
            }
            return (202, "application/json".into(), vec![]);
        }
        // $batch endpoint (read/flag/move/delete mutations)
        if method == "POST" && gp == "/$batch" {
            let mut responses = Vec::new();
            if let Some(reqs) = json_body["requests"].as_array() {
                for r in reqs {
                    let rid = r["id"].as_str().unwrap_or("1").to_string();
                    let rm = r["method"].as_str().unwrap_or("POST").to_string();
                    let rurl = r["url"].as_str().unwrap_or("").to_string();
                    st.batch_ops_received.push((rm.clone(), rurl.clone()));
                    if rm == "POST" && rurl.ends_with("/move") {
                        let old_id = rurl.trim_start_matches("/me/messages/").trim_end_matches("/move");
                        let dest = r["body"]["destinationId"].as_str().unwrap_or("archive").to_string();
                        let new_id = st.alloc_id("g-moved");
                        if let Some(m) = st.graph_messages.iter_mut().find(|m| m.id == old_id) {
                            m.id = new_id.clone();
                            m.folder_id = dest;
                        }
                        responses.push(json!({ "id": rid, "status": 201, "body": { "id": new_id } }));
                    } else if rm == "PATCH" {
                        let mid = rurl.trim_start_matches("/me/messages/");
                        if let Some(m) = st.graph_messages.iter_mut().find(|m| m.id == mid) {
                            if let Some(is_read) = r["body"]["isRead"].as_bool() {
                                m.is_read = is_read;
                            }
                            if let Some(fs) = r["body"]["flag"]["flagStatus"].as_str() {
                                m.flagged = fs == "flagged";
                            }
                        }
                        responses.push(json!({ "id": rid, "status": 200, "body": {} }));
                    } else {
                        responses.push(json!({ "id": rid, "status": 200, "body": {} }));
                    }
                }
            }
            return (200, "application/json".into(), serde_json::to_vec(&json!({ "responses": responses })).unwrap());
        }
        // Permanent delete message
        if method == "DELETE" && gp.starts_with("/me/messages/") {
            let mid = gp.trim_start_matches("/me/messages/").to_string();
            st.graph_messages.retain(|m| m.id != mid);
            st.permanent_deletes.push(mid);
            return (204, "application/json".into(), vec![]);
        }
        // Calendars
        if method == "GET" && gp == "/me/calendars" {
            return (
                200,
                "application/json".into(),
                serde_json::to_vec(&json!({
                    "value": [
                        { "id": "cal-primary", "name": "Calendar", "hexColor": "#0078d4", "isDefaultCalendar": true, "canEdit": true }
                    ]
                }))
                .unwrap(),
            );
        }
        if method == "GET" && gp.contains("/calendarView") {
            return (
                200,
                "application/json".into(),
                serde_json::to_vec(&json!({ "value": st.graph_events })).unwrap(),
            );
        }
        if method == "POST" && gp.ends_with("/events") {
            let id = st.alloc_id("ev");
            let mut ev = json_body.clone();
            ev["id"] = Value::String(id.clone());
            st.graph_events.push(ev.clone());
            return (201, "application/json".into(), serde_json::to_vec(&ev).unwrap());
        }
        if method == "PATCH" && gp.starts_with("/me/events/") {
            let eid = gp.trim_start_matches("/me/events/");
            if let Some(ev) = st.graph_events.iter_mut().find(|e| e["id"].as_str() == Some(eid)) {
                if let Some(s) = json_body["subject"].as_str() {
                    ev["subject"] = Value::String(s.to_string());
                }
                return (200, "application/json".into(), serde_json::to_vec(ev).unwrap());
            }
            return (404, "application/json".into(), b"{}".to_vec());
        }
        if method == "DELETE" && gp.starts_with("/me/events/") {
            let eid = gp.trim_start_matches("/me/events/");
            st.graph_events.retain(|e| e["id"].as_str() != Some(eid));
            return (204, "application/json".into(), vec![]);
        }
        // Reminders
        if method == "GET" && gp.starts_with("/me/reminderView") {
            return (
                200,
                "application/json".into(),
                serde_json::to_vec(&json!({ "value": st.graph_reminders })).unwrap(),
            );
        }
        if method == "POST" && (gp.ends_with("/snoozeReminder") || gp.ends_with("/dismissReminder")) {
            let eid = gp
                .trim_start_matches("/me/events/")
                .split('/')
                .next()
                .unwrap_or("");
            st.graph_reminders.retain(|r| r["eventId"].as_str() != Some(eid));
            return (200, "application/json".into(), b"{}".to_vec());
        }
        // Contacts & Photo upload/download
        if method == "GET" && gp == "/me/contactFolders" {
            return (
                200,
                "application/json".into(),
                serde_json::to_vec(&json!({ "value": [] })).unwrap(),
            );
        }
        if method == "GET" && gp == "/me/contacts" {
            return (
                200,
                "application/json".into(),
                serde_json::to_vec(&json!({ "value": st.graph_contacts })).unwrap(),
            );
        }
        if method == "POST" && gp == "/me/contacts" {
            let id = st.alloc_id("ct");
            let mut c = json_body.clone();
            c["id"] = Value::String(id.clone());
            st.graph_contacts.push(c.clone());
            return (201, "application/json".into(), serde_json::to_vec(&c).unwrap());
        }
        if method == "PATCH" && gp.starts_with("/me/contacts/") && !gp.contains("/photo") {
            let cid = gp.trim_start_matches("/me/contacts/");
            if let Some(c) = st.graph_contacts.iter_mut().find(|c| c["id"].as_str() == Some(cid)) {
                if let Some(dn) = json_body["displayName"].as_str() {
                    c["displayName"] = Value::String(dn.to_string());
                }
                return (200, "application/json".into(), serde_json::to_vec(c).unwrap());
            }
            return (404, "application/json".into(), b"{}".to_vec());
        }
        if method == "PUT" && gp.starts_with("/me/contacts/") && gp.ends_with("/photo/$value") {
            let cid = gp
                .trim_start_matches("/me/contacts/")
                .trim_end_matches("/photo/$value")
                .to_string();
            st.contact_photos.insert(cid, body.to_vec());
            return (200, "application/json".into(), vec![]);
        }
        if method == "GET" && gp.starts_with("/me/contacts/") && gp.ends_with("/photo/$value") {
            let cid = gp
                .trim_start_matches("/me/contacts/")
                .trim_end_matches("/photo/$value");
            if let Some(bytes) = st.contact_photos.get(cid) {
                return (200, "image/png".into(), bytes.clone());
            }
            return (404, "application/json".into(), b"{}".to_vec());
        }
        if method == "DELETE" && gp.starts_with("/me/contacts/") {
            let cid = gp.trim_start_matches("/me/contacts/");
            st.graph_contacts.retain(|c| c["id"].as_str() != Some(cid));
            return (204, "application/json".into(), vec![]);
        }
    }

    // -------------------- GOOGLE GMAIL ROUTES (/gmail/...) --------------------
    if let Some(gp) = path.strip_prefix("/gmail") {
        if method == "GET" && gp == "/users/me/labels" {
            return (
                200,
                "application/json".into(),
                serde_json::to_vec(&json!({
                    "labels": [
                        { "id": "INBOX", "name": "INBOX", "type": "system", "messagesTotal": 1, "messagesUnread": 1 },
                        { "id": "SENT", "name": "SENT", "type": "system", "messagesTotal": 0, "messagesUnread": 0 },
                        { "id": "DRAFT", "name": "DRAFT", "type": "system", "messagesTotal": 0, "messagesUnread": 0 },
                        { "id": "SPAM", "name": "SPAM", "type": "system", "messagesTotal": 0, "messagesUnread": 0 },
                        { "id": "TRASH", "name": "TRASH", "type": "system", "messagesTotal": 0, "messagesUnread": 0 },
                        { "id": "Label_Projects", "name": "Projects", "type": "user", "messagesTotal": 0, "messagesUnread": 0 }
                    ]
                }))
                .unwrap(),
            );
        }
        if method == "GET" && gp == "/users/me/messages" {
            let stubs: Vec<Value> = st
                .gmail_messages
                .iter()
                .map(|m| json!({ "id": m.id, "threadId": format!("th-{}", m.id) }))
                .collect();
            return (200, "application/json".into(), serde_json::to_vec(&json!({ "messages": stubs })).unwrap());
        }
        if method == "GET" && gp.starts_with("/users/me/messages/") {
            let mid = gp.trim_start_matches("/users/me/messages/");
            if let Some(m) = st.gmail_messages.iter().find(|x| x.id == mid) {
                return (200, "application/json".into(), serde_json::to_vec(&gmail_msg_to_json(m)).unwrap());
            }
            return (404, "application/json".into(), b"{}".to_vec());
        }
        if method == "POST" && gp == "/users/me/messages/send" {
            let raw_b64 = json_body["raw"].as_str().unwrap_or("");
            let raw_bytes = B64URL.decode(raw_b64.trim_end_matches('=')).unwrap_or_default();
            let raw_str = String::from_utf8_lossy(&raw_bytes).into_owned();
            let subject = raw_str
                .lines()
                .find_map(|l| l.strip_prefix("Subject: ").map(str::trim))
                .unwrap_or("(No subject)")
                .to_string();
            let id = st.alloc_id("gm-sent");
            let msg = MockCloudMessage {
                id: id.clone(),
                folder_id: "SENT".into(),
                internet_message_id: format!("<{id}@gmail.com>"),
                subject,
                from_name: "Alice Work".into(),
                from_email: "alice.work@gmail.com".into(),
                to: vec!["alice@hotmail.com".into()],
                cc: vec![],
                html_body: raw_str,
                is_read: true,
                flagged: false,
                received_iso: "2026-12-09T09:10:00Z".into(),
                attachments: vec![],
            };
            st.gmail_messages.push(msg.clone());
            // Also deliver a copy to Hotmail inbox if addressed there
            if msg.html_body.contains("alice@hotmail.com") {
                let mut gcopy = msg;
                gcopy.id = st.alloc_id("g-from-gmail");
                gcopy.folder_id = "inbox".into();
                gcopy.is_read = false;
                st.graph_messages.push(gcopy);
            }
            return (200, "application/json".into(), serde_json::to_vec(&json!({ "id": id })).unwrap());
        }
        if method == "POST" && gp == "/users/me/drafts" {
            let did = st.alloc_id("gm-draft");
            let raw_b64 = json_body["message"]["raw"].as_str().unwrap_or("");
            let raw_str = String::from_utf8_lossy(
                &B64URL.decode(raw_b64.trim_end_matches('=')).unwrap_or_default(),
            )
            .into_owned();
            let subject = raw_str
                .lines()
                .find_map(|l| l.strip_prefix("Subject: ").map(str::trim))
                .unwrap_or("Draft")
                .to_string();
            st.gmail_drafts.insert(
                did.clone(),
                MockCloudMessage {
                    id: did.clone(),
                    folder_id: "DRAFT".into(),
                    internet_message_id: format!("<{did}@gmail.com>"),
                    subject,
                    from_name: "Alice Work".into(),
                    from_email: "alice.work@gmail.com".into(),
                    to: vec!["carol@partner.example".into()],
                    cc: vec![],
                    html_body: raw_str,
                    is_read: true,
                    flagged: false,
                    received_iso: "2026-12-09T09:12:00Z".into(),
                    attachments: vec![],
                },
            );
            return (
                200,
                "application/json".into(),
                serde_json::to_vec(&json!({ "id": did, "message": { "id": did } })).unwrap(),
            );
        }
        if method == "POST" && gp == "/users/me/drafts/send" {
            let did = json_body["id"].as_str().unwrap_or("");
            if let Some(mut d) = st.gmail_drafts.remove(did) {
                d.folder_id = "SENT".into();
                let mid = d.id.clone();
                st.gmail_messages.push(d);
                return (200, "application/json".into(), serde_json::to_vec(&json!({ "id": mid })).unwrap());
            }
            return (404, "application/json".into(), b"{}".to_vec());
        }
    }

    (404, "application/json".into(), serde_json::to_vec(&json!({ "error": format!("unhandled {method} {full_path}") })).unwrap())
}

async fn spawn_mock_cloud_server() -> (String, Arc<Mutex<MockCloudState>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind loopback");
    let addr = listener.local_addr().unwrap();
    let state = Arc::new(Mutex::new(MockCloudState::new_seeded()));
    let state_bg = Arc::clone(&state);

    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let st = Arc::clone(&state_bg);
            tokio::spawn(async move {
                if let Some((method, path, _headers, body)) = read_http_request(&mut stream).await {
                    let (status, ct, resp_body) = handle_mock_request(&st, &method, &path, &body);
                    write_http_response(&mut stream, status, &ct, &resp_body).await;
                }
            });
        }
    });

    (format!("http://{addr}"), state)
}

// ==================== SCENARIO 1: PST CREATION, NESTED FOLDERS & VERIFICATION ====================

#[test]
fn scenario_01_create_psts_nested_folders_crud_and_verify() {
    let ws = TestWorkspace::new("pst_folders");
    let archive_path = ws.0.join("Archive_2026.pst");
    let tax_path = ws.0.join("Tax_Vault.pst");

    // Create two fresh Unicode-512 PST files on disk
    let mut archive = Pst::create(&archive_path, "Archive 2026").expect("create Archive_2026.pst");
    let tax = Pst::create(&tax_path, "Tax Vault").expect("create Tax_Vault.pst");
    assert_pst_healthy(&archive, "Archive_2026.pst (initial)");
    assert_pst_healthy(&tax, "Tax_Vault.pst (initial)");
    drop(tax);

    let root = archive.ipm_root();
    let deleted = archive.deleted_items();
    assert!(archive.folder_is_protected(root).unwrap());
    assert!(archive.folder_is_protected(deleted).unwrap());

    // Special folders must refuse rename & delete
    assert!(archive.folder_rename(deleted, "Hacked").is_err());
    assert!(archive.folder_delete(deleted).is_err());

    // Build nested folder hierarchy: Projects -> Q4 Launch -> Budgets, Receipts -> Travel
    let f_projects = archive.folder_create(root, "Projects", None).expect("create Projects");
    let f_q4 = archive.folder_create(f_projects, "Q4 Launch", None).expect("create Q4 Launch");
    let f_budgets = archive.folder_create(f_q4, "Budgets", None).expect("create Budgets");
    let f_receipts = archive.folder_create(root, "Receipts", None).expect("create Receipts");
    let f_travel = archive.folder_create(f_receipts, "Travel", None).expect("create Travel");

    // Rename & reparent (move folder)
    archive.folder_rename(f_q4, "Q4 Release").expect("rename Q4 Launch");
    archive.folder_move(f_budgets, f_receipts).expect("move Budgets under Receipts");
    assert_eq!(archive.folder_info(f_q4).unwrap().name, "Q4 Release");

    // Import an email into Travel, then delete Travel: 1st delete -> Deleted Items, 2nd -> purge
    let now_ft = unix_to_filetime(now_unix());
    archive
        .import_message(
            f_travel,
            &ImportMessage {
                subject: "Flight Confirmation #AA402",
                sender_name: "Airlines",
                sender_email: "tickets@airlines.example",
                body_text: Some("Confirmed seat 12A"),
                body_html: Some("<p>Confirmed seat 12A</p>"),
                sent: now_ft,
                received: now_ft,
                read: false,
                ..Default::default()
            },
        )
        .expect("import travel email");

    let del1 = archive.folder_delete(f_travel).expect("soft delete Travel");
    assert!(!del1.permanent, "first folder delete must move to Deleted Items");
    let del2 = archive.folder_delete(f_travel).expect("hard delete Travel");
    assert!(del2.permanent, "second folder delete inside Deleted Items must purge");

    // Verify PST health & structural validate after folder mutations
    assert_pst_healthy(&archive, "Archive_2026.pst (after folder CRUD)");
    let problems = archive.test_validate().expect("test_validate");
    assert!(problems.is_empty(), "test_validate reported: {problems:?}");
    drop(archive);

    // Reopen read-only and verify mutations are refused (archive safety invariant)
    let mut ro = Pst::open(&archive_path, false).expect("reopen read-only");
    assert!(!ro.is_writable());
    assert!(ro.folder_create(ro.ipm_root(), "BlockedWrite", None).is_err());
    assert_pst_healthy(&ro, "Archive_2026.pst (reopened read-only)");
}

// ==================== SCENARIO 2: LIVE MOCK CLOUD SYNC, SEND, RECEIVE, REPLY, FORWARD & SELF-SEND ====================

#[tokio::test]
async fn scenario_02_live_graph_and_gmail_sync_receive_reply_forward_and_self_send() {
    let ws = TestWorkspace::new("live_cloud");
    let (base, cloud_state) = spawn_mock_cloud_server().await;

    let graph = GraphClient::with_base_url(format!("{base}/graph")).expect("graph client");
    let gmail = GmailClient::with_base_url(format!("{base}/gmail")).expect("gmail client");

    let mut ms_mirror = AccountMirror::open_or_create(
        &ws.0,
        "acct-ms",
        "alice@hotmail.com",
        "Alice Hotmail",
        DEFAULT_SYNC_WINDOW_MONTHS,
    )
    .expect("open Hotmail mirror");

    let mut gm_mirror = AccountMirror::open_or_create(
        &ws.0,
        "acct-gm",
        "alice.work@gmail.com",
        "Alice Gmail",
        DEFAULT_SYNC_WINDOW_MONTHS,
    )
    .expect("open Gmail mirror");

    // 1. Sync folders & initial Inbox messages from Mock Microsoft Graph
    let ms_folders = graph.list_folders("tok-ms").await.expect("list graph folders");
    assert!(ms_folders.len() >= 6);
    let mut ms_folder_nids = HashMap::new();
    for f in &ms_folders {
        let role = FolderRole::infer_from_name(&f.display_name);
        let nid = ms_mirror
            .ensure_folder_mapping(&f.id, &f.display_name, None, role)
            .expect("map graph folder");
        ms_folder_nids.insert(f.id.clone(), nid);
    }

    let delta = graph
        .sync_folder_delta_page("tok-ms", "inbox", None, None)
        .await
        .expect("sync graph inbox delta");
    assert_eq!(delta.messages.len(), 2);

    let now = now_unix();
    let mut remote_msgs = Vec::new();
    for gm in &delta.messages {
        let atts = if gm.has_attachments.unwrap_or(false) {
            graph
                .list_attachments("tok-ms", &gm.id)
                .await
                .unwrap_or_default()
                .into_iter()
                .filter_map(|a| {
                    let bytes = a.content_bytes.as_deref().and_then(|b| B64.decode(b).ok())?;
                    Some(RemoteMirrorAttachment {
                        filename: if a.name.is_empty() { "file.bin".into() } else { a.name },
                        mime: a.content_type,
                        content_id: a.content_id,
                        hidden: a.is_inline,
                        data: bytes,
                    })
                })
                .collect()
        } else {
            Vec::new()
        };
        let from_addr = gm.from.as_ref().map(|r| &r.email_address);
        remote_msgs.push(RemoteMirrorMessage {
            remote_id: gm.id.clone(),
            internet_message_id: gm.internet_message_id.clone(),
            etag: None,
            subject: gm.subject.clone().unwrap_or_default(),
            sender_name: from_addr.and_then(|e| e.name.clone()).unwrap_or_default(),
            sender_email: from_addr.and_then(|e| e.address.clone()).unwrap_or_default(),
            body_html: gm.body.as_ref().map(|b| b.content.clone()),
            body_text: None,
            transport_headers: None,
            sent_unix: now - 300,
            received_unix: now - 300,
            importance: 1,
            is_read: gm.is_read.unwrap_or(false),
            flag_status: if gm.flag.as_ref().map(|f| f.flag_status.as_str()) == Some("flagged") {
                FlagStatus::Flagged
            } else {
                FlagStatus::None
            },
            recipients: vec![RemoteMirrorRecipient {
                name: "Alice Hotmail".into(),
                email: "alice@hotmail.com".into(),
                kind: 1,
            }],
            attachments: atts,
            size_bytes: 0,
        });
    }
    let stats = ms_mirror
        .apply_remote_messages("inbox", &remote_msgs, true)
        .expect("ingest graph inbox");
    assert_eq!(stats.imported, 2);

    // 2. Sync labels & initial Inbox message from Mock Gmail
    let gm_labels = gmail.list_labels("tok-gm").await.expect("list gmail labels");
    for lbl in &gm_labels {
        if let Some((disp, role)) = lbl.display_name_and_role() {
            gm_mirror
                .ensure_folder_mapping(&lbl.id, &disp, None, role)
                .expect("map gmail label");
        }
    }
    let gm_list = gmail.list_messages("tok-gm", None, None, None, 20).await.expect("list gmail msgs");
    assert_eq!(gm_list.messages.len(), 1);
    let gm_full = gmail
        .get_message_full("tok-gm", &gm_list.messages[0].id)
        .await
        .expect("get gmail full msg");
    let gm_mirror_msg = gm_full.to_mirror_message();
    let gm_stats = gm_mirror
        .apply_remote_messages("INBOX", &[gm_mirror_msg], true)
        .expect("ingest gmail inbox");
    assert_eq!(gm_stats.imported, 1);

    // 3. Compose & Forward newsletter from Hotmail -> Gmail (preserving remote https:// image & attachment!)
    let inbox_nid = ms_folder_nids["inbox"];
    let inbox_rows = ms_mirror.pst().messages(inbox_nid).expect("read inbox rows");
    let newsletter_row = inbox_rows
        .iter()
        .find(|r| r.subject.contains("Q4 Architecture"))
        .expect("find newsletter");
    let newsletter_msg = ms_mirror.pst().open_message(newsletter_row.nid).expect("open newsletter");
    let orig_html = newsletter_msg.html_body().expect("newsletter html");
    let orig_atts = newsletter_msg.attachments().expect("newsletter atts");
    let pdf_att = orig_atts.iter().find(|a| a.filename == "q4-deck.pdf").expect("pdf att");
    let pdf_bytes = newsletter_msg.attachment_data(pdf_att.index).expect("pdf bytes");

    // Step 3a: Editor sanitization proxies safe remote https:// image & strips 1x1 tracker
    let mut inline_cids = HashMap::new();
    inline_cids.insert("logo-inline".to_string(), sample_png_2x2());
    let editor_san = sanitize_compose_html_for_editor(
        &orig_html,
        &inline_cids,
        "http://oo-img.localhost/proxy-",
    )
    .expect("sanitize_compose_html_for_editor");
    assert!(
        editor_san.html.contains("data-oo-remote-src=\"https://cdn.partner.example/hero-banner.png\""),
        "safe remote banner must be preserved for forward: {}",
        editor_san.html
    );
    assert!(
        !editor_san.html.contains("track.partner.example"),
        "1x1 tracking pixel must be stripped from forwarded editor html"
    );

    // Step 3b: User adds their own reply text + pasted inline PNG + signature
    let inline_b64 = B64.encode(sample_png_2x2());
    let composed_html = format!(
        "<p>FYI — forwarding the Q4 deck and my inline screenshot:</p><img src=\"data:image/png;base64,{inline_b64}\">{}{}",
        build_signature_html("Best,\nAlice"),
        editor_san.html
    );
    // Missing-attachment warning heuristic (was `|| true`, which could never fail).
    assert!(
        mentions_missing_attachment("Q4 deck", &html_to_plain_text("<p>Please see the attached deck.</p>")),
        "body saying 'attached' must trigger the missing-attachment warning"
    );
    assert!(
        mentions_missing_attachment("Enclosed: Q4 deck", "FYI"),
        "subject saying 'Enclosed' must trigger the missing-attachment warning"
    );
    assert!(
        !mentions_missing_attachment("Lunch?", &html_to_plain_text("<p>Tacos at noon?</p>")),
        "a body with no attachment words must not trigger the warning"
    );
    let prepared = prepare_outgoing_compose_html(&composed_html, 123456);
    assert_eq!(prepared.inline_images.len(), 2, "inline logo + pasted screenshot extract to 2 cid: images");
    assert!(
        prepared.html.contains("https://cdn.partner.example/hero-banner.png"),
        "original remote https:// image must be restored on send"
    );
    assert!(
        !prepared.html.contains("oo-img.localhost"),
        "internal oo-img proxy URI must never leak into outgoing mail"
    );

    // Send Forward via Graph (Hotmail -> Gmail) with preserved PDF + extracted inline CID images
    let mut outgoing_atts = vec![GraphOutgoingAttachment {
        filename: "q4-deck.pdf".into(),
        mime_type: "application/pdf".into(),
        content_id: None,
        data: pdf_bytes.clone(),
    }];
    for img in &prepared.inline_images {
        outgoing_atts.push(GraphOutgoingAttachment {
            filename: img.filename.clone(),
            mime_type: "image/png".into(),
            content_id: Some(img.cid.clone()),
            data: B64.decode(&img.base64_data).unwrap_or_default(),
        });
    }
    graph
        .send_mail(
            "tok-ms",
            &GraphOutgoingMail {
                to: vec!["alice.work@gmail.com".into()],
                cc: vec![],
                bcc: vec![],
                subject: "Fwd: Q4 Architecture Review & Newsletter".into(),
                body_html: prepared.html.clone(),
                body_content_type: "HTML".into(),
                importance: "normal".into(),
                attachments: outgoing_atts,
            },
        )
        .await
        .expect("send forward via graph");

    // Verify Gmail received the forwarded email!
    let gm_list_after = gmail.list_messages("tok-gm", None, None, None, 20).await.expect("list gmail after");
    assert_eq!(gm_list_after.messages.len(), 2, "Gmail should have received the forwarded mail");

    // 4. Self-Send Regression Test: alice@hotmail.com -> alice@hotmail.com must keep BOTH Sent Items AND Inbox copies!
    graph
        .send_mail(
            "tok-ms",
            &GraphOutgoingMail {
                to: vec!["alice@hotmail.com".into()],
                cc: vec![],
                bcc: vec![],
                subject: "Self-Sent Reminder Checklist".into(),
                body_html: "<p>Don't forget to check the PST backup!</p>".into(),
                body_content_type: "HTML".into(),
                importance: "normal".into(),
                attachments: vec![],
            },
        )
        .await
        .expect("send self-email via graph");

    // Sync Sent Items first, then Inbox — verify BOTH copies land in local PST mirror!
    let sent_delta = graph.sync_folder_delta_page("tok-ms", "sentitems", None, None).await.unwrap();
    let inbox_delta2 = graph.sync_folder_delta_page("tok-ms", "inbox", None, None).await.unwrap();
    let to_mirror = |gm: &oo_graph::GraphMessage| RemoteMirrorMessage {
        remote_id: gm.id.clone(),
        internet_message_id: gm.internet_message_id.clone(),
        etag: None,
        subject: gm.subject.clone().unwrap_or_default(),
        sender_name: "Alice Hotmail".into(),
        sender_email: "alice@hotmail.com".into(),
        body_html: gm.body.as_ref().map(|b| b.content.clone()),
        body_text: None,
        transport_headers: None,
        sent_unix: now,
        received_unix: now,
        importance: 1,
        is_read: gm.is_read.unwrap_or(false),
        flag_status: FlagStatus::None,
        recipients: vec![RemoteMirrorRecipient {
            name: "Alice Hotmail".into(),
            email: "alice@hotmail.com".into(),
            kind: 1,
        }],
        attachments: vec![],
        size_bytes: 0,
    };
    let sent_batch: Vec<_> = sent_delta.messages.iter().map(to_mirror).collect();
    let inbox_batch: Vec<_> = inbox_delta2.messages.iter().map(to_mirror).collect();
    ms_mirror.apply_remote_messages("sentitems", &sent_batch, true).expect("ingest sentitems");
    ms_mirror.apply_remote_messages("inbox", &inbox_batch, true).expect("ingest self inbox");

    let sent_rows = ms_mirror.pst().messages(ms_folder_nids["sentitems"]).unwrap();
    let inbox_rows_after = ms_mirror.pst().messages(ms_folder_nids["inbox"]).unwrap();
    assert!(
        sent_rows.iter().any(|r| r.subject == "Self-Sent Reminder Checklist"),
        "Self-sent message must exist in Sent Items"
    );
    assert!(
        inbox_rows_after.iter().any(|r| r.subject == "Self-Sent Reminder Checklist"),
        "Self-sent message must ALSO exist in Inbox (never eaten by move-dedup!)"
    );

    // 5. Gmail Reply with RFC 2822 MIME (inline CID + attachment + Bcc) & Draft Save -> Send
    let table_html = build_table_html(2, 2, true);
    assert!(table_html.contains("<table"));
    let reply_mime = OutgoingMimeMessage {
        from: "Alice Work <alice.work@gmail.com>".into(),
        to: vec!["alice@hotmail.com".into()],
        cc: vec!["carol@partner.example".into()],
        bcc: vec!["audit@work.example".into()],
        subject: "Re: Fwd: Q4 Architecture Review & Newsletter".into(),
        in_reply_to: Some("<newsletter-1@partner.example>".into()),
        references: Some("<newsletter-1@partner.example>".into()),
        body_text: Some("Thanks! Looks great.".into()),
        body_html: Some(format!("<p>Thanks! Looks great.</p>{table_html}")),
        attachments: vec![MimeAttachment {
            filename: "notes.txt".into(),
            mime_type: "text/plain".into(),
            content_id: None,
            data: b"Approved for Q4.".to_vec(),
        }],
    };
    let built_mime = build_rfc2822_mime(&reply_mime).expect("build rfc2822 mime");
    let built_str = String::from_utf8_lossy(&built_mime);
    assert!(built_str.contains("In-Reply-To: <newsletter-1@partner.example>"));
    assert!(built_str.contains("Bcc: audit@work.example"));
    assert!(built_str.contains("notes.txt"));

    gmail.send_message("tok-gm", &reply_mime).await.expect("gmail send reply");
    let draft_id = gmail
        .save_draft("tok-gm", None, &OutgoingMimeMessage {
            from: "Alice Work <alice.work@gmail.com>".into(),
            to: vec!["carol@partner.example".into()],
            subject: "Draft Proposal".into(),
            body_text: Some("Work in progress".into()),
            body_html: Some(plain_text_to_compose_html("Work in progress\nLine 2")),
            ..Default::default()
        })
        .await
        .expect("gmail save draft");
    gmail.send_draft("tok-gm", &draft_id).await.expect("gmail send draft");

    // Verify mock Hotmail received Gmail's reply
    {
        let st = cloud_state.lock().unwrap();
        assert!(
            st.graph_messages.iter().any(|m| m.subject.starts_with("Re: Fwd: Q4 Architecture")),
            "Hotmail mock should have received Gmail reply"
        );
    }

    // 6. Full PST Integrity Verification on BOTH cloud mirrors!
    assert_pst_healthy(ms_mirror.pst(), "Hotmail AccountMirror PST");
    assert_pst_healthy(gm_mirror.pst(), "Gmail AccountMirror PST");
}

// ==================== SCENARIO 3: 4-STORE CROSS-PST COPY, MOVE, DELETE, OUTBOX & VERIFY ====================

#[tokio::test]
async fn scenario_03_cross_store_move_copy_delete_outbox_and_pst_verification() {
    let ws = TestWorkspace::new("cross_store");
    let (base, cloud_state) = spawn_mock_cloud_server().await;
    let graph = GraphClient::with_base_url(format!("{base}/graph")).expect("graph client");

    let mut ms_mirror = AccountMirror::open_or_create(
        &ws.0, "acct-ms", "alice@hotmail.com", "Alice Hotmail", DEFAULT_SYNC_WINDOW_MONTHS,
    ).unwrap();
    let mut gm_mirror = AccountMirror::open_or_create(
        &ws.0, "acct-gm", "alice.work@gmail.com", "Alice Gmail", DEFAULT_SYNC_WINDOW_MONTHS,
    ).unwrap();

    let archive_path = ws.0.join("Archive_2026.pst");
    let mut archive_pst = Pst::create(&archive_path, "Archive 2026").unwrap();
    let arch_projects = archive_pst.folder_create(archive_pst.ipm_root(), "Projects", None).unwrap();
    let arch_tax = archive_pst.folder_create(arch_projects, "Tax 2026", None).unwrap();

    // Seed a Read-Only Legacy PST archive
    let legacy_path = ws.0.join("Legacy_RO.pst");
    let legacy_inbox;
    {
        let mut leg = Pst::create(&legacy_path, "Legacy 2024").unwrap();
        legacy_inbox = leg.folder_create(leg.ipm_root(), "Old Inbox", None).unwrap();
        let ft = unix_to_filetime(now_unix() - 86_400);
        leg.import_message(
            legacy_inbox,
            &ImportMessage {
                subject: "2024 Tax Receipt",
                sender_name: "CPA Office",
                sender_email: "cpa@tax.example",
                body_text: Some("Attached is your 2024 receipt."),
                body_html: Some("<p>Attached is your 2024 receipt.</p>"),
                sent: ft,
                received: ft,
                read: true,
                attachments: vec![ImportAttachment {
                    filename: "receipt-2024.pdf",
                    mime: Some("application/pdf"),
                    content_id: None,
                    data: b"%PDF-1.4\n2024 RECEIPT\n",
                    hidden: false,
                    modified: ft,
                }],
                ..Default::default()
            },
        )
        .unwrap();
    }
    let mut legacy_ro = Pst::open(&legacy_path, false).expect("open Legacy_RO read-only");
    assert!(!legacy_ro.is_writable());

    // Map & seed Hotmail and Gmail mirrors
    let ms_inbox = ms_mirror.ensure_folder_mapping("inbox", "Inbox", None, FolderRole::Inbox).unwrap();
    let ms_archive = ms_mirror.ensure_folder_mapping("archive", "Archive", None, FolderRole::Archive).unwrap();
    let _ms_del = ms_mirror.ensure_folder_mapping("deleteditems", "Deleted Items", None, FolderRole::DeletedItems).unwrap();
    let gm_inbox = gm_mirror.ensure_folder_mapping("INBOX", "Inbox", None, FolderRole::Inbox).unwrap();

    let now = now_unix();
    let seed_ms = vec![
        RemoteMirrorMessage {
            remote_id: "g-msg-1".into(),
            internet_message_id: Some("<m1@example>".into()),
            etag: None,
            subject: "Invoice #901".into(),
            sender_name: "Billing".into(),
            sender_email: "billing@vendor.example".into(),
            body_html: Some("<p>Invoice 901 attached.</p>".into()),
            body_text: None,
            transport_headers: None,
            sent_unix: now - 100,
            received_unix: now - 100,
            importance: 1,
            is_read: false,
            flag_status: FlagStatus::None,
            recipients: vec![],
            attachments: vec![RemoteMirrorAttachment {
                filename: "inv901.pdf".into(),
                mime: Some("application/pdf".into()),
                content_id: None,
                hidden: false,
                data: b"%PDF-1.4\nINV-901\n".to_vec(),
            }],
            size_bytes: 0,
        },
        RemoteMirrorMessage {
            remote_id: "g-msg-2".into(),
            internet_message_id: Some("<m2@example>".into()),
            etag: None,
            subject: "Team Lunch".into(),
            sender_name: "Bob".into(),
            sender_email: "bob@partner.example".into(),
            body_html: Some("<p>Tacos at noon?</p>".into()),
            body_text: None,
            transport_headers: None,
            sent_unix: now - 200,
            received_unix: now - 200,
            importance: 1,
            is_read: false,
            flag_status: FlagStatus::None,
            recipients: vec![],
            attachments: vec![],
            size_bytes: 0,
        },
    ];
    ms_mirror.apply_remote_messages("inbox", &seed_ms, true).unwrap();

    let ms_rows = ms_mirror.pst().messages(ms_inbox).unwrap();
    let inv_nid = ms_rows.iter().find(|r| r.subject == "Invoice #901").unwrap().nid;
    let lunch_nid = ms_rows.iter().find(|r| r.subject == "Team Lunch").unwrap().nid;

    // 1. Copy Hotmail Inbox -> Archive_2026.pst / Projects / Tax 2026 (cross-PST lossless copy!)
    let copied = ms_mirror
        .pst()
        .copy_messages_to(&[inv_nid], &mut archive_pst, arch_tax)
        .expect("cross-PST copy Hotmail -> Archive");
    assert_eq!(copied.len(), 1);
    let copied_msg = archive_pst.open_message(copied[0]).unwrap();
    assert_eq!(copied_msg.subject(), "Invoice #901");
    let copied_atts = copied_msg.attachments().unwrap();
    assert_eq!(copied_atts.len(), 1);
    assert_eq!(copied_msg.attachment_data(copied_atts[0].index).unwrap(), b"%PDF-1.4\nINV-901\n");
    // Source still retains Invoice #901 because this was Copy!
    assert_eq!(ms_mirror.pst().messages(ms_inbox).unwrap().len(), 2);

    // 2. Copy from Read-Only Legacy_RO.pst -> Gmail Mirror Inbox (must SUCCEED!)
    let leg_rows = legacy_ro.messages(legacy_inbox).unwrap();
    let leg_nid = leg_rows[0].nid;
    let copied_to_gm = legacy_ro
        .copy_messages_to(&[leg_nid], gm_mirror.pst_mut(), gm_inbox)
        .expect("copy from read-only PST to Gmail mirror");
    assert_eq!(copied_to_gm.len(), 1);
    assert_eq!(gm_mirror.pst().open_message(copied_to_gm[0]).unwrap().subject(), "2024 Tax Receipt");
    // Delete on Read-Only PST must be REFUSED!
    assert!(legacy_ro.delete_messages(&[leg_nid]).is_err());

    // 3. Optimistic local Read/Flag + Move (Hotmail Inbox -> Hotmail Archive) + push $batch outbox!
    ms_mirror
        .local_set_state(&[inv_nid], Some(true), Some(FlagStatus::Flagged))
        .expect("local_set_state");
    assert_eq!(ms_mirror.pst().unread_nids(ms_inbox).unwrap(), vec![lunch_nid]);

    ms_mirror
        .local_move_messages(&[inv_nid], "archive")
        .expect("local_move_messages to Archive");
    assert_eq!(ms_mirror.pst().messages(ms_inbox).unwrap().len(), 1);
    assert_eq!(ms_mirror.pst().messages(ms_archive).unwrap().len(), 1);

    let pending = ms_mirror.pending_ops(20).unwrap();
    assert!(pending.len() >= 2, "expected queued set_state + move ops");
    let push_results = graph
        .push_pending_ops("tok-ms", &pending, PermanentDeleteGuard::Confirmed)
        .await
        .expect("push_pending_ops");
    for (op_id, outcome) in &push_results {
        assert!(outcome.is_ok(), "Graph batch op {op_id} failed: {outcome:?}");
        ms_mirror.mark_op_done(*op_id).unwrap();
    }
    assert!(ms_mirror.pending_ops(20).unwrap().is_empty(), "outbox must drain cleanly");
    assert!(cloud_state.lock().unwrap().batch_ops_received.len() >= 2);

    // 4. Permanent delete with tombstone (must refuse resurrection on next sync!)
    ms_mirror.local_delete_messages(&[lunch_nid], true).expect("permanent local delete");
    assert_eq!(ms_mirror.pst().messages(ms_inbox).unwrap().len(), 0);
    // PermanentDeleteGuard enforcement
    assert!(
        graph
            .delete_message_permanent("tok-ms", "g-msg-2", PermanentDeleteGuard::NotConfirmed)
            .await
            .is_err()
    );
    graph
        .delete_message_permanent("tok-ms", "g-msg-2", PermanentDeleteGuard::Confirmed)
        .await
        .expect("confirmed permanent delete");
    assert!(cloud_state.lock().unwrap().permanent_deletes.contains(&"g-msg-2".to_string()));

    // Next sync re-delivering g-msg-2 must be ignored because of tombstone!
    let resurrect = ms_mirror.apply_remote_messages("inbox", &seed_ms[1..2], true).unwrap();
    assert_eq!(resurrect.imported, 0, "tombstoned message must never resurrect");

    // 5. Verify ALL 4 PST files on disk with opst_check + opst_verify!
    assert_pst_healthy(ms_mirror.pst(), "Hotmail Mirror PST (post cross-store ops)");
    assert_pst_healthy(gm_mirror.pst(), "Gmail Mirror PST (post cross-store ops)");
    assert_pst_healthy(&archive_pst, "Archive_2026.pst (post cross-store ops)");
    assert_pst_healthy(&legacy_ro, "Legacy_RO.pst (post cross-store ops)");
}

// ==================== SCENARIO 4: READING PANE SECURITY, PHISHING, DARK MODE & ATTACHMENTS ====================

#[test]
fn scenario_04_reading_pane_security_sanitization_phishing_darkmode_and_attachments() {
    let html = concat!(
        "<!doctype html><html><head><style>",
        "@media (prefers-color-scheme: dark) { body { background:#000 !important; color:#fff !important; } }",
        "body { background-image: url('https://beacon.evil.example/px.gif'); }",
        "</style></head><body>",
        "<script>alert('xss')</script>",
        "<p onclick=\"steal()\">Verify your account at ",
        "<a href=\"https://evil-phish.example/login\">https://paypal.com/verify</a></p>",
        "<img src=\"cid:hero\" alt=\"Hero\">",
        "<img src=\"https://cdn.trusted.example/banner.png\" width=\"400\" height=\"100\">",
        "<img src=\"https://track.example/pixel.png\" width=\"1\" height=\"1\">",
        "</body></html>"
    );
    let mut cid_map = HashMap::new();
    cid_map.insert("hero".to_string(), sample_png_2x2());
    cid_map.insert("tiny".to_string(), sample_png_1x1());

    // Blocked remote images mode (default untrusted sender)
    let blocked = sanitize_email_html_progressive(
        html,
        &cid_map,
        false,
        "http://oo-img.localhost/tok/",
        "http://oo-img.localhost",
    )
    .expect("sanitize blocked");
    assert!(!blocked.html.contains("<script"));
    assert!(!blocked.html.contains("onclick"));
    assert!(!blocked.html.contains("prefers-color-scheme: dark"));
    assert!(blocked.html.contains("color-scheme:light only"));
    assert!(!blocked.html.contains("beacon.evil.example"));
    assert!(!blocked.html.contains("track.example"));
    assert!(blocked.stats.remote_images_blocked >= 1);
    assert!(
        blocked.stats.phishing_warning.is_some(),
        "mismatched href vs visible URL must trigger phishing warning"
    );
    assert!(
        blocked.slots.iter().all(|slot| matches!(slot, ServedImageSlot::Ready { .. })),
        "blocked mode must not create PendingRemote slots"
    );

    // Allowed remote images mode (after user clicks Download Pictures or Trust Sender)
    let allowed = sanitize_email_html_progressive(
        html,
        &cid_map,
        true,
        "http://oo-img.localhost/tok/",
        "http://oo-img.localhost",
    )
    .expect("sanitize allowed");
    assert!(
        allowed.slots.iter().any(|slot| matches!(slot, ServedImageSlot::PendingRemote { url, .. } if url.contains("cdn.trusted.example"))),
        "allowed mode must queue PendingRemote slot for safe remote image"
    );

    // Safe link validation
    assert!(try_parse_link("https://example.com/ok").is_some());
    assert!(try_parse_link("mailto:alice@hotmail.com").is_some());
    assert!(try_parse_link("javascript:alert(1)").is_none());
    assert!(try_parse_link("file:///C:/Windows/System32/cmd.exe").is_none());
}

// ==================== SCENARIO 5: 19-RULE JUNK CLEANER & INBOX CLEANER ON REAL PST MESSAGES ====================

#[test]
fn scenario_05_19_rule_junk_cleaner_inbox_spam_check_and_txt_roundtrip() {
    let mut lists = JunkLists::default();
    lists.add_entry_for_tab("safe_senders", "boss@company.example");
    lists.add_entry_for_tab("blocked_senders", "scam@evil.example");
    lists.add_entry_for_tab("blocked_tlds", ".xyz");

    // Mutual exclusion: promoting blocked sender to safe removes from blocked
    lists.add_entry_for_tab("safe_senders", "reformed@example.com");
    lists.add_entry_for_tab("blocked_senders", "reformed@example.com");
    assert!(lists.is_blocked("reformed@example.com"));
    assert!(!lists.is_safe("reformed@example.com"));

    // Outlook .txt export & re-import round-trip
    let exported = lists.export_txt_lines("safe_senders");
    assert!(exported.contains("boss@company.example"));
    let mut imported = JunkLists::default();
    assert!(imported.import_txt_lines("safe_senders", &exported) >= 1);
    assert!(imported.is_safe("boss@company.example"));

    let mut keywords = JunkKeywords::default();
    keywords.add_keyword("crypto giveaway", 10);
    let engine = JunkEngine::new(lists, keywords);
    let junk_rules = JunkRuleOptions::default_junk_rules();

    // 1. Safe sender bypasses even if subject looks suspicious
    let safe_verdict = engine.evaluate_with_rules(
        &MessageInspectInput {
            sender_name: "PayPal Boss",
            sender_email: "boss@company.example",
            to: "alice@hotmail.com",
            subject: "Urgent PayPal crypto giveaway",
            own_address: Some("alice@hotmail.com"),
            ..Default::default()
        },
        &junk_rules,
        true,
        None,
        None,
    );
    assert_eq!(safe_verdict.action, JunkAction::SafeBypass);

    // 2. Blocked TLD (.xyz) triggers MarkJunk immediately
    let tld_verdict = engine.evaluate_with_rules(
        &MessageInspectInput {
            sender_name: "Promo",
            sender_email: "deals@cheap-promo.xyz",
            to: "alice@hotmail.com",
            subject: "Big sale today",
            own_address: Some("alice@hotmail.com"),
            ..Default::default()
        },
        &junk_rules,
        true,
        None,
        None,
    );
    assert_eq!(tld_verdict.action, JunkAction::MarkJunk);

    // 3. Brand impersonation ("PayPal" from non-paypal domain)
    let brand_verdict = engine.evaluate_with_rules(
        &MessageInspectInput {
            sender_name: "PayPal Billing",
            sender_email: "notice@billing-verify-99.org",
            to: "alice@hotmail.com",
            subject: "Action Required",
            own_address: Some("alice@hotmail.com"),
            ..Default::default()
        },
        &junk_rules,
        true,
        None,
        None,
    );
    assert_eq!(brand_verdict.action, JunkAction::MarkJunk);

    // 4. Hidden zero-width Unicode in subject
    let hidden_verdict = engine.evaluate_with_rules(
        &MessageInspectInput {
            sender_name: "Sender",
            sender_email: "mail@normal-domain.org",
            to: "alice@hotmail.com",
            subject: "Win\u{200B}Prize",
            own_address: Some("alice@hotmail.com"),
            ..Default::default()
        },
        &junk_rules,
        true,
        None,
        None,
    );
    assert_eq!(hidden_verdict.action, JunkAction::MarkJunk);
}

// ==================== SCENARIO 6: SEARCH, ARRANGE, CALENDAR, REMINDERS, PEOPLE & PERSISTENCE ====================

#[tokio::test]
async fn scenario_06_search_arrange_calendar_reminders_people_and_persistence() {
    let ws = TestWorkspace::new("productivity");
    let (base, _cloud) = spawn_mock_cloud_server().await;
    let graph = GraphClient::with_base_url(format!("{base}/graph")).expect("graph client");

    // 1. Accent-folded PST search (searching "cafe" finds "Café Sync Notes" in body & subject!)
    let pst_path = ws.0.join("Search_Test.pst");
    let mut pst = Pst::create(&pst_path, "Search Test").unwrap();
    let inbox = pst.folder_create(pst.ipm_root(), "Inbox", None).unwrap();
    let ft = unix_to_filetime(now_unix());
    pst.import_message(
        inbox,
        &ImportMessage {
            subject: "Café Sync Notes",
            sender_name: "Renée",
            sender_email: "renee@example.org",
            body_text: Some("Meet at the naïve résumé café."),
            sent: ft,
            received: ft,
            read: false,
            ..Default::default()
        },
    )
    .unwrap();
    let hits = pst
        .search(
            "resume",
            &SearchOptions {
                search_body: true,
                skip_deleted: true,
                limit: 50,
                folders: None,
                cancel: None,
            },
        )
        .expect("accent-folded body search");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].subject, "Café Sync Notes");
    assert_pst_healthy(&pst, "Search_Test.pst");

    // 2. Message list arrangement & neighbor selection
    let rows = vec![
        ListRow {
            i: 0,
            received: ft as f64,
            subject: "Beta".into(),
            sender: "Bob".into(),
            size: 5000.0,
            is_read: Some(false),
            flag_status: 2,
            ..Default::default()
        },
        ListRow {
            i: 1,
            received: (ft - 10_000_000) as f64,
            subject: "Alpha".into(),
            sender: "Alice".into(),
            size: 12000.0,
            is_read: Some(true),
            flag_status: 0,
            ..Default::default()
        },
    ];
    let arranged_subj = arrange_messages_local(
        &rows,
        &ArrangeOptions {
            sort_field: SortField::Subject,
            sort_dir: SortDir::Asc,
            filter: ListFilter::All,
            group_by_date: false,
        },
    );
    assert_eq!(rows[arranged_subj.items[0].i as usize].subject, "Alpha");
    let ordered_pairs = vec![("acct:ms".to_string(), 11u32), ("acct:ms".to_string(), 10u32)];
    let next_sel = compute_neighbor_after_removal(&ordered_pairs, Some(("acct:ms", 11)), "acct:ms", &[11]);
    assert_eq!(next_sel.map(|(_, nid)| nid), Some(10));

    // 3. Live Graph Calendar CRUD + Overlap Layout + Reminders Snooze/Dismiss + Persistence
    let cals = graph.list_calendars("tok-ms", "acct-ms").await.expect("list calendars");
    assert_eq!(cals.len(), 1);
    let created_ev = graph
        .create_calendar_event(
            "tok-ms",
            "acct-ms",
            Some("cal-primary"),
            &GraphCalendarEventUpsert {
                subject: "PST Verification Review".into(),
                start_iso: "2026-12-09T17:15:00Z".into(),
                end_iso: "2026-12-09T18:00:00Z".into(),
                is_all_day: false,
                location: "Conf Room 2".into(),
                body_text: "Review all 4 PSTs".into(),
                attendees: vec!["carol@partner.example".into()],
                show_as: "busy".into(),
                is_reminder_on: true,
                reminder_minutes_before_start: 15,
            },
        )
        .await
        .expect("create calendar event");
    let mut updated_req = GraphCalendarEventUpsert {
        subject: "PST Verification Review (Final)".into(),
        ..Default::default()
    };
    updated_req.start_iso = created_ev.start_iso.clone();
    updated_req.end_iso = created_ev.end_iso.clone();
    let updated_ev = graph
        .update_calendar_event("tok-ms", "acct-ms", &created_ev.event_id, None, &updated_req)
        .await
        .expect("update calendar event");
    assert_eq!(updated_ev.subject, "PST Verification Review (Final)");

    let events: Vec<CalendarEvent> = graph
        .list_calendar_events("tok-ms", "acct-ms", "2026-12-01T00:00:00Z", "2026-12-31T23:59:59Z")
        .await
        .expect("list events");
    assert_eq!(events.len(), 2);

    // Overlapping timed events layout across Week view
    let view = build_calendar_view_local(
        &events,
        CalendarViewMode::Week,
        Some("2026-12-09"),
        None,
        Some("08:00"),
        Some("17:00"),
    );
    assert!(!view.timed_columns.is_empty());
    assert_eq!(view.mini_months.len(), 2);

    graph.delete_calendar_event("tok-ms", &created_ev.event_id).await.expect("delete event");

    // Reminders poll -> snooze 1st -> dismiss 2nd -> empty!
    let rems = graph
        .list_reminders("tok-ms", "acct-ms", "alice@hotmail.com", "2026-12-09T00:00:00Z", "2026-12-10T00:00:00Z")
        .await
        .expect("list reminders");
    assert_eq!(rems.len(), 2);
    graph
        .snooze_reminder("tok-ms", &rems[0].event_id, "2026-12-09T17:10:00Z")
        .await
        .expect("snooze reminder");
    graph
        .dismiss_reminder("tok-ms", &rems[1].event_id)
        .await
        .expect("dismiss reminder");
    let rems_after = graph
        .list_reminders("tok-ms", "acct-ms", "alice@hotmail.com", "2026-12-09T00:00:00Z", "2026-12-10T00:00:00Z")
        .await
        .expect("list reminders after");
    assert!(rems_after.is_empty());

    // 4. Live Graph Contacts CRUD + Contact Photo Upload & Download + A-Z Jump Map + Recipients
    let created_ct = graph
        .create_contact(
            "tok-ms",
            "acct-ms",
            None,
            &GraphContactUpsert {
                given_name: "Élodie".into(),
                surname: "Martin".into(),
                display_name: "Élodie Martin".into(),
                company_name: "Paris Labs".into(),
                job_title: "Architect".into(),
                emails: vec!["elodie@paris.example".into()],
                mobile_phone: "+33-6-00-00-00".into(),
                ..Default::default()
            },
        )
        .await
        .expect("create contact");
    let photo_bytes = sample_png_2x2();
    graph
        .upload_contact_photo("tok-ms", &created_ct.contact_id, "image/png", &photo_bytes)
        .await
        .expect("upload contact photo");
    let fetched_photo = graph
        .get_contact_photo("tok-ms", &created_ct.contact_id)
        .await
        .expect("download contact photo");
    assert!(fetched_photo.is_some(), "uploaded contact photo must round-trip as data URL");

    let contacts = graph.list_contacts("tok-ms", "acct-ms").await.expect("list contacts");
    assert_eq!(contacts.len(), 3);
    let arranged_ct = arrange_contacts(
        &contacts,
        Some("acct-ms"),
        &ContactsViewOptions {
            query: "elodie".into(),
            ..Default::default()
        },
    );
    assert_eq!(arranged_ct.rows.len(), 1, "accent-folded search 'elodie' must find 'Élodie Martin'");

    graph.delete_contact("tok-ms", &created_ct.contact_id).await.expect("delete contact");

    // Recipient autocomplete with quoted comma ("Petri, Bryan" <b@x.com>)
    let dir = vec![RecipientEntry {
        name: "Petri, Bryan".into(),
        address: "bryan@example.com".into(),
        source: RecipientSource::Contact,
        last_used_unix: 0,
        uses: 1,
    }];
    assert_eq!(current_recipient_token("alice@x.com; bry"), "bry");
    let (_tok, sugg_items) = suggest_for_field_input(&dir, "alice@x.com; bry", 8);
    assert_eq!(sugg_items.len(), 1);
    let accepted = accept_recipient_token("alice@x.com; bry", &sugg_items[0].address);
    assert!(accepted.contains("bryan@example.com"));
    assert_eq!(filter_recipients_for_book(&dir, "petri", false).len(), 1);

    // 5. Atomic Config & State Persistence Round-Trips (strictly in isolated TempDir)
    let ui_path = ws.0.join("openoutlook-rust-ui-state.json");
    let mut ui = UiState::load_or_default(&ui_path);
    ui.apply_patch(UiStatePatch {
        theme: Some("dark".into()),
        reader_zoom: Some(125),
        ..Default::default()
    });
    ui.save_atomic(&ui_path).expect("save ui state");
    let ui2 = UiState::load_or_default(&ui_path);
    assert_eq!(ui2.theme, "dark");
    assert_eq!(ui2.reader_zoom, 125);

    let set_path = ws.0.join("openoutlook-rust-settings.json");
    let mut settings = AppSettings::default();
    settings.options.default_signature = "Best,\nAlice".into();
    settings.save_atomic(&set_path).expect("save settings");
    let settings2 = AppSettings::load_or_default(&set_path).expect("reload settings");
    assert_eq!(settings2.options.default_signature, "Best,\nAlice");

    let ord_path = ws.0.join("openoutlook-rust-folder-order.json");
    let mut ord = FolderOrderStore::load_or_default(&ord_path);
    ord.set_order("acct:ms|100", vec!["101".into(), "102".into()]);
    ord.save_atomic(&ord_path).expect("save folder order");
    assert_eq!(FolderOrderStore::load_or_default(&ord_path).rank_of("acct:ms|100", "102"), 1);

    let rem_path = ws.0.join("openoutlook-rust-reminders-state.json");
    let mut rem_store = RemindersStateStore::load_or_default(&rem_path);
    rem_store.mark_snoozed("acct-ms:ev-1", now_unix() + 600, now_unix());
    rem_store.save_atomic(&rem_path).expect("save reminders state");
    assert!(RemindersStateStore::load_or_default(&rem_path).is_suppressed("acct-ms:ev-1", now_unix()));

    let rec_path = ws.0.join("openoutlook-rust-recent-recipients.json");
    let mut rec = RecentRecipientsStore::load_or_default(&rec_path);
    rec.record_many(
        "acct-ms",
        vec![("Carol Designer".into(), "carol@partner.example".into(), now_unix())],
        true,
    );
    rec.save_atomic(&rec_path).expect("save recent recipients");
    assert!(!RecentRecipientsStore::load_or_default(&rec_path).entries_for(Some("acct-ms")).is_empty());
}
