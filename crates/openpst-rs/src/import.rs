//! Builds a new message from plain fields (subject, addresses, bodies, recipients, attachments) and files it into a folder (port of op_import.c):
//! the message node, its row in the folder's contents table, the folder counts and the message index.

use crate::edit::{PcProps, TcCol, Tctx, WSub};
use crate::error::{bail, Result};
use crate::ops::{md5, row_conv_key, row_fill_missing, upper16, Ops};
use crate::platform;
use crate::types::{ImportAttachment, ImportMessage};
use crate::util::{u32le, wr32};
use crate::wr::{Opw, BIGDISPLAY, BLOCKMAX};

/// values larger than this live in a subnode, not in the property heap
const BIG_VALUE: usize = 3000;
const NID_RECIP_TBL: u32 = 0x692;
const NID_ATTACH_TBL: u32 = 0x671;

fn test_hook(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| !v.is_empty())
}

/// The current time as a FILETIME (`OPST_TEST_NOW` = Unix seconds pins it for the differential tests).
pub(crate) fn now_filetime() -> i64 {
    let secs = std::env::var("OPST_TEST_NOW").ok().and_then(|v| v.trim().parse::<i64>().ok()).unwrap_or_else(|| {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
    });
    secs * 10_000_000 + 116_444_736_000_000_000
}

pub(crate) fn u16s(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
}

fn next_local(w: &mut Opw, t: u32) -> u32 {
    let at = 44 + 4 * t as usize;
    let idx = u32le(&w.hdr, at).wrapping_add(1);
    if !test_hook("OPST_TEST_BAD_NIDCOUNTER") {
        wr32(&mut w.hdr, at, idx); // test hook: leave the counter behind, as the first version did
    }
    (idx << 5) | t
}

#[derive(Default)]
struct SubList {
    e: Vec<WSub>,
    ext_bytes: usize,
}

fn p_i32(p: &mut PcProps, pid: u16, v: i32) {
    p.set(pid, 3, &v.to_le_bytes());
}
fn p_bool(p: &mut PcProps, pid: u16, v: bool) {
    p.set(pid, 0x0B, &[u8::from(v)]);
}
fn p_time(p: &mut PcProps, pid: u16, v: i64) {
    p.set(pid, 0x40, &v.to_le_bytes());
}
fn p_str(p: &mut PcProps, pid: u16, s: &str) {
    p.set(pid, 0x1F, &u16s(s));
}

/// Stores `data` as a data tree and makes the property a reference to a new subnode.
fn p_ext(w: &mut Opw, subs: &mut SubList, p: &mut PcProps, pid: u16, ptype: u16, data: &[u8]) -> Result<()> {
    let nid = next_local(w, 0x1F);
    subs.ext_bytes += data.len();
    let parts: Vec<&[u8]> = data.chunks(BLOCKMAX).collect();
    let top = w.put_block_slices(&parts)?;
    subs.e.push(WSub { nid, bd: top, bs: 0 });
    p.set(pid, ptype, &[]);
    p.find_mut(pid).expect("just set").ext_nid = nid;
    Ok(())
}

/// String value, in the heap when small and in a subnode when large.
fn p_str_big(w: &mut Opw, subs: &mut SubList, p: &mut PcProps, pid: u16, s: &str) -> Result<()> {
    let b = u16s(s);
    let limit = if pid == 0x0E03 || pid == 0x0E04 { BIGDISPLAY } else { BIG_VALUE };
    if b.len() > limit {
        p_ext(w, subs, p, pid, 0x1F, &b)
    } else {
        p.set(pid, 0x1F, &b);
        Ok(())
    }
}

