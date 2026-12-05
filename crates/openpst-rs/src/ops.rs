//! Message operations (move / copy / delete / purge), folder counters, the ID map (node 0xC01) and Outlook's message index (node 0xE01)
//! (port of op_ops.c). All functions work inside one writer transaction (Pst::ops_begin ... Pst::ops_commit).

use crate::edit::{heap_append_item, heap_bth_insert, heap_bth_repoint, heap_bth_walk, heap_client, heap_find_record, heap_get, heap_grow_item,
                  heap_is_heap, heap_loc, heap_root, HBuild, Hb, PcProps, Tctx};
use crate::error::{bail, err, Kind, Result};
use crate::ndb::Pst;
use crate::platform;
use crate::util::{u16le, u32le, u64le, wr32};
use crate::wr::Opw;

fn zcrc32(p: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for &b in p {
        let mut x = (c ^ b as u32) & 0xFF;
        for _ in 0..8 {
            x = if x & 1 != 0 { (x >> 1) ^ 0xEDB8_8320 } else { x >> 1 };
        }
        c = x ^ (c >> 8);
    }
    c ^ 0xFFFF_FFFF
}

// ---- ID map ------------------------------------------------------------------------------------------------------------------------

#[derive(Default)]
pub(crate) struct IdMap {
    pub present: bool,
    /// sorted by GUID
    pub r: Vec<([u8; 16], u32)>,
    pub dirty: bool,
}

impl IdMap {
    pub fn lookup(&self, g: &[u8; 16]) -> Option<u32> {
        self.r.binary_search_by(|x| x.0.cmp(g)).ok().map(|i| self.r[i].1)
    }
    pub fn add(&mut self, g: &[u8; 16], nid: u32) {
        if !self.present {
            return;
        }
        match self.r.binary_search_by(|x| x.0.cmp(g)) {
            Ok(i) => self.r[i].1 = nid,
            Err(i) => self.r.insert(i, (*g, nid)),
        }
        self.dirty = true;
    }
    /// SCANPST convention for a deleted object: keep the record, set its NID to 0.
    pub fn zero_nid(&mut self, nid: u32) -> usize {
        if !self.present {
            return 0;
        }
        let mut n = 0;
        for x in self.r.iter_mut().filter(|x| x.1 == nid) {
            x.1 = 0;
            n += 1;
        }
        if n != 0 {
            self.dirty = true;
        }
        n
    }
}

pub(crate) struct IdxGroup {
    pub topic: Vec<u8>,
    pub nids: Vec<u32>,
}

/// One transaction with the operation helpers.
pub(crate) struct Ops {
    pub w: Opw,
    im: Option<IdMap>,
    /// NID of Deleted Items (0 = unknown)
    pub deleted: u32,
}

/// The row's 0x3013 (PidTagConversationId) as Outlook writes it: the GUID inside a valid conversation index, else MD5 of the upper-cased topic.
pub(crate) fn msg_conv_id(mp: &PcProps) -> Option<[u8; 16]> {
    let ci = mp.find(0x71)?;
    if ci.ext_nid != 0 || ci.v.is_empty() {
        return None;
    }
    if ci.v.len() >= 22 && ci.v[0] == 0x01 {
        let mut o = [0u8; 16];
        o.copy_from_slice(&ci.v[6..22]);
        return Some(o);
    }
    let tp = mp.find(0x0070)?;
    if tp.ext_nid != 0 || tp.ptype != 0x1F {
        return None;
    }
    let mut u = vec![0u8; tp.v.len() & !1];
    let mut i = 0;
    while i + 1 < tp.v.len() {
        let c = upper16(u16::from_le_bytes([tp.v[i], tp.v[i + 1]]));
        u[i..i + 2].copy_from_slice(&c.to_le_bytes());
        i += 2;
    }
    Some(md5(&u))
}

pub(crate) fn conv_key_of_guid(g: &[u8]) -> u32 {
    let mut h = 0u32;
    for (j, &b) in g.iter().take(16).enumerate() {
        h ^= (b as u32) << (15 - j);
    }
    0xFFFF_0000 ^ h
}

pub(crate) fn row_conv_key(tc: &Tctx, rowid: u32) -> Option<u32> {
    let ri = tc.find(rowid)?;
    let v = tc.cell(ri, 0x3013)?;
    (v.len() == 16).then(|| conv_key_of_guid(v))
}

pub(crate) fn upper16(c: u16) -> u16 {
    match c {
        0x61..=0x7A => c - 32,
        0xB5 => 0x39C,
        0xE0..=0xFE if c != 0xF7 => c - 32,
        0xFF => 0x178,
        0x100..=0x137 | 0x14A..=0x177 => {
            if c & 1 != 0 {
                c - 1
            } else {
                c
            }
        }
        0x13A..=0x148 | 0x17A | 0x17C | 0x17E => {
            if c & 1 != 0 {
                c
            } else {
                c - 1
            }
        }
        0x3C2 => 0x3A3,
        0x3B1..=0x3C9 => c - 32,
        0x430..=0x44F => c - 32,
        0x450..=0x45F => c - 80,
        _ => c,
    }
}

