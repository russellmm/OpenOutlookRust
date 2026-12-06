#![allow(non_camel_case_types, non_snake_case, dead_code)]

use std::ffi::{c_char, c_int, c_uint, c_void};

// The C engine calls op_rs_fold_cp / op_rs_htmlent from this crate; referencing it makes sure it is linked.
use openpst_text as _;

pub const OPST_VERSION_MAJOR: c_int = 0;
pub const OPST_VERSION_MINOR: c_int = 3;
pub const OPST_VERSION_PATCH: c_int = 0;

// Error codes
pub const OPST_OK: c_int = 0;
pub const OPST_E_IO: c_int = -1;
pub const OPST_E_FORMAT: c_int = -2;
pub const OPST_E_UNSUPPORTED: c_int = -3;
pub const OPST_E_NOTFOUND: c_int = -4;
pub const OPST_E_NOMEM: c_int = -5;
pub const OPST_E_ARG: c_int = -6;
pub const OPST_E_STATE: c_int = -7;
pub const OPST_E_REFUSED: c_int = -8;

// Open flags
pub const OPST_OPEN_READONLY: c_uint = 0;
pub const OPST_OPEN_WRITE: c_uint = 1;

// Message flags
pub const OPST_MSGFLAG_READ: u32 = 0x0001;
pub const OPST_MSGFLAG_UNSENT: u32 = 0x0008;
pub const OPST_MSGFLAG_HASATTACH: u32 = 0x0010;

// Well-known property IDs
pub const OPST_PID_SUBJECT: u16 = 0x0037;
pub const OPST_PID_SENT_NAME: u16 = 0x0042;
pub const OPST_PID_TRANSPORT_HDRS: u16 = 0x007D;
pub const OPST_PID_SENDER_NAME: u16 = 0x0C1A;
pub const OPST_PID_SENDER_EMAIL: u16 = 0x0C1F;
pub const OPST_PID_SENDER_SMTP: u16 = 0x5D01;
pub const OPST_PID_BCC: u16 = 0x0E02;
pub const OPST_PID_CC: u16 = 0x0E03;
pub const OPST_PID_TO: u16 = 0x0E04;
pub const OPST_PID_RECEIVED: u16 = 0x0E06;
pub const OPST_PID_FLAGS: u16 = 0x0E07;
pub const OPST_PID_SIZE: u16 = 0x0E08;
pub const OPST_PID_SENT: u16 = 0x0039;
pub const OPST_PID_BODY_TEXT: u16 = 0x1000;
pub const OPST_PID_BODY_RTF: u16 = 0x1009;
pub const OPST_PID_BODY_HTML: u16 = 0x1013;
pub const OPST_PID_CLASS: u16 = 0x001A;
pub const OPST_PID_TOPIC: u16 = 0x0070;

// Body kinds
pub type opst_body_kind = c_int;
pub const OPST_BODY_TEXT: opst_body_kind = 0;
pub const OPST_BODY_HTML: opst_body_kind = 1;
pub const OPST_BODY_RTF: opst_body_kind = 2;

// Search flags
pub const OPST_SEARCH_BODY: u32 = 0x1;
pub const OPST_SEARCH_SKIP_DELETED: u32 = 0x2;

#[repr(C)]
pub struct opst {
    _private: [u8; 0],
}

#[repr(C)]
pub struct opst_msg {
    _private: [u8; 0],
}

#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct opst_folder_info {
    pub nid: u32,
    pub parent: u32,
    pub name: *const c_char,
    pub content_count: i32,
    pub unread_count: i32,
    pub has_subfolders: i32,
}

#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct opst_msg_row {
    pub nid: u32,
    pub flags: u32,
    pub sent: i64,
    pub received: i64,
    pub size: i64,
    pub importance: i32,
    pub has_attachments: i32,
    pub subject: *const c_char,
    pub sender: *const c_char,
    pub to: *const c_char,
    pub cc: *const c_char,
    pub topic: *const c_char,
    pub message_class: *const c_char,
    pub flag_status: i32,
}