/// One-off entry id: flags, provider GUID, version/flags 0x8000 (Unicode), then display name, address type and address as UTF-16 strings.
fn one_off_entry_id(name: &str, email: &str) -> Vec<u8> {
    const GUID: [u8; 16] = [0x81, 0x2B, 0x1F, 0xA4, 0xBE, 0xA3, 0x10, 0x19, 0x9D, 0x6E, 0x00, 0xDD, 0x01, 0x0F, 0x54, 0x02];
    let mut out = vec![0u8; 4];
    out.extend_from_slice(&GUID);
    out.extend_from_slice(&[0, 0, 0x00, 0x80]);
    out.extend(u16s(if name.is_empty() { email } else { name }));
    out.extend_from_slice(&[0, 0]);
    out.extend(u16s("SMTP"));
    out.extend_from_slice(&[0, 0]);
    out.extend(u16s(email));
    out.extend_from_slice(&[0, 0]);
    out
}

/// "SMTP:ADDRESS" in upper case plus a NUL: the search key of an SMTP address.
fn search_key(email: &str) -> Vec<u8> {
    let mut out = b"SMTP:".to_vec();
    out.extend(email.bytes().map(|c| c.to_ascii_uppercase()));
    out.push(0);
    out
}

fn topic_guid(topic: &str) -> [u8; 16] {
    let mut b = u16s(topic);
    let mut i = 0;
    while i + 1 < b.len() {
        let u = upper16(u16::from_le_bytes([b[i], b[i + 1]]));
        b[i..i + 2].copy_from_slice(&u.to_le_bytes());
        i += 2;
    }
    md5(&b)
}

fn has_prefix_ci(s: &str, pre: &str) -> bool {
    s.len() >= pre.len() && s.as_bytes()[..pre.len()].iter().zip(pre.bytes()).all(|(a, b)| a.to_ascii_lowercase() == b)
}

/// The conversation topic: the subject without any leading RE: / FW: / FWD: markers.
fn normalized_subject(mut s: &str) -> &str {
    loop {
        s = s.trim_start_matches(' ');
        if has_prefix_ci(s, "re:") || has_prefix_ci(s, "fw:") {
            s = &s[3..];
        } else if has_prefix_ci(s, "fwd:") {
            s = &s[4..];
        } else {
            break;
        }
    }
    s.trim_start_matches(' ')
}

