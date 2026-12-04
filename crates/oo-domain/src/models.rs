use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Supported account / store backing providers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountProvider {
    Microsoft,
    Google,
    LocalPst,
}

/// Canonical email address pair.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct EmailAddress {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub address: String,
}

impl EmailAddress {
    pub fn new(name: impl Into<String>, address: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            address: address.into(),
        }
    }

    pub fn normalized_address(&self) -> String {
        self.address.trim().to_ascii_lowercase()
    }

    pub fn domain(&self) -> Option<String> {
        let norm = self.normalized_address();
        let (_, dom) = norm.split_once('@')?;
        let dom = dom.trim();
        if dom.is_empty() {
            None
        } else {
            Some(dom.to_string())
        }
    }

    pub fn display(&self) -> String {
        let name = self.name.trim();
        let addr = self.address.trim();
        match (name.is_empty(), addr.is_empty()) {
            (false, false) => format!("{name} <{addr}>"),
            (false, true) => name.to_string(),
            (true, false) => addr.to_string(),
            (true, true) => "(unknown)".to_string(),
        }
    }
}

/// Non-secret account configuration persisted in `settings.json`.
///
/// SECURITY INVARIANT: OAuth refresh/access tokens and credentials MUST NEVER be stored
/// in this struct or any JSON config file — they live exclusively in the OS credential store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountConfig {
    pub id: String,
    pub display_name: String,
    pub email: String,
    pub provider: AccountProvider,
    #[serde(default)]
    pub pst_path: Option<PathBuf>,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Local mirror rolling window in months (default: 12).
    #[serde(default = "default_sync_months")]
    pub sync_months: u16,
    /// Periodic background sync interval in minutes (default: 5).
    #[serde(default = "default_check_minutes")]
    pub auto_check_minutes: u16,
}

fn default_true() -> bool {
    true
}

fn default_sync_months() -> u16 {
    12
}

fn default_check_minutes() -> u16 {
    5
}

/// Well-known folder semantic roles across PST, Microsoft Graph, and Gmail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FolderRole {
    Inbox,
    Drafts,
    SentItems,
    DeletedItems,
    JunkEmail,
    Archive,
    Outbox,
    Calendar,
    Contacts,
    Custom,
}

impl FolderRole {
    /// Infers a canonical role from a folder display name (case-insensitive).
    pub fn infer_from_name(name: &str) -> Self {
        match name.trim().to_ascii_lowercase().as_str() {
            "inbox" => Self::Inbox,
            "drafts" | "draft" => Self::Drafts,
            "sent" | "sent items" | "sent mail" => Self::SentItems,
            "deleted items" | "trash" | "bin" => Self::DeletedItems,
            "junk" | "junk email" | "junk e-mail" | "spam" => Self::JunkEmail,
            "archive" | "all mail" => Self::Archive,
            "outbox" => Self::Outbox,
            "calendar" => Self::Calendar,
            "contacts" | "people" => Self::Contacts,
            _ => Self::Custom,
        }
    }

    pub fn is_protected(self) -> bool {
        !matches!(self, Self::Custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderSummary {
    pub store_id: String,
    pub folder_id: String,
    pub parent_id: Option<String>,
    pub name: String,
    pub role: FolderRole,
    pub total_count: u32,
    pub unread_count: u32,
    pub has_subfolders: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageImportance {
    Low,
    #[default]
    Normal,
    High,
}

impl MessageImportance {
    pub fn from_mapi(val: i32) -> Self {
        match val {
            0 => Self::Low,
            2 => Self::High,
            _ => Self::Normal,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlagStatus {
    #[default]
    None,
    Complete,
    Flagged,
}

impl FlagStatus {
    pub fn from_mapi(val: i32) -> Self {
        match val {
            1 => Self::Complete,
            2 => Self::Flagged,
            _ => Self::None,
        }
    }

    pub fn to_mapi(self) -> i32 {
        match self {
            Self::None => 0,
            Self::Complete => 1,
            Self::Flagged => 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageSummary {
    pub store_id: String,
    pub folder_id: String,
    pub message_id: String,
    pub subject: String,
    pub sender: EmailAddress,
    pub to: String,
    pub cc: String,
    pub sent_iso: Option<String>,
    pub received_iso: Option<String>,
    pub size_bytes: u64,
    pub is_read: bool,
    pub is_draft: bool,
    pub has_attachments: bool,
    pub importance: MessageImportance,
    pub flag: FlagStatus,
    pub conversation_topic: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentMeta {
    pub id: String,
    pub filename: String,
    pub mime_type: String,
    pub content_id: Option<String>,
    pub size_bytes: u64,
    pub is_inline: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageDetail {
    pub summary: MessageSummary,
    pub internet_message_id: Option<String>,
    pub recipients_to: Vec<EmailAddress>,
    pub recipients_cc: Vec<EmailAddress>,
    pub recipients_bcc: Vec<EmailAddress>,
    pub body_html: Option<String>,
    pub body_text: Option<String>,
    pub transport_headers: Option<String>,
    pub attachments: Vec<AttachmentMeta>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalendarSummary {
    pub account_id: String,
    pub calendar_id: String,
    pub name: String,
    #[serde(default)]
    pub color: String,
    #[serde(default = "default_true")]
    pub can_edit: bool,
    #[serde(default)]
    pub is_default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalendarEvent {
    pub account_id: String,
    pub event_id: String,
    #[serde(default)]
    pub calendar_id: Option<String>,
    pub subject: String,
    pub start_iso: String,
    pub end_iso: String,
    pub is_all_day: bool,
    pub location: Option<String>,
    pub organizer: Option<EmailAddress>,
    pub attendees: Vec<EmailAddress>,
    pub body_preview: Option<String>,
    #[serde(default)]
    pub body_text: Option<String>,
    #[serde(default)]
    pub show_as: Option<String>,
    #[serde(default)]
    pub is_reminder_on: Option<bool>,
    #[serde(default)]
    pub reminder_minutes_before_start: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReminderItem {
    pub account_id: String,
    pub account_email: String,
    pub event_id: String,
    #[serde(default)]
    pub change_key: String,
    pub subject: String,
    #[serde(default)]
    pub location: String,
    pub event_start_iso: String,
    pub event_end_iso: String,
    pub fire_time_iso: String,
    pub event_start_unix: i64,
    pub fire_time_unix: i64,
}

impl ReminderItem {
    pub fn key(&self) -> String {
        format!("{}|{}|{}", self.account_id, self.event_id, self.event_start_unix)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactFolderSummary {
    pub account_id: String,
    pub folder_id: String,
    pub name: String,
    #[serde(default)]
    pub is_default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactItem {
    pub account_id: String,
    pub contact_id: String,
    pub display_name: String,
    #[serde(default)]
    pub given_name: Option<String>,
    #[serde(default)]
    pub surname: Option<String>,
    pub emails: Vec<String>,
    pub phones: Vec<String>,
    #[serde(default)]
    pub mobile_phone: Option<String>,
    #[serde(default)]
    pub business_phones: Vec<String>,
    #[serde(default)]
    pub home_phones: Vec<String>,
    pub company: Option<String>,
    pub job_title: Option<String>,
    pub notes: Option<String>,
    #[serde(default)]
    pub folder_id: Option<String>,
}