#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct opst_recipient {
    pub name: *const c_char,
    pub email: *const c_char,
    pub r#type: i32,
}

#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct opst_attachment {
    pub index: u32,
    pub nid: u32,
    pub filename: *const c_char,
    pub mime: *const c_char,
    pub cid: *const c_char,
    pub size: i64,
    pub method: i32,
    pub hidden: i32,
}

pub type opst_search_progress = Option<
    unsafe extern "C" fn(
        user: *mut c_void,
        folder_index: usize,
        folder_count: usize,
        folder_path: *const c_char,
    ),
>;

#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct opst_search_opts {
    pub size: u32,
    pub flags: u32,
    pub limit: u32,
    pub reserved: u32,
    pub folders: *const u32,
    pub nfolders: usize,
    pub cancel: *mut i32,
    pub progress: opst_search_progress,
    pub user: *mut c_void,
}

#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct opst_hit {
    pub nid: u32,
    pub folder: u32,
    pub flags: u32,
    pub has_attachments: i32,
    pub sent: i64,
    pub received: i64,
    pub size: i64,
    pub folder_path: *const c_char,
    pub subject: *const c_char,
    pub sender: *const c_char,
    pub to: *const c_char,
}

#[repr(C)]
#[derive(Debug, Copy, Clone, Default)]
pub struct opst_purge_stats {
    pub folders: i32,
    pub messages: i32,
}

#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct opst_import_recipient {
    pub name: *const c_char,
    pub email: *const c_char,
    pub r#type: i32,
}

#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct opst_import_attachment {
    pub filename: *const c_char,
    pub mime: *const c_char,
    pub content_id: *const c_char,
    pub data: *const u8,
    pub len: usize,
    pub hidden: i32,
    pub modified: i64,
}

#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct opst_import_msg {
    pub message_class: *const c_char,
    pub subject: *const c_char,
    pub sender_name: *const c_char,
    pub sender_email: *const c_char,
    pub body_text: *const c_char,
    pub body_html: *const c_char,
    pub transport_headers: *const c_char,
    pub message_id: *const c_char,
    pub sent: i64,
    pub received: i64,
    pub importance: i32,
    pub read: i32,
    pub recipients: *const opst_import_recipient,
    pub nrecipients: usize,
    pub attachments: *const opst_import_attachment,
    pub nattachments: usize,
}

#[repr(C)]
#[derive(Debug, Copy, Clone, Default)]
pub struct opst_fix_report {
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
    pub id_conflicts: i32,
}