fn md5_block(st: &mut [u32; 4], b: &[u8]) {
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be,
        0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
        0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c,
        0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
        0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1, 0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1,
        0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
    ];
    const R: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16,
        23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    let m: Vec<u32> = (0..16).map(|i| u32le(b, 4 * i)).collect();
    let (mut a, mut bb, mut cc, mut d) = (st[0], st[1], st[2], st[3]);
    for i in 0..64 {
        let (f, g) = if i < 16 {
            ((bb & cc) | (!bb & d), i)
        } else if i < 32 {
            ((d & bb) | (!d & cc), (5 * i + 1) & 15)
        } else if i < 48 {
            (bb ^ cc ^ d, (3 * i + 5) & 15)
        } else {
            (cc ^ (bb | !d), (7 * i) & 15)
        };
        let t = d;
        d = cc;
        cc = bb;
        let x = a.wrapping_add(f).wrapping_add(K[i]).wrapping_add(m[g]);
        bb = bb.wrapping_add(x.rotate_left(R[i]));
        a = t;
    }
    st[0] = st[0].wrapping_add(a);
    st[1] = st[1].wrapping_add(bb);
    st[2] = st[2].wrapping_add(cc);
    st[3] = st[3].wrapping_add(d);
}

pub(crate) fn md5(p: &[u8]) -> [u8; 16] {
    let mut st = [0x67452301u32, 0xefcdab89, 0x98badcfe, 0x10325476];
    let mut i = 0;
    while i + 64 <= p.len() {
        md5_block(&mut st, &p[i..i + 64]);
        i += 64;
    }
    let mut tail = [0u8; 128];
    let r = p.len() - i;
    tail[..r].copy_from_slice(&p[i..]);
    tail[r] = 0x80;
    let tl = if r < 56 { 64 } else { 128 };
    let bits = (p.len() as u64) * 8;
    tail[tl - 8..tl].copy_from_slice(&bits.to_le_bytes());
    md5_block(&mut st, &tail[..64]);
    if tl == 128 {
        md5_block(&mut st, &tail[64..]);
    }
    let mut out = [0u8; 16];
    for k in 0..4 {
        out[4 * k..4 * k + 4].copy_from_slice(&st[k].to_le_bytes());
    }
    out
}

/// Every cell a contents row must carry: for each column of the table the row lacks, the message's own value. apply false only counts.
pub(crate) fn row_fill_missing(tc: &mut Tctx, r: usize, mp: &PcProps, apply: bool) -> usize {
    const SKIP: [u16; 11] = [0x0E17, 0x3013, 0x67F2, 0x67F3, 0x0E30, 0x0E33, 0x0E34, 0x0E1B, 0x0E08, 0x0E07, 0x0E06];
    let mut n = 0;
    for c in 0..tc.cols.len() {
        let (pid, pt) = (tc.cols[c].pid, tc.cols[c].ptype);
        let present = tc.rows[r].cell[c].as_ref();
        if SKIP.contains(&pid) || present.is_some_and(|v| !v.is_empty()) {
            continue;
        }
        let empty_cell = pid == 0x0037 || pid == 0x0042 || pid == 0x0070; // these three get a cell even when the message has them empty
        let Some(p) = mp.find(pid) else { continue };
        if p.ext_nid != 0 || p.ptype != pt || (p.v.is_empty() && !empty_cell) {
            continue;
        }
        if present.is_some() && p.v.is_empty() {
            continue;
        }
        n += 1;
        if apply {
            let v = p.v.clone();
            tc.set_cell(r, c, &v);
        }
    }
    n
}

impl Opw {
    /// Completes a row just added to a contents table from its message.
    pub fn row_fill_node(&self, tc: &mut Tctx, rowid: u32) {
        let Ok(mp) = self.pcprops_get_ex(rowid, 1) else { return };
        if let Some(ri) = tc.find(rowid) {
            row_fill_missing(tc, ri, &mp, true);
        }
    }

    pub fn row_sync_conv_id(&self, tc: &mut Tctx, rowid: u32) {
        let (Some(ri), Some(ci)) = (tc.find(rowid), tc.col(0x3013)) else { return };
        let Ok(mp) = self.pcprops_get_ex(rowid, 1) else { return };
        if let Some(id) = msg_conv_id(&mp) {
            tc.set_cell(ri, ci, &id);
        }
    }

