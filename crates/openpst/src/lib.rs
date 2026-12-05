#![deny(unsafe_op_in_unsafe_fn)]

pub mod lock;

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::marker::PhantomData;
use std::path::Path;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicI32, Ordering};

pub use lock::PstLock;
use openpst_sys as sys;
use serde::Serialize;

/// Defensive upper bound on C-returned array lengths so corrupted PST files
/// cannot trigger an aborting `Vec::with_capacity` allocation.
const MAX_C_ARRAY_LEN: usize = 1_000_000;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("openpst I/O error ({code}): {message}")]
    Io { code: i32, message: String },
    #[error("openpst format error ({code}): {message}")]
    Format { code: i32, message: String },
    #[error("openpst unsupported ({code}): {message}")]
    Unsupported { code: i32, message: String },
    #[error("openpst not found ({code}): {message}")]
    NotFound { code: i32, message: String },
    #[error("openpst out of memory ({code}): {message}")]
    NoMem { code: i32, message: String },
    #[error("openpst invalid argument ({code}): {message}")]
    Arg { code: i32, message: String },
    #[error("openpst invalid state ({code}): {message}")]
    State { code: i32, message: String },
    #[error("openpst refused ({code}): {message}")]
    Refused { code: i32, message: String },
    #[error("openpst error ({code}): {message}")]
    Other { code: i32, message: String },
    #[error("PST lock file '{path}' is held ({detail})")]
    Locked { path: String, detail: String },
    #[error("string contains interior NUL byte")]
    InteriorNul,
    #[error("path is not valid UTF-8")]
    InvalidPath,
}

pub type Result<T> = std::result::Result<T, Error>;

fn last_error_string() -> String {
    // SAFETY: opst_last_error returns a thread-local NUL-terminated static/buffer string or null.
    unsafe {
        let ptr = sys::opst_last_error();
        if ptr.is_null() {
            String::new()
        } else {
            CStr::from_ptr(ptr).to_string_lossy().into_owned()
        }
    }
}

fn check_rc(rc: c_int) -> Result<()> {
    if rc == sys::OPST_OK {
        return Ok(());
    }
    let message = last_error_string();
    Err(match rc {
        sys::OPST_E_IO => Error::Io { code: rc, message },
        sys::OPST_E_FORMAT => Error::Format { code: rc, message },
        sys::OPST_E_UNSUPPORTED => Error::Unsupported { code: rc, message },
        sys::OPST_E_NOTFOUND => Error::NotFound { code: rc, message },
        sys::OPST_E_NOMEM => Error::NoMem { code: rc, message },
        sys::OPST_E_ARG => Error::Arg { code: rc, message },
        sys::OPST_E_STATE => Error::State { code: rc, message },
        sys::OPST_E_REFUSED => Error::Refused { code: rc, message },
        _ => Error::Other { code: rc, message },
    })
}

fn to_cstring(s: &str) -> Result<CString> {
    CString::new(s).map_err(|_| Error::InteriorNul)
}

fn opt_cstring(s: Option<&str>) -> Result<Option<CString>> {
    match s {
        Some(v) => Ok(Some(to_cstring(v)?)),
        None => Ok(None),
    }
}

fn path_to_cstring(path: &Path) -> Result<CString> {
    let s = path.to_str().ok_or(Error::InvalidPath)?;
    to_cstring(s)
}

/// SAFETY: `ptr` must be null or a valid NUL-terminated C string for the duration of the call.
unsafe fn ptr_to_string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned()
    }
}

/// Validates a C-returned `(ptr, count)` pair before slicing or allocating.
///
/// SAFETY: When `count > 0` and `ptr` is non-null, `ptr` must point to `count` initialized `T`
/// elements valid for lifetime `'a`.
unsafe fn c_array_slice<'a, T>(ptr: *const T, count: usize, ctx: &str) -> Result<&'a [T]> {
    if count == 0 {
        return Ok(&[]);
    }
    if ptr.is_null() {
        return Err(Error::Format {
            code: sys::OPST_E_FORMAT,
            message: format!("{ctx} returned null array with non-zero count ({count})"),
        });
    }
    if count > MAX_C_ARRAY_LEN {
        return Err(Error::Format {
            code: sys::OPST_E_FORMAT,
            message: format!("{ctx} returned implausible count ({count} > {MAX_C_ARRAY_LEN})"),
        });
    }
    Ok(unsafe { std::slice::from_raw_parts(ptr, count) })
}

pub fn version() -> &'static str {
    // SAFETY: opst_version returns a static NUL-terminated version string.
    unsafe {
        let ptr = sys::opst_version();
        if ptr.is_null() {
            "unknown"
        } else {
            CStr::from_ptr(ptr).to_str().unwrap_or("unknown")
        }
    }
}

pub fn filetime_to_unix(filetime: i64) -> i64 {
    // SAFETY: pure conversion function with no pointer arguments.
    unsafe { sys::opst_filetime_to_unix(filetime) }
}

pub fn filetime_to_iso(filetime: i64) -> Option<String> {
    if filetime == 0 {
        return None;
    }
    let mut buf = [0u8; 64];
    // SAFETY: buf is valid writable memory of length 64.
    let rc = unsafe {
        sys::opst_filetime_to_iso(filetime, buf.as_mut_ptr() as *mut c_char, buf.len())
    };
    if rc == sys::OPST_OK {
        // SAFETY: opst_filetime_to_iso NUL-terminates buf on OPST_OK.
        let cstr = unsafe { CStr::from_ptr(buf.as_ptr() as *const c_char) };
        let s = cstr.to_string_lossy().into_owned();
        if s.is_empty() { None } else { Some(s) }
    } else {
        None
    }
}

/// Converts an RTF buffer to a complete HTML document via `openpst`, safely freeing the C allocation.
pub fn rtf_to_html(rtf: &[u8]) -> Result<String> {
    let mut out: *mut c_char = ptr::null_mut();
    let mut out_len: usize = 0;
    // SAFETY: rtf slice pointer/len are valid; out/out_len are valid out-pointers.
    let rc = unsafe {
        sys::opst_rtf_to_html(rtf.as_ptr() as *const c_char, rtf.len(), &mut out, &mut out_len)
    };
    check_rc(rc)?;
    take_owned_c_string(out, out_len)
}

/// Converts an RTF buffer to plain text via `openpst`, safely freeing the C allocation.
pub fn rtf_to_text(rtf: &[u8]) -> Result<String> {
    let mut out: *mut c_char = ptr::null_mut();
    let mut out_len: usize = 0;
    // SAFETY: rtf slice pointer/len are valid; out/out_len are valid out-pointers.
    let rc = unsafe {
        sys::opst_rtf_to_text(rtf.as_ptr() as *const c_char, rtf.len(), &mut out, &mut out_len)
    };
    check_rc(rc)?;
    take_owned_c_string(out, out_len)
}

/// Converts HTML to plain text (decoding entities) via `openpst`, safely freeing the C allocation.
pub fn html_to_text(html: &str) -> Result<String> {
    let mut out: *mut c_char = ptr::null_mut();
    let mut out_len: usize = 0;
    // SAFETY: html bytes pointer/len are valid; out/out_len are valid out-pointers.
    let rc = unsafe {
        sys::opst_html_to_text(
            html.as_ptr() as *const c_char,
            html.len(),
            &mut out,
            &mut out_len,
        )
    };
    check_rc(rc)?;
    take_owned_c_string(out, out_len)
}

