//! Public result types. They have the same names and fields as the C-backed `openpst` crate so that crate can switch engines.

use serde::Serialize;

pub const MSGFLAG_READ: u32 = 0x0001;
pub const MSGFLAG_UNSENT: u32 = 0x0008;
pub const MSGFLAG_HASATTACH: u32 = 0x0010;

pub const PID_SUBJECT: u16 = 0x0037;
pub const PID_SENT_NAME: u16 = 0x0042;
pub const PID_TRANSPORT_HDRS: u16 = 0x007D;
pub const PID_SENDER_NAME: u16 = 0x0C1A;
pub const PID_SENDER_EMAIL: u16 = 0x0C1F;
pub const PID_SENDER_SMTP: u16 = 0x5D01;
pub const PID_BCC: u16 = 0x0E02;
pub const PID_CC: u16 = 0x0E03;
pub const PID_TO: u16 = 0x0E04;
pub const PID_RECEIVED: u16 = 0x0E06;
pub const PID_FLAGS: u16 = 0x0E07;
pub const PID_SIZE: u16 = 0x0E08;
pub const PID_SENT: u16 = 0x0039;
pub const PID_BODY_TEXT: u16 = 0x1000;
pub const PID_BODY_RTF: u16 = 0x1009;
pub const PID_BODY_HTML: u16 = 0x1013;
pub const PID_CLASS: u16 = 0x001A;
pub const PID_TOPIC: u16 = 0x0070;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FolderInfo {
    pub nid: u32,
    pub parent: u32,
    pub name: String,
    pub content_count: i32,
    pub unread_count: i32,
    pub has_subfolders: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MsgRow {
    pub nid: u32,
    pub flags: u32,
    pub is_read: bool,
    pub is_unsent: bool,
    pub sent: i64,
    pub sent_iso: Option<String>,
    pub received: i64,
    pub received_iso: Option<String>,
    pub size: i64,
    pub importance: i32,
    pub has_attachments: bool,
    pub subject: String,
    pub sender: String,
    pub to: String,
    pub cc: String,
    pub topic: String,
    pub message_class: String,
    pub flag_status: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Recipient {
    pub name: String,
    pub email: String,
    /// 1 To, 2 Cc, 3 Bcc
    pub kind: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AttachmentInfo {
    pub index: u32,
    pub nid: u32,
    pub filename: String,
    pub mime: String,
    pub cid: String,
    pub size: i64,
    pub method: i32,
    pub hidden: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawProperty {
    pub ptype: u16,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyKind {
    Text,
    Html,
    Rtf,
}

#[derive(Debug, Clone, Default)]
pub struct SearchOptions<'a> {
    pub search_body: bool,
    pub skip_deleted: bool,
    pub limit: u32,
    pub folders: Option<&'a [u32]>,
    pub cancel: Option<&'a std::sync::atomic::AtomicI32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SearchHit {
    pub nid: u32,
    pub folder: u32,
    pub flags: u32,
    pub is_read: bool,
    pub has_attachments: bool,
    pub sent: i64,
    pub sent_iso: Option<String>,
    pub received: i64,
    pub received_iso: Option<String>,
    pub size: i64,
    pub folder_path: String,
    pub subject: String,
    pub sender: String,
    pub to: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct PurgeStats {
    pub folders: i32,
    pub messages: i32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct FolderDeleteResult {
    pub permanent: bool,
    pub stats: PurgeStats,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct DeleteResult {
    pub moved: usize,
    pub purged: usize,
}

#[derive(Debug, Clone)]
pub struct ImportRecipient<'a> {
    pub name: &'a str,
    pub email: &'a str,
    pub kind: i32,
}

#[derive(Debug, Clone)]
pub struct ImportAttachment<'a> {
    pub filename: &'a str,
    pub mime: Option<&'a str>,
    pub content_id: Option<&'a str>,
    pub data: &'a [u8],
    pub hidden: bool,
    pub modified: i64,
}

#[derive(Debug, Clone, Default)]
pub struct ImportMessage<'a> {
    pub message_class: Option<&'a str>,
    pub subject: &'a str,
    pub sender_name: &'a str,
    pub sender_email: &'a str,
    pub body_text: Option<&'a str>,
    pub body_html: Option<&'a str>,
    pub transport_headers: Option<&'a str>,
    pub message_id: Option<&'a str>,
    pub sent: i64,
    pub received: i64,
    pub importance: i32,
    pub read: bool,
    pub recipients: Vec<ImportRecipient<'a>>,
    pub attachments: Vec<ImportAttachment<'a>>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct FixReport {
    pub rows_without_ids: i32,
    pub dangling_idmap: i32,
    pub messages_not_indexed: i32,
    pub row_version_issues: i32,
    pub nid_mark_issues: i32,
    pub rowcell_issues: i32,
    pub amap_issues: i32,
    pub folder_issues: i32,
    pub refs_issues: i32,
    pub rowsync_issues: i32,
    pub table_issues: i32,
    /// R14: table rows whose ID does not map back to them (duplicate IDs get a new ID; a missing record is added).
    pub id_conflicts: i32,
}

impl FixReport {
    pub fn total_issues(&self) -> i32 {
        self.rows_without_ids
            + self.dangling_idmap
            + self.messages_not_indexed
            + self.row_version_issues
            + self.nid_mark_issues
            + self.rowcell_issues
            + self.amap_issues
            + self.folder_issues
            + self.refs_issues
            + self.rowsync_issues
            + self.table_issues
            + self.id_conflicts
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct CheckReport {
    pub problems: i32,
    pub refs_problems: i32,
    pub nids_problems: i32,
    pub tables_problems: i32,
    pub idmap_problems: i32,
    pub xblocks_problems: i32,
    pub rowver_problems: i32,
    pub subnode_problems: i32,
    pub rowcell_problems: i32,
    pub amap_problems: i32,
    pub folder_problems: i32,
}
