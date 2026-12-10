use std::time::Duration;

use base64::Engine;
use oo_domain::{
    CalendarEvent, CalendarSummary, ContactFolderSummary, ContactItem, FlagStatus, ReminderItem,
};
use oo_mirror::{PendingOp, PendingOpPayload};
use reqwest::Method;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, RETRY_AFTER};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::error::{GraphError, Result};
use crate::models::{
    GraphAttachment, GraphBatchRequestItem, GraphBatchResponseItem, GraphCalendar,
    GraphCalendarEvent, GraphContact, GraphContactFolder, GraphDeltaPage, GraphMailFolder,
    GraphMessage, GraphReminder, PR_MESSAGE_SIZE_EXT_PROP,
};

pub const DEFAULT_GRAPH_BASE_URL: &str = "https://graph.microsoft.com/v1.0";

/// Microsoft Graph enforces a hard ceiling of 20 requests per `$batch` payload.
pub const GRAPH_MAX_BATCH_SIZE: usize = 20;

/// Attachments larger than 3 MiB must use Graph's `createUploadSession` chunked PUT flow.
pub const GRAPH_SIMPLE_ATTACHMENT_MAX_BYTES: usize = 3 * 1024 * 1024;
/// Microsoft Graph upload session chunks must be multiples of 320 KiB (3.2 MiB here).
const GRAPH_UPLOAD_CHUNK_BYTES: usize = 10 * 320 * 1024;
/// Hard safety cap per composed attachment on Graph (35 MiB).
pub const GRAPH_MAX_ATTACHMENT_BYTES: usize = 35 * 1024 * 1024;
/// Largest raw MIME message imported into a Microsoft (Hotmail / Outlook.com) mailbox: 25 MiB, the same as Gmail.
pub const GRAPH_MAX_IMPORT_MIME_BYTES: usize = 25 * 1024 * 1024;

const MAX_RETRY_ATTEMPTS: u32 = 4;
const MAX_RETRY_AFTER_SECS: u64 = 30;

/// Explicit safety token required to permanently delete a message via Microsoft Graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermanentDeleteGuard {
    NotConfirmed,
    Confirmed,
}

#[derive(Debug, Clone)]
pub struct GraphOutgoingAttachment {
    pub filename: String,
    pub mime_type: String,
    pub content_id: Option<String>,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Default)]
pub struct GraphOutgoingMail {
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub subject: String,
    pub body_html: String,
    /// `"HTML"` (default when empty) or `"Text"`.
    pub body_content_type: String,
    /// `"low"`, `"normal"` (default), or `"high"`.
    pub importance: String,
    pub attachments: Vec<GraphOutgoingAttachment>,
}

#[derive(Debug, Clone, Default)]
pub struct GraphCalendarEventUpsert {
    pub subject: String,
    pub start_iso: String,
    pub end_iso: String,
    pub is_all_day: bool,
    pub location: String,
    pub body_text: String,
    pub attendees: Vec<String>,
    pub show_as: String,
    pub is_reminder_on: bool,
    pub reminder_minutes_before_start: u32,
}

#[derive(Debug, Clone, Default)]
pub struct GraphContactUpsert {
    pub given_name: String,
    pub surname: String,
    pub display_name: String,
    pub company_name: String,
    pub job_title: String,
    pub emails: Vec<String>,
    pub mobile_phone: String,
    pub business_phones: Vec<String>,
    pub home_phones: Vec<String>,
    pub personal_notes: String,
}

#[derive(Deserialize)]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
struct ODataList<T> {
    #[serde(default = "Vec::new")]
    value: Vec<T>,
    #[serde(rename = "@odata.nextLink", default)]
    next_link: Option<String>,
    #[serde(rename = "@odata.deltaLink", default)]
    delta_link: Option<String>,
}

#[derive(Deserialize)]
struct BatchResponseEnvelope {
    #[serde(default)]
    responses: Vec<GraphBatchResponseItem>,
}

/// Pure-Rust TLS (`rustls`) Microsoft Graph client with `$batch` chunking and `Retry-After` handling.
#[derive(Clone)]
pub struct GraphClient {
    http: reqwest::Client,
    base_url: String,
}

impl GraphClient {
    pub fn new() -> Result<Self> {
        Self::with_base_url(DEFAULT_GRAPH_BASE_URL)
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
        if path.starts_with("http://") || path.starts_with("https://") {
            path.to_string()
        } else {
            format!("{}/{}", self.base_url, path.trim_start_matches('/'))
        }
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
                let wait = parse_retry_after(&resp)
                    .unwrap_or_else(|| Duration::from_millis(250 * (1u64 << attempt)));
                tokio::time::sleep(wait).await;
                continue;
            }

