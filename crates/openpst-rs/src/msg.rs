//! Messaging layer: folders, message lists, messages, recipients, attachments (port of op_msg.c).

use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;

use crate::error::{err, Result};
use crate::ltp::{value_i64, value_to_utf8, Pc, Tc};
use crate::ndb::{Node, Pst, NID_ATTACH_TBL, NID_RECIP_TBL, NID_ROOT};
use crate::types::*;
use crate::util::{ansi_to_utf8, filetime_to_iso, lzfu, stricmp_utf8, utf16_to_utf8};

pub(crate) const NID_TYPE_MASK: u32 = 0x1F;

/// Outlook stores "\x01\x01"-style prefix control characters: "\x01" plus one more character are removed.
pub(crate) fn strip_subject_prefix(s: &mut String) {
    if s.len() < 2 || !s.starts_with('\u{1}') {
        return;
    }
    let mut it = s.char_indices();
    it.next();
    let cut = match it.next() {
        Some((i, c)) => i + c.len_utf8(),
        None => s.len(),
    };
    s.drain(..cut);
}

/// Text of a table cell ("" when absent or not a string).
fn cell_str(tc: &Tc, p: &Pst, row: &[u8], col: Option<usize>, cp: u32, subject: bool) -> String {
    match tc.cell_str(p, row, col, cp) {
        Some(mut s) => {
            if subject {
                strip_subject_prefix(&mut s);
            }
            s
        }
        None => String::new(),
    }
}

/// (value, present): a property as an integer, `dflt` when absent / unresolvable.
pub(crate) fn pc_i32(pc: &Pc, p: &Pst, pid: u16, dflt: i64) -> (i64, bool) {
    match pc.value(p, pid) {
        Some((t, d)) => (value_i64(t, &d, dflt), true),
        None => (dflt, false),
    }
}

impl Pst {
    fn table_rows(&self, nid: u32) -> Option<usize> {
        let n = self.node_get(nid).ok()?;
        Tc::open(self, &n).ok().map(|tc| tc.nrows())
    }

    fn folder_fill(&self, nid: u32) -> Result<FolderInfo> {
        let n = self.node_get(nid)?;
        let pc = Pc::open(self, &n)?;
        let parent = self.nbt_find(nid).map_or(0, |e| e.parent);
        let name = match pc.str(self, 0x3001, 0) {
            Some(s) if !s.is_empty() => s,
            _ => "(unnamed)".to_string(),
        };
        let content_count = pc_i32(&pc, self, 0x3602, 0).0 as i32;
        let unread_count = pc_i32(&pc, self, 0x3603, 0).0 as i32;
        let (mut v, present) = pc_i32(&pc, self, 0x360A, 0);
        if !present {
            v = (self.table_rows((nid & !NID_TYPE_MASK) | 0x0D).unwrap_or(0) > 0) as i64;
        }
        Ok(FolderInfo { nid, parent, name, content_count, unread_count, has_subfolders: v != 0 })
    }

    /// Children of folder `parent`, sorted case-insensitively by name (then NID). Damaged children are skipped.
    pub fn folder_children(&self, parent: u32) -> Result<Vec<FolderInfo>> {
        let mut out = Vec::new();
        if let Ok(n) = self.node_get((parent & !NID_TYPE_MASK) | 0x0D) {
            let tc = Tc::open(self, &n)?;
            for &rid in &tc.rowid {
                if let Ok(fi) = self.folder_fill(rid) {
                    out.push(fi);
                }
            }
        }
        out.sort_by(|a, b| stricmp_utf8(&a.name, &b.name).then(a.nid.cmp(&b.nid)));
        Ok(out)
    }

    pub fn folder_info(&self, nid: u32) -> Result<FolderInfo> {
        self.folder_fill(nid)
    }

    /// "Inbox/Projects" style path below `start` (0 = root folder); case-insensitive.
    pub fn folder_find(&self, start: u32, path: &str) -> Result<u32> {
        let mut cur = if start != 0 { start } else { NID_ROOT };
        for part in path.split('/').filter(|s| !s.is_empty()) {
            let kids = self.folder_children(cur)?;
            match kids.iter().find(|k| stricmp_utf8(&k.name, part).is_eq()) {
                Some(k) => cur = k.nid,
                None => return Err(err!(NotFound, "folder not found: {part}")),
            }
        }
        Ok(cur)
    }