fn take_owned_c_string(ptr: *mut c_char, len: usize) -> Result<String> {
    if ptr.is_null() {
        return Ok(String::new());
    }
    // SAFETY: ptr was allocated by openpst with at least `len` bytes and must be freed via opst_free.
    let result = unsafe {
        let bytes = std::slice::from_raw_parts(ptr as *const u8, len);
        let s = String::from_utf8_lossy(bytes).into_owned();
        sys::opst_free(ptr as *mut c_void);
        s
    };
    Ok(result)
}

#[derive(Debug, Clone, Serialize)]
pub struct FolderInfo {
    pub nid: u32,
    pub parent: u32,
    pub name: String,
    pub content_count: i32,
    pub unread_count: i32,
    pub has_subfolders: bool,
}

#[derive(Debug, Clone, Serialize)]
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

#[derive(Debug, Clone, Serialize)]
pub struct Recipient {
    pub name: String,
    pub email: String,
    pub kind: i32,
}

#[derive(Debug, Clone, Serialize)]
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

#[derive(Debug, Clone)]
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

impl BodyKind {
    fn as_raw(self) -> sys::opst_body_kind {
        match self {
            Self::Text => sys::OPST_BODY_TEXT,
            Self::Html => sys::OPST_BODY_HTML,
            Self::Rtf => sys::OPST_BODY_RTF,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct SearchOptions<'a> {
    pub search_body: bool,
    pub skip_deleted: bool,
    pub limit: u32,
    pub folders: Option<&'a [u32]>,
    pub cancel: Option<&'a AtomicI32>,
}

#[derive(Debug, Clone, Serialize)]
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

#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct PurgeStats {
    pub folders: i32,
    pub messages: i32,
}

#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct FolderDeleteResult {
    pub permanent: bool,
    pub stats: PurgeStats,
}

#[derive(Debug, Clone, Copy, Default, Serialize)]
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

#[derive(Debug, Clone, Copy, Default, Serialize)]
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
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize)]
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

#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct VerifyReport {
    pub blocks: u64,
    pub crc_errors: u64,
    pub problems: u64,
}

struct MarshaledAttachment<'a> {
    filename: CString,
    mime: Option<CString>,
    content_id: Option<CString>,
    data: &'a [u8],
    hidden: bool,
    modified: i64,
}

struct MarshaledImport<'a> {
    _c_class: Option<CString>,
    _c_subject: CString,
    _c_sender_name: CString,
    _c_sender_email: CString,
    _c_body_text: Option<CString>,
    _c_body_html: Option<CString>,
    _c_headers: Option<CString>,
    _c_msg_id: Option<CString>,
    _recip_strings: Vec<(CString, CString, i32)>,
    _raw_recips: Vec<sys::opst_import_recipient>,
    _att_strings: Vec<MarshaledAttachment<'a>>,
    _raw_atts: Vec<sys::opst_import_attachment>,
    raw_msg: sys::opst_import_msg,
}

impl<'a> MarshaledImport<'a> {
    fn build(msg: &ImportMessage<'a>) -> Result<Box<Self>> {
        let c_class = opt_cstring(msg.message_class)?;
        let c_subject = to_cstring(msg.subject)?;
        let c_sender_name = to_cstring(msg.sender_name)?;
        let c_sender_email = to_cstring(msg.sender_email)?;
        let c_body_text = opt_cstring(msg.body_text)?;
        let c_body_html = opt_cstring(msg.body_html)?;
        let c_headers = opt_cstring(msg.transport_headers)?;
        let c_msg_id = opt_cstring(msg.message_id)?;

        let mut recip_strings = Vec::with_capacity(msg.recipients.len());
        for r in &msg.recipients {
            recip_strings.push((to_cstring(r.name)?, to_cstring(r.email)?, r.kind));
        }

        let mut att_strings = Vec::with_capacity(msg.attachments.len());
        for a in &msg.attachments {
            att_strings.push(MarshaledAttachment {
                filename: to_cstring(a.filename)?,
                mime: opt_cstring(a.mime)?,
                content_id: opt_cstring(a.content_id)?,
                data: a.data,
                hidden: a.hidden,
                modified: a.modified,
            });
        }

        // Box before constructing pointer arrays so backing Vecs and CStrings have stable addresses.
        let mut boxed = Box::new(Self {
            _c_class: c_class,
            _c_subject: c_subject,
            _c_sender_name: c_sender_name,
            _c_sender_email: c_sender_email,
            _c_body_text: c_body_text,
            _c_body_html: c_body_html,
            _c_headers: c_headers,
            _c_msg_id: c_msg_id,
            _recip_strings: recip_strings,
            _raw_recips: Vec::new(),
            _att_strings: att_strings,
            _raw_atts: Vec::new(),
            raw_msg: sys::opst_import_msg {
                message_class: ptr::null(),
                subject: ptr::null(),
                sender_name: ptr::null(),
                sender_email: ptr::null(),
                body_text: ptr::null(),
                body_html: ptr::null(),
                transport_headers: ptr::null(),
                message_id: ptr::null(),
                sent: msg.sent,
                received: msg.received,
                importance: msg.importance,
                read: if msg.read { 1 } else { 0 },
                recipients: ptr::null(),
                nrecipients: 0,
                attachments: ptr::null(),
                nattachments: 0,
            },
        });

        boxed._raw_recips = boxed
            ._recip_strings
            .iter()
            .map(|(n, e, k)| sys::opst_import_recipient {
                name: n.as_ptr(),
                email: e.as_ptr(),
                r#type: *k,
            })
            .collect();

        boxed._raw_atts = boxed
            ._att_strings
            .iter()
            .map(|a| sys::opst_import_attachment {
                filename: a.filename.as_ptr(),
                mime: a.mime.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
                content_id: a.content_id.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
                data: a.data.as_ptr(),
                len: a.data.len(),
                hidden: if a.hidden { 1 } else { 0 },
                modified: a.modified,
            })
            .collect();

        boxed.raw_msg.message_class = boxed._c_class.as_ref().map_or(ptr::null(), |s| s.as_ptr());
        boxed.raw_msg.subject = boxed._c_subject.as_ptr();
        boxed.raw_msg.sender_name = boxed._c_sender_name.as_ptr();
        boxed.raw_msg.sender_email = boxed._c_sender_email.as_ptr();
        boxed.raw_msg.body_text = boxed
            ._c_body_text
            .as_ref()
            .map_or(ptr::null(), |s| s.as_ptr());
        boxed.raw_msg.body_html = boxed
            ._c_body_html
            .as_ref()
            .map_or(ptr::null(), |s| s.as_ptr());
        boxed.raw_msg.transport_headers =
            boxed._c_headers.as_ref().map_or(ptr::null(), |s| s.as_ptr());
        boxed.raw_msg.message_id = boxed._c_msg_id.as_ref().map_or(ptr::null(), |s| s.as_ptr());
        boxed.raw_msg.recipients = if boxed._raw_recips.is_empty() {
            ptr::null()
        } else {
            boxed._raw_recips.as_ptr()
        };
        boxed.raw_msg.nrecipients = boxed._raw_recips.len();
        boxed.raw_msg.attachments = if boxed._raw_atts.is_empty() {
            ptr::null()
        } else {
            boxed._raw_atts.as_ptr()
        };
        boxed.raw_msg.nattachments = boxed._raw_atts.len();

        Ok(boxed)
    }
}