            if !status.is_success() {
                if last_status == 429 {
                    return Err(GraphError::RateLimited {
                        attempts: attempt + 1,
                    });
                }
                let text = resp.text().await.unwrap_or_default();
                return Err(GraphError::Api {
                    status: last_status,
                    message: truncate_msg(&text),
                });
            }
            return Ok(resp);
        }

        if last_status == 429 {
            Err(GraphError::RateLimited {
                attempts: MAX_RETRY_ATTEMPTS,
            })
        } else {
            Err(GraphError::Api {
                status: last_status,
                message: "exhausted retry attempts".into(),
            })
        }
    }

    async fn get_json<T: DeserializeOwned>(&self, path_or_url: &str, token: &str) -> Result<T> {
        let url = self.url(path_or_url);
        let resp = self.send_with_retry(Method::GET, &url, token, None).await?;
        let text = resp.text().await?;
        Ok(serde_json::from_str(&text)?)
    }

    /// Lists all mail folders (paginating via `@odata.nextLink`).
    pub async fn list_folders(&self, token: &str) -> Result<Vec<GraphMailFolder>> {
        let mut out = Vec::new();
        let mut next = Some(
            "me/mailFolders?$top=100&$select=id,displayName,parentFolderId,childFolderCount,unreadItemCount,totalItemCount"
                .to_string(),
        );
        while let Some(url) = next {
            let page: ODataList<GraphMailFolder> = self.get_json(&url, token).await?;
            out.extend(page.value);
            next = page.next_link;
        }
        Ok(out)
    }

    /// Lists messages in a folder ordered newest-first (`receivedDateTime desc`).
    /// Every message ID in a folder (received on or after `received_since_iso` when given), following all pages.
    /// Used to find local mirror messages that are no longer in the server folder (moved or deleted elsewhere).
    pub async fn list_folder_message_ids(
        &self,
        token: &str,
        folder_id: &str,
        received_since_iso: Option<&str>,
    ) -> Result<Vec<String>> {
        #[derive(serde::Deserialize)]
        struct IdOnly {
            id: String,
        }
        let fid = encode_path_segment(folder_id);
        let filter = received_since_iso
            .map(|iso| format!("&$filter=receivedDateTime%20ge%20{iso}"))
            .unwrap_or_default();
        let mut url = format!("me/mailFolders/{fid}/messages?$top=500&$select=id{filter}");
        let mut ids = Vec::new();
        loop {
            let page: ODataList<IdOnly> = self.get_json(&url, token).await?;
            ids.extend(page.value.into_iter().map(|m| m.id));
            match page.next_link {
                Some(link) if !link.trim().is_empty() => url = link,
                _ => break,
            }
        }
        Ok(ids)
    }

    pub async fn list_folder_messages_page(
        &self,
        token: &str,
        folder_id: &str,
        next_link: Option<&str>,
        top: u32,
    ) -> Result<GraphDeltaPage> {
        let url = match next_link {
            Some(link) if !link.trim().is_empty() => link.to_string(),
            _ => {
                let fid = encode_path_segment(folder_id);
                let top = top.clamp(1, 100);
                format!(
                    "me/mailFolders/{fid}/messages?$top={top}&$orderby=receivedDateTime%20desc&$select=id,parentFolderId,internetMessageId,subject,from,toRecipients,ccRecipients,sentDateTime,receivedDateTime,importance,isRead,hasAttachments,flag,bodyPreview"
                )
            }
        };
        let page: ODataList<GraphMessage> = self.get_json(&url, token).await?;
        Ok(GraphDeltaPage {
            messages: page.value,
            removed_ids: Vec::new(),
            next_link: page.next_link,
            delta_link: page.delta_link,
        })
    }

    /// Lists up to `top` messages in `folder_id` strictly older than `before_iso` (newest-first).
    pub async fn list_folder_messages_before(
        &self,
        token: &str,
        folder_id: &str,
        before_iso: &str,
        top: u32,
    ) -> Result<GraphDeltaPage> {
        let fid = encode_path_segment(folder_id);
        let top = top.clamp(1, 100);
        let before_enc: String =
            url::form_urlencoded::byte_serialize(before_iso.as_bytes()).collect();
        let url = format!(
            "me/mailFolders/{fid}/messages?$top={top}&$filter=receivedDateTime%20lt%20{before_enc}&$orderby=receivedDateTime%20desc&$select=id,parentFolderId,internetMessageId,subject,from,toRecipients,ccRecipients,sentDateTime,receivedDateTime,importance,isRead,hasAttachments,flag,bodyPreview"
        );
        let page: ODataList<GraphMessage> = self.get_json(&url, token).await?;
        Ok(GraphDeltaPage {
            messages: page.value,
            removed_ids: Vec::new(),
            next_link: page.next_link,
            delta_link: page.delta_link,
        })
    }

    /// Fetches one delta sync page for a folder (note: Graph `/messages/delta` does not allow `$expand`).
    /// Without a link this starts a new delta round over the folder, limited to messages received on or after
    /// `received_since_iso` when given (the filter is part of the round: change it only by starting a new round).
    pub async fn sync_folder_delta_page(
        &self,
        token: &str,
        folder_id: &str,
        delta_or_next_link: Option<&str>,
        received_since_iso: Option<&str>,
    ) -> Result<GraphDeltaPage> {
        let url = match delta_or_next_link {
            Some(link) if !link.trim().is_empty() => link.to_string(),
            _ => {
                let fid = encode_path_segment(folder_id);
                let filter = received_since_iso
                    .map(|iso| format!("&$filter=receivedDateTime%20ge%20{iso}"))
                    .unwrap_or_default();
                format!(
                    "me/mailFolders/{fid}/messages/delta?$top=50&$select=id,parentFolderId,internetMessageId,subject,from,toRecipients,ccRecipients,sentDateTime,receivedDateTime,importance,isRead,hasAttachments,flag,bodyPreview{filter}"
                )
            }
        };
        let page: ODataList<GraphMessage> = self.get_json(&url, token).await?;
        let mut messages = Vec::new();
        let mut removed_ids = Vec::new();
        for m in page.value {
            if m.is_removed() {
                removed_ids.push(m.id);
            } else {
                messages.push(m);
            }
        }
        Ok(GraphDeltaPage {
            messages,
            removed_ids,
            next_link: page.next_link,
            delta_link: page.delta_link,
        })
    }

    /// Fetches a full message including HTML body, transport headers, and `PR_MESSAGE_SIZE`.
    pub async fn get_message(&self, token: &str, message_id: &str) -> Result<GraphMessage> {
        let mid = encode_path_segment(message_id);
        let prop = url::form_urlencoded::byte_serialize(PR_MESSAGE_SIZE_EXT_PROP.as_bytes())
            .collect::<String>();
        let path = format!(
            "me/messages/{mid}?$select=id,parentFolderId,internetMessageId,subject,from,toRecipients,ccRecipients,bccRecipients,sentDateTime,receivedDateTime,importance,isRead,hasAttachments,flag,body,bodyPreview,internetMessageHeaders&$expand=singleValueExtendedProperties($filter=id%20eq%20'{prop}')"
        );
        self.get_json(&path, token).await
    }

    /// Downloads raw RFC 2822 MIME bytes of a message (`/me/messages/{id}/$value`).
    pub async fn download_mime(&self, token: &str, message_id: &str) -> Result<Vec<u8>> {
        let mid = encode_path_segment(message_id);
        let url = self.url(&format!("me/messages/{mid}/$value"));
        let resp = self.send_with_retry(Method::GET, &url, token, None).await?;
        Ok(resp.bytes().await?.to_vec())
    }

    /// Downloads one attachment's raw content (`/me/messages/{id}/attachments/{aid}/$value`): file attachments of any
    /// size, and attached messages as MIME.
    pub async fn download_attachment(&self, token: &str, message_id: &str, attachment_id: &str) -> Result<Vec<u8>> {
        let mid = encode_path_segment(message_id);
        let aid = encode_path_segment(attachment_id);
        let url = self.url(&format!("me/messages/{mid}/attachments/{aid}/$value"));
        let resp = self.send_with_retry(Method::GET, &url, token, None).await?;
        Ok(resp.bytes().await?.to_vec())
    }

    /// Lists attachments for a message.
    pub async fn list_attachments(
        &self,
        token: &str,
        message_id: &str,
    ) -> Result<Vec<GraphAttachment>> {
        let mid = encode_path_segment(message_id);
        let path = format!("me/messages/{mid}/attachments");
        let page: ODataList<GraphAttachment> = self.get_json(&path, token).await?;
        Ok(page.value)
    }

    /// Executes an arbitrary list of Graph sub-requests chunked into `$batch` calls of at most 20.
    pub async fn execute_batch(
        &self,
        token: &str,
        requests: &[GraphBatchRequestItem],
    ) -> Result<Vec<GraphBatchResponseItem>> {
        if requests.is_empty() {
            return Ok(Vec::new());
        }
        let batch_url = self.url("$batch");
        let mut all_responses = Vec::with_capacity(requests.len());

        for chunk in requests.chunks(GRAPH_MAX_BATCH_SIZE) {
            let payload = json!({ "requests": chunk });
            let resp = self
                .send_with_retry(Method::POST, &batch_url, token, Some(&payload))
                .await?;
            let env: BatchResponseEnvelope = serde_json::from_str(&resp.text().await?)?;
            all_responses.extend(env.responses);
        }
        Ok(all_responses)
    }

    /// Updates read and/or flag state on a single message.
    pub async fn set_message_state(
        &self,
        token: &str,
        message_id: &str,
        read: Option<bool>,
        flag: Option<FlagStatus>,
    ) -> Result<()> {
        let mut obj = serde_json::Map::new();
        if let Some(is_read) = read {
            obj.insert("isRead".into(), Value::Bool(is_read));
        }
        if let Some(f) = flag {
            let status_str = match f {
                FlagStatus::None => "notFlagged",
                FlagStatus::Complete => "complete",
                FlagStatus::Flagged => "flagged",
            };
            obj.insert("flag".into(), json!({ "flagStatus": status_str }));
        }
        if obj.is_empty() {
            return Ok(());
        }
        let url = self.url(&format!("me/messages/{message_id}"));
        let _ = self
            .send_with_retry(Method::PATCH, &url, token, Some(&Value::Object(obj)))
            .await?;
        Ok(())
    }

    /// Moves a message to `dest_folder_id`.
    pub async fn move_message(
        &self,
        token: &str,
        message_id: &str,
        dest_folder_id: &str,
    ) -> Result<()> {
        let mid = encode_path_segment(message_id);
        let url = self.url(&format!("me/messages/{mid}/move"));
        let body = json!({ "destinationId": dest_folder_id });
        let _ = self
            .send_with_retry(Method::POST, &url, token, Some(&body))
            .await?;
        Ok(())
    }

    /// Copies a message to `dest_folder_id` within the same mailbox and returns the new message ID.
    pub async fn copy_message(
        &self,
        token: &str,
        message_id: &str,
        dest_folder_id: &str,
    ) -> Result<String> {
        let mid = encode_path_segment(message_id);
        let url = self.url(&format!("me/messages/{mid}/copy"));
        let body = json!({ "destinationId": dest_folder_id });
        let resp = self
            .send_with_retry(Method::POST, &url, token, Some(&body))
            .await?;
        let val: Value = serde_json::from_str(&resp.text().await?)?;
        Ok(val
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string())
    }

    /// Imports a raw RFC 2822 MIME message directly into `dest_folder_id` without sending it:
    /// `POST /me/mailFolders/{dest_folder_id}/messages` with base64-encoded MIME as `text/plain`.
    /// Preserves headers, dates, HTML/plain bodies, and attachments; sets `isRead` afterward.
    pub async fn import_mime_message(
        &self,
        token: &str,
        dest_folder_id: &str,
        mime_bytes: &[u8],
        is_read: bool,
    ) -> Result<String> {
        if mime_bytes.is_empty() {
            return Err(GraphError::InvalidArgument(
                "cannot import empty MIME message".into(),
            ));
        }
        if mime_bytes.len() > GRAPH_MAX_IMPORT_MIME_BYTES {
            return Err(GraphError::InvalidArgument(format!(
                "message ({:.1} MB) is over the 25 MB limit for Hotmail / Outlook.com",
                mime_bytes.len() as f64 / 1_048_576.0
            )));
        }
        let fid = encode_path_segment(dest_folder_id);
        let url = self.url(&format!("me/mailFolders/{fid}/messages"));
        let b64 = base64::engine::general_purpose::STANDARD.encode(mime_bytes);

        let mut last_status = 0u16;
        let mut created_id: Option<String> = None;
        for attempt in 0..MAX_RETRY_ATTEMPTS {
            let resp = self
                .http
                .post(&url)
                .header(AUTHORIZATION, format!("Bearer {token}"))
                .header(CONTENT_TYPE, "text/plain")
                .body(b64.clone())
                .send()
                .await?;
            let status = resp.status();
            last_status = status.as_u16();
            if matches!(last_status, 429 | 503 | 504) && attempt + 1 < MAX_RETRY_ATTEMPTS {
                let wait = parse_retry_after(&resp)
                    .unwrap_or_else(|| Duration::from_millis(250 * (1u64 << attempt)));
                tokio::time::sleep(wait).await;
                continue;
            }
            if !status.is_success() {
                let text = resp.text().await.unwrap_or_default();
                return Err(GraphError::Api {
                    status: last_status,
                    message: truncate_msg(&text),
                });
            }
            let val: Value = serde_json::from_str(&resp.text().await?)?;
            created_id = val
                .get("id")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            break;
        }
        let id = created_id.ok_or_else(|| GraphError::Api {
            status: last_status.max(500),
            message: "Graph import_mime_message response missing id".into(),
        })?;
        if is_read {
            let _ = self.set_message_state(token, &id, Some(true), None).await;
        }
        Ok(id)
    }

    /// Creates a mail folder at top level or under `parent_folder_id`.
    pub async fn create_folder(
        &self,
        token: &str,
        parent_folder_id: Option<&str>,
        display_name: &str,
    ) -> Result<GraphMailFolder> {
        let name = display_name.trim();
        if name.is_empty() {
            return Err(GraphError::InvalidArgument("Folder name cannot be empty".into()));
        }
        let path = match parent_folder_id.filter(|s| !s.trim().is_empty()) {
            Some(p) => format!("me/mailFolders/{}/childFolders", encode_path_segment(p)),
            None => "me/mailFolders".to_string(),
        };
        let url = self.url(&path);
        let resp = self
            .send_with_retry(Method::POST, &url, token, Some(&json!({ "displayName": name })))
            .await?;
        Ok(serde_json::from_str(&resp.text().await?)?)
    }

    /// Permanently deletes a message ONLY when `guard == PermanentDeleteGuard::Confirmed`.
    pub async fn delete_message_permanent(
        &self,
        token: &str,
        message_id: &str,
        guard: PermanentDeleteGuard,
    ) -> Result<()> {
        if guard != PermanentDeleteGuard::Confirmed {
            return Err(GraphError::PermanentDeleteRefused);
        }
        let url = self.url(&format!("me/messages/{message_id}"));
        let _ = self
            .send_with_retry(Method::DELETE, &url, token, None)
            .await?;
        Ok(())
    }

    /// Converts a batch of `oo-mirror` [`PendingOp`] entries into Graph `$batch` sub-requests
    /// and executes them in chunks of 20.
    ///
    /// Returns `(op_id, Ok(optional_new_remote_id))` so callers can immediately rebind
    /// `sync_db` when Microsoft Graph assigns a new message `id` after a `/move` operation.
    pub async fn push_pending_ops(
        &self,
        token: &str,
        ops: &[PendingOp],
        allow_permanent_delete: PermanentDeleteGuard,
    ) -> Result<Vec<(i64, std::result::Result<Option<String>, String>)>> {
        let mut batch_items = Vec::new();
        let mut immediate_results = Vec::new();

        for op in ops {
            match build_batch_item_for_op(op, allow_permanent_delete) {
                Ok(Some(item)) => batch_items.push(item),
                Ok(None) => immediate_results.push((op.id, Ok(None))),
                Err(msg) => immediate_results.push((op.id, Err(msg))),
            }
        }

        let responses = self.execute_batch(token, &batch_items).await?;
        for r in responses {
            if let Ok(op_id) = r.id.parse::<i64>() {
                if (200..300).contains(&r.status) || r.status == 404 {
                    let new_id = r
                        .body
                        .get("id")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    immediate_results.push((op_id, Ok(new_id)));
                } else {
                    immediate_results
                        .push((op_id, Err(format!("Graph batch status {}: {}", r.status, r.body))));
                }
            }
        }
        Ok(immediate_results)
    }

    /// Creates a new server-side draft in `/me/messages` and returns its Graph message ID.
    pub async fn create_draft(&self, token: &str, mail: &GraphOutgoingMail) -> Result<String> {
        let payload = build_graph_message_body(mail, false);
        let url = self.url("me/messages");
        let resp = self
            .send_with_retry(Method::POST, &url, token, Some(&payload))
            .await?;
        let val: Value = serde_json::from_str(&resp.text().await?)?;
        val.get("id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .ok_or_else(|| GraphError::Api {
                status: 500,
                message: "Graph create_draft response missing id".into(),
            })
    }

    /// Updates an existing server-side draft (`PATCH /me/messages/{id}`).
    pub async fn update_draft(
        &self,
        token: &str,
        draft_id: &str,
        mail: &GraphOutgoingMail,
    ) -> Result<()> {
        let did = encode_path_segment(draft_id);
        let payload = build_graph_message_body(mail, false);
        let url = self.url(&format!("me/messages/{did}"));
        let _ = self
            .send_with_retry(Method::PATCH, &url, token, Some(&payload))
            .await?;
        Ok(())
    }

    /// Deletes an attachment from a server-side draft.
    pub async fn delete_attachment(
        &self,
        token: &str,
        message_id: &str,
        attachment_id: &str,
    ) -> Result<()> {
        let mid = encode_path_segment(message_id);
        let aid = encode_path_segment(attachment_id);
        let url = self.url(&format!("me/messages/{mid}/attachments/{aid}"));
        let _ = self.send_with_retry(Method::DELETE, &url, token, None).await?;
        Ok(())
    }

    /// Uploads a single attachment to a server-side draft.
    /// Automatically uses Graph `createUploadSession` + 3.2 MiB chunked `PUT` when `data.len() > 3 MiB`.
    pub async fn add_attachment_to_draft(
        &self,
        token: &str,
        draft_id: &str,
        att: &GraphOutgoingAttachment,
    ) -> Result<()> {
        if att.data.len() > GRAPH_MAX_ATTACHMENT_BYTES {
            return Err(GraphError::InvalidArgument(format!(
                "Attachment '{}' ({} bytes) exceeds Microsoft Graph {}-byte limit",
                att.filename,
                att.data.len(),
                GRAPH_MAX_ATTACHMENT_BYTES
            )));
        }
        let did = encode_path_segment(draft_id);
        let is_inline = att
            .content_id
            .as_deref()
            .is_some_and(|c| !c.trim().is_empty());

        if att.data.len() <= GRAPH_SIMPLE_ATTACHMENT_MAX_BYTES {
            let payload = build_simple_file_attachment_json(att);
            let url = self.url(&format!("me/messages/{did}/attachments"));
            let _ = self
                .send_with_retry(Method::POST, &url, token, Some(&payload))
                .await?;
            return Ok(());
        }

        // Large attachment (> 3 MiB): createUploadSession + chunked PUT with Content-Range
        let mut att_item = serde_json::Map::new();
        att_item.insert("attachmentType".into(), Value::String("file".into()));
        att_item.insert("name".into(), Value::String(att.filename.clone()));
        att_item.insert("size".into(), Value::from(att.data.len() as u64));
        if !att.mime_type.trim().is_empty() {
            att_item.insert("contentType".into(), Value::String(att.mime_type.clone()));
        }
        if is_inline {
            att_item.insert("isInline".into(), Value::Bool(true));
            if let Some(ref cid) = att.content_id {
                att_item.insert("contentId".into(), Value::String(cid.trim().to_string()));
            }
        }
        let session_payload = json!({ "AttachmentItem": Value::Object(att_item) });
        let session_url = self.url(&format!("me/messages/{did}/attachments/createUploadSession"));
        let session_resp = self
            .send_with_retry(Method::POST, &session_url, token, Some(&session_payload))
            .await?;
        let session_val: Value = serde_json::from_str(&session_resp.text().await?)?;
        let upload_url = session_val
            .get("uploadUrl")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| GraphError::Api {
                status: 500,
                message: "Graph createUploadSession response missing uploadUrl".into(),
            })?
            .to_string();

        let total = att.data.len();
        let mut offset = 0usize;
        while offset < total {
            let end = (offset + GRAPH_UPLOAD_CHUNK_BYTES).min(total);
            let chunk = &att.data[offset..end];
            let range_header = format!("bytes {offset}-{}/{total}", end - 1);

            let mut last_status = 0u16;
            let mut uploaded_chunk = false;
            for attempt in 0..MAX_RETRY_ATTEMPTS {
                // Note: Graph uploadUrl is pre-authenticated — do NOT attach Authorization header.
                let resp = self
                    .http
                    .put(&upload_url)
                    .header(CONTENT_TYPE, "application/octet-stream")
                    .header("Content-Range", &range_header)
                    .body(chunk.to_vec())
                    .send()
                    .await?;
                let status = resp.status();
                last_status = status.as_u16();
                if matches!(last_status, 429 | 503 | 504) && attempt + 1 < MAX_RETRY_ATTEMPTS {
                    let wait = parse_retry_after(&resp)
                        .unwrap_or_else(|| Duration::from_millis(250 * (1u64 << attempt)));
                    tokio::time::sleep(wait).await;
                    continue;
                }
                if !status.is_success() {
                    let text = resp.text().await.unwrap_or_default();
                    return Err(GraphError::Api {
                        status: last_status,
                        message: format!(
                            "Upload session chunk {range_header} failed: {}",
                            truncate_msg(&text)
                        ),
                    });
                }
                uploaded_chunk = true;
                break;
            }
            if !uploaded_chunk {
                return Err(GraphError::Api {
                    status: last_status,
                    message: format!("Upload session chunk {range_header} exhausted retries"),
                });
            }
            offset = end;
        }
        Ok(())
    }

    /// Sends an existing server-side draft (`POST /me/messages/{id}/send`).
    pub async fn send_draft(&self, token: &str, draft_id: &str) -> Result<()> {
        let did = encode_path_segment(draft_id);
        let url = self.url(&format!("me/messages/{did}/send"));
        let _ = self
            .send_with_retry(Method::POST, &url, token, Some(&json!({})))
            .await?;
        Ok(())
    }

    /// Saves or updates a server-side draft and synchronizes its attachments (using upload sessions
    /// automatically for files > 3 MiB). Returns the server-side `draft_id`.
    pub async fn save_draft_with_attachments(
        &self,
        token: &str,
        existing_draft_id: Option<&str>,
        mail: &GraphOutgoingMail,
    ) -> Result<String> {
        let draft_id = match existing_draft_id.filter(|s| !s.trim().is_empty()) {
            Some(id) => {
                self.update_draft(token, id, mail).await?;
                // Replace existing draft attachments cleanly so removed attachments don't linger
                if let Ok(existing) = self.list_attachments(token, id).await {
                    for att in existing {
                        let _ = self.delete_attachment(token, id, &att.id).await;
                    }
                }
                id.to_string()
            }
            None => self.create_draft(token, mail).await?,
        };

        for att in &mail.attachments {
            self.add_attachment_to_draft(token, &draft_id, att).await?;
        }
        Ok(draft_id)
    }

    /// Sends an HTML or plain-text email (with optional inline `cid:` and file attachments).
    /// Automatically switches to the server-side draft + `createUploadSession` + `send` flow when
    /// an existing `draft_id` is supplied or when attachments exceed Graph's 3 MiB direct send limit.
    pub async fn send_mail(&self, token: &str, mail: &GraphOutgoingMail) -> Result<()> {
        self.send_mail_with_draft(token, None, mail).await
    }

    pub async fn send_mail_with_draft(
        &self,
        token: &str,
        existing_draft_id: Option<&str>,
        mail: &GraphOutgoingMail,
    ) -> Result<()> {
        if mail.to.is_empty() && mail.cc.is_empty() && mail.bcc.is_empty() {
            return Err(GraphError::InvalidArgument(
                "send_mail requires at least one recipient".into(),
            ));
        }

        let total_att_bytes: usize = mail.attachments.iter().map(|a| a.data.len()).sum();
        let needs_upload_session = existing_draft_id.is_some_and(|s| !s.trim().is_empty())
            || total_att_bytes > GRAPH_SIMPLE_ATTACHMENT_MAX_BYTES
            || mail
                .attachments
                .iter()
                .any(|a| a.data.len() > GRAPH_SIMPLE_ATTACHMENT_MAX_BYTES);

        if needs_upload_session {
            let draft_id = self
                .save_draft_with_attachments(token, existing_draft_id, mail)
                .await?;
            self.send_draft(token, &draft_id).await?;
            return Ok(());
        }

        let message_obj = build_graph_message_body(mail, true);
        let url = self.url("me/sendMail");
        let payload = json!({
            "message": message_obj,
            "saveToSentItems": true
        });
        let _ = self
            .send_with_retry(Method::POST, &url, token, Some(&payload))
            .await?;
        Ok(())
    }

    /// Lists all calendars for an account (`GET /me/calendars`).
    pub async fn list_calendars(
        &self,
        token: &str,
        account_id: &str,
    ) -> Result<Vec<CalendarSummary>> {
        let page: ODataList<GraphCalendar> = self
            .get_json(
                "me/calendars?$top=50&$select=id,name,color,canEdit,isDefaultCalendar",
                token,
            )
            .await?;
        let mut out: Vec<CalendarSummary> = page
            .value
            .into_iter()
            .map(|c| c.into_domain(account_id))
            .collect();
        out.sort_by_key(|c| (!c.is_default, c.name.to_ascii_lowercase()));
        Ok(out)
    }

    /// Lists calendar events for an account (default calendar).
    pub async fn list_calendar_events(
        &self,
        token: &str,
        account_id: &str,
        start_iso: &str,
        end_iso: &str,
    ) -> Result<Vec<CalendarEvent>> {
        self.list_calendar_events_for_calendar(token, account_id, None, start_iso, end_iso)
            .await
    }

    /// Lists calendar events for a specific `calendar_id` (or default calendar when `None`),
    /// always requesting UTC timestamps via `Prefer: outlook.timezone="UTC"`.
    pub async fn list_calendar_events_for_calendar(
        &self,
        token: &str,
        account_id: &str,
        calendar_id: Option<&str>,
        start_iso: &str,
        end_iso: &str,
    ) -> Result<Vec<CalendarEvent>> {
        let base_path = match calendar_id.filter(|s| !s.trim().is_empty()) {
            Some(cid) => format!("me/calendars/{}/calendarView", encode_path_segment(cid)),
            None => "me/calendarView".to_string(),
        };
        let mut out = Vec::new();
        let mut next = Some(format!(
            "{base_path}?startDateTime={}&endDateTime={}&$top=200&$select=id,subject,start,end,isAllDay,location,organizer,attendees,bodyPreview,body,showAs,isReminderOn,reminderMinutesBeforeStart",
            url::form_urlencoded::byte_serialize(start_iso.as_bytes()).collect::<String>(),
            url::form_urlencoded::byte_serialize(end_iso.as_bytes()).collect::<String>(),
        ));
        let mut pages = 0usize;
        while let Some(path_or_url) = next {
            if pages >= 5 {
                break;
            }
            pages += 1;
            let url = self.url(&path_or_url);
            let resp = self
                .http
                .get(&url)
                .header(AUTHORIZATION, format!("Bearer {token}"))
                .header("Prefer", "outlook.timezone=\"UTC\"")
                .send()
                .await?;
            if !resp.status().is_success() {
                let st = resp.status().as_u16();
                let txt = resp.text().await.unwrap_or_default();
                return Err(GraphError::Api {
                    status: st,
                    message: truncate_msg(&txt),
                });
            }
            let page: ODataList<GraphCalendarEvent> = serde_json::from_str(&resp.text().await?)?;
            out.extend(
                page.value
                    .into_iter()
                    .map(|e| e.into_domain_with_calendar(account_id, calendar_id)),
            );
            next = page.next_link;
        }
        Ok(out)
    }

    /// Creates a new calendar event / meeting (`POST /me/events` or `/me/calendars/{id}/events`).
    pub async fn create_calendar_event(
        &self,
        token: &str,
        account_id: &str,
        calendar_id: Option<&str>,
        input: &GraphCalendarEventUpsert,
    ) -> Result<CalendarEvent> {
        let path = match calendar_id.filter(|s| !s.trim().is_empty()) {
            Some(cid) => format!("me/calendars/{}/events", encode_path_segment(cid)),
            None => "me/events".to_string(),
        };
        let url = self.url(&path);
        let payload = build_calendar_event_json(input);
        let resp = self
            .send_with_retry(Method::POST, &url, token, Some(&payload))
            .await?;
        let created: GraphCalendarEvent = serde_json::from_str(&resp.text().await?)?;
        Ok(created.into_domain_with_calendar(account_id, calendar_id))
    }

    /// Updates an existing calendar event / meeting (`PATCH /me/events/{id}`).
    pub async fn update_calendar_event(
        &self,
        token: &str,
        account_id: &str,
        event_id: &str,
        calendar_id: Option<&str>,
        input: &GraphCalendarEventUpsert,
    ) -> Result<CalendarEvent> {
        let eid = encode_path_segment(event_id);
        let url = self.url(&format!("me/events/{eid}"));
        let payload = build_calendar_event_json(input);
        let resp = self
            .send_with_retry(Method::PATCH, &url, token, Some(&payload))
            .await?;
        let updated: GraphCalendarEvent = serde_json::from_str(&resp.text().await?)?;
        Ok(updated.into_domain_with_calendar(account_id, calendar_id))
    }

    /// Deletes a calendar event (`DELETE /me/events/{id}`).
    pub async fn delete_calendar_event(&self, token: &str, event_id: &str) -> Result<()> {
        let eid = encode_path_segment(event_id);
        let url = self.url(&format!("me/events/{eid}"));
        let _ = self.send_with_retry(Method::DELETE, &url, token, None).await?;
        Ok(())
    }

    /// Lists undismissed calendar reminders in `[start_iso, end_iso]` via Graph `reminderView`.
    pub async fn list_reminders(
        &self,
        token: &str,
        account_id: &str,
        account_email: &str,
        start_iso: &str,
        end_iso: &str,
    ) -> Result<Vec<ReminderItem>> {
        let s = start_iso.trim().trim_end_matches('Z');
        let e = end_iso.trim().trim_end_matches('Z');
        let path = format!("me/reminderView(startDateTime='{s}',endDateTime='{e}')");
        let mut out = Vec::new();
        let mut next = Some(path);
        let mut pages = 0usize;
        while let Some(p) = next {
            if pages >= 5 {
                break;
            }
            pages += 1;
            let url = self.url(&p);
            let resp = self
                .http
                .get(&url)
                .header(AUTHORIZATION, format!("Bearer {token}"))
                .header("Prefer", "outlook.timezone=\"UTC\"")
                .send()
                .await?;
            if !resp.status().is_success() {
                let st = resp.status().as_u16();
                let txt = resp.text().await.unwrap_or_default();
                return Err(GraphError::Api {
                    status: st,
                    message: truncate_msg(&txt),
                });
            }
            let page: ODataList<GraphReminder> = serde_json::from_str(&resp.text().await?)?;
            out.extend(
                page.value
                    .into_iter()
                    .filter_map(|r| r.into_domain(account_id, account_email)),
            );
            next = page.next_link;
        }
        out.sort_by_key(|r| r.fire_time_unix);
        Ok(out)
    }

    /// Dismisses a reminder on the server (`POST /me/events/{id}/dismissReminder`).
    pub async fn dismiss_reminder(&self, token: &str, event_id: &str) -> Result<()> {
        let eid = encode_path_segment(event_id);
        let url = self.url(&format!("me/events/{eid}/dismissReminder"));
        let _ = self
            .send_with_retry(Method::POST, &url, token, Some(&json!({})))
            .await?;
        Ok(())
    }

    /// Snoozes a reminder on the server until `until_utc_iso` (`POST /me/events/{id}/snoozeReminder`).
    pub async fn snooze_reminder(
        &self,
        token: &str,
        event_id: &str,
        until_utc_iso: &str,
    ) -> Result<()> {
        let eid = encode_path_segment(event_id);
        let dt = until_utc_iso.trim().trim_end_matches('Z');
        let url = self.url(&format!("me/events/{eid}/snoozeReminder"));
        let payload = json!({
            "newReminderTime": {
                "dateTime": dt,
                "timeZone": "UTC"
            }
        });
        let _ = self
            .send_with_retry(Method::POST, &url, token, Some(&payload))
            .await?;
        Ok(())
    }

    /// Lists contact folders for an account (`GET /me/contactFolders`), prepending default `Contacts`.
    pub async fn list_contact_folders(
        &self,
        token: &str,
        account_id: &str,
    ) -> Result<Vec<ContactFolderSummary>> {
        let mut out = vec![ContactFolderSummary {
            account_id: account_id.to_string(),
            folder_id: "default".to_string(),
            name: "Contacts".to_string(),
            is_default: true,
        }];
        if let Ok(page) = self
            .get_json::<ODataList<GraphContactFolder>>(
                "me/contactFolders?$top=50&$select=id,displayName",
                token,
            )
            .await
        {
            for f in page.value {
                if !f.display_name.trim().is_empty() {
                    out.push(f.into_domain(account_id));
                }
            }
        }
        Ok(out)
    }

    /// Lists contacts (People) for an account (default Contacts folder).
    pub async fn list_contacts(&self, token: &str, account_id: &str) -> Result<Vec<ContactItem>> {
        self.list_contacts_in_folder(token, account_id, None).await
    }

    /// Lists contacts in a specific contact folder (or default `me/contacts` when `None` / `"default"`).
    pub async fn list_contacts_in_folder(
        &self,
        token: &str,
        account_id: &str,
        folder_id: Option<&str>,
    ) -> Result<Vec<ContactItem>> {
        let mut out = Vec::new();
        let base = match folder_id.filter(|s| !s.trim().is_empty() && *s != "default") {
            Some(fid) => format!("me/contactFolders/{}/contacts", encode_path_segment(fid)),
            None => "me/contacts".to_string(),
        };
        let mut next = Some(format!(
            "{base}?$top=100&$select=id,displayName,givenName,surname,emailAddresses,businessPhones,homePhones,mobilePhone,companyName,jobTitle,personalNotes"
        ));
        let mut pages = 0usize;
        while let Some(url) = next {
            if pages >= 10 {
                break;
            }
            pages += 1;
            let page: ODataList<GraphContact> = self.get_json(&url, token).await?;
            out.extend(
                page.value
                    .into_iter()
                    .map(|c| c.into_domain_with_folder(account_id, folder_id)),
            );
            next = page.next_link;
        }
        Ok(out)
    }

    /// Creates a new contact (`POST /me/contacts` or `/me/contactFolders/{fid}/contacts`).
    pub async fn create_contact(
        &self,
        token: &str,
        account_id: &str,
        folder_id: Option<&str>,
        input: &GraphContactUpsert,
    ) -> Result<ContactItem> {
        let path = match folder_id.filter(|s| !s.trim().is_empty() && *s != "default") {
            Some(fid) => format!("me/contactFolders/{}/contacts", encode_path_segment(fid)),
            None => "me/contacts".to_string(),
        };
        let url = self.url(&path);
        let payload = build_contact_json(input);
        let resp = self
            .send_with_retry(Method::POST, &url, token, Some(&payload))
            .await?;
        let created: GraphContact = serde_json::from_str(&resp.text().await?)?;
        Ok(created.into_domain_with_folder(account_id, folder_id))
    }

    /// Updates an existing contact (`PATCH /me/contacts/{id}`).
    pub async fn update_contact(
        &self,
        token: &str,
        account_id: &str,
        contact_id: &str,
        folder_id: Option<&str>,
        input: &GraphContactUpsert,
    ) -> Result<ContactItem> {
        let cid = encode_path_segment(contact_id);
        let url = self.url(&format!("me/contacts/{cid}"));
        let payload = build_contact_json(input);
        let resp = self
            .send_with_retry(Method::PATCH, &url, token, Some(&payload))
            .await?;
        let updated: GraphContact = serde_json::from_str(&resp.text().await?)?;
        Ok(updated.into_domain_with_folder(account_id, folder_id))
    }

    /// Deletes a contact (`DELETE /me/contacts/{id}`).
    pub async fn delete_contact(&self, token: &str, contact_id: &str) -> Result<()> {
        let cid = encode_path_segment(contact_id);
        let url = self.url(&format!("me/contacts/{cid}"));
        let _ = self.send_with_retry(Method::DELETE, &url, token, None).await?;
        Ok(())
    }

    /// Downloads a contact's avatar photo bytes (`GET /me/contacts/{id}/photo/$value`), returning `Ok(None)` if 404.
    pub async fn get_contact_photo(
        &self,
        token: &str,
        contact_id: &str,
    ) -> Result<Option<(String, Vec<u8>)>> {
        let cid = encode_path_segment(contact_id);
        let url = self.url(&format!("me/contacts/{cid}/photo/$value"));
        let resp = self
            .http
            .get(&url)
            .header(AUTHORIZATION, format!("Bearer {token}"))
            .send()
            .await?;
        let status = resp.status();
        if status.as_u16() == 404 {
            return Ok(None);
        }
        if !status.is_success() {
            return Ok(None);
        }
        let mime = resp
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("image/jpeg")
            .split(';')
            .next()
            .unwrap_or("image/jpeg")
            .trim()
            .to_string();
        let bytes = resp.bytes().await?.to_vec();
        if bytes.is_empty() || bytes.len() > 2 * 1024 * 1024 {
            return Ok(None);
        }
        Ok(Some((mime, bytes)))
    }

    /// Uploads/replaces a contact's avatar photo (`PUT /me/contacts/{id}/photo/$value`).
    pub async fn upload_contact_photo(
        &self,
        token: &str,
        contact_id: &str,
        mime_type: &str,
        bytes: &[u8],
    ) -> Result<()> {
        if bytes.is_empty() || bytes.len() > 4 * 1024 * 1024 {
            return Err(GraphError::InvalidArgument(
                "Contact photo must be between 1 byte and 4 MB".into(),
            ));
        }
        let cid = encode_path_segment(contact_id);
        let url = self.url(&format!("me/contacts/{cid}/photo/$value"));
        let resp = self
            .http
            .put(&url)
            .header(AUTHORIZATION, format!("Bearer {token}"))
            .header(CONTENT_TYPE, mime_type)
            .body(bytes.to_vec())
            .send()
            .await?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(GraphError::Api {
                status: status.as_u16(),
                message: body.chars().take(300).collect(),
            });
        }
        Ok(())
    }
}