    /// Key from the conversation GUID; None = the message has no conversation index.
    pub fn msg_conv_key(&self, nid: u32) -> Option<u32> {
        let e = self.node(nid).ok()?;
        let hp = self.leaf_blocks(e.bd).ok()?;
        if !heap_is_heap(&hp) || heap_client(&hp) != 0xBC {
            return None;
        }
        let (blk, off) = heap_find_record(&hp, heap_root(&hp), &0x71u16.to_le_bytes())?;
        let hid = u32le(&hp[blk], off + 2);
        if hid == 0 || hid & 0x1F != 0 {
            return None;
        }
        let d = heap_get(&hp, hid).ok()?;
        (d.len() >= 22).then(|| conv_key_of_guid(&d[6..22]))
    }

    /// Writes a changed heap back as the node's new data tree.
    pub fn store_heap(&mut self, nid: u32, hp: &Hb, bs: u64, parent: u32, old_bd: u64) -> Result<()> {
        let new_bd = self.put_blocks(hp)?;
        self.node_put(nid, new_bd, bs, parent)?;
        self.release(old_bd)
    }
}

impl Pst {
    pub(crate) fn ops_begin(&self) -> Result<Ops> {
        Ok(Ops { w: self.txn_begin()?, im: None, deleted: self.deleted })
    }
    pub(crate) fn ops_begin_ro(&self) -> Result<Ops> {
        Ok(Ops { w: self.ro_begin()?, im: None, deleted: self.deleted })
    }
    /// Flushes the ID map, commits, refreshes the reader.
    pub(crate) fn ops_commit(&mut self, mut o: Ops) -> Result<()> {
        o.idmap_flush()?;
        self.txn_commit(o.w)
    }
}

impl Ops {
    pub fn idmap(&mut self) -> Result<&mut IdMap> {
        if self.im.is_none() {
            let mut m = IdMap::default();
            if let Some(e) = self.w.node_opt(0xC01)? {
                let hp = self.w.leaf_blocks(e.bd)?;
                let d = heap_get(&hp, heap_root(&hp))?;
                if d.len() < 4 {
                    bail!(Format, "ID map root item is too short");
                }
                let mut recs = Vec::new();
                heap_bth_walk(
                    &hp,
                    u32le(d, 0),
                    Some(&mut |k: &[u8], v: &[u8]| {
                        let mut g = [0u8; 16];
                        g.copy_from_slice(&k[..16]);
                        recs.push((g, u32le(v, 0)));
                        Ok(())
                    }),
                )?;
                recs.sort_by(|a, b| a.0.cmp(&b.0));
                m.r = recs;
                m.present = true;
            }
            self.im = Some(m);
        }
        Ok(self.im.as_mut().expect("loaded"))
    }

    pub fn idmap_flush(&mut self) -> Result<()> {
        let Some(m) = &self.im else { return Ok(()) };
        if !m.present || !m.dirty {
            return Ok(());
        }
        let e = self.w.node(0xC01)?;
        let mut hb = HBuild::new(0x9C);
        let h0 = hb.alloc(None, 4)?;
        let recs: Vec<(Vec<u8>, Vec<u8>)> = m.r.iter().map(|x| (x.0.to_vec(), x.1.to_le_bytes().to_vec())).collect();
        let hh = hb.build_bth(16, 4, &recs, 0)?;
        hb.set(h0, &hh.to_le_bytes())?;
        let blocks = hb.finalize(h0)?;
        let new_bd = self.w.put_blocks(&blocks)?;
        if e.bs != 0 {
            self.w.add_ref(e.bs)?;
        }
        self.w.node_put(0xC01, new_bd, e.bs, e.parent)?;
        self.w.release(e.bd)?;
        if e.bs != 0 {
            self.w.release(e.bs)?;
        }
        self.im.as_mut().expect("loaded").dirty = false;
        Ok(())
    }

    pub fn next_row_ver(&mut self) -> u32 {
        self.w.unique = self.w.unique.wrapping_add(1);
        self.w.unique
    }

    /// Adds `delta` to an int32 property in place (clamped at 0); false when the property is absent.
    pub fn pc_add(&mut self, nid: u32, pid: u16, delta: i32) -> Result<bool> {
        let w = &mut self.w;
        let e = match w.node(nid) {
            Ok(e) => e,
            Err(x) if x.kind == Kind::NotFound => bail!(NotFound, "node 0x{nid:x} not found"),
            Err(x) => return Err(x),
        };
        let mut hp = w.leaf_blocks(e.bd)?;
        if !heap_is_heap(&hp) {
            bail!(Format, "not a heap-on-node");
        }
        let Some((blk, off)) = heap_find_record(&hp, heap_root(&hp), &pid.to_le_bytes()) else { return Ok(false) };
        let b = &mut hp[blk];
        if u16le(b, off) != 0x0003 {
            bail!(Format, "property 0x{pid:04x} of node 0x{nid:x} is not an int32");
        }
        let v = u32le(b, off + 2) as i32;
        let nv = v as i64 + delta as i64;
        wr32(b, off + 2, if nv < 0 { 0 } else { nv as u32 });
        w.store_heap(nid, &hp, e.bs, e.parent, e.bd)?;
        Ok(true)
    }