/// Safe handle to an open PST file.
///
/// `openpst` handles are single-threaded (`!Sync`), but independent handles or a
/// handle protected by a `Mutex` may be moved between threads (`Send`).
pub struct Pst {
    raw: NonNull<sys::opst>,
    writable: bool,
}

// SAFETY: openpst.h guarantees independent handles are thread-safe as long as a single handle
// is not accessed concurrently from two threads at the same time. Pst is !Sync so Rust enforces
// exclusive access across threads (e.g. via Mutex<Pst>).
unsafe impl Send for Pst {}

impl Drop for Pst {
    fn drop(&mut self) {
        // SAFETY: self.raw is exclusively owned and closed exactly once on Drop.
        unsafe {
            sys::opst_close(self.raw.as_ptr());
        }
    }
}

fn convert_msg_rows(slice: &[sys::opst_msg_row]) -> Vec<MsgRow> {
    let mut out = Vec::with_capacity(slice.len());
    for m in slice {
        // SAFETY: strings in opst_msg_row are valid NUL-terminated UTF-8 owned by the C array.
        out.push(MsgRow {
            nid: m.nid,
            flags: m.flags,
            is_read: (m.flags & sys::OPST_MSGFLAG_READ) != 0,
            is_unsent: (m.flags & sys::OPST_MSGFLAG_UNSENT) != 0,
            sent: m.sent,
            sent_iso: filetime_to_iso(m.sent),
            received: m.received,
            received_iso: filetime_to_iso(m.received),
            size: m.size,
            importance: m.importance,
            has_attachments: m.has_attachments != 0,
            subject: unsafe { ptr_to_string(m.subject) },
            sender: unsafe { ptr_to_string(m.sender) },
            to: unsafe { ptr_to_string(m.to) },
            cc: unsafe { ptr_to_string(m.cc) },
            topic: unsafe { ptr_to_string(m.topic) },
            message_class: unsafe { ptr_to_string(m.message_class) },
            flag_status: m.flag_status,
        });
    }
    out
}

impl Pst {
    pub fn open(path: &Path, writable: bool) -> Result<Self> {
        let cpath = path_to_cstring(path)?;
        let flags = if writable {
            sys::OPST_OPEN_WRITE
        } else {
            sys::OPST_OPEN_READONLY
        };
        let mut raw: *mut sys::opst = ptr::null_mut();
        // SAFETY: cpath is valid NUL-terminated UTF-8 and raw is a valid out-pointer.
        let rc = unsafe { sys::opst_open(cpath.as_ptr(), flags, &mut raw) };
        check_rc(rc)?;
        let raw = NonNull::new(raw).ok_or_else(|| Error::Other {
            code: -1,
            message: "opst_open succeeded but returned null handle".into(),
        })?;
        Ok(Self { raw, writable })
    }

    pub fn create(path: &Path, display_name: &str) -> Result<Self> {
        let cpath = path_to_cstring(path)?;
        let cname = to_cstring(display_name)?;
        let mut raw: *mut sys::opst = ptr::null_mut();
        // SAFETY: cpath and cname are valid NUL-terminated UTF-8 strings.
        let rc = unsafe { sys::opst_create(cpath.as_ptr(), cname.as_ptr(), &mut raw) };
        check_rc(rc)?;
        let raw = NonNull::new(raw).ok_or_else(|| Error::Other {
            code: -1,
            message: "opst_create succeeded but returned null handle".into(),
        })?;
        Ok(Self {
            raw,
            writable: true,
        })
    }

    pub fn create_ex(
        path: &Path,
        display_name: &str,
        top_folder_name: Option<&str>,
    ) -> Result<Self> {
        let cpath = path_to_cstring(path)?;
        let cname = to_cstring(display_name)?;
        let ctop = opt_cstring(top_folder_name)?;
        let mut raw: *mut sys::opst = ptr::null_mut();
        // SAFETY: all CStrings live across the FFI call.
        let rc = unsafe {
            sys::opst_create_ex(
                cpath.as_ptr(),
                cname.as_ptr(),
                ctop.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
                &mut raw,
            )
        };
        check_rc(rc)?;
        let raw = NonNull::new(raw).ok_or_else(|| Error::Other {
            code: -1,
            message: "opst_create_ex succeeded but returned null handle".into(),
        })?;
        Ok(Self {
            raw,
            writable: true,
        })
    }

    pub fn is_writable(&self) -> bool {
        self.writable
    }

    pub fn display_name(&self) -> String {
        // SAFETY: self.raw is a valid open handle; returned string is owned by the handle.
        unsafe { ptr_to_string(sys::opst_display_name(self.raw.as_ptr())) }
    }

    pub fn root_folder(&self) -> u32 {
        // SAFETY: self.raw is a valid open handle.
        unsafe { sys::opst_root_folder(self.raw.as_ptr()) }
    }

    pub fn ipm_root(&self) -> u32 {
        // SAFETY: self.raw is a valid open handle.
        unsafe { sys::opst_ipm_root(self.raw.as_ptr()) }
    }

    pub fn deleted_items(&self) -> u32 {
        // SAFETY: self.raw is a valid open handle.
        unsafe { sys::opst_deleted_items(self.raw.as_ptr()) }
    }

    /// Returns `true` if a leftover write journal was rolled back on open.
    pub fn recovered(&self) -> bool {
        // SAFETY: self.raw is a valid open handle; negative return codes indicate error, not true.
        unsafe { sys::opst_recovered(self.raw.as_ptr()) > 0 }
    }

    /// Returns `true` if the file was opened read-only and a pending write journal exists beside it.
    pub fn journal_pending(&self) -> bool {
        // SAFETY: self.raw is a valid open handle; negative return codes indicate error, not true.
        unsafe { sys::opst_journal_pending(self.raw.as_ptr()) > 0 }
    }

    pub fn folder_info(&self, nid: u32) -> Result<FolderInfo> {
        let mut raw_info = sys::opst_folder_info {
            nid: 0,
            parent: 0,
            name: ptr::null(),
            content_count: 0,
            unread_count: 0,
            has_subfolders: 0,
        };
        let mut name_buf = vec![0u8; 1024];
        // SAFETY: raw_info and name_buf are valid writable buffers.
        let rc = unsafe {
            sys::opst_folder_info_get(
                self.raw.as_ptr(),
                nid,
                &mut raw_info,
                name_buf.as_mut_ptr() as *mut c_char,
                name_buf.len(),
            )
        };
        check_rc(rc)?;
        // SAFETY: opst_folder_info_get sets raw_info.name into name_buf (NUL-terminated).
        let name = unsafe { ptr_to_string(raw_info.name) };
        Ok(FolderInfo {
            nid: raw_info.nid,
            parent: raw_info.parent,
            name,
            content_count: raw_info.content_count,
            unread_count: raw_info.unread_count,
            has_subfolders: raw_info.has_subfolders != 0,
        })
    }

    pub fn folder_is_protected(&self, nid: u32) -> Result<bool> {
        // SAFETY: self.raw is a valid open handle.
        let rc = unsafe { sys::opst_folder_is_protected(self.raw.as_ptr(), nid) };
        if rc < 0 {
            check_rc(rc)?;
        }
        Ok(rc > 0)
    }