fn build_calendar_event_json(input: &GraphCalendarEventUpsert) -> Value {
    let attendees: Vec<Value> = input
        .attendees
        .iter()
        .map(|s| s.trim())
        .filter(|s| s.contains('@'))
        .map(|addr| {
            json!({
                "emailAddress": { "address": addr },
                "type": "required"
            })
        })
        .collect();
    let show_as = match input.show_as.to_ascii_lowercase().as_str() {
        "free" => "free",
        "tentative" => "tentative",
        "oof" | "outofoffice" | "out of office" => "oof",
        "workingelsewhere" => "workingElsewhere",
        _ => "busy",
    };
    let start_dt = input.start_iso.trim().trim_end_matches('Z');
    let end_dt = input.end_iso.trim().trim_end_matches('Z');
    json!({
        "subject": if input.subject.trim().is_empty() { "(No title)" } else { input.subject.trim() },
        "body": {
            "contentType": "text",
            "content": input.body_text
        },
        "start": {
            "dateTime": start_dt,
            "timeZone": "UTC"
        },
        "end": {
            "dateTime": end_dt,
            "timeZone": "UTC"
        },
        "isAllDay": input.is_all_day,
        "location": {
            "displayName": input.location.trim()
        },
        "attendees": attendees,
        "showAs": show_as,
        "isReminderOn": input.is_reminder_on,
        "reminderMinutesBeforeStart": input.reminder_minutes_before_start
    })
}