#[repr(C)]
#[derive(Debug, Copy, Clone, Default)]
pub struct opst_check_report {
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

#[repr(C)]
#[derive(Debug, Copy, Clone, Default)]
pub struct opst_verify_report {
    pub blocks: u64,
    pub crc_errors: u64,
    pub problems: u64,
}

extern "C" {
    pub fn opst_version() -> *const c_char;
    pub fn opst_last_error() -> *const c_char;

    // Opening / creating
    pub fn opst_open(path_utf8: *const c_char, flags: c_uint, out: *mut *mut opst) -> c_int;
    pub fn opst_close(p: *mut opst);
    pub fn opst_create(
        path_utf8: *const c_char,
        display_name: *const c_char,
        out: *mut *mut opst,
    ) -> c_int;
    pub fn opst_create_ex(
        path_utf8: *const c_char,
        display_name: *const c_char,
        top_folder_name: *const c_char,
        out: *mut *mut opst,
    ) -> c_int;

    pub fn opst_display_name(p: *mut opst) -> *const c_char;
    pub fn opst_root_folder(p: *mut opst) -> u32;
    pub fn opst_ipm_root(p: *mut opst) -> u32;
    pub fn opst_deleted_items(p: *mut opst) -> u32;

    // Folders
    pub fn opst_folder_children(
        p: *mut opst,
        parent: u32,
        out: *mut *mut opst_folder_info,
        count: *mut usize,
    ) -> c_int;
    pub fn opst_free_folders(arr: *mut opst_folder_info);
    pub fn opst_folder_info_get(
        p: *mut opst,
        nid: u32,
        out_struct: *mut opst_folder_info,
        name_buf: *mut c_char,
        name_cap: usize,
    ) -> c_int;
    pub fn opst_folder_find(
        p: *mut opst,
        start: u32,
        path_utf8: *const c_char,
        nid_out: *mut u32,
    ) -> c_int;

    // Message lists
    pub fn opst_messages(
        p: *mut opst,
        folder: u32,
        out: *mut *mut opst_msg_row,
        count: *mut usize,
    ) -> c_int;
    pub fn opst_free_messages(arr: *mut opst_msg_row);
    pub fn opst_folder_assoc_messages(
        p: *mut opst,
        folder: u32,
        out: *mut *mut opst_msg_row,
        count: *mut usize,
    ) -> c_int;

    // Single message
    pub fn opst_msg_open(p: *mut opst, nid: u32, out: *mut *mut opst_msg) -> c_int;
    pub fn opst_msg_close(m: *mut opst_msg);
    pub fn opst_msg_str(m: *mut opst_msg, pid: u16) -> *const c_char;
    pub fn opst_msg_prop(
        m: *mut opst_msg,
        pid: u16,
        ptype: *mut u16,
        data: *mut *const u8,
        len: *mut usize,
    ) -> c_int;
    pub fn opst_msg_i64(m: *mut opst_msg, pid: u16, dflt: i64) -> i64;
    pub fn opst_msg_body(
        m: *mut opst_msg,
        kind: opst_body_kind,
        len: *mut usize,
    ) -> *const c_char;
    pub fn opst_msg_bodies(m: *mut opst_msg) -> c_uint;
    pub fn opst_msg_text(m: *mut opst_msg, len: *mut usize) -> *const c_char;
    pub fn opst_msg_html(m: *mut opst_msg, len: *mut usize) -> *const c_char;

    pub fn opst_msg_recipients(
        m: *mut opst_msg,
        out: *mut *mut opst_recipient,
        count: *mut usize,
    ) -> c_int;
    pub fn opst_free_recipients(arr: *mut opst_recipient);

    pub fn opst_msg_attachments(
        m: *mut opst_msg,
        out: *mut *mut opst_attachment,
        count: *mut usize,
    ) -> c_int;
    pub fn opst_free_attachments(arr: *mut opst_attachment);
    pub fn opst_attachment_data(
        m: *mut opst_msg,
        index: u32,
        data: *mut *const u8,
        len: *mut usize,
    ) -> c_int;

    // Text conversion
    pub fn opst_rtf_to_html(
        rtf: *const c_char,
        len: usize,
        out: *mut *mut c_char,
        out_len: *mut usize,
    ) -> c_int;
    pub fn opst_rtf_to_text(
        rtf: *const c_char,
        len: usize,
        out: *mut *mut c_char,
        out_len: *mut usize,
    ) -> c_int;
    pub fn opst_html_to_text(
        html: *const c_char,
        len: usize,
        out: *mut *mut c_char,
        out_len: *mut usize,
    ) -> c_int;

    // Search
    pub fn opst_search(
        p: *mut opst,
        query_utf8: *const c_char,
        opts: *const opst_search_opts,
        out: *mut *mut opst_hit,
        count: *mut usize,
    ) -> c_int;
    pub fn opst_free_hits(arr: *mut opst_hit);

    // Writing
    pub fn opst_recovered(p: *mut opst) -> c_int;
    pub fn opst_journal_pending(p: *mut opst) -> c_int;

    pub fn opst_folder_is_protected(p: *mut opst, nid: u32) -> c_int;
    pub fn opst_folder_create(
        p: *mut opst,
        parent: u32,
        name: *const c_char,
        container_class: *const c_char,
        nid_out: *mut u32,
    ) -> c_int;
    pub fn opst_folder_rename(p: *mut opst, nid: u32, name: *const c_char) -> c_int;
    pub fn opst_folder_move(p: *mut opst, nid: u32, dest_parent: u32) -> c_int;
    pub fn opst_folder_delete(
        p: *mut opst,
        nid: u32,
        permanent: *mut c_int,
        stats: *mut opst_purge_stats,
    ) -> c_int;
    pub fn opst_folder_purge(
        p: *mut opst,
        nid: u32,
        stats: *mut opst_purge_stats,
    ) -> c_int;

    pub fn opst_msgs_move(
        p: *mut opst,
        nids: *const u32,
        n: usize,
        dest_folder: u32,
    ) -> c_int;
    pub fn opst_msgs_copy(
        p: *mut opst,
        nids: *const u32,
        n: usize,
        dest_folder: u32,
        new_nids: *mut u32,
    ) -> c_int;
    pub fn opst_msgs_delete(
        p: *mut opst,
        nids: *const u32,
        n: usize,
        moved: *mut usize,
        purged: *mut usize,
    ) -> c_int;
    pub fn opst_msgs_set_state(
        p: *mut opst,
        nids: *const u32,
        n: usize,
        read: c_int,
        flag: c_int,
    ) -> c_int;

    pub fn opst_msg_import(
        p: *mut opst,
        folder: u32,
        msg: *const opst_import_msg,
        nid_out: *mut u32,
    ) -> c_int;
    pub fn opst_msgs_import(
        p: *mut opst,
        folder: u32,
        msgs: *const opst_import_msg,
        n: usize,
        nids: *mut u32,
    ) -> c_int;
    pub fn opst_msgs_purge(p: *mut opst, nids: *const u32, n: usize) -> c_int;
    pub fn opst_msgs_copy_to(
        src: *mut opst,
        nids: *const u32,
        n: usize,
        dst: *mut opst,
        dest_folder: u32,
        new_nids: *mut u32,
    ) -> c_int;

    pub fn opst_fix(p: *mut opst, apply: c_int, report: *mut opst_fix_report) -> c_int;
    pub fn opst_check(
        p: *mut opst,
        report: *mut opst_check_report,
        text: *mut c_char,
        text_cap: usize,
    ) -> c_int;

    // Utilities
    pub fn opst_filetime_to_unix(filetime: i64) -> i64;
    pub fn opst_filetime_to_iso(filetime: i64, buf: *mut c_char, cap: usize) -> c_int;
    pub fn opst_free(p: *mut c_void);

    pub fn opst_verify(
        p: *mut opst,
        rep: *mut opst_verify_report,
        text: *mut c_char,
        text_cap: usize,
    ) -> c_int;
}

#[cfg(test)]
mod abi_tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn abi_struct_layouts_64bit() {
        assert_eq!(size_of::<opst_folder_info>(), 32);
        assert_eq!(offset_of!(opst_folder_info, name), 8);
        assert_eq!(offset_of!(opst_folder_info, content_count), 16);

        assert_eq!(size_of::<opst_msg_row>(), 96);
        assert_eq!(offset_of!(opst_msg_row, sent), 8);
        assert_eq!(offset_of!(opst_msg_row, subject), 40);
        assert_eq!(offset_of!(opst_msg_row, flag_status), 88);

        assert_eq!(size_of::<opst_search_opts>(), 56);
        assert_eq!(offset_of!(opst_search_opts, folders), 16);
        assert_eq!(offset_of!(opst_search_opts, cancel), 32);
        assert_eq!(offset_of!(opst_search_opts, progress), 40);

        assert_eq!(size_of::<opst_import_msg>(), 120);
        assert_eq!(offset_of!(opst_import_msg, sent), 64);
        assert_eq!(offset_of!(opst_import_msg, recipients), 88);
        assert_eq!(offset_of!(opst_import_msg, attachments), 104);

        assert_eq!(size_of::<opst_fix_report>(), 48); // 12 x int32 (R14 added id_conflicts)
        assert_eq!(size_of::<opst_check_report>(), 44);
        assert_eq!(size_of::<opst_verify_report>(), 24);
    }
}