fn cut_chars(s: &str, maxchars: usize) -> &str {
    match s.char_indices().nth(maxchars) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

fn table_new(cols: &[(u16, u16, u16, u8, u8)], rgib: [u16; 4]) -> Tctx {
    Tctx {
        cols: cols.iter().map(|&(pid, ptype, ibd, cbd, ibit)| TcCol { pid, ptype, ibd, cbd, ibit }).collect(),
        rgib,
        ..Default::default()
    }
}
fn cell(t: &mut Tctx, row: usize, pid: u16, d: &[u8]) {
    if let Some(c) = t.col(pid) {
        t.set_cell(row, c, d);
    }
}
fn cell_i32(t: &mut Tctx, row: usize, pid: u16, v: i32) {
    cell(t, row, pid, &v.to_le_bytes());
}
fn cell_str(t: &mut Tctx, row: usize, pid: u16, s: &str) {
    cell(t, row, pid, &u16s(s));
}

const RECIP_COLS: [(u16, u16, u16, u8, u8); 18] = [
    (0x0C15, 3, 24, 4, 7),
    (0x0E0F, 0xB, 64, 1, 2),
    (0x0FF9, 0x102, 32, 4, 9),
    (0x0FFE, 3, 36, 4, 10),
    (0x0FFF, 0x102, 16, 4, 5),
    (0x3001, 0x1F, 20, 4, 6),
    (0x3002, 0x1F, 8, 4, 3),
    (0x3003, 0x1F, 12, 4, 4),
    (0x300B, 0x102, 28, 4, 8),
    (0x3900, 3, 40, 4, 11),
    (0x39FE, 0x1F, 48, 4, 14),
    (0x39FF, 0x1F, 44, 4, 13),
    (0x3A20, 0x1F, 52, 4, 15),
    (0x3A40, 0xB, 65, 1, 12),
    (0x5FF7, 0x102, 56, 4, 16),
    (0x5FFD, 3, 60, 4, 17),
    (0x67F2, 3, 0, 4, 0),
    (0x67F3, 3, 4, 4, 1),
];
const ATTACH_COLS: [(u16, u16, u16, u8, u8); 6] =
    [(0x0E20, 3, 12, 4, 3), (0x3704, 0x1F, 20, 4, 5), (0x3705, 3, 16, 4, 4), (0x370B, 3, 8, 4, 2), (0x67F2, 3, 0, 4, 0), (0x67F3, 3, 4, 4, 1)];

/// Stores a built table as the data of a subnode. Returns (bd, bs, stored bytes).
fn table_store(w: &mut Opw, t: &Tctx) -> Result<(u64, u64, usize)> {
    let (heap, rows, rows_nid, bigs) = crate::edit::tc_build_ex(t, Some(w))?;
    let mut bytes: usize = heap.iter().map(|b| b.len()).sum();
    bytes += rows.iter().map(|b| b.len()).sum::<usize>();
    bytes += bigs.iter().map(|b| b.p.len()).sum::<usize>();
    let mut ns = Vec::new();
    let bd = w.put_blocks(&heap)?;
    if !rows.is_empty() {
        let top = w.put_blocks(&rows)?;
        ns.push(WSub { nid: rows_nid, bd: top, bs: 0 });
    }
    if !bigs.is_empty() {
        ns.extend(w.tcbig_put(&bigs)?);
    }
    let mut bs = 0;
    if !ns.is_empty() {
        ns.sort_by_key(|x| x.nid);
        bs = w.put_subnodes(&ns)?;
    }
    Ok((bd, bs, bytes))
}

fn extension_of(name: &str) -> &str {
    name.rfind('.').map_or("", |i| &name[i..])
}

impl Ops {
    fn build_recipient_table(&mut self, m: &ImportMessage<'_>) -> Result<(u64, u64, usize)> {
        let mut t = table_new(&RECIP_COLS, [64, 64, 66, 69]);
        for (i, r) in m.recipients.iter().enumerate() {
            let email = r.email;
            let name = if r.name.is_empty() { email } else { r.name };
            t.add_row(0x1000 + i as u32);
            let eid = one_off_entry_id(name, email);
            let key = search_key(email);
            let mut rec = [0u8; 16];
            platform::random(&mut rec)?;
            cell_i32(&mut t, i, 0x0C15, if (1..=3).contains(&r.kind) { r.kind } else { 1 });
            cell(&mut t, i, 0x0E0F, &[1]);
            cell(&mut t, i, 0x0FF9, &rec);
            cell_i32(&mut t, i, 0x0FFE, 6);
            cell(&mut t, i, 0x0FFF, &eid);
            cell_str(&mut t, i, 0x3001, name);
            cell_str(&mut t, i, 0x3002, "SMTP");
            cell_str(&mut t, i, 0x3003, email);
            cell(&mut t, i, 0x300B, &key);
            cell_i32(&mut t, i, 0x3900, 0);
            cell_str(&mut t, i, 0x39FE, email);
            cell_str(&mut t, i, 0x39FF, name);
            cell_str(&mut t, i, 0x3A20, name);
            cell(&mut t, i, 0x3A40, &[0]);
            cell(&mut t, i, 0x5FF7, &eid);
            cell_i32(&mut t, i, 0x5FFD, 1);
            cell_i32(&mut t, i, 0x67F2, (0x1000 + i) as i32);
            let rv = self.next_row_ver();
            cell_i32(&mut t, i, 0x67F3, rv as i32);
        }
        table_store(&mut self.w, &t)
    }

    fn build_attachment_table(&mut self, m: &ImportMessage<'_>, att_nids: &[u32], att_sizes: &[i32]) -> Result<(u64, u64, usize)> {
        let mut t = table_new(&ATTACH_COLS, [24, 24, 24, 25]);
        for (i, a) in m.attachments.iter().enumerate() {
            t.add_row(att_nids[i]);
            cell_i32(&mut t, i, 0x0E20, att_sizes[i]);
            cell_str(&mut t, i, 0x3704, if a.filename.is_empty() { "attachment" } else { a.filename });
            cell_i32(&mut t, i, 0x3705, 1);
            cell_i32(&mut t, i, 0x370B, -1);
            cell_i32(&mut t, i, 0x67F2, att_nids[i] as i32);
            let rv = self.next_row_ver();
            cell_i32(&mut t, i, 0x67F3, rv as i32);
        }
        table_store(&mut self.w, &t)
    }

    fn build_attachment(&mut self, a: &ImportAttachment<'_>, now: i64) -> Result<(u64, u64, i32)> {
        let w = &mut self.w;
        let mut p = PcProps::default();
        let mut own = SubList::default();
        let name = if a.filename.is_empty() { "attachment" } else { a.filename };
        let modified = if a.modified != 0 { a.modified } else { now };
        p_i32(&mut p, 0x0E20, 0); // the real size is set below
        p_str(&mut p, 0x3001, name);
        p_time(&mut p, 0x3007, modified);
        p_time(&mut p, 0x3008, modified);
        if a.data.len() > BIG_VALUE {
            p_ext(w, &mut own, &mut p, 0x3701, 0x102, a.data)?;
        } else {
            p.set(0x3701, 0x102, a.data);
        }
        p_str(&mut p, 0x3703, extension_of(name));
        p_str(&mut p, 0x3704, name);
        p_i32(&mut p, 0x3705, 1); // attach by value
        p_str(&mut p, 0x3707, name);
        p_i32(&mut p, 0x370B, -1);
        let cid = a.content_id.unwrap_or("");
        if let Some(mime) = a.mime.filter(|s| !s.is_empty()) {
            p_str(&mut p, 0x370E, mime);
        }
        if !cid.is_empty() {
            p_str(&mut p, 0x3712, cid);
        }
        p_i32(&mut p, 0x3714, if cid.is_empty() { 0 } else { 4 });
        p_bool(&mut p, 0x7FFE, a.hidden);
        let mut total = a.data.len();
        total += p.0.iter().filter(|x| x.pid != 0x3701).map(|x| x.v.len()).sum::<usize>();
        if test_hook("OPST_TEST_BAD_ATTSIZE") {
            total += 1024; // test hook: the first version padded the size
        }
        let size = total as i32;
        p_i32(&mut p, 0x0E20, size);
        let hb = crate::edit::pc_build(&p)?;
        let bd = w.put_blocks(&hb)?;
        let bs = w.put_subnodes(&own.e)?;
        Ok((bd, bs, size))
    }

    /// Builds one message and adds its row to `dtc`; returns (nid, message-index key or 0).
    fn import_one(&mut self, folder: u32, dtc: &mut Tctx, m: &ImportMessage<'_>) -> Result<(u32, u32)> {
        let now = now_filetime();
        let sent = if m.sent != 0 { m.sent } else if m.received != 0 { m.received } else { now };
        let recv = if m.received != 0 { m.received } else { sent };
        let subject = cut_chars(m.subject, 255);
        let cls = m.message_class.filter(|s| !s.is_empty()).unwrap_or("IPM.Note");
        let sname = cut_chars(if m.sender_name.is_empty() { m.sender_email } else { m.sender_name }, 255);
        let semail = m.sender_email;
        let imp = if (0..=2).contains(&m.importance) { m.importance } else { 1 };
        let natt = m.attachments.len();
        if natt > 250 || m.recipients.len() > 2000 {
            bail!(Arg, "too many attachments or recipients");
        }
        // display strings: "To", "Cc" and "Bcc" lists
        let (mut to, mut cc, mut bcc) = (String::new(), String::new(), String::new());
        for r in &m.recipients {
            let b = match r.kind {
                2 => &mut cc,
                3 => &mut bcc,
                _ => &mut to,
            };
            let nm = if r.name.is_empty() { r.email } else { r.name };
            if !b.is_empty() {
                b.push_str("; ");
            }
            b.push_str(nm);
        }
        let mut p = PcProps::default();
        let mut subs = SubList::default();
        let idx = u32le(&self.w.hdr, 44 + 4 * 4).wrapping_add(1);
        let nn = (idx << 5) | 4;
        let hasatt = natt > 0;
        let mut guid = [0u8; 16];
        let mut skey = [0u8; 16];
        platform::random(&mut guid)?;
        platform::random(&mut skey)?;
        // change key / source key: GUID + 6-byte counter; predecessor change list: length byte + change key
        let mut rk = [0u8; 22];
        rk[..16].copy_from_slice(&guid);
        let mut ctr = ((now / 10_000_000) as u64) & 0xFFFF_FFFF_FFFF;
        for i in (0..6).rev() {
            rk[16 + i] = ctr as u8;
            ctr >>= 8;
        }
        let mut pred = [0u8; 23];
        pred[0] = 22;
        pred[1..].copy_from_slice(&rk);
        // conversation index: 0x01, 5 bytes of the time, the topic's GUID
        let g2 = topic_guid(normalized_subject(subject));
        let mut conv = [0u8; 22];
        conv[0] = 1;
        let t5 = (now as u64) >> 24;
        for i in 0..5 {
            conv[1 + i] = (t5 >> (8 * (4 - i))) as u8;
        }
        conv[6..].copy_from_slice(&g2);
        let w = &mut self.w;
        p_str(&mut p, 0x001A, cls);
        p_i32(&mut p, 0x0017, imp);
        p_i32(&mut p, 0x0026, imp - 1);
        p_bool(&mut p, 0x0029, false);
        p_i32(&mut p, 0x0036, 0);
        p_str_big(w, &mut subs, &mut p, 0x0037, subject)?;
        p_time(&mut p, 0x0039, sent);
        p_str_big(w, &mut subs, &mut p, 0x0042, sname)?;
        p_str(&mut p, 0x0064, "SMTP");
        p_str_big(w, &mut subs, &mut p, 0x0065, semail)?;
        p_str_big(w, &mut subs, &mut p, 0x0070, normalized_subject(subject))?;
        p.set(0x0071, 0x102, &conv);
        p_bool(&mut p, 0x0C06, false);
        p_str_big(w, &mut subs, &mut p, 0x0C1A, sname)?;
        p_str(&mut p, 0x0C1E, "SMTP");
        p_str_big(w, &mut subs, &mut p, 0x0C1F, semail)?;
        if !bcc.is_empty() && !test_hook("OPST_TEST_NO_DISPLAYBCC") {
            p_str_big(w, &mut subs, &mut p, 0x0E02, &bcc)?;
        }
        if !cc.is_empty() {
            p_str_big(w, &mut subs, &mut p, 0x0E03, &cc)?; // an empty display-cc is not written (SCANPST removes it)
        }
        if !to.is_empty() {
            p_str_big(w, &mut subs, &mut p, 0x0E04, &to)?;
        }
        p_time(&mut p, 0x0E06, recv);
        p_i32(&mut p, 0x0E07, i32::from(m.read) | if hasatt { 0x10 } else { 0 });
        p_i32(&mut p, 0x1080, -1);
        p_time(&mut p, 0x3007, now);
        p_time(&mut p, 0x3008, now);
        p.set(0x300B, 0x102, &skey);
        p_i32(&mut p, 0x3FDE, 65001);
        p_i32(&mut p, 0x3FF1, 1033);
        p_i32(&mut p, 0x3FFD, 65001);
        p_str_big(w, &mut subs, &mut p, 0x5D01, semail)?;
        p_str_big(w, &mut subs, &mut p, 0x5D02, semail)?;
        p.set(0x65E0, 0x102, &rk);
        p.set(0x65E2, 0x102, &rk);
        p.set(0x65E3, 0x102, &pred);
        if let Some(mid) = m.message_id.filter(|s| !s.is_empty()) {
            p_str_big(w, &mut subs, &mut p, 0x1035, mid)?;
        }
        if !semail.is_empty() {
            let e1 = one_off_entry_id(sname, semail);
            let k1 = search_key(semail);
            p.set(0x0041, 0x102, &e1);
            p.set(0x0C19, 0x102, &e1);
            p.set(0x003B, 0x102, &k1);
            p.set(0x0C1D, 0x102, &k1);
        }
        if let Some(th) = m.transport_headers.filter(|s| !s.is_empty()) {
            p_str_big(w, &mut subs, &mut p, 0x007D, th)?;
        }
        if let Some(bt) = m.body_text.filter(|s| !s.is_empty()) {
            p_str_big(w, &mut subs, &mut p, 0x1000, bt)?;
        }
        if let Some(bh) = m.body_html.filter(|s| !s.is_empty()) {
            if bh.len() > BIG_VALUE {
                p_ext(w, &mut subs, &mut p, 0x1013, 0x102, bh.as_bytes())?;
            } else {
                p.set(0x1013, 0x102, bh.as_bytes());
            }
        }

        // subnodes: recipient table, attachment table, attachments
        let mut table_bytes = 0;
        let (rbd, rbs, tb) = self.build_recipient_table(m)?;
        table_bytes += tb;
        subs.e.push(WSub { nid: NID_RECIP_TBL, bd: rbd, bs: rbs });
        let mut att_nids = Vec::with_capacity(natt);
        let mut att_sizes = Vec::with_capacity(natt);
        for a in &m.attachments {
            let an = next_local(&mut self.w, 5);
            att_nids.push(an);
            let (abd, abs, sz) = self.build_attachment(a, now)?;
            att_sizes.push(sz);
            subs.e.push(WSub { nid: an, bd: abd, bs: abs });
        }
        if natt != 0 {
            let (tbd, tbs, tb) = self.build_attachment_table(m, &att_nids, &att_sizes)?;
            table_bytes += tb;
            subs.e.push(WSub { nid: NID_ATTACH_TBL, bd: tbd, bs: tbs });
        }
        // PidTagMessageSize placeholder: every property value of the message plus its attachments
        let mut total = subs.ext_bytes + table_bytes;
        total += p.0.iter().map(|x| x.v.len()).sum::<usize>();
        total += att_sizes.iter().map(|&s| s as usize).sum::<usize>();
        p_i32(&mut p, 0x0E08, if total + 4 > 0x7FFF_FFFF { 0x7FFF_FFFF } else { (total + 4) as i32 });
        let w = &mut self.w;
        let hb = crate::edit::pc_build(&p)?;
        let bd = w.put_blocks(&hb)?;
        let bs = w.put_subnodes(&subs.e)?;
        wr32(&mut w.hdr, 44 + 4 * 4, idx);
        w.node_put(nn, bd, bs, folder)?;
        // PidTagMessageSize as SCANPST computes it: the stored size of the message's data and subnode trees minus 40 bytes
        let mut real = 0u64;
        w.tree_bytes(bd, &mut real, 0)?;
        if bs != 0 {
            w.tree_bytes(bs, &mut real, 0)?;
        }
        if real > 40 {
            real -= 40;
        }
        real = real.min(0x7FFF_FFFF);
        self.set_i32(nn, 0x0E08, real as u32)?;
        p_i32(&mut p, 0x0E08, real as i32);

        // the row in the folder's contents table: every column the table has and the message has a value for
        let mut row = PcProps::default();
        for x in &p.0 {
            if x.ext_nid != 0 {
                continue; // large values are added below, from their source
            }
            if (x.ptype == 0x1F || x.ptype == 0x1E) && x.v.is_empty() && x.pid != 0x0037 && x.pid != 0x0042 && x.pid != 0x0070 {
                continue;
            }
            row.set(x.pid, x.ptype, &x.v);
        }
        for (pid, src) in [(0x0E03u16, &cc), (0x0E04, &to)] {
            if p.find(pid).is_some_and(|pp| pp.ext_nid != 0) {
                row.set(pid, 0x1F, &u16s(src));
            }
        }
        p_i32(&mut row, 0x67F2, nn as i32);
        let rv = self.next_row_ver();
        p_i32(&mut row, 0x67F3, rv as i32);
        p_bool(&mut row, 0x0E1B, hasatt);
        // row-only cells Outlook writes for every message: the message status and a 16-byte per-row key
        let no_rowcells = test_hook("OPST_TEST_NO_ROWCELLS");
        if !no_rowcells {
            p_i32(&mut row, 0x0E17, 0);
        }
        let mut rkey = [0u8; 16];
        platform::random(&mut rkey)?;
        rkey[7] = (rkey[7] & 0x0F) | 0x40; // a version-4 GUID, like Outlook's own
        rkey[8] = (rkey[8] & 0x3F) | 0x80;
        if !no_rowcells {
            row.set(0x3013, 0x102, &rkey);
        }
        // files that keep an ID map register each message there and carry the id, change number and version history in the row
        if dtc.col(0x0E30).is_some() && self.idmap()?.present {
            let mut g = [0u8; 16];
            platform::random(&mut g)?;
            self.idmap()?.add(&g, nn);
            row.set(0x0E30, 0x102, &g);
            row.set(0x0E33, 0x14, &self.w.bid_next_b.to_le_bytes());
            let mut g2 = [0u8; 16];
            platform::random(&mut g2)?;
            let mut vh = [0u8; 24];
            wr32(&mut vh, 0, 1);
            vh[4..20].copy_from_slice(&g2);
            wr32(&mut vh, 20, 1);
            row.set(0x0E34, 0x102, &vh);
        }
        dtc.add_by_pid(nn, &row)?;
        self.w.row_sync_conv_id(dtc, nn);
        if let Some(ri) = dtc.find(nn) {
            row_fill_missing(dtc, ri, &p, true);
        }
        let key = self.w.msg_conv_key(nn).unwrap_or(0);
        Ok((nn, key))
    }

    /// Files the messages into `folder` with one contents-table rewrite, one folder-count update and one message-index update.
    pub fn import_msgs(&mut self, folder: u32, msgs: &[ImportMessage<'_>]) -> Result<Vec<u32>> {
        if folder & 0x1F != 2 || self.w.node(folder).is_err() {
            bail!(Arg, "destination 0x{folder:x} is not a folder");
        }
        if msgs.is_empty() {
            return Ok(Vec::new());
        }
        let dtc_nid = (folder & !0x1F) | 0x0E;
        let mut dtc = self.w.load_tc(dtc_nid)?;
        let mut keys = Vec::with_capacity(msgs.len());
        let mut unread = 0;
        for m in msgs {
            keys.push(self.import_one(folder, &mut dtc, m)?);
            if !m.read {
                unread += 1;
            }
        }
        self.w.store_tc(dtc_nid, &mut dtc)?;
        self.counts(folder, msgs.len() as i32, unread)?;
        let mut all = Vec::new();
        for &(nid, key) in &keys {
            if key != 0 {
                all.push((key, nid)); // every imported message carries a conversation index
            }
            if let Some(k2) = row_conv_key(&dtc, nid) {
                if k2 != key {
                    all.push((k2, nid));
                }
            }
        }
        self.note_max_message_nid(&[], &[], &all)?;
        Ok(keys.into_iter().map(|k| k.0).collect())
    }
}