fn build_contact_json(input: &GraphContactUpsert) -> Value {
    let emails: Vec<Value> = input
        .emails
        .iter()
        .map(|e| e.trim())
        .filter(|e| !e.is_empty())
        .map(|addr| json!({ "address": addr, "name": input.display_name.trim() }))
        .collect();
    let bphones: Vec<String> = input
        .business_phones
        .iter()
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .collect();
    let hphones: Vec<String> = input
        .home_phones
        .iter()
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .collect();
    let mut obj = serde_json::Map::new();
    obj.insert("givenName".into(), Value::String(input.given_name.trim().into()));
    obj.insert("surname".into(), Value::String(input.surname.trim().into()));
    if !input.display_name.trim().is_empty() {
        obj.insert("displayName".into(), Value::String(input.display_name.trim().into()));
    }
    obj.insert("companyName".into(), Value::String(input.company_name.trim().into()));
    obj.insert("jobTitle".into(), Value::String(input.job_title.trim().into()));
    obj.insert("emailAddresses".into(), Value::Array(emails));
    obj.insert("mobilePhone".into(), Value::String(input.mobile_phone.trim().into()));
    obj.insert(
        "businessPhones".into(),
        Value::Array(bphones.into_iter().map(Value::String).collect()),
    );
    obj.insert(
        "homePhones".into(),
        Value::Array(hphones.into_iter().map(Value::String).collect()),
    );
    obj.insert("personalNotes".into(), Value::String(input.personal_notes.clone()));
    Value::Object(obj)
}