    /// PidTagFlagStatus from the message itself: for contents tables without that column (tables built from the PST template, as
    /// in files this engine creates), where a flag set on the message would otherwise not show in the list.
    fn msg_flag_status(&self, nid: u32) -> i32 {
        let Ok(n) = self.node_get(nid) else { return 0 };
        let Ok(pc) = Pc::open(self, &n) else { return 0 };
        pc.i64(self, 0x1090, 0) as i32
    }

    /// Rows of a folder's contents table (type 0x0E) or associated contents table (type 0x0F, hidden FAI messages).
    fn table_messages(&self, table_nid: u32) -> Result<Vec<MsgRow>> {
        let mut out = Vec::new();
        let Ok(n) = self.node_get(table_nid) else { return Ok(out) };
        let tc = Tc::open(self, &n)?;
        let c = |pid| tc.col(pid);
        let (c_subj, c_from, c_from2, c_to, c_cc, c_sent, c_recv, c_flags, c_size, c_imp, c_att, c_topic, c_cls, c_flag) = (
            c(0x0037),
            c(0x0C1A),
            c(0x0042),
            c(0x0E04),
            c(0x0E03),
            c(0x0039),
            c(0x0E06),
            c(0x0E07),
            c(0x0E08),
            c(0x0017),
            c(0x0E1B),
            c(0x0070),
            c(0x001A),
            c(0x1090),
        );
        for i in 0..tc.nrows() {
            let Some(row) = tc.row(i) else { continue };
            let flags = tc.cell_i64(self, row, c_flags, 0) as u32;
            let sent = tc.cell_i64(self, row, c_sent, 0);
            let received = tc.cell_i64(self, row, c_recv, 0);
            let mut sender = cell_str(&tc, self, row, c_from, 0, false);
            if sender.is_empty() {
                sender = cell_str(&tc, self, row, c_from2, 0, false);
            }
            let to = cell_str(&tc, self, row, c_to, 0, false);
            if sender.is_empty() {
                sender = to.clone();
            }
            out.push(MsgRow {
                nid: tc.rowid[i],
                flags,
                is_read: flags & MSGFLAG_READ != 0,
                is_unsent: flags & MSGFLAG_UNSENT != 0,
                sent,
                sent_iso: filetime_to_iso(sent),
                received,
                received_iso: filetime_to_iso(received),
                size: tc.cell_i64(self, row, c_size, 0),
                importance: tc.cell_i64(self, row, c_imp, 1) as i32,
                has_attachments: flags & MSGFLAG_HASATTACH != 0 || tc.cell_i64(self, row, c_att, 0) != 0,
                subject: cell_str(&tc, self, row, c_subj, 0, true),
                sender,
                to,
                cc: cell_str(&tc, self, row, c_cc, 0, false),
                topic: cell_str(&tc, self, row, c_topic, 0, false),
                message_class: cell_str(&tc, self, row, c_cls, 0, false),
                flag_status: if c_flag.is_some() { tc.cell_i64(self, row, c_flag, 0) as i32 } else { self.msg_flag_status(tc.rowid[i]) },
            });
        }
        Ok(out)
    }

    /// One row per message of the folder, from its contents table.
    pub fn messages(&self, folder: u32) -> Result<Vec<MsgRow>> {
        self.table_messages((folder & !NID_TYPE_MASK) | 0x0E)
    }

    /// Fast unread message NID scan reading only `PidTagMessageFlags` (`0x0E07`) from the folder's
    /// contents table without opening individual message nodes or allocating strings.
    pub fn unread_nids(&self, folder: u32) -> Result<Vec<u32>> {
        let mut out = Vec::new();
        let Ok(n) = self.node_get((folder & !NID_TYPE_MASK) | 0x0E) else {
            return Ok(out);
        };
        let tc = Tc::open(self, &n)?;
        let c_flags = tc.col(0x0E07);
        for i in 0..tc.nrows() {
            let Some(row) = tc.row(i) else { continue };
            let flags = tc.cell_i64(self, row, c_flags, 0) as u32;
            if flags & MSGFLAG_READ == 0 {
                out.push(tc.rowid[i]);
            }
        }
        Ok(out)
    }