    pub fn folder_children(&self, parent: u32) -> Result<Vec<FolderInfo>> {
        let mut arr: *mut sys::opst_folder_info = ptr::null_mut();
        let mut count: usize = 0;
        // SAFETY: self.raw is valid; arr/count are valid out-pointers.
        let rc =
            unsafe { sys::opst_folder_children(self.raw.as_ptr(), parent, &mut arr, &mut count) };
        check_rc(rc)?;
        let res = (|| -> Result<Vec<FolderInfo>> {
            // SAFETY: arr was returned by opst_folder_children with length `count`.
            let slice = unsafe { c_array_slice(arr, count, "opst_folder_children")? };
            let mut out = Vec::with_capacity(slice.len());
            for f in slice {
                out.push(FolderInfo {
                    nid: f.nid,
                    parent: f.parent,
                    name: unsafe { ptr_to_string(f.name) },
                    content_count: f.content_count,
                    unread_count: f.unread_count,
                    has_subfolders: f.has_subfolders != 0,
                });
            }
            Ok(out)
        })();
        // SAFETY: opst_free_folders handles null and releases arr allocated by opst_folder_children.
        unsafe {
            sys::opst_free_folders(arr);
        }
        res
    }

    pub fn folder_find(&self, start: u32, path: &str) -> Result<u32> {
        let cpath = to_cstring(path)?;
        let mut nid: u32 = 0;
        // SAFETY: self.raw and cpath are valid.
        let rc =
            unsafe { sys::opst_folder_find(self.raw.as_ptr(), start, cpath.as_ptr(), &mut nid) };
        check_rc(rc)?;
        Ok(nid)
    }

    pub fn folder_create(
        &mut self,
        parent: u32,
        name: &str,
        container_class: Option<&str>,
    ) -> Result<u32> {
        let cname = to_cstring(name)?;
        let cclass = opt_cstring(container_class)?;
        let mut nid: u32 = 0;
        // SAFETY: self.raw, cname, and cclass are valid across the call.
        let rc = unsafe {
            sys::opst_folder_create(
                self.raw.as_ptr(),
                parent,
                cname.as_ptr(),
                cclass.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
                &mut nid,
            )
        };
        check_rc(rc)?;
        Ok(nid)
    }

    pub fn folder_rename(&mut self, nid: u32, name: &str) -> Result<()> {
        let cname = to_cstring(name)?;
        // SAFETY: self.raw and cname are valid.
        let rc = unsafe { sys::opst_folder_rename(self.raw.as_ptr(), nid, cname.as_ptr()) };
        check_rc(rc)
    }

    pub fn folder_move(&mut self, nid: u32, dest_parent: u32) -> Result<()> {
        // SAFETY: self.raw is valid.
        let rc = unsafe { sys::opst_folder_move(self.raw.as_ptr(), nid, dest_parent) };
        check_rc(rc)
    }

    pub fn folder_delete(&mut self, nid: u32) -> Result<FolderDeleteResult> {
        let mut permanent: c_int = 0;
        let mut stats = sys::opst_purge_stats::default();
        // SAFETY: self.raw is valid; permanent and stats are valid out-pointers.
        let rc =
            unsafe { sys::opst_folder_delete(self.raw.as_ptr(), nid, &mut permanent, &mut stats) };
        check_rc(rc)?;
        Ok(FolderDeleteResult {
            permanent: permanent != 0,
            stats: PurgeStats {
                folders: stats.folders,
                messages: stats.messages,
            },
        })
    }

    pub fn folder_purge(&mut self, nid: u32) -> Result<PurgeStats> {
        let mut stats = sys::opst_purge_stats::default();
        // SAFETY: self.raw is valid; stats is a valid out-pointer.
        let rc = unsafe { sys::opst_folder_purge(self.raw.as_ptr(), nid, &mut stats) };
        check_rc(rc)?;
        Ok(PurgeStats {
            folders: stats.folders,
            messages: stats.messages,
        })
    }

    pub fn messages(&self, folder: u32) -> Result<Vec<MsgRow>> {
        let mut arr: *mut sys::opst_msg_row = ptr::null_mut();
        let mut count: usize = 0;
        // SAFETY: self.raw is valid; arr/count are valid out-pointers.
        let rc = unsafe { sys::opst_messages(self.raw.as_ptr(), folder, &mut arr, &mut count) };
        check_rc(rc)?;
        let res = (|| -> Result<Vec<MsgRow>> {
            // SAFETY: arr was returned by opst_messages with length `count`.
            let slice = unsafe { c_array_slice(arr, count, "opst_messages")? };
            Ok(convert_msg_rows(slice))
        })();
        // SAFETY: releases arr allocated by opst_messages.
        unsafe {
            sys::opst_free_messages(arr);
        }
        res
    }

    /// Returns a folder's hidden associated ("FAI") messages (views, rules, Junk E-mail Rule).
    pub fn assoc_messages(&self, folder: u32) -> Result<Vec<MsgRow>> {
        let mut arr: *mut sys::opst_msg_row = ptr::null_mut();
        let mut count: usize = 0;
        // SAFETY: self.raw is valid; arr/count are valid out-pointers.
        let rc = unsafe {
            sys::opst_folder_assoc_messages(self.raw.as_ptr(), folder, &mut arr, &mut count)
        };
        check_rc(rc)?;
        let res = (|| -> Result<Vec<MsgRow>> {
            // SAFETY: arr was returned by opst_folder_assoc_messages with length `count`.
            let slice = unsafe { c_array_slice(arr, count, "opst_folder_assoc_messages")? };
            Ok(convert_msg_rows(slice))
        })();
        // SAFETY: releases arr allocated by opst_folder_assoc_messages.
        unsafe {
            sys::opst_free_messages(arr);
        }
        res
    }

