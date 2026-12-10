use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use oo_domain::{FlagStatus, FolderRole};
use oo_mirror::{RemoteMirrorMessage, RemoteMirrorRecipient};
use reqwest::Method;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, RETRY_AFTER};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::error::{GmailError, Result};
use crate::mime::{OutgoingMimeMessage, build_rfc2822_mime, build_rfc2822_mime_draft};

pub const DEFAULT_GMAIL_BASE_URL: &str = "https://gmail.googleapis.com/gmail/v1";

const MAX_RETRY_ATTEMPTS: u32 = 4;
const MAX_RETRY_AFTER_SECS: u64 = 30;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GmailLabel {
    pub id: String,
    pub name: String,
    #[serde(default, rename = "type")]
    pub label_type: String,
    #[serde(default)]
    pub messages_total: u32,
    #[serde(default)]
    pub messages_unread: u32,
}

impl GmailLabel {
    pub fn inferred_role(&self) -> FolderRole {
        match self.id.as_str() {
            "INBOX" => FolderRole::Inbox,
            "SENT" => FolderRole::SentItems,
            "DRAFT" => FolderRole::Drafts,
            "TRASH" => FolderRole::DeletedItems,
            "SPAM" => FolderRole::JunkEmail,
            _ => FolderRole::infer_from_name(&self.name),
        }
    }