fn build_batch_item_for_op(
    op: &PendingOp,
    allow_permanent_delete: PermanentDeleteGuard,
) -> std::result::Result<Option<GraphBatchRequestItem>, String> {
    let mut json_headers = serde_json::Map::new();
    json_headers.insert("Content-Type".into(), Value::String("application/json".into()));

    match &op.payload {
        PendingOpPayload::SetState { read, flag } => {
            let Some(ref msg_id) = op.message_remote_id else {
                return Err("missing message_remote_id".into());
            };
            let mut obj = serde_json::Map::new();
            if let Some(is_read) = read {
                obj.insert("isRead".into(), Value::Bool(*is_read));
            }
            if let Some(f) = flag {
                let s = match f {
                    FlagStatus::None => "notFlagged",
                    FlagStatus::Complete => "complete",
                    FlagStatus::Flagged => "flagged",
                };
                obj.insert("flag".into(), json!({ "flagStatus": s }));
            }
            if obj.is_empty() {
                return Ok(None);
            }
            Ok(Some(GraphBatchRequestItem {
                id: op.id.to_string(),
                method: "PATCH".into(),
                url: format!("/me/messages/{msg_id}"),
                headers: Some(json_headers),
                body: Some(Value::Object(obj)),
            }))
        }
        PendingOpPayload::MoveMessage {
            dest_folder_remote_id,
        } => {
            let Some(ref msg_id) = op.message_remote_id else {
                return Err("missing message_remote_id".into());
            };
            Ok(Some(GraphBatchRequestItem {
                id: op.id.to_string(),
                method: "POST".into(),
                url: format!("/me/messages/{msg_id}/move"),
                headers: Some(json_headers),
                body: Some(json!({ "destinationId": dest_folder_remote_id })),
            }))
        }
        PendingOpPayload::DeleteMessage { permanent } => {
            let Some(ref msg_id) = op.message_remote_id else {
                return Err("missing message_remote_id".into());
            };
            if *permanent {
                if allow_permanent_delete != PermanentDeleteGuard::Confirmed {
                    return Err("permanent delete refused without confirmation".into());
                }
                Ok(Some(GraphBatchRequestItem {
                    id: op.id.to_string(),
                    method: "DELETE".into(),
                    url: format!("/me/messages/{msg_id}"),
                    headers: None,
                    body: None,
                }))
            } else {
                Ok(Some(GraphBatchRequestItem {
                    id: op.id.to_string(),
                    method: "POST".into(),
                    url: format!("/me/messages/{msg_id}/move"),
                    headers: Some(json_headers),
                    body: Some(json!({ "destinationId": "deleteditems" })),
                }))
            }
        }
        PendingOpPayload::CreateFolder {
            parent_remote_id,
            display_name,
        } => {
            let url = match parent_remote_id {
                Some(p) => format!("/me/mailFolders/{p}/childFolders"),
                None => "/me/mailFolders".into(),
            };
            Ok(Some(GraphBatchRequestItem {
                id: op.id.to_string(),
                method: "POST".into(),
                url,
                headers: Some(json_headers),
                body: Some(json!({ "displayName": display_name })),
            }))
        }
        PendingOpPayload::RenameFolder {
            folder_remote_id,
            new_name,
        } => Ok(Some(GraphBatchRequestItem {
            id: op.id.to_string(),
            method: "PATCH".into(),
            url: format!("/me/mailFolders/{folder_remote_id}"),
            headers: Some(json_headers),
            body: Some(json!({ "displayName": new_name })),
        })),
        PendingOpPayload::DeleteFolder { folder_remote_id } => Ok(Some(GraphBatchRequestItem {
            id: op.id.to_string(),
            method: "DELETE".into(),
            url: format!("/me/mailFolders/{folder_remote_id}"),
            headers: None,
            body: None,
        })),
    }
}