    pub fn hier_add(&mut self, folder: u32, d_cnt: i32, d_unread: i32) -> Result<()> {
        let fe = match self.w.node(folder) {
            Ok(e) => e,
            Err(x) if x.kind == Kind::NotFound => bail!(NotFound, "folder 0x{folder:x} not found"),
            Err(x) => return Err(x),
        };
        let hn = (fe.parent & !0x1F) | 0x0D;
        if self.w.node_opt(hn)?.is_none() {
            return Ok(());
        }
        let mut tc = self.w.load_tc(hn)?;
        let Some(i) = tc.find(folder) else { return Ok(()) };
        let mut changed = false;
        for (pid, delta) in [(0x3602u16, d_cnt), (0x3603, d_unread)] {
            let Some(ci) = tc.col(pid) else { continue };
            if delta == 0 {
                continue;
            }
            if let Some(cell) = &tc.rows[i].cell[ci] {
                if cell.len() >= 4 {
                    let v = u32le(cell, 0) as i32 as i64 + delta as i64;
                    tc.set_cell(i, ci, &(if v < 0 { 0 } else { v as u32 }).to_le_bytes());
                    changed = true;
                }
            }
        }
        if changed {
            if let Some(vi) = tc.col(0x67F3) {
                if tc.rows[i].cell[vi].is_some() {
                    let rv = self.next_row_ver();
                    tc.set_cell(i, vi, &rv.to_le_bytes());
                }
            }
            self.w.store_tc(hn, &mut tc)?;
        }
        Ok(())
    }

    pub fn counts(&mut self, folder: u32, d_cnt: i32, d_unread: i32) -> Result<()> {
        if d_cnt != 0 {
            self.pc_add(folder, 0x3602, d_cnt)?;
        }
        if d_unread != 0 {
            self.pc_add(folder, 0x3603, d_unread)?;
        }
        self.hier_add(folder, d_cnt, d_unread)
    }

    /// Messages grouped by parent folder, in first-seen order.
    fn group_msgs(&self, nids: &[u32]) -> Result<Vec<(u32, Vec<u32>)>> {
        let mut out: Vec<(u32, Vec<u32>)> = Vec::new();
        for &n in nids {
            let e = match self.w.node(n) {
                Ok(e) => e,
                Err(x) if x.kind == Kind::NotFound => bail!(NotFound, "message 0x{n:x} not found"),
                Err(x) => return Err(x),
            };
            if n & 0x1F != 4 {
                bail!(Arg, "0x{n:x} is not a normal message");
            }
            match out.iter_mut().find(|g| g.0 == e.parent) {
                Some(g) => g.1.push(n),
                None => out.push((e.parent, vec![n])),
            }
        }
        Ok(out)
    }

    pub fn move_msgs(&mut self, nids: &[u32], dest: u32) -> Result<usize> {
        let gs = self.group_msgs(nids)?;
        let dtc_nid = (dest & !0x1F) | 0x0E;
        let mut dtc = self.w.load_tc(dtc_nid)?;
        let (mut d_cnt, mut d_unread) = (0i32, 0i32);
        for (src, list) in &gs {
            let src = *src;
            if src == dest {
                continue;
            }
            let stc_nid = (src & !0x1F) | 0x0E;
            let mut stc = self.w.load_tc(stc_nid)?;
            let mut s_unread = 0;
            for &m in list {
                let row = stc.find(m).ok_or_else(|| err!(NotFound, "row 0x{m:x} not in table"))?;
                let vals = stc.row_pidvals(row);
                stc.remove(m)?;
                dtc.add_by_pid(m, &vals)?;
                self.w.row_fill_node(&mut dtc, m);
                let e = self.w.node(m)?;
                self.w.node_put(m, e.bd, e.bs, dest)?;
                let u = ops_unread(&vals) as i32;
                s_unread += u;
                d_unread += u;
                d_cnt += 1;
            }
            self.w.store_tc(stc_nid, &mut stc)?;
            self.counts(src, -(list.len() as i32), -s_unread)?;
        }
        if d_cnt != 0 {
            self.w.store_tc(dtc_nid, &mut dtc)?;
            self.counts(dest, d_cnt, d_unread)?;
        }
        Ok(d_cnt as usize)
    }