    /// Returns the clean Outlook-style folder display name and role for Gmail labels that should
    /// appear in the folder tree (skipping internal system noise like `UNREAD`, `CHAT`, `CATEGORY_*`).
    pub fn display_name_and_role(&self) -> Option<(String, FolderRole)> {
        match self.id.as_str() {
            "INBOX" => Some(("Inbox".into(), FolderRole::Inbox)),
            "STARRED" => Some(("Starred".into(), FolderRole::Custom)),
            "IMPORTANT" => Some(("Important".into(), FolderRole::Custom)),
            "SENT" => Some(("Sent".into(), FolderRole::SentItems)),
            "DRAFT" => Some(("Drafts".into(), FolderRole::Drafts)),
            "SPAM" => Some(("Spam".into(), FolderRole::JunkEmail)),
            "TRASH" => Some(("Trash".into(), FolderRole::DeletedItems)),
            _ if self.label_type.eq_ignore_ascii_case("user") && !self.name.trim().is_empty() => {
                Some((self.name.trim().to_string(), FolderRole::Custom))
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GmailMessageStub {
    pub id: String,
    #[serde(default)]
    pub thread_id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GmailHeader {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GmailPartBody {
    #[serde(default)]
    pub attachment_id: Option<String>,
    #[serde(default)]
    pub size: usize,
    #[serde(default)]
    pub data: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GmailPayloadPart {
    #[serde(default)]
    pub part_id: String,
    #[serde(default)]
    pub mime_type: String,
    #[serde(default)]
    pub filename: String,
    #[serde(default)]
    pub headers: Vec<GmailHeader>,
    #[serde(default)]
    pub body: GmailPartBody,
    #[serde(default)]
    pub parts: Vec<GmailPayloadPart>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GmailMessage {
    pub id: String,
    #[serde(default)]
    pub thread_id: String,
    #[serde(default)]
    pub label_ids: Vec<String>,
    #[serde(default)]
    pub snippet: String,
    #[serde(default)]
    pub history_id: Option<String>,
    #[serde(default)]
    pub internal_date: Option<String>,
    #[serde(default)]
    pub size_estimate: i64,
    #[serde(default)]
    pub payload: Option<GmailPayloadPart>,
}

impl GmailMessage {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.payload.as_ref()?.headers.iter().find_map(|h| {
            if h.name.eq_ignore_ascii_case(name) {
                Some(h.value.as_str())
            } else {
                None
            }
        })
    }

    pub fn is_read(&self) -> bool {
        !self.label_ids.iter().any(|l| l == "UNREAD")
    }

    pub fn flag_status(&self) -> FlagStatus {
        if self.label_ids.iter().any(|l| l == "STARRED") {
            FlagStatus::Flagged
        } else {
            FlagStatus::None
        }
    }

    /// The message's attachment parts (files and inline pictures), in order.
    pub fn attachment_parts(&self) -> Vec<GmailAttachmentPart> {
        let mut out = Vec::new();
        if let Some(ref root) = self.payload {
            walk_attachments(root, &mut out);
        }
        out
    }

    /// Received time (Unix seconds) from `internalDate`.
    pub fn internal_unix(&self) -> Option<i64> {
        self.internal_date.as_deref().and_then(|s| s.trim().parse::<i64>().ok()).map(|ms| ms / 1000)
    }

    /// Converts a Gmail `format=full` message into `oo-mirror`'s [`RemoteMirrorMessage`].
    pub fn to_mirror_message(&self) -> RemoteMirrorMessage {
        let mut body_text = None;
        let mut body_html = None;
        if let Some(ref root) = self.payload {
            walk_bodies(root, &mut body_text, &mut body_html);
        }

        let from_raw = self.header("From").unwrap_or("");
        let (sender_name, sender_email) = parse_name_addr(from_raw);
        let mut recipients = Vec::new();
        for addr in split_addr_list(self.header("To").unwrap_or("")) {
            let (name, email) = parse_name_addr(addr);
            recipients.push(RemoteMirrorRecipient {
                name,
                email,
                kind: 1,
            });
        }
        for addr in split_addr_list(self.header("Cc").unwrap_or("")) {
            let (name, email) = parse_name_addr(addr);
            recipients.push(RemoteMirrorRecipient {
                name,
                email,
                kind: 2,
            });
        }

        let received_unix = self
            .internal_date
            .as_deref()
            .and_then(|s| s.trim().parse::<i64>().ok())
            .map(|ms| ms / 1000)
            .unwrap_or(0);

        let transport_headers = self.payload.as_ref().and_then(|p| {
            if p.headers.is_empty() {
                None
            } else {
                let mut s = String::new();
                for h in &p.headers {
                    s.push_str(&h.name);
                    s.push_str(": ");
                    s.push_str(&h.value);
                    s.push_str("\r\n");
                }
                Some(s)
            }
        });

        RemoteMirrorMessage {
            remote_id: self.id.clone(),
            internet_message_id: self.header("Message-ID").map(str::to_string),
            etag: self.history_id.clone(),
            subject: self.header("Subject").unwrap_or("").to_string(),
            sender_name,
            sender_email,
            body_text: body_text.or_else(|| {
                if self.snippet.is_empty() {
                    None
                } else {
                    Some(self.snippet.clone())
                }
            }),
            body_html,
            transport_headers,
            sent_unix: received_unix,
            received_unix,
            importance: 1,
            is_read: self.is_read(),
            flag_status: self.flag_status(),
            size_bytes: self.size_estimate.max(0),
            recipients,
            attachments: Vec::new(),
        }
    }
}

fn part_header<'a>(part: &'a GmailPayloadPart, name: &str) -> Option<&'a str> {
    part.headers.iter().find(|h| h.name.eq_ignore_ascii_case(name)).map(|h| h.value.as_str())
}

fn walk_attachments(part: &GmailPayloadPart, out: &mut Vec<GmailAttachmentPart>) {
    if !part.parts.is_empty() {
        for child in &part.parts {
            walk_attachments(child, out);
        }
        return;
    }
    let lower = part.mime_type.to_ascii_lowercase();
    let disposition = part_header(part, "Content-Disposition").unwrap_or("").to_ascii_lowercase();
    let content_id = part_header(part, "Content-ID")
        .map(|c| c.trim().trim_start_matches('<').trim_end_matches('>').to_string())
        .filter(|c| !c.is_empty());
    let is_body = (lower == "text/plain" || lower == "text/html")
        && part.filename.is_empty()
        && !disposition.starts_with("attachment");
    let is_attachment = !part.filename.is_empty() || disposition.starts_with("attachment") || content_id.is_some();
    if is_body || !is_attachment {
        return;
    }
    let inline = content_id.is_some() && !disposition.starts_with("attachment");
    let filename = if part.filename.is_empty() {
        match lower.split_once('/') {
            Some((_, sub)) => format!("attachment.{sub}"),
            None => "attachment".to_string(),
        }
    } else {
        part.filename.clone()
    };
    out.push(GmailAttachmentPart {
        filename,
        mime: (!part.mime_type.is_empty()).then(|| part.mime_type.clone()),
        content_id,
        inline,
        data: part.body.data.as_deref().and_then(decode_gmail_b64url),
        attachment_id: part.body.attachment_id.clone(),
    });
}

fn walk_bodies(part: &GmailPayloadPart, text: &mut Option<String>, html: &mut Option<String>) {
    let lower = part.mime_type.to_ascii_lowercase();
    if lower == "text/plain" && text.is_none() {
        if let Some(ref data) = part.body.data {
            if let Some(decoded) = decode_gmail_b64url(data) {
                *text = Some(String::from_utf8_lossy(&decoded).into_owned());
            }
        }
    } else if lower == "text/html" && html.is_none() {
        if let Some(ref data) = part.body.data {
            if let Some(decoded) = decode_gmail_b64url(data) {
                *html = Some(String::from_utf8_lossy(&decoded).into_owned());
            }
        }
    }
    for child in &part.parts {
        walk_bodies(child, text, html);
    }
}

pub fn decode_gmail_b64url(input: &str) -> Option<Vec<u8>> {
    let cleaned = input.trim().trim_end_matches('=');
    URL_SAFE_NO_PAD.decode(cleaned).ok()
}

fn parse_name_addr(raw: &str) -> (String, String) {
    let trimmed = raw.trim();
    if let (Some(lt), Some(gt)) = (trimmed.rfind('<'), trimmed.rfind('>')) {
        if lt < gt {
            let name = trimmed[..lt].trim().trim_matches('"').to_string();
            let email = trimmed[lt + 1..gt].trim().to_string();
            return (name, email);
        }
    }
    (String::new(), trimmed.to_string())
}

fn split_addr_list(raw: &str) -> Vec<&str> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect()
}

#[derive(Deserialize)]
struct LabelsListResponse {
    #[serde(default)]
    labels: Vec<GmailLabel>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MessagesListResponse {
    #[serde(default)]
    messages: Vec<GmailMessageStub>,
    #[serde(default)]
    next_page_token: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GmailMessageListPage {
    pub messages: Vec<GmailMessageStub>,
    pub next_page_token: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GmailHistoryRecord {
    pub id: String,
    #[serde(default)]
    pub messages_added: Vec<GmailHistoryMessageEvent>,
    #[serde(default)]
    pub messages_deleted: Vec<GmailHistoryMessageEvent>,
    #[serde(default)]
    pub labels_added: Vec<GmailHistoryMessageEvent>,
    #[serde(default)]
    pub labels_removed: Vec<GmailHistoryMessageEvent>,
}

impl GmailHistoryRecord {
    /// IDs of every message this record touches.
    pub fn message_ids(&self) -> impl Iterator<Item = &str> {
        self.messages_added
            .iter()
            .chain(&self.messages_deleted)
            .chain(&self.labels_added)
            .chain(&self.labels_removed)
            .map(|e| e.message.id.as_str())
    }
}

/// An attachment (or inline picture) part of a Gmail `format=full` message.
#[derive(Debug, Clone)]
pub struct GmailAttachmentPart {
    pub filename: String,
    pub mime: Option<String>,
    pub content_id: Option<String>,
    /// Inline picture referenced from the HTML body (`cid:`).
    pub inline: bool,
    /// Small parts come with their data; larger ones must be fetched with [`GmailClient::get_attachment`].
    pub data: Option<Vec<u8>>,
    pub attachment_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GmailHistoryMessageEvent {
    pub message: GmailMessageStub,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GmailHistoryPage {
    #[serde(default)]
    pub history: Vec<GmailHistoryRecord>,
    #[serde(default)]
    pub history_id: Option<String>,
    #[serde(default)]
    pub next_page_token: Option<String>,
}

/// Pure-Rust TLS (`rustls`) Gmail REST API client.
#[derive(Clone)]
pub struct GmailClient {
    http: reqwest::Client,
    base_url: String,
}

impl GmailClient {
    pub fn new() -> Result<Self> {
        Self::with_base_url(DEFAULT_GMAIL_BASE_URL)
    }

    pub fn with_base_url(base_url: impl Into<String>) -> Result<Self> {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .build()?;
        Ok(Self {
            http,
            base_url: base_url.into().trim_end_matches('/').to_string(),
        })
    }

    fn url(&self, path: &str) -> String {
        format!("{}/{}", self.base_url, path.trim_start_matches('/'))
    }

    async fn send_with_retry(
        &self,
        method: Method,
        url: &str,
        access_token: &str,
        body: Option<&Value>,
    ) -> Result<reqwest::Response> {
        let mut last_status = 0u16;
        for attempt in 0..MAX_RETRY_ATTEMPTS {
            let mut req = self
                .http
                .request(method.clone(), url)
                .header(AUTHORIZATION, format!("Bearer {access_token}"));
            if let Some(json_body) = body {
                req = req
                    .header(CONTENT_TYPE, "application/json")
                    .json(json_body);
            }
            let resp = req.send().await?;
            let status = resp.status();
            last_status = status.as_u16();

            if matches!(last_status, 429 | 503 | 504) && attempt + 1 < MAX_RETRY_ATTEMPTS {
                let wait = resp
                    .headers()
                    .get(RETRY_AFTER)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.trim().parse::<u64>().ok())
                    .map(|s| Duration::from_secs(s.min(MAX_RETRY_AFTER_SECS)))
                    .unwrap_or_else(|| Duration::from_millis(250 * (1u64 << attempt)));
                tokio::time::sleep(wait).await;
                continue;
            }

            if !status.is_success() {
                if last_status == 429 {
                    return Err(GmailError::RateLimited {
                        attempts: attempt + 1,
                    });
                }
                let text = resp.text().await.unwrap_or_default();
                return Err(GmailError::Api {
                    status: last_status,
                    message: truncate_msg(&text),
                });
            }
            return Ok(resp);
        }

        Err(GmailError::Api {
            status: last_status,
            message: "exhausted retry attempts".into(),
        })
    }

    async fn get_json<T: DeserializeOwned>(&self, path: &str, token: &str) -> Result<T> {
        let url = self.url(path);
        let resp = self.send_with_retry(Method::GET, &url, token, None).await?;
        Ok(serde_json::from_str(&resp.text().await?)?)
    }

    pub async fn list_labels(&self, token: &str) -> Result<Vec<GmailLabel>> {
        let env: LabelsListResponse = self.get_json("users/me/labels", token).await?;
        Ok(env.labels)
    }

    pub async fn list_messages(
        &self,
        token: &str,
        label_id: Option<&str>,
        query: Option<&str>,
        page_token: Option<&str>,
        max_results: u32,
    ) -> Result<GmailMessageListPage> {
        let mut params = vec![format!("maxResults={}", max_results.clamp(1, 500))];
        if let Some(lid) = label_id {
            params.push(format!(
                "labelIds={}",
                url::form_urlencoded::byte_serialize(lid.as_bytes()).collect::<String>()
            ));
        }
        if let Some(q) = query.filter(|q| !q.trim().is_empty()) {
            params.push(format!(
                "q={}",
                url::form_urlencoded::byte_serialize(q.as_bytes()).collect::<String>()
            ));
        }
        if let Some(pt) = page_token.filter(|p| !p.trim().is_empty()) {
            params.push(format!(
                "pageToken={}",
                url::form_urlencoded::byte_serialize(pt.as_bytes()).collect::<String>()
            ));
        }
        let path = format!("users/me/messages?{}", params.join("&"));
        let env: MessagesListResponse = self.get_json(&path, token).await?;
        Ok(GmailMessageListPage {
            messages: env.messages,
            next_page_token: env.next_page_token,
        })
    }

    pub async fn get_message_full(&self, token: &str, message_id: &str) -> Result<GmailMessage> {
        self.get_json(&format!("users/me/messages/{message_id}?format=full"), token)
            .await
    }

    /// Labels and date only (`format=minimal`).
    pub async fn get_message_minimal(&self, token: &str, message_id: &str) -> Result<GmailMessage> {
        self.get_json(&format!("users/me/messages/{message_id}?format=minimal"), token)
            .await
    }

    /// The mailbox's current history ID.
    pub async fn get_profile_history_id(&self, token: &str) -> Result<String> {
        let val: Value = self.get_json("users/me/profile", token).await?;
        val.get("historyId")
            .and_then(|v| v.as_str().map(str::to_string).or_else(|| v.as_u64().map(|n| n.to_string())))
            .ok_or_else(|| GmailError::InvalidArgument("profile has no historyId".into()))
    }

    /// Downloads the exact raw RFC 2822 MIME bytes of a Gmail message (`format=raw`).
    pub async fn get_message_raw(&self, token: &str, message_id: &str) -> Result<Vec<u8>> {
        let val: Value = self
            .get_json(&format!("users/me/messages/{message_id}?format=raw"), token)
            .await?;
        let raw = val
            .get("raw")
            .and_then(|v| v.as_str())
            .ok_or_else(|| GmailError::InvalidArgument("Gmail raw message missing data".into()))?;
        decode_gmail_b64url(raw)
            .ok_or_else(|| GmailError::InvalidArgument("invalid base64url raw message".into()))
    }

    /// Imports an RFC 2822 MIME message into Gmail under `label_ids` (preserving Date header &
    /// read state without marking spam).
    pub async fn import_mime_message(
        &self,
        token: &str,
        mime_bytes: &[u8],
        label_ids: &[&str],
        is_read: bool,
    ) -> Result<GmailMessageStub> {
        if mime_bytes.is_empty() {
            return Err(GmailError::InvalidArgument(
                "cannot import empty MIME message".into(),
            ));
        }
        crate::mime::ensure_gmail_size(mime_bytes)?;
        let mut labels: Vec<String> = label_ids
            .iter()
            .filter(|l| !l.trim().is_empty() && **l != "UNREAD")
            .map(|l| l.trim().to_string())
            .collect();
        if !is_read {
            labels.push("UNREAD".to_string());
        }
        let encoded = URL_SAFE_NO_PAD.encode(mime_bytes);
        let url = self.url("users/me/messages/import?internalDateSource=dateHeader&neverMarkSpam=true");
        let body = json!({
            "raw": encoded,
            "labelIds": labels
        });
        let resp = self
            .send_with_retry(Method::POST, &url, token, Some(&body))
            .await?;
        Ok(serde_json::from_str(&resp.text().await?)?)
    }

    /// Creates a new Gmail user label.
    pub async fn create_label(&self, token: &str, name: &str) -> Result<GmailLabel> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(GmailError::InvalidArgument("Label name cannot be empty".into()));
        }
        let url = self.url("users/me/labels");
        let body = json!({
            "name": trimmed,
            "labelListVisibility": "labelShow",
            "messageListVisibility": "show"
        });
        let resp = self
            .send_with_retry(Method::POST, &url, token, Some(&body))
            .await?;
        Ok(serde_json::from_str(&resp.text().await?)?)
    }

    pub async fn get_attachment(
        &self,
        token: &str,
        message_id: &str,
        attachment_id: &str,
    ) -> Result<Vec<u8>> {
        let part: GmailPartBody = self
            .get_json(
                &format!("users/me/messages/{message_id}/attachments/{attachment_id}"),
                token,
            )
            .await?;
        let data = part.data.as_deref().unwrap_or("");
        decode_gmail_b64url(data)
            .ok_or_else(|| GmailError::InvalidArgument("invalid base64url attachment data".into()))
    }

    pub async fn modify_labels(
        &self,
        token: &str,
        message_id: &str,
        add_labels: &[&str],
        remove_labels: &[&str],
    ) -> Result<()> {
        let url = self.url(&format!("users/me/messages/{message_id}/modify"));
        let body = json!({
            "addLabelIds": add_labels,
            "removeLabelIds": remove_labels,
        });
        let _ = self
            .send_with_retry(Method::POST, &url, token, Some(&body))
            .await?;
        Ok(())
    }

    pub async fn trash_message(&self, token: &str, message_id: &str) -> Result<()> {
        let url = self.url(&format!("users/me/messages/{message_id}/trash"));
        let _ = self
            .send_with_retry(Method::POST, &url, token, Some(&json!({})))
            .await?;
        Ok(())
    }

    /// Builds a local RFC 2822 MIME message and sends it via Gmail (25 MB limit, `ensure_gmail_size`).
    pub async fn send_message(
        &self,
        token: &str,
        outgoing: &OutgoingMimeMessage,
    ) -> Result<GmailMessageStub> {
        let raw_bytes = build_rfc2822_mime(outgoing)?;
        crate::mime::ensure_gmail_size(&raw_bytes)?;
        let encoded = URL_SAFE_NO_PAD.encode(raw_bytes);
        let url = self.url("users/me/messages/send");
        let body = json!({ "raw": encoded });
        let resp = self
            .send_with_retry(Method::POST, &url, token, Some(&body))
            .await?;
        Ok(serde_json::from_str(&resp.text().await?)?)
    }

    /// Creates or updates a Gmail server-side draft and returns the Gmail `draft.id`.
    pub async fn save_draft(
        &self,
        token: &str,
        existing_draft_id: Option<&str>,
        outgoing: &OutgoingMimeMessage,
    ) -> Result<String> {
        let raw_bytes = build_rfc2822_mime_draft(outgoing)?;
        crate::mime::ensure_gmail_size(&raw_bytes)?;
        let encoded = URL_SAFE_NO_PAD.encode(raw_bytes);
        let body = json!({ "message": { "raw": encoded } });
        let (method, url) = match existing_draft_id.filter(|s| !s.trim().is_empty()) {
            Some(id) => (Method::PUT, self.url(&format!("users/me/drafts/{id}"))),
            None => (Method::POST, self.url("users/me/drafts")),
        };
        let resp = self
            .send_with_retry(method, &url, token, Some(&body))
            .await?;
        let val: Value = serde_json::from_str(&resp.text().await?)?;
        val.get("id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .ok_or_else(|| GmailError::Api {
                status: 500,
                message: "Gmail save_draft response missing id".into(),
            })
    }

    /// Sends an existing Gmail server-side draft.
    pub async fn send_draft(
        &self,
        token: &str,
        draft_id: &str,
    ) -> Result<GmailMessageStub> {
        let url = self.url("users/me/drafts/send");
        let body = json!({ "id": draft_id });
        let resp = self
            .send_with_retry(Method::POST, &url, token, Some(&body))
            .await?;
        Ok(serde_json::from_str(&resp.text().await?)?)
    }

    pub async fn list_history(
        &self,
        token: &str,
        start_history_id: &str,
        page_token: Option<&str>,
    ) -> Result<GmailHistoryPage> {
        let mut path = format!(
            "users/me/history?startHistoryId={}",
            url::form_urlencoded::byte_serialize(start_history_id.as_bytes()).collect::<String>()
        );
        if let Some(pt) = page_token {
            path.push_str(&format!(
                "&pageToken={}",
                url::form_urlencoded::byte_serialize(pt.as_bytes()).collect::<String>()
            ));
        }
        self.get_json(&path, token).await
    }
}

fn truncate_msg(s: &str) -> String {
    const MAX: usize = 400;
    if s.len() <= MAX {
        return s.to_string();
    }
    let mut i = MAX;
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    format!("{}…", &s[..i])
}