    /// The folder's hidden associated ("FAI") messages: views, rules, the Junk E-mail Rule.
    pub fn assoc_messages(&self, folder: u32) -> Result<Vec<MsgRow>> {
        self.table_messages((folder & !NID_TYPE_MASK) | 0x0F)
    }

    pub fn open_message(&self, nid: u32) -> Result<Message<'_>> {
        let n = self.node_get(nid)?;
        let pc = Pc::open(self, &n)?;
        let (mut cp, _) = pc_i32(&pc, self, 0x3FFD, 0);
        if cp == 0 {
            cp = pc_i32(&pc, self, 0x3FDE, 0).0;
        }
        Ok(Message {
            p: self,
            nid,
            pc,
            cp: cp as u32,
            strs: RefCell::new(HashMap::new()),
            bodies: Default::default(),
            text: OnceCell::new(),
            html: OnceCell::new(),
            atts: OnceCell::new(),
        })
    }
}

/// An open message. Reads go through the PST handle it borrows.
pub struct Message<'a> {
    p: &'a Pst,
    nid: u32,
    pc: Pc,
    cp: u32,
    strs: RefCell<HashMap<u16, Option<String>>>,
    bodies: [OnceCell<Option<Vec<u8>>>; 3],
    text: OnceCell<Option<String>>,
    html: OnceCell<Option<String>>,
    atts: OnceCell<Result<AttList>>,
}

/// (attachment NID, its property context when it could be read).
type AttList = Vec<(u32, Option<Pc>)>;

impl<'a> Message<'a> {
    pub fn nid(&self) -> u32 {
        self.nid
    }

    /// Property as UTF-8 text (string properties; None otherwise). The subject prefix characters are removed for PID_SUBJECT.
    pub fn str_prop(&self, pid: u16) -> Option<String> {
        if let Some(s) = self.strs.borrow().get(&pid) {
            return s.clone();
        }
        let mut s = self.pc.str(self.p, pid, self.cp);
        if pid == PID_SUBJECT {
            if let Some(s) = s.as_mut() {
                strip_subject_prefix(s);
            }
        }
        self.strs.borrow_mut().insert(pid, s.clone());
        s
    }

    /// Raw property bytes and MAPI type.
    pub fn raw_prop(&self, pid: u16) -> Result<RawProperty> {
        let pr = *self.pc.find(pid).ok_or_else(|| err!(NotFound, "property 0x{pid:04x} not present"))?;
        let d = self.pc.resolve(self.p, &pr)?;
        Ok(RawProperty { ptype: pr.ptype, data: d.into_owned() })
    }

    /// int16 / int32 / int64 / bool / FILETIME property.
    pub fn i64_prop(&self, pid: u16, dflt: i64) -> i64 {
        pc_i32(&self.pc, self.p, pid, dflt).0
    }

    /// Bit mask: 1 << 0 text, 1 << 1 HTML, 1 << 2 RTF for each body present.
    pub fn available_bodies(&self) -> u32 {
        let mut r = 0;
        if self.pc.find(PID_BODY_TEXT).is_some() {
            r |= 1;
        }
        if self.pc.find(PID_BODY_HTML).is_some() {
            r |= 2;
        }
        if self.pc.find(PID_BODY_RTF).is_some() {
            r |= 4;
        }
        r
    }