fn build_simple_file_attachment_json(a: &GraphOutgoingAttachment) -> Value {
    let is_inline = a
        .content_id
        .as_deref()
        .is_some_and(|c| !c.trim().is_empty());
    let mut obj = serde_json::Map::new();
    obj.insert(
        "@odata.type".into(),
        Value::String("#microsoft.graph.fileAttachment".into()),
    );
    obj.insert("name".into(), Value::String(a.filename.clone()));
    obj.insert("contentType".into(), Value::String(a.mime_type.clone()));
    obj.insert("isInline".into(), Value::Bool(is_inline));
    if let Some(ref cid) = a.content_id {
        if !cid.trim().is_empty() {
            obj.insert("contentId".into(), Value::String(cid.trim().to_string()));
        }
    }
    obj.insert(
        "contentBytes".into(),
        Value::String(base64::engine::general_purpose::STANDARD.encode(&a.data)),
    );
    Value::Object(obj)
}

fn build_graph_message_body(mail: &GraphOutgoingMail, include_attachments: bool) -> Value {
    let to_recips: Vec<Value> = mail
        .to
        .iter()
        .map(|addr| json!({ "emailAddress": { "address": addr.trim() } }))
        .collect();
    let cc_recips: Vec<Value> = mail
        .cc
        .iter()
        .map(|addr| json!({ "emailAddress": { "address": addr.trim() } }))
        .collect();
    let bcc_recips: Vec<Value> = mail
        .bcc
        .iter()
        .map(|addr| json!({ "emailAddress": { "address": addr.trim() } }))
        .collect();
    let content_type = if mail.body_content_type.eq_ignore_ascii_case("text") {
        "Text"
    } else {
        "HTML"
    };
    let importance = match mail.importance.to_ascii_lowercase().as_str() {
        "low" => "low",
        "high" => "high",
        _ => "normal",
    };

    let mut message_obj = json!({
        "subject": mail.subject,
        "importance": importance,
        "body": {
            "contentType": content_type,
            "content": mail.body_html
        },
        "toRecipients": to_recips,
        "ccRecipients": cc_recips,
        "bccRecipients": bcc_recips
    });
    if include_attachments && !mail.attachments.is_empty() {
        let atts: Vec<Value> = mail
            .attachments
            .iter()
            .map(build_simple_file_attachment_json)
            .collect();
        message_obj["attachments"] = Value::Array(atts);
    }
    message_obj
}

fn parse_retry_after(resp: &reqwest::Response) -> Option<Duration> {
    let hdr = resp.headers().get(RETRY_AFTER)?.to_str().ok()?.trim();
    let secs: u64 = hdr.parse().ok()?;
    Some(Duration::from_secs(secs.min(MAX_RETRY_AFTER_SECS)))
}

fn encode_path_segment(seg: &str) -> String {
    url::form_urlencoded::byte_serialize(seg.as_bytes()).collect()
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