    /// Read-modify-write of an int32 property in place: new = (old & and) | or. Returns (old, new, found).
    fn pc_rmw(&mut self, nid: u32, pid: u16, andmask: u32, ormask: u32, create: bool) -> Result<(u32, u32, bool)> {
        let w = &mut self.w;
        let e = match w.node(nid) {
            Ok(e) => e,
            Err(x) if x.kind == Kind::NotFound => bail!(NotFound, "node 0x{nid:x} not found"),
            Err(x) => return Err(x),
        };
        let mut hp = w.leaf_blocks(e.bd)?;
        if !heap_is_heap(&hp) {
            bail!(Format, "not a heap-on-node");
        }
        let (ov, nv);
        match heap_find_record(&hp, heap_root(&hp), &pid.to_le_bytes()) {
            None => {
                if !create {
                    return Ok((0, 0, false));
                }
                // the property is absent: insert a 6-byte int32 record into the (single-level) property BTH, keeping the keys sorted
                let hd = heap_get(&hp, heap_root(&hp))?;
                if hd.len() < 8 || hd[0] != 0xB5 || hd[1] != 2 || hd[2] != 6 || hd[3] != 0 {
                    bail!(Unsupported, "property context of node 0x{nid:x} has a layout that cannot take a new property in place");
                }
                let leaf = u32le(hd, 4);
                let ld = heap_get(&hp, leaf)?.to_vec();
                let nrec = ld.len() / 8;
                let mut at = 0;
                while at < nrec && u16le(&ld, at * 8) < pid {
                    at += 1;
                }
                let mut nb = Vec::with_capacity(ld.len() + 8);
                nb.extend_from_slice(&ld[..at * 8]);
                nb.extend_from_slice(&pid.to_le_bytes());
                nb.extend_from_slice(&3u16.to_le_bytes());
                nb.extend_from_slice(&ormask.to_le_bytes());
                nb.extend_from_slice(&ld[at * 8..nrec * 8]);
                if !heap_grow_item(&mut hp, leaf, &nb)? {
                    bail!(Unsupported, "no room in the property context of node 0x{nid:x} for a new property");
                }
                ov = 0;
                nv = ormask;
            }
            Some((blk, off)) => {
                let b = &mut hp[blk];
                if u16le(b, off) != 0x0003 {
                    bail!(Format, "property 0x{pid:04x} of node 0x{nid:x} is not an int32");
                }
                ov = u32le(b, off + 2);
                nv = (ov & andmask) | ormask;
                if nv == ov {
                    return Ok((ov, nv, true));
                }
                wr32(b, off + 2, nv);
            }
        }
        w.store_heap(nid, &hp, e.bs, e.parent, e.bd)?;
        Ok((ov, nv, true))
    }

    pub fn set_i32(&mut self, nid: u32, pid: u16, v: u32) -> Result<()> {
        self.pc_rmw(nid, pid, 0, v, false).map(|_| ())
    }

    /// read: -1 unchanged, 0 unread, 1 read. flag: -1 unchanged, else PidTagFlagStatus (0 none, 1 complete, 2 flagged).
    pub fn set_msg_state(&mut self, nids: &[u32], read: i32, flag: i32) -> Result<()> {
        if !(-1..=1).contains(&read) || !(-1..=2).contains(&flag) {
            bail!(Arg, "bad read/flag value");
        }
        let gs = self.group_msgs(nids)?;
        for (folder, list) in &gs {
            let folder = *folder;
            let tc_nid = (folder & !0x1F) | 0x0E;
            let mut tc = self.w.load_tc(tc_nid)?;
            let (mut d_unread, mut changed) = (0i32, false);
            let (cf, cs, cv) = (tc.col(0x0E07), tc.col(0x1090), tc.col(0x67F3));
            for &m in list {
                let (mut nf, mut ns, mut fs) = (0u32, 0u32, true);
                let mut touched = false;
                if read >= 0 {
                    let (of, n2, ff) = self.pc_rmw(m, 0x0E07, if read != 0 { 0xFFFF_FFFF } else { !1 }, if read != 0 { 1 } else { 0 }, false)?;
                    nf = n2;
                    if !ff {
                        bail!(Format, "message 0x{m:x} has no flags property");
                    }
                    if of != nf {
                        touched = true;
                        d_unread += if nf & 1 != 0 { -1 } else { 1 };
                    }
                }
                if flag >= 0 {
                    let (os, n2, f2) = self.pc_rmw(m, 0x1090, 0, flag as u32, flag != 0)?;
                    ns = n2;
                    fs = f2;
                    if !fs && flag != 0 {
                        bail!(Unsupported, "message 0x{m:x} has no flag status property");
                    }
                    if fs && os != ns {
                        touched = true;
                    }
                }
                if !touched {
                    continue;
                }
                if let Some(row) = tc.find(m) {
                    if let Some(cf) = cf.filter(|&c| read >= 0 && tc.rows[row].cell[c].is_some()) {
                        tc.set_cell(row, cf, &nf.to_le_bytes());
                    }
                    if let Some(cs) = cs.filter(|_| flag >= 0 && fs) {
                        tc.set_cell(row, cs, &ns.to_le_bytes());
                    }
                    if let Some(cv) = cv.filter(|&c| tc.rows[row].cell[c].is_some()) {
                        let rv = self.next_row_ver();
                        tc.set_cell(row, cv, &rv.to_le_bytes());
                    }
                    changed = true;
                }
            }
            if changed {
                self.w.store_tc(tc_nid, &mut tc)?;
            }
            if d_unread != 0 {
                self.counts(folder, 0, d_unread)?;
            }
        }
        Ok(())
    }