    pub fn subject(&self) -> String {
        self.str_prop(PID_SUBJECT).unwrap_or_default()
    }
    pub fn sender_name(&self) -> String {
        self.str_prop(PID_SENDER_NAME).or_else(|| self.str_prop(PID_SENT_NAME)).unwrap_or_default()
    }
    pub fn sender_email(&self) -> String {
        self.str_prop(PID_SENDER_SMTP).or_else(|| self.str_prop(PID_SENDER_EMAIL)).unwrap_or_default()
    }
    pub fn to(&self) -> String {
        self.str_prop(PID_TO).unwrap_or_default()
    }
    pub fn cc(&self) -> String {
        self.str_prop(PID_CC).unwrap_or_default()
    }
    pub fn bcc(&self) -> String {
        self.str_prop(PID_BCC).unwrap_or_default()
    }
    pub fn transport_headers(&self) -> Option<String> {
        self.str_prop(PID_TRANSPORT_HDRS)
    }
    pub fn message_class(&self) -> String {
        self.str_prop(PID_CLASS).unwrap_or_default()
    }
    pub fn topic(&self) -> String {
        self.str_prop(PID_TOPIC).unwrap_or_default()
    }
    pub fn sent(&self) -> i64 {
        self.i64_prop(PID_SENT, 0)
    }
    pub fn received(&self) -> i64 {
        self.i64_prop(PID_RECEIVED, 0)
    }

    /// Body as bytes: text / HTML as UTF-8, RTF decompressed. None when that body is absent.
    pub fn raw_body(&self, kind: BodyKind) -> Option<Vec<u8>> {
        let k = kind as usize;
        self.bodies[k]
            .get_or_init(|| {
                let pid = match kind {
                    BodyKind::Text => PID_BODY_TEXT,
                    BodyKind::Html => PID_BODY_HTML,
                    BodyKind::Rtf => PID_BODY_RTF,
                };
                let (pt, d) = self.pc.value(self.p, pid)?;
                match kind {
                    BodyKind::Text => {
                        Some(value_to_utf8(pt, &d, self.cp).unwrap_or_else(|| ansi_to_utf8(&d, self.cp)).into_bytes())
                    }
                    BodyKind::Html => {
                        if pt == 0x1F {
                            Some(utf16_to_utf8(&d).into_bytes())
                        } else {
                            let (cp, _) = pc_i32(&self.pc, self.p, 0x3FDE, 0);
                            Some(ansi_to_utf8(&d, if cp != 0 { cp as u32 } else { self.cp }).into_bytes())
                        }
                    }
                    BodyKind::Rtf => lzfu(&d).ok(),
                }
            })
            .clone()
    }

    /// Plain text for display / indexing: the text body, else the HTML body without tags, else the RTF body without formatting.
    pub fn text_body(&self) -> Option<String> {
        self.text
            .get_or_init(|| {
                if let Some(b) = self.raw_body(BodyKind::Text).filter(|b| !b.is_empty()) {
                    return Some(String::from_utf8_lossy(&b).into_owned());
                }
                if let Some(b) = self.raw_body(BodyKind::Html).filter(|b| !b.is_empty()) {
                    if let Ok(t) = crate::rtf::html_to_text(&b) {
                        return Some(t);
                    }
                }
                if let Some(b) = self.raw_body(BodyKind::Rtf).filter(|b| !b.is_empty()) {
                    if let Ok(t) = crate::rtf::rtf_to_text(&b) {
                        return Some(t);
                    }
                }
                None
            })
            .clone()
    }

    /// HTML for display: the HTML body, else the RTF body converted to a complete HTML page.
    pub fn html_body(&self) -> Option<String> {
        self.html
            .get_or_init(|| {
                if let Some(b) = self.raw_body(BodyKind::Html).filter(|b| !b.is_empty()) {
                    return Some(String::from_utf8_lossy(&b).into_owned());
                }
                if let Some(b) = self.raw_body(BodyKind::Rtf).filter(|b| !b.is_empty()) {
                    if let Ok(t) = crate::rtf::rtf_to_html(&b) {
                        return Some(t);
                    }
                }
                None
            })
            .clone()
    }

    pub fn recipients(&self) -> Result<Vec<Recipient>> {
        let mut out = Vec::new();
        let Some(s) = self.pc.heap.subs(self.p).find(NID_RECIP_TBL).copied() else { return Ok(out) };
        let tc = Tc::open(self.p, &Node { nid: s.nid, bd: s.bd, bs: s.bs })?;
        let (c_name, c_smtp, c_addr, c_type) = (tc.col(0x3001), tc.col(0x39FE), tc.col(0x3003), tc.col(0x0C15));
        for i in 0..tc.nrows() {
            let Some(row) = tc.row(i) else { continue };
            let name = cell_str(&tc, self.p, row, c_name, self.cp, false);
            let mut email = cell_str(&tc, self.p, row, c_smtp, self.cp, false);
            if email.is_empty() {
                email = cell_str(&tc, self.p, row, c_addr, self.cp, false);
            }
            out.push(Recipient { name, email, kind: tc.cell_i64(self.p, row, c_type, 0) as i32 });
        }
        Ok(out)
    }