    pub fn open_message(&self, nid: u32) -> Result<Message<'_>> {
        let mut raw: *mut sys::opst_msg = ptr::null_mut();
        // SAFETY: self.raw is valid; raw is a valid out-pointer.
        let rc = unsafe { sys::opst_msg_open(self.raw.as_ptr(), nid, &mut raw) };
        check_rc(rc)?;
        let raw = NonNull::new(raw).ok_or_else(|| Error::Other {
            code: -1,
            message: "opst_msg_open succeeded but returned null handle".into(),
        })?;
        Ok(Message {
            raw,
            _owner: PhantomData,
        })
    }

    pub fn move_messages(&mut self, nids: &[u32], dest_folder: u32) -> Result<()> {
        if nids.is_empty() {
            return Ok(());
        }
        // SAFETY: self.raw and nids slice are valid.
        let rc = unsafe {
            sys::opst_msgs_move(self.raw.as_ptr(), nids.as_ptr(), nids.len(), dest_folder)
        };
        check_rc(rc)
    }

    pub fn copy_messages(&mut self, nids: &[u32], dest_folder: u32) -> Result<Vec<u32>> {
        if nids.is_empty() {
            return Ok(Vec::new());
        }
        let mut new_nids = vec![0u32; nids.len()];
        // SAFETY: self.raw, nids, and new_nids (same length) are valid.
        let rc = unsafe {
            sys::opst_msgs_copy(
                self.raw.as_ptr(),
                nids.as_ptr(),
                nids.len(),
                dest_folder,
                new_nids.as_mut_ptr(),
            )
        };
        check_rc(rc)?;
        Ok(new_nids)
    }

    /// Outlook-semantics delete: moves messages to Deleted Items on first delete,
    /// or permanently purges messages already inside Deleted Items.
    pub fn delete_messages(&mut self, nids: &[u32]) -> Result<DeleteResult> {
        if nids.is_empty() {
            return Ok(DeleteResult::default());
        }
        let mut moved: usize = 0;
        let mut purged: usize = 0;
        // SAFETY: self.raw, nids, moved, and purged are valid.
        let rc = unsafe {
            sys::opst_msgs_delete(
                self.raw.as_ptr(),
                nids.as_ptr(),
                nids.len(),
                &mut moved,
                &mut purged,
            )
        };
        check_rc(rc)?;
        Ok(DeleteResult { moved, purged })
    }

    /// Permanently removes messages regardless of folder.
    pub fn purge_messages(&mut self, nids: &[u32]) -> Result<()> {
        if nids.is_empty() {
            return Ok(());
        }
        // SAFETY: self.raw and nids are valid.
        let rc = unsafe { sys::opst_msgs_purge(self.raw.as_ptr(), nids.as_ptr(), nids.len()) };
        check_rc(rc)
    }

    /// Copies messages from `self` (read-only) into `dest_folder` of another writable PST `dest`.
    pub fn copy_messages_to(
        &self,
        nids: &[u32],
        dest: &mut Pst,
        dest_folder: u32,
    ) -> Result<Vec<u32>> {
        if nids.is_empty() {
            return Ok(Vec::new());
        }
        let mut new_nids = vec![0u32; nids.len()];
        // SAFETY: self and dest are distinct handles (shared + exclusive borrow), slices match len.
        let rc = unsafe {
            sys::opst_msgs_copy_to(
                self.raw.as_ptr(),
                nids.as_ptr(),
                nids.len(),
                dest.raw.as_ptr(),
                dest_folder,
                new_nids.as_mut_ptr(),
            )
        };
        check_rc(rc)?;
        Ok(new_nids)
    }

    pub fn set_message_state(
        &mut self,
        nids: &[u32],
        read: Option<bool>,
        flag: Option<i32>,
    ) -> Result<()> {
        if nids.is_empty() {
            return Ok(());
        }
        let read_val = match read {
            None => -1,
            Some(false) => 0,
            Some(true) => 1,
        };
        let flag_val = flag.unwrap_or(-1);
        // SAFETY: self.raw and nids are valid.
        let rc = unsafe {
            sys::opst_msgs_set_state(
                self.raw.as_ptr(),
                nids.as_ptr(),
                nids.len(),
                read_val,
                flag_val,
            )
        };
        check_rc(rc)
    }

    pub fn import_message(&mut self, folder: u32, msg: &ImportMessage<'_>) -> Result<u32> {
        let marshaled = MarshaledImport::build(msg)?;
        let mut nid: u32 = 0;
        // SAFETY: marshaled keeps all CStrings and slice buffers alive across the FFI call.
        let rc = unsafe {
            sys::opst_msg_import(self.raw.as_ptr(), folder, &marshaled.raw_msg, &mut nid)
        };
        check_rc(rc)?;
        Ok(nid)
    }

    /// Imports a batch of messages into `folder` in a single atomic transaction.
    pub fn import_messages(&mut self, folder: u32, msgs: &[ImportMessage<'_>]) -> Result<Vec<u32>> {
        if msgs.is_empty() {
            return Ok(Vec::new());
        }
        let mut marshaled = Vec::with_capacity(msgs.len());
        for m in msgs {
            marshaled.push(MarshaledImport::build(m)?);
        }
        let raw_msgs: Vec<sys::opst_import_msg> = marshaled.iter().map(|m| m.raw_msg).collect();
        let mut nids = vec![0u32; msgs.len()];
        // SAFETY: marshaled keeps every pointed-to CString/array alive while raw_msgs is passed.
        let rc = unsafe {
            sys::opst_msgs_import(
                self.raw.as_ptr(),
                folder,
                raw_msgs.as_ptr(),
                raw_msgs.len(),
                nids.as_mut_ptr(),
            )
        };
        check_rc(rc)?;
        Ok(nids)
    }

    pub fn search(&self, query: &str, opts: &SearchOptions<'_>) -> Result<Vec<SearchHit>> {
        let cquery = to_cstring(query)?;
        let mut flags = 0u32;
        if opts.search_body {
            flags |= sys::OPST_SEARCH_BODY;
        }
        if opts.skip_deleted {
            flags |= sys::OPST_SEARCH_SKIP_DELETED;
        }
        let (folders_ptr, nfolders) = match opts.folders {
            Some(f) if !f.is_empty() => (f.as_ptr(), f.len()),
            _ => (ptr::null(), 0),
        };
        let cancel_ptr = match opts.cancel {
            Some(c) => {
                // Ensure ordering visibility; AtomicI32 has identical layout to i32.
                let _ = c.load(Ordering::Relaxed);
                c.as_ptr()
            }
            None => ptr::null_mut(),
        };
        let raw_opts = sys::opst_search_opts {
            size: std::mem::size_of::<sys::opst_search_opts>() as u32,
            flags,
            limit: opts.limit,
            reserved: 0,
            folders: folders_ptr,
            nfolders,
            cancel: cancel_ptr,
            progress: None,
            user: ptr::null_mut(),
        };

        let mut arr: *mut sys::opst_hit = ptr::null_mut();
        let mut count: usize = 0;
        // SAFETY: cquery, raw_opts, and any referenced folder/cancel buffers live across the call.
        let rc = unsafe {
            sys::opst_search(
                self.raw.as_ptr(),
                cquery.as_ptr(),
                &raw_opts,
                &mut arr,
                &mut count,
            )
        };
        check_rc(rc)?;
        let res = (|| -> Result<Vec<SearchHit>> {
            // SAFETY: arr was returned by opst_search with length `count`.
            let slice = unsafe { c_array_slice(arr, count, "opst_search")? };
            let mut out = Vec::with_capacity(slice.len());
            for h in slice {
                out.push(SearchHit {
                    nid: h.nid,
                    folder: h.folder,
                    flags: h.flags,
                    is_read: (h.flags & sys::OPST_MSGFLAG_READ) != 0,
                    has_attachments: h.has_attachments != 0,
                    sent: h.sent,
                    sent_iso: filetime_to_iso(h.sent),
                    received: h.received,
                    received_iso: filetime_to_iso(h.received),
                    size: h.size,
                    folder_path: unsafe { ptr_to_string(h.folder_path) },
                    subject: unsafe { ptr_to_string(h.subject) },
                    sender: unsafe { ptr_to_string(h.sender) },
                    to: unsafe { ptr_to_string(h.to) },
                });
            }
            Ok(out)
        })();
        // SAFETY: releases arr allocated by opst_search.
        unsafe {
            sys::opst_free_hits(arr);
        }
        res
    }

    /// Scans (`apply = false`) or repairs (`apply = true`) known SCANPST inconsistencies (R1–R11).
    pub fn fix(&mut self, apply: bool) -> Result<FixReport> {
        let mut raw_rep = sys::opst_fix_report::default();
        // SAFETY: self.raw and raw_rep are valid.
        let rc = unsafe { sys::opst_fix(self.raw.as_ptr(), if apply { 1 } else { 0 }, &mut raw_rep) };
        check_rc(rc)?;
        Ok(FixReport {
            rows_without_ids: raw_rep.rows_without_ids,
            dangling_idmap: raw_rep.dangling_idmap,
            messages_not_indexed: raw_rep.messages_not_indexed,
            row_version_issues: raw_rep.row_version_issues,
            nid_mark_issues: raw_rep.nid_mark_issues,
            rowcell_issues: raw_rep.rowcell_issues,
            amap_issues: raw_rep.amap_issues,
            folder_issues: raw_rep.folder_issues,
            refs_issues: raw_rep.refs_issues,
            rowsync_issues: raw_rep.rowsync_issues,
            table_issues: raw_rep.table_issues,
            id_conflicts: raw_rep.id_conflicts,
        })
    }

    pub fn check(&self) -> Result<(CheckReport, String)> {
        let mut raw_rep = sys::opst_check_report::default();
        let mut buf = vec![0u8; 64 * 1024];
        // SAFETY: self.raw, raw_rep, and buf are valid.
        let rc = unsafe {
            sys::opst_check(
                self.raw.as_ptr(),
                &mut raw_rep,
                buf.as_mut_ptr() as *mut c_char,
                buf.len(),
            )
        };
        check_rc(rc)?;
        // SAFETY: opst_check NUL-terminates buf on success.
        let text = unsafe {
            CStr::from_ptr(buf.as_ptr() as *const c_char)
                .to_string_lossy()
                .into_owned()
        };
        Ok((
            CheckReport {
                problems: raw_rep.problems,
                refs_problems: raw_rep.refs_problems,
                nids_problems: raw_rep.nids_problems,
                tables_problems: raw_rep.tables_problems,
                idmap_problems: raw_rep.idmap_problems,
                xblocks_problems: raw_rep.xblocks_problems,
                rowver_problems: raw_rep.rowver_problems,
                subnode_problems: raw_rep.subnode_problems,
                rowcell_problems: raw_rep.rowcell_problems,
                amap_problems: raw_rep.amap_problems,
                folder_problems: raw_rep.folder_problems,
            },
            text,
        ))
    }

    /// Runs read-only CRC and structural block verification (`opst_verify`).
    pub fn verify(&self) -> Result<(VerifyReport, String)> {
        let mut raw_rep = sys::opst_verify_report::default();
        let mut buf = vec![0u8; 64 * 1024];
        // SAFETY: self.raw, raw_rep, and buf are valid.
        let rc = unsafe {
            sys::opst_verify(
                self.raw.as_ptr(),
                &mut raw_rep,
                buf.as_mut_ptr() as *mut c_char,
                buf.len(),
            )
        };
        check_rc(rc)?;
        // SAFETY: opst_verify NUL-terminates buf on success.
        let text = unsafe {
            CStr::from_ptr(buf.as_ptr() as *const c_char)
                .to_string_lossy()
                .into_owned()
        };
        Ok((
            VerifyReport {
                blocks: raw_rep.blocks,
                crc_errors: raw_rep.crc_errors,
                problems: raw_rep.problems,
            },
            text,
        ))
    }
}