    pub fn copy_msgs(&mut self, nids: &[u32], dest: u32, share: bool, ids: bool, fresh: bool) -> Result<Vec<u32>> {
        let gs = self.group_msgs(nids)?;
        let dtc_nid = (dest & !0x1F) | 0x0E;
        let mut dtc = self.w.load_tc(dtc_nid)?;
        let (mut cnt, mut unread) = (0i32, 0i32);
        let mut pairs: Vec<(u32, u32)> = Vec::new();
        let mut new_nids = Vec::new();
        for (src, list) in &gs {
            let stc = self.w.load_tc((src & !0x1F) | 0x0E)?;
            for &m in list {
                let row = stc.find(m).ok_or_else(|| err!(NotFound, "row 0x{m:x} not in table"))?;
                let mut vals = stc.row_pidvals(row);
                let idx = u32le(&self.w.hdr, 44 + 4 * 4).wrapping_add(1);
                wr32(&mut self.w.hdr, 44 + 4 * 4, idx);
                let nn = (idx << 5) | 4;
                vals.set(0x67F2, 3, &nn.to_le_bytes());
                if vals.find(0x67F3).is_some() {
                    let rv = self.next_row_ver();
                    vals.set(0x67F3, 3, &rv.to_le_bytes());
                }
                let e = self.w.node(m)?;
                let (nbd, nbs) = if share {
                    self.w.add_ref(e.bd)?;
                    if e.bs != 0 {
                        self.w.add_ref(e.bs)?;
                    }
                    (e.bd, e.bs)
                } else if fresh {
                    self.w.clone_node(e.bd, e.bs, Some(&mut fresh_keys))?
                } else {
                    self.w.clone_node(e.bd, e.bs, None)?
                };
                self.w.node_put(nn, nbd, nbs, dest)?;
                let use_ids = ids && vals.find(0x0E30).is_some() && self.idmap()?.present;
                if use_ids {
                    let mut g = [0u8; 16];
                    platform::random(&mut g)?;
                    vals.set(0x0E30, 0x0102, &g);
                    self.idmap()?.add(&g, nn);
                    if vals.find(0x0E33).is_some() {
                        let b = self.w.bid_next_b;
                        vals.set(0x0E33, 0x0014, &b.to_le_bytes());
                    }
                } else {
                    vals.del(0x0E30);
                    vals.del(0x0E33);
                    vals.del(0x0E34);
                }
                dtc.add_by_pid(nn, &vals)?;
                self.w.row_fill_node(&mut dtc, nn);
                self.w.row_sync_conv_id(&mut dtc, nn);
                cnt += 1;
                unread += ops_unread(&vals) as i32;
                new_nids.push(nn);
                pairs.push((m, nn));
            }
        }
        self.w.store_tc(dtc_nid, &mut dtc)?;
        self.counts(dest, cnt, unread)?;
        // attach every copy to the bucket of its own conversation key; copies without a conversation index follow their source's bucket
        let mut keyed = Vec::new();
        let mut rest = Vec::new();
        for &(m, nn) in &pairs {
            let k1 = match self.w.msg_conv_key(nn) {
                Some(k) => {
                    keyed.push((k, nn));
                    k
                }
                None => {
                    rest.push((m, nn));
                    0
                }
            };
            if let Some(k) = row_conv_key(&dtc, nn) {
                if k != k1 {
                    keyed.push((k, nn));
                }
            }
        }
        self.note_max_message_nid(&rest, &[], &keyed)?;
        Ok(new_nids)
    }