    /// (NID, property context) of each attachment row that has a subnode; the PC is None when it cannot be opened.
    fn att_list(&self) -> Result<&Vec<(u32, Option<Pc>)>> {
        self.atts
            .get_or_init(|| {
                let subs = self.pc.heap.subs(self.p);
                let Some(s) = subs.find(NID_ATTACH_TBL).copied() else { return Ok(Vec::new()) };
                let tc = Tc::open(self.p, &Node { nid: s.nid, bd: s.bd, bs: s.bs })?;
                Ok(tc
                    .rowid
                    .iter()
                    .filter_map(|&rid| {
                        let s = subs.find(rid)?;
                        Some((rid, Pc::open(self.p, &Node { nid: s.nid, bd: s.bd, bs: s.bs }).ok()))
                    })
                    .collect())
            })
            .as_ref()
            .map_err(|e| e.clone())
    }

    pub fn attachments(&self) -> Result<Vec<AttachmentInfo>> {
        let mut out = Vec::new();
        for (i, (nid, pc)) in self.att_list()?.iter().enumerate() {
            let Some(pc) = pc else { continue };
            let s = |pid| pc.str(self.p, pid, self.cp);
            let filename = s(0x3707)
                .filter(|x| !x.is_empty())
                .or_else(|| s(0x3704).filter(|x| !x.is_empty()))
                .or_else(|| s(0x3001).filter(|x| !x.is_empty()))
                .unwrap_or_else(|| "attachment".to_string());
            let mime = s(0x370E).unwrap_or_default();
            let cid = s(0x3712).unwrap_or_default();
            let method = pc_i32(pc, self.p, 0x3705, 0).0 as i32;
            let hidden = pc_i32(pc, self.p, 0x7FFE, 0).0 != 0;
            let (mut size, present) = pc_i32(pc, self.p, 0x0E20, 0);
            if !present {
                size = pc.value(self.p, 0x3701).map_or(0, |(_, d)| d.len() as i64);
            }
            out.push(AttachmentInfo { index: i as u32, nid: *nid, filename, mime, cid, size, method, hidden });
        }
        Ok(out)
    }

    pub fn attachment_data(&self, index: u32) -> Result<Vec<u8>> {
        let list = self.att_list()?;
        let pc = list
            .get(index as usize)
            .and_then(|(_, pc)| pc.as_ref())
            .ok_or_else(|| err!(NotFound, "attachment {index} not found"))?;
        let Some(pr) = pc.find(0x3701).copied() else { return Ok(Vec::new()) };
        Ok(pc.resolve(self.p, &pr)?.into_owned())
    }
}

#[cfg(test)]
mod diag {
    //! Diagnostic (ignored): `DIAG_PST=<file> DIAG_NID=<message nid hex> cargo test -p openpst-rs --lib diag -- --ignored --nocapture`
    //! prints the message's attachment table, each cell next to the attachment object's own value. `DIAG_FIND=<pst>` also lists the
    //! messages with the same subject in that file and prints theirs.
    use super::*;

    /// `DIAG_PST=<file> DIAG_RAW=<node nid hex>`: prints the node's data blocks as hex.
    #[test]
    #[ignore]
    fn raw_node() {
        let (Ok(f), Ok(n)) = (std::env::var("DIAG_PST"), std::env::var("DIAG_RAW")) else { return };
        let p = Pst::open(&f, false).unwrap();
        let nid = u32::from_str_radix(n.trim_start_matches("0x"), 16).unwrap();
        let nd = p.node_get(nid).unwrap();
        println!("node 0x{nid:x} bd 0x{:x} bs 0x{:x}", nd.bd, nd.bs);
        for b in p.blocks_load(nd.bd).unwrap() {
            println!("block {} bytes", b.len());
            for c in b.chunks(16) {
                println!("  {}", c.iter().map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(" "));
            }
        }
    }