pub struct Message<'a> {
    raw: NonNull<sys::opst_msg>,
    _owner: PhantomData<&'a Pst>,
}

impl Drop for Message<'_> {
    fn drop(&mut self) {
        // SAFETY: self.raw is exclusively owned and closed before parent Pst via lifetime `'a`.
        unsafe {
            sys::opst_msg_close(self.raw.as_ptr());
        }
    }
}

impl Message<'_> {
    pub fn str_prop(&self, pid: u16) -> Option<String> {
        // SAFETY: self.raw is valid; returned string is owned by the message handle.
        unsafe {
            let ptr = sys::opst_msg_str(self.raw.as_ptr(), pid);
            if ptr.is_null() {
                None
            } else {
                Some(CStr::from_ptr(ptr).to_string_lossy().into_owned())
            }
        }
    }

    pub fn raw_prop(&self, pid: u16) -> Result<RawProperty> {
        let mut ptype: u16 = 0;
        let mut data: *const u8 = ptr::null();
        let mut len: usize = 0;
        // SAFETY: self.raw is valid; out-pointers are valid.
        let rc = unsafe {
            sys::opst_msg_prop(self.raw.as_ptr(), pid, &mut ptype, &mut data, &mut len)
        };
        check_rc(rc)?;
        let bytes = if data.is_null() || len == 0 {
            Vec::new()
        } else {
            // SAFETY: data/len are valid and owned by self.raw for this borrow.
            unsafe { std::slice::from_raw_parts(data, len) }.to_vec()
        };
        Ok(RawProperty { ptype, data: bytes })
    }

    pub fn i64_prop(&self, pid: u16, default: i64) -> i64 {
        // SAFETY: self.raw is valid.
        unsafe { sys::opst_msg_i64(self.raw.as_ptr(), pid, default) }
    }

    /// Bitmask of available body kinds (`1 << OPST_BODY_TEXT`, `1 << OPST_BODY_HTML`, `1 << OPST_BODY_RTF`).
    pub fn available_bodies(&self) -> u32 {
        // SAFETY: self.raw is valid.
        unsafe { sys::opst_msg_bodies(self.raw.as_ptr()) }
    }

    pub fn subject(&self) -> String {
        self.str_prop(sys::OPST_PID_SUBJECT).unwrap_or_default()
    }

    pub fn sender_name(&self) -> String {
        self.str_prop(sys::OPST_PID_SENDER_NAME)
            .or_else(|| self.str_prop(sys::OPST_PID_SENT_NAME))
            .unwrap_or_default()
    }

    pub fn sender_email(&self) -> String {
        self.str_prop(sys::OPST_PID_SENDER_SMTP)
            .or_else(|| self.str_prop(sys::OPST_PID_SENDER_EMAIL))
            .unwrap_or_default()
    }

    pub fn to(&self) -> String {
        self.str_prop(sys::OPST_PID_TO).unwrap_or_default()
    }

    pub fn cc(&self) -> String {
        self.str_prop(sys::OPST_PID_CC).unwrap_or_default()
    }

    pub fn bcc(&self) -> String {
        self.str_prop(sys::OPST_PID_BCC).unwrap_or_default()
    }

    pub fn transport_headers(&self) -> Option<String> {
        self.str_prop(sys::OPST_PID_TRANSPORT_HDRS)
    }

    pub fn message_class(&self) -> String {
        self.str_prop(sys::OPST_PID_CLASS).unwrap_or_default()
    }

    pub fn topic(&self) -> String {
        self.str_prop(sys::OPST_PID_TOPIC).unwrap_or_default()
    }

    pub fn sent(&self) -> i64 {
        self.i64_prop(sys::OPST_PID_SENT, 0)
    }

    pub fn received(&self) -> i64 {
        self.i64_prop(sys::OPST_PID_RECEIVED, 0)
    }

    pub fn raw_body(&self, kind: BodyKind) -> Option<Vec<u8>> {
        let mut len: usize = 0;
        // SAFETY: self.raw is valid; returned pointer is owned by self.raw.
        let ptr = unsafe { sys::opst_msg_body(self.raw.as_ptr(), kind.as_raw(), &mut len) };
        if ptr.is_null() {
            return None;
        }
        // SAFETY: ptr points to `len` valid bytes owned by self.raw.
        let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len) };
        Some(bytes.to_vec())
    }

    /// HTML for display (HTML body, or RTF converted to HTML by openpst).
    pub fn html_body(&self) -> Option<String> {
        let mut len: usize = 0;
        // SAFETY: self.raw is valid.
        let ptr = unsafe { sys::opst_msg_html(self.raw.as_ptr(), &mut len) };
        if ptr.is_null() {
            return None;
        }
        // SAFETY: ptr points to `len` valid bytes owned by self.raw.
        let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len) };
        Some(String::from_utf8_lossy(bytes).into_owned())
    }

    /// Plain text for display / fallback.
    pub fn text_body(&self) -> Option<String> {
        let mut len: usize = 0;
        // SAFETY: self.raw is valid.
        let ptr = unsafe { sys::opst_msg_text(self.raw.as_ptr(), &mut len) };
        if ptr.is_null() {
            return None;
        }
        // SAFETY: ptr points to `len` valid bytes owned by self.raw.
        let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len) };
        Some(String::from_utf8_lossy(bytes).into_owned())
    }

    pub fn recipients(&self) -> Result<Vec<Recipient>> {
        let mut arr: *mut sys::opst_recipient = ptr::null_mut();
        let mut count: usize = 0;
        // SAFETY: self.raw is valid; arr/count are valid out-pointers.
        let rc = unsafe { sys::opst_msg_recipients(self.raw.as_ptr(), &mut arr, &mut count) };
        check_rc(rc)?;
        let res = (|| -> Result<Vec<Recipient>> {
            // SAFETY: arr was returned by opst_msg_recipients with length `count`.
            let slice = unsafe { c_array_slice(arr, count, "opst_msg_recipients")? };
            let mut out = Vec::with_capacity(slice.len());
            for r in slice {
                out.push(Recipient {
                    name: unsafe { ptr_to_string(r.name) },
                    email: unsafe { ptr_to_string(r.email) },
                    kind: r.r#type,
                });
            }
            Ok(out)
        })();
        // SAFETY: releases arr allocated by opst_msg_recipients.
        unsafe {
            sys::opst_free_recipients(arr);
        }
        res
    }

    pub fn attachments(&self) -> Result<Vec<AttachmentInfo>> {
        let mut arr: *mut sys::opst_attachment = ptr::null_mut();
        let mut count: usize = 0;
        // SAFETY: self.raw is valid; arr/count are valid out-pointers.
        let rc = unsafe { sys::opst_msg_attachments(self.raw.as_ptr(), &mut arr, &mut count) };
        check_rc(rc)?;
        let res = (|| -> Result<Vec<AttachmentInfo>> {
            // SAFETY: arr was returned by opst_msg_attachments with length `count`.
            let slice = unsafe { c_array_slice(arr, count, "opst_msg_attachments")? };
            let mut out = Vec::with_capacity(slice.len());
            for a in slice {
                out.push(AttachmentInfo {
                    index: a.index,
                    nid: a.nid,
                    filename: unsafe { ptr_to_string(a.filename) },
                    mime: unsafe { ptr_to_string(a.mime) },
                    cid: unsafe { ptr_to_string(a.cid) },
                    size: a.size,
                    method: a.method,
                    hidden: a.hidden != 0,
                });
            }
            Ok(out)
        })();
        // SAFETY: releases arr allocated by opst_msg_attachments.
        unsafe {
            sys::opst_free_attachments(arr);
        }
        res
    }

    pub fn attachment_data(&self, index: u32) -> Result<Vec<u8>> {
        let mut data: *const u8 = ptr::null();
        let mut len: usize = 0;
        // SAFETY: self.raw is valid; data/len are valid out-pointers.
        let rc = unsafe { sys::opst_attachment_data(self.raw.as_ptr(), index, &mut data, &mut len) };
        check_rc(rc)?;
        if data.is_null() || len == 0 {
            return Ok(Vec::new());
        }
        // SAFETY: data points to `len` valid bytes owned by self.raw.
        let slice = unsafe { std::slice::from_raw_parts(data, len) };
        Ok(slice.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    // Valid 1x1 red PNG (67 bytes)
    const SAMPLE_PNG: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8,
        0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00,
        0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    /// RAII guard so test PST files (and any `.lck`) are always cleaned up even on panic.
    struct TempPstGuard {
        path: PathBuf,
    }

    impl TempPstGuard {
        fn new(tag: &str) -> Self {
            static COUNTER: AtomicI32 = AtomicI32::new(1);
            let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "openoutlook_rust_{}_{}_{}_{}.pst",
                tag,
                std::process::id(),
                seq,
                nanos
            ));
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::remove_file(PstLock::lock_path_for(&path));
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempPstGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
            let _ = std::fs::remove_file(PstLock::lock_path_for(&self.path));
        }
    }

    #[test]
    fn c_array_slice_rejects_null_nonzero_and_oversized() {
        let empty: &[u32] = unsafe { c_array_slice(ptr::null(), 0, "test").unwrap() };
        assert!(empty.is_empty());

        let err = unsafe { c_array_slice::<u32>(ptr::null(), 5, "test") }.unwrap_err();
        assert!(matches!(err, Error::Format { .. }));

        let dummy = 42u32;
        let err = unsafe { c_array_slice(&dummy, MAX_C_ARRAY_LEN + 1, "test") }.unwrap_err();
        assert!(matches!(err, Error::Format { .. }));
    }

    #[test]
    fn text_conversion_helpers_work_without_leaks() {
        let plain = html_to_text("<p>Hello <b>Rust</b> &amp; OpenPST!</p>").expect("html_to_text");
        let collapsed = plain.split_whitespace().collect::<Vec<_>>().join(" ");
        assert_eq!(collapsed, "Hello Rust & OpenPST!");

        // Named entities come from the Rust crate openpst-text (op_rs_htmlent), including legacy forms without ';'.
        let ents = html_to_text("&eacute;t&eacute; &copy 2026 &mdash; &NotEqualTilde; &bogus;")
            .expect("entities");
        assert_eq!(
            ents.trim(),
            "\u{e9}t\u{e9} \u{a9} 2026 \u{2014} \u{2242}\u{338} &bogus;"
        );

        let rtf = br"{\rtf1\ansi Hello \b World\b0 !}";
        let rtf_txt = rtf_to_text(rtf).expect("rtf_to_text");
        assert!(rtf_txt.contains("Hello"));
        assert!(rtf_txt.contains("World"));

        let rtf_html = rtf_to_html(rtf).expect("rtf_to_html");
        assert!(rtf_html.contains("World"));
    }

    #[test]
    fn pst_lock_blocks_second_holder_and_releases_on_drop() {
        let guard = TempPstGuard::new("lock");
        {
            let lock1 = PstLock::acquire(guard.path()).expect("first lock");
            assert!(lock1.path().exists());

            let err = PstLock::acquire(guard.path()).expect_err("second lock must fail");
            assert!(matches!(err, Error::Locked { .. }));
        }
        // Released on Drop -> acquiring again must succeed
        let lock2 = PstLock::acquire(guard.path()).expect("re-acquire after drop");
        assert!(lock2.path().exists());
        drop(lock2);

        // Stale lock left by a dead PID must be cleaned up automatically on Linux & Windows
        let dead_pid = 999_999u32;
        std::fs::write(
            PstLock::lock_path_for(guard.path()),
            format!("pid={dead_pid}\ncreated_unix=1\n"),
        )
        .expect("write stale lock");
        let lock3 = PstLock::acquire(guard.path()).expect("stale dead-pid lock should be cleared");
        assert!(lock3.path().exists());
    }

    #[test]
    fn create_import_read_move_and_check_pst() {
        assert!(!version().is_empty());

        let guard = TempPstGuard::new("roundtrip");
        let path = guard.path();

        let inbox_nid;
        let archive_nid;
        let msg_nid;
        {
            let mut pst =
                Pst::create_ex(path, "Spike Test Store", Some("Top of Outlook data file"))
                    .expect("create_ex failed");
            assert_eq!(pst.display_name(), "Spike Test Store");
            assert!(!pst.recovered());
            assert!(!pst.journal_pending());
            let ipm = pst.ipm_root();
            assert_ne!(ipm, 0);

            inbox_nid = pst
                .folder_create(ipm, "Inbox", Some("IPF.Note"))
                .expect("create Inbox");
            archive_nid = pst
                .folder_create(ipm, "Archive", Some("IPF.Note"))
                .expect("create Archive");

            // Empty folder reads cleanly
            assert!(pst.messages(inbox_nid).unwrap().is_empty());
            assert!(pst.assoc_messages(inbox_nid).unwrap().is_empty());

            let html = r#"<html><body><h1>Hello OpenPST</h1><img src="cid:hero-banner@spike"></body></html>"#;
            let import = ImportMessage {
                message_class: Some("IPM.Note"),
                subject: "Welcome to OpenOutlookRust",
                sender_name: "Spike Sender",
                sender_email: "sender@example.com",
                body_text: Some("Hello OpenPST plain text"),
                body_html: Some(html),
                read: false,
                importance: 1,
                recipients: vec![ImportRecipient {
                    name: "Spike User",
                    email: "user@example.com",
                    kind: 1,
                }],
                attachments: vec![ImportAttachment {
                    filename: "banner.png",
                    mime: Some("image/png"),
                    content_id: Some("hero-banner@spike"),
                    data: SAMPLE_PNG,
                    hidden: true,
                    modified: 0,
                }],
                ..Default::default()
            };
            msg_nid = pst.import_message(inbox_nid, &import).expect("import_message");
            assert_ne!(msg_nid, 0);
        }

        // Reopen read-only and verify folders, rows, HTML, inline cid attachment, search, and verify
        {
            let pst = Pst::open(path, false).expect("reopen read-only");
            let ipm = pst.ipm_root();
            let folders = pst.folder_children(ipm).expect("folder_children");
            assert!(folders.iter().any(|f| f.name == "Inbox" && f.nid == inbox_nid));
            assert!(folders.iter().any(|f| f.name == "Archive" && f.nid == archive_nid));

            let info = pst.folder_info(inbox_nid).expect("folder_info");
            assert_eq!(info.name, "Inbox");
            assert_eq!(info.content_count, 1);

            let hits = pst
                .search(
                    "OpenOutlookRust",
                    &SearchOptions {
                        search_body: true,
                        skip_deleted: true,
                        limit: 10,
                        ..Default::default()
                    },
                )
                .expect("search");
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].nid, msg_nid);

            // Case- and accent-insensitive search goes through op_rs_fold_cp (Rust crate openpst-text).
            let folded_hits = pst
                .search(
                    "W\u{c9}LCOME",
                    &SearchOptions {
                        limit: 10,
                        ..Default::default()
                    },
                )
                .expect("folded search");
            assert_eq!(folded_hits.len(), 1);

            let rows = pst.messages(inbox_nid).expect("messages");
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].subject, "Welcome to OpenOutlookRust");
            assert!(!rows[0].is_read);

            let msg = pst.open_message(rows[0].nid).expect("open_message");
            assert_ne!(msg.available_bodies(), 0);
            assert_eq!(msg.message_class(), "IPM.Note");
            let html = msg.html_body().expect("html_body");
            assert!(html.contains("cid:hero-banner@spike"));
            let atts = msg.attachments().expect("attachments");
            assert_eq!(atts.len(), 1);
            assert_eq!(atts[0].cid, "hero-banner@spike");
            let data = msg.attachment_data(atts[0].index).expect("attachment_data");
            assert_eq!(data, SAMPLE_PNG);

            let (report, text) = pst.check().expect("opst_check");
            assert_eq!(report.problems, 0, "check reported issues:\n{}", text);

            let (vrep, vtext) = pst.verify().expect("opst_verify");
            assert_eq!(vrep.problems, 0, "verify reported issues:\n{}", vtext);
            assert_eq!(vrep.crc_errors, 0);
        }

        // Reopen writable, test folder ops, batch import, copy, delete, purge, cross-store copy, fix
        let guard2 = TempPstGuard::new("dest");
        {
            let mut pst = Pst::open(path, true).expect("reopen writable");
            pst.set_message_state(&[msg_nid], Some(true), Some(2))
                .expect("set_message_state");
            pst.move_messages(&[msg_nid], archive_nid)
                .expect("move_messages");
            assert!(pst.messages(inbox_nid).unwrap().is_empty());
            let archived = pst.messages(archive_nid).unwrap();
            assert_eq!(archived.len(), 1);
            assert!(archived[0].is_read);
            let moved_msg = pst.open_message(archived[0].nid).expect("open moved msg");
            assert_eq!(moved_msg.i64_prop(0x1090, 0), 2);
            drop(moved_msg);

            // Folder create -> rename -> move -> purge
            let ipm = pst.ipm_root();
            let tmp_folder = pst
                .folder_create(ipm, "TempWork", Some("IPF.Note"))
                .expect("create TempWork");
            assert!(!pst.folder_is_protected(tmp_folder).unwrap());
            pst.folder_rename(tmp_folder, "TempRenamed")
                .expect("rename folder");
            assert_eq!(pst.folder_info(tmp_folder).unwrap().name, "TempRenamed");
            pst.folder_move(tmp_folder, archive_nid)
                .expect("move folder");

            // Batch import + copy + delete (moves to Deleted Items) + purge
            let batch_nids = pst
                .import_messages(
                    tmp_folder,
                    &[
                        ImportMessage {
                            subject: "Batch A",
                            sender_name: "Alice",
                            sender_email: "alice@example.com",
                            body_text: Some("Body A"),
                            read: true,
                            ..Default::default()
                        },
                        ImportMessage {
                            subject: "Batch B",
                            sender_name: "Bob",
                            sender_email: "bob@example.com",
                            body_text: Some("Body B"),
                            read: false,
                            ..Default::default()
                        },
                    ],
                )
                .expect("import_messages");
            assert_eq!(batch_nids.len(), 2);

            let copied = pst
                .copy_messages(&[batch_nids[0]], inbox_nid)
                .expect("copy_messages");
            assert_eq!(copied.len(), 1);

            // Cross-store copy to a second PST
            let mut dest_pst =
                Pst::create_ex(guard2.path(), "Dest Store", Some("Top of Outlook data file"))
                    .expect("create dest pst");
            let dest_inbox = dest_pst
                .folder_create(dest_pst.ipm_root(), "Inbox", Some("IPF.Note"))
                .expect("create dest inbox");
            let xcopied = pst
                .copy_messages_to(&copied, &mut dest_pst, dest_inbox)
                .expect("copy_messages_to");
            assert_eq!(xcopied.len(), 1);
            assert_eq!(dest_pst.messages(dest_inbox).unwrap().len(), 1);
            let (dest_rep, dest_txt) = dest_pst.check().expect("check dest pst");
            assert_eq!(dest_rep.problems, 0, "dest check:\n{dest_txt}");

            let del = pst.delete_messages(&copied).expect("delete_messages");
            assert_eq!(del.moved + del.purged, 1);

            let purge_stats = pst.folder_purge(tmp_folder).expect("folder_purge");
            assert_eq!(purge_stats.folders, 1);
            assert_eq!(purge_stats.messages, 2);

            let fix_rep = pst.fix(false).expect("fix dry-run");
            assert_eq!(fix_rep.total_issues(), 0);

            let (report, text) = pst.check().expect("opst_check after ops");
            assert_eq!(report.problems, 0, "check after ops reported issues:\n{text}");
        }
    }
}