    /// Updates Outlook's message index (node 0xE01): the highest message NID, buckets for copies (`pairs` = (source, copy): the copy joins
    /// its source's bucket), keyed entries (key, nid) and new buckets for groups of messages without a relative.
    pub fn note_max_message_nid(&mut self, pairs: &[(u32, u32)], groups: &[IdxGroup], keyed: &[(u32, u32)]) -> Result<()> {
        let w = &mut self.w;
        let Some(e) = w.node_opt(0xE01)? else { return Ok(()) };
        let mut hp = w.leaf_blocks(e.bd)?;
        if !heap_is_heap(&hp) || heap_client(&hp) != 0xCC {
            return Ok(());
        }
        let mut changed = false;
        let (blk, s, _) = heap_loc(&hp, heap_root(&hp))?;
        let cur = u32le(&hp[blk], s + 8);
        let mut top = 0u32;
        w.bt_items(true, &mut |ent| {
            let nid = u64le(ent, 0) as u32;
            if nid & 0x1F == 4 && nid > top {
                top = nid;
            }
            Ok(())
        })?;
        let top = if top != 0 { top } else { cur };
        if top > cur {
            wr32(&mut hp[blk], s + 8, top);
            changed = true;
        }
        if !pairs.is_empty() {
            let mut bl: Vec<(u32, Option<Vec<u8>>)> = Vec::new();
            {
                let hpr = &hp;
                let r = heap_bth_walk(
                    hpr,
                    0x40,
                    Some(&mut |_k: &[u8], v: &[u8]| {
                        let hid = u32le(v, 0);
                        if let Ok(d) = heap_get(hpr, hid) {
                            bl.push((hid, Some(d.to_vec()))); // an unreadable bucket is skipped
                        }
                        Ok(())
                    }),
                );
                if r.is_err() {
                    bl.clear(); // the BTH could not be read: nothing to attach to
                }
            }
            for &(srcn, newn) in pairs {
                let cnt0 = bl.len();
                for bi in 0..cnt0 {
                    let Some(d) = &bl[bi].1 else { continue };
                    let (mut has_new, mut has_src) = (false, false);
                    let mut q = 0;
                    while q + 4 <= d.len() {
                        let v = u32le(d, q);
                        has_new |= v == newn;
                        has_src |= v == srcn;
                        q += 4;
                    }
                    if has_new {
                        break;
                    }
                    if !has_src {
                        continue;
                    }
                    let mut nl = d.clone();
                    nl.extend_from_slice(&newn.to_le_bytes());
                    let hid = bl[bi].0;
                    if heap_grow_item(&mut hp, hid, &nl)? {
                        bl[bi].1 = Some(nl);
                    } else {
                        // no room in its block: move the list to the end of the heap
                        let nh = heap_append_item(&mut hp, &nl)?;
                        if !heap_bth_repoint(&mut hp, 0x40, hid, nh) {
                            bail!(Format, "message index: bucket 0x{hid:x} not found in its BTH");
                        }
                        bl[bi].1 = None;
                        bl.push((nh, Some(nl)));
                    }
                    changed = true;
                    break;
                }
            }
        }
        if !keyed.is_empty() {
            let mut km: Vec<(u32, u32)> = Vec::new();
            heap_bth_walk(
                &hp,
                0x40,
                Some(&mut |k: &[u8], v: &[u8]| {
                    km.push((u32le(k, 0), u32le(v, 0)));
                    Ok(())
                }),
            )?;
            for &(key, newn) in keyed {
                let Some(at) = km.iter().position(|x| x.0 == key) else {
                    // no bucket with this key yet: a new one holding just this message
                    let lh = heap_append_item(&mut hp, &newn.to_le_bytes())?;
                    heap_bth_insert(&mut hp, key, lh)?;
                    km.push((key, lh));
                    changed = true;
                    continue;
                };
                let hid = km[at].1;
                let lst = heap_get(&hp, hid)?;
                let mut has = false;
                let mut q = 0;
                while q + 4 <= lst.len() {
                    has |= u32le(lst, q) == newn;
                    q += 4;
                }
                if has {
                    continue;
                }
                let mut nl = lst.to_vec();
                nl.extend_from_slice(&newn.to_le_bytes());
                if heap_grow_item(&mut hp, hid, &nl)? {
                    changed = true;
                } else {
                    let nh = heap_append_item(&mut hp, &nl)?;
                    if !heap_bth_repoint(&mut hp, 0x40, hid, nh) {
                        bail!(Format, "message index: bucket 0x{hid:x} not found in its BTH");
                    }
                    km[at].1 = nh;
                    changed = true;
                }
            }
        }
        if !groups.is_empty() {
            let mut used: Vec<u32> = Vec::new();
            heap_bth_walk(
                &hp,
                0x40,
                Some(&mut |k: &[u8], _v: &[u8]| {
                    used.push(u32le(k, 0));
                    Ok(())
                }),
            )?;
            for g in groups {
                let low: Vec<u8> = g.topic.iter().map(|c| c.to_ascii_lowercase()).collect();
                let mut key = 0xFF80_0000 | (zcrc32(&low) & 0x7F_FFFF);
                while used.contains(&key) {
                    key = 0xFF80_0000 | (key.wrapping_add(1) & 0x7F_FFFF);
                }
                used.push(key);
                let lst: Vec<u8> = g.nids.iter().flat_map(|n| n.to_le_bytes()).collect();
                let lh = heap_append_item(&mut hp, &lst)?;
                heap_bth_insert(&mut hp, key, lh)?;
                changed = true;
            }
        }
        if !changed {
            return Ok(());
        }
        let w = &mut self.w;
        w.store_heap(0xE01, &hp, e.bs, e.parent, e.bd)
    }