    fn dump(p: &Pst, nid: u32) {
        let m = p.open_message(nid).unwrap();
        println!("== 0x{nid:x} {:?}", m.subject());
        let subs = m.pc.heap.subs(p);
        let Some(s) = subs.find(NID_ATTACH_TBL).copied() else { return println!("  no attachment table") };
        let tc = Tc::open(p, &Node { nid: s.nid, bd: s.bd, bs: s.bs }).unwrap();
        println!("  columns: {}", tc.cols.iter().map(|c| format!("{:04x}/{:04x}", c.pid, c.ptype)).collect::<Vec<_>>().join(" "));
        for i in 0..tc.nrows() {
            let Some(row) = tc.row(i) else { continue };
            let rid = tc.rowid[i];
            let apc = subs.find(rid).map(|s| Pc::open(p, &Node { nid: s.nid, bd: s.bd, bs: s.bs }));
            println!("  row {i} rowid 0x{rid:x} sub {}", if apc.is_some() { "found" } else { "MISSING" });
            for (ci, c) in tc.cols.iter().enumerate() {
                let cell = tc.cell(p, row, Some(ci)).map(|(t, d)| format!("{t:04x}:{}", hex(&d)));
                let own = apc.as_ref().and_then(|r| r.as_ref().ok()).and_then(|pc| pc.value(p, c.pid)).map(|(t, d)| format!("{t:04x}:{}", hex(&d)));
                let mark = if cell != own { "  <-- differs" } else { "" };
                println!("    {:04x} row={:?} att={:?}{mark}", c.pid, cell, own);
                if !crate::ltp::is_fixed_type(c.ptype) && c.ibdata as usize + 4 <= row.len() {
                    let h = crate::util::u32le(row, c.ibdata as usize);
                    if h & 0x1F != 0 {
                        let ah = apc.as_ref().and_then(|r| r.as_ref().ok()).and_then(|pc| pc.props.iter().find(|x| x.pid == c.pid).map(|x| x.hnid));
                        println!("      DIAG-HNID row 0x{h:x} att {ah:x?}; table subs {:x?}; att subs {:x?}", tc.heap.subs(p).0.iter().map(|e| (e.nid, e.bd, e.bs)).collect::<Vec<_>>(), apc.as_ref().and_then(|r| r.as_ref().ok()).map(|pc| pc.heap.subs(p).0.iter().map(|e| (e.nid, e.bd, e.bs)).collect::<Vec<_>>()));
                    }
                }
            }
        }
    }

    fn hex(d: &[u8]) -> String {
        let s: String = d.iter().take(24).map(|b| format!("{b:02x}")).collect();
        if d.len() > 24 { format!("{s}..({} bytes)", d.len()) } else { s }
    }

    fn walk(p: &Pst, f: u32, subj: &str, out: &mut Vec<u32>) {
        if let Ok(rows) = p.messages(f) {
            out.extend(rows.iter().filter(|r| r.subject == subj).map(|r| r.nid));
        }
        for k in p.folder_children(f).unwrap_or_default() {
            walk(p, k.nid, subj, out);
        }
    }

    #[test]
    #[ignore = "diagnostic; needs DIAG_PST and DIAG_NID"]
    fn attachment_table() {
        let p = Pst::open(std::env::var("DIAG_PST").unwrap(), false).unwrap();
        let nid = u32::from_str_radix(std::env::var("DIAG_NID").unwrap().trim_start_matches("0x"), 16).unwrap();
        dump(&p, nid);
        if let Ok(src) = std::env::var("DIAG_FIND") {
            let subj = p.open_message(nid).unwrap().subject();
            let q = Pst::open(&src, false).unwrap();
            let mut v = Vec::new();
            walk(&q, q.root_folder(), &subj, &mut v);
            println!("== {} message(s) with that subject in {src}", v.len());
            for n in v {
                dump(&q, n);
            }
        }
    }
}