    pub fn bump_hwm(&mut self, nids: &[u32]) {
        let h = &mut self.w.hdr;
        for &n in nids {
            let t = (n & 0x1F) as usize;
            let idx = n >> 5;
            if (t == 5 || t == 0x1F) && idx > u32le(h, 44 + 4 * t) {
                wr32(h, 44 + 4 * t, idx);
            }
        }
    }

    pub fn purge_msgs(&mut self, nids: &[u32]) -> Result<()> {
        let gs = self.group_msgs(nids)?;
        self.idmap()?;
        for (src, list) in &gs {
            let src = *src;
            let stc_nid = (src & !0x1F) | 0x0E;
            let mut stc = self.w.load_tc(stc_nid)?;
            let mut unread = 0i32;
            for &m in list {
                self.im.as_mut().expect("loaded").zero_nid(m);
                if let Some(row) = stc.find(m) {
                    unread += ops_unread(&stc.row_pidvals(row)) as i32;
                    stc.remove(m)?;
                }
                let e = self.w.node(m)?;
                self.w.node_del(m)?;
                self.w.release(e.bd)?;
                if e.bs != 0 {
                    self.w.release(e.bs)?;
                }
            }
            self.w.store_tc(stc_nid, &mut stc)?;
            self.counts(src, -(list.len() as i32), -unread)?;
        }
        Ok(())
    }

    /// Moves to Deleted Items; messages already there are purged. Returns (moved, purged).
    pub fn delete_msgs(&mut self, nids: &[u32]) -> Result<(usize, usize)> {
        if self.deleted == 0 {
            bail!(Format, "Deleted Items folder not found in the store");
        }
        let (mut other, mut indel) = (Vec::new(), Vec::new());
        for &n in nids {
            match self.w.node(n) {
                Ok(e) if e.parent == self.deleted => indel.push(n),
                _ => other.push(n),
            }
        }
        let mut moved = 0;
        let mut purged = 0;
        if !other.is_empty() {
            let d = self.deleted;
            moved = self.move_msgs(&other, d)?;
        }
        if !indel.is_empty() {
            self.purge_msgs(&indel)?;
            purged = indel.len();
        }
        Ok((moved, purged))
    }
}

pub(crate) fn ops_unread(vals: &PcProps) -> bool {
    match vals.find(0x0E07) {
        Some(p) => p.v.len() >= 4 && u32le(&p.v, 0) & 1 == 0,
        None => false,
    }
}

fn fresh_slot(hp: &Hb, pid: u16, size: usize) -> Option<(usize, usize)> {
    let (b, off) = heap_find_record(hp, heap_root(hp), &pid.to_le_bytes())?;
    let hid = u32le(&hp[b], off + 2);
    if hid == 0 || hid & 0x1F != 0 {
        return None;
    }
    let (bb, ss, ee) = heap_loc(hp, hid).ok()?;
    (ee - ss == size).then_some((bb, ss))
}

/// A copy must not carry the original's identity: new PidTagSearchKey (0x300B), change key (0x65E2) and the matching predecessor list (0x65E3).
pub(crate) fn fresh_keys(blocks: &mut Hb) {
    if !heap_is_heap(blocks) || heap_client(blocks) != 0xBC {
        return;
    }
    if let Some((b, s)) = fresh_slot(blocks, 0x300B, 16) {
        let _ = platform::random(&mut blocks[b][s..s + 16]);
    }
    if let Some((b, s)) = fresh_slot(blocks, 0x65E2, 22) {
        let mut old = [0u8; 22];
        old.copy_from_slice(&blocks[b][s..s + 22]);
        let mut r2 = [0u8; 2];
        let _ = platform::random(&mut r2);
        let mut cnt = 0u64;
        for &x in &old[16..22] {
            cnt = (cnt << 8) | x as u64;
        }
        cnt = cnt.wrapping_add(1 + (((r2[0] as u64) << 8) | r2[1] as u64));
        let mut nw = old;
        for i in (0..6).rev() {
            nw[16 + i] = cnt as u8;
            cnt >>= 8;
        }
        blocks[b][s..s + 22].copy_from_slice(&nw);
        if let Some((b2, s2)) = fresh_slot(blocks, 0x65E3, 23) {
            if blocks[b2][s2 + 1..s2 + 23] == old {
                blocks[b2][s2 + 1..s2 + 23].copy_from_slice(&nw);
            }
        }
    }
}
