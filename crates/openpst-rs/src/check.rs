//! Read-only scan-style checks, a stand-in for much of SCANPST (port of op_check.c): block references, NID high-water marks, folder
//! tables vs messages, ID map, data-tree blocks, row versions, attachment sizes / local NID counters, row cells, allocation maps, folders.

use crate::edit::{fixed_size, heap_bth_walk, heap_client, heap_get, heap_is_heap, heap_root, WSub};
use crate::error::Result;
use crate::fix::fix_display_bcc;
use crate::folders::folder_index_floor;
use crate::ltp::{value_i64, Pc};
use crate::ndb::{Fmt, Pst};
use crate::ops::{msg_conv_id, row_fill_missing, Ops};
use crate::types::CheckReport;
use crate::util::{u16le, u32le, u64le};
use crate::wr::Opw;

const ROOT: u32 = 0x122;

struct Chk {
    out: Option<String>,
    rep: CheckReport,
}

/// Which counter of the report a finding goes to.
#[derive(Clone, Copy)]
enum Cnt {
    Refs,
    Nids,
    Tables,
    Idmap,
    Xblocks,
    Rowver,
    Subnode,
    Rowcell,
    Amap,
    Folder,
}

fn clip(mut s: String) -> String {
    // the C engine formats into a 400-byte buffer
    if s.len() > 399 {
        let mut n = 399;
        while !s.is_char_boundary(n) {
            n -= 1;
        }
        s.truncate(n);
    }
    s
}

impl Chk {
    /// One finding: counted in `probs` and the total, written to the text (up to ~60,000 bytes).
    fn note(&mut self, probs: &mut i32, s: String) {
        *probs += 1;
        self.rep.problems += 1;
        if let Some(o) = &mut self.out {
            if o.len() < 60000 {
                o.push_str(&clip(s));
                o.push('\n');
            }
        }
    }
    fn info(&mut self, s: String) {
        if let Some(o) = &mut self.out {
            o.push_str(&clip(s));
            o.push('\n');
        }
    }
    fn add(&mut self, c: Cnt, n: i32) {
        let r = &mut self.rep;
        let f = match c {
            Cnt::Refs => &mut r.refs_problems,
            Cnt::Nids => &mut r.nids_problems,
            Cnt::Tables => &mut r.tables_problems,
            Cnt::Idmap => &mut r.idmap_problems,
            Cnt::Xblocks => &mut r.xblocks_problems,
            Cnt::Rowver => &mut r.rowver_problems,
            Cnt::Subnode => &mut r.subnode_problems,
            Cnt::Rowcell => &mut r.rowcell_problems,
            Cnt::Amap => &mut r.amap_problems,
            Cnt::Folder => &mut r.folder_problems,
        };
        *f += n;
    }
}

// ---- open hash map bid -> counters (the C engine's, so that orphan blocks come out in the same order) --------------------------------

#[derive(Clone, Copy, Default)]
struct HEnt {
    key: u64,
    refs: u32,
    cref: u32,
    used: bool,
    expanded: bool,
    ib: u64,
    cb: u32,
}

#[derive(Default)]
struct HMap {
    e: Vec<HEnt>,
    n: usize,
}

impl HMap {
    fn slot(&self, key: u64) -> usize {
        let mask = self.e.len() - 1;
        let mut h = ((key.wrapping_mul(0x9E37_79B9_7F4A_7C15)) >> 24) as usize & mask;
        loop {
            let x = &self.e[h];
            if !x.used || x.key == key {
                return h;
            }
            h = (h + 1) & mask;
        }
    }
    fn grow(&mut self) {
        let nc = if self.e.is_empty() { 4096 } else { self.e.len() * 2 };
        let old = std::mem::replace(&mut self.e, vec![HEnt::default(); nc]);
        self.n = 0;
        for o in old.into_iter().filter(|o| o.used) {
            let i = self.slot(o.key);
            self.e[i] = o;
            self.n += 1;
        }
    }
    fn get(&mut self, key: u64, create: bool) -> Option<usize> {
        if create && (self.n + 1) * 2 > self.e.len() {
            self.grow();
        }
        if self.e.is_empty() {
            return None;
        }
        let i = self.slot(key);
        if !self.e[i].used {
            if !create {
                return None;
            }
            self.e[i].used = true;
            self.e[i].key = key;
            self.n += 1;
        }
        Some(i)
    }
    fn load_bbt(w: &Opw) -> Result<HMap> {
        let mut m = HMap::default();
        w.bt_items(false, &mut |e| {
            let i = m.get(u64le(e, 0) & !1, true).expect("created");
            let h = &mut m.e[i];
            h.ib = u64le(e, 8);
            h.cb = u16le(e, 16) as u32;
            h.cref = u16le(e, 18) as u32;
            Ok(())
        })?;
        Ok(m)
    }
}

/// Orphan blocks and blocks whose reference count differs from what the references imply.
type RefsFix = (Vec<u64>, Vec<(u64, u32)>);

fn check_refs(c: &mut Chk, w: &Opw, mut fix: Option<&mut RefsFix>) -> Result<()> {
    let mut m = HMap::load_bbt(w)?;
    let mut q: Vec<u64> = Vec::new();
    w.bt_items(true, &mut |e| {
        for k in 0..2 {
            let b = u64le(e, 8 + 8 * k);
            if b == 0 {
                continue;
            }
            let i = m.get(b & !1, true).expect("created");
            m.e[i].refs += 1;
            q.push(b);
        }
        Ok(())
    })?;
    let (mut probs, mut orphans, mut bad, mut missing) = (0i32, 0i32, 0i32, 0i32);
    while let Some(b) = q.pop() {
        let Some(hi) = m.get(b & !1, false) else {
            missing += 1;
            c.note(&mut probs, format!("  referenced block 0x{b:x} is missing from the BBT"));
            continue;
        };
        if m.e[hi].expanded {
            continue;
        }
        m.e[hi].expanded = true;
        if b & 2 == 0 {
            continue;
        }
        let (ib, cb) = (m.e[hi].ib, m.e[hi].cb as usize);
        let mut d = vec![0u8; cb];
        w.read(ib, &mut d)?;
        if cb < 8 {
            continue;
        }
        let (bt, lv, cent) = (d[0], d[1], u16le(&d, 2) as usize);
        let mut kids: Vec<u64> = Vec::new();
        if bt == 1 && 8 + cent * 8 <= cb {
            kids.extend((0..cent).map(|i| u64le(&d, 8 + 8 * i)));
        } else if bt == 2 && lv == 0 && 8 + cent * 24 <= cb {
            for i in 0..cent {
                for k in 0..2 {
                    let x = u64le(&d, 8 + 24 * i + 8 + 8 * k);
                    if x != 0 {
                        kids.push(x);
                    }
                }
            }
        } else if bt == 2 && lv != 0 && 8 + cent * 16 <= cb {
            kids.extend((0..cent).map(|i| u64le(&d, 8 + 16 * i + 8)));
        }
        for k in kids {
            if let Some(ci) = m.get(k & !1, true) {
                m.e[ci].refs += 1;
            }
            q.push(k);
        }
    }
    let mut nb = 0usize;
    let has_out = c.out.is_some();
    for i in 0..m.e.len() {
        let h = m.e[i];
        if !h.used || h.ib == 0 {
            continue; // entries created only by reference counting have no location
        }
        nb += 1;
        if h.refs == 0 {
            orphans += 1;
            if let Some(f) = fix.as_deref_mut() {
                f.0.push(h.key);
            }
            if has_out || fix.is_none() {
                c.note(&mut probs, format!("  ??Couldn't find BBT entry in the RBT ({:X})", h.key));
            } else {
                probs += 1;
            }
        } else if h.cref != h.refs + 1 {
            bad += 1;
            if let Some(f) = fix.as_deref_mut() {
                f.1.push((h.key, h.refs + 1));
            }
            if bad <= 50 {
                c.note(&mut probs, format!("  refcount mismatch for block 0x{:x}: BBT has {}, references imply {}", h.key, h.cref, h.refs + 1));
            } else {
                probs += 1;
            }
        }
    }
    c.add(Cnt::Refs, probs);
    c.info(format!("refs: {nb} blocks, {orphans} orphans, {bad} refcount mismatches, {missing} missing blocks"));
    Ok(())
}

/// Orphan blocks and blocks whose BBT reference count differs from what the references imply (the fixer's R9).
pub(crate) fn refs_collect(w: &Opw) -> Result<RefsFix> {
    let mut c = Chk { out: None, rep: CheckReport::default() };
    let mut f: RefsFix = (Vec::new(), Vec::new());
    check_refs(&mut c, w, Some(&mut f))?;
    Ok(f)
}

// ---- header NID high-water marks ------------------------------------------------------------------------------------------------------

fn check_nids(c: &mut Chk, w: &Opw) -> Result<()> {
    let mut mx = [0u32; 32];
    w.bt_items(true, &mut |e| {
        let nid = u64le(e, 0) as u32;
        let (t, i) = ((nid & 0x1F) as usize, nid >> 5);
        if i > mx[t] {
            mx[t] = i;
        }
        Ok(())
    })?;
    let mut probs = 0;
    for (t, &m) in mx.iter().enumerate() {
        if m == 0 || t == 0x06 || t == 0x07 || t == 0x10 {
            continue;
        }
        let hv = u32le(&w.hdr, 44 + 4 * t);
        if m > hv {
            c.note(
                &mut probs,
                format!("  type 0x{t:02x}: highest index in NBT {m} (0x{m:x}), header says {hv}   <-- NBT has a higher index than the header allows"),
            );
        }
    }
    let (fl, fc) = (folder_index_floor(w), u32le(&w.hdr, 44 + 8));
    if fc < fl {
        c.note(
            &mut probs,
            format!("  folder counter (type 0x02) is {fc} (0x{fc:x}), below {fl} (0x{fl:x}) of the folder-indexed table counters   <-- SCANPST: Folder invalid high-water-mark"),
        );
    }
    c.add(Cnt::Nids, probs);
    c.info(format!("nids: {probs} problems"));
    Ok(())
}

// ---- data trees -------------------------------------------------------------------------------------------------------------------------

fn check_xblocks(c: &mut Chk, w: &Opw) -> Result<()> {
    let mut m = HMap::load_bbt(w)?;
    let mut ents: Vec<(u64, u64, usize)> = Vec::new();
    w.bt_items(false, &mut |e| {
        ents.push((u64le(e, 0), u64le(e, 8), u16le(e, 16) as usize));
        Ok(())
    })?;
    let (mut probs, mut n) = (0i32, 0i32);
    for (bid, ib, cb) in ents {
        if bid & 2 == 0 || cb < 8 {
            continue;
        }
        let r = w.read_vec(ib, cb)?;
        if r[0] != 1 {
            continue;
        }
        let (lvl, cent, tot) = (r[1], u16le(&r, 2) as usize, u32le(&r, 4));
        if (lvl != 1 && lvl != 2) || 8 + cent * 8 > cb {
            continue;
        }
        n += 1;
        let mut sum = 0u64;
        let (mut notfull, mut absent) = (false, false);
        for i in 0..cent {
            let h = m.get(u64le(&r, 8 + 8 * i) & !1, false).map(|k| m.e[k]);
            let Some(h) = h.filter(|h| h.ib != 0) else {
                absent = true;
                continue;
            };
            if lvl == 1 {
                sum += h.cb as u64;
                if i + 1 < cent && h.cb != 8176 {
                    notfull = true;
                }
            } else {
                let mut sub = [0u8; 8];
                if w.read(h.ib, &mut sub).is_ok() {
                    sum += u32le(&sub, 4) as u64;
                }
            }
        }
        if absent {
            c.note(&mut probs, format!("  XBLOCK 0x{bid:x} lists a block that is not in the BBT"));
        } else {
            if tot as u64 != sum {
                let x = if lvl == 1 { "X" } else { "XX" };
                c.note(&mut probs, format!("  {x}BLOCK 0x{bid:x}: cbTotal {tot} != sum of children {sum}"));
            }
            if lvl == 1 && notfull {
                c.note(&mut probs, format!("  XBLOCK 0x{bid:x}: a non-final block is not full"));
            }
        }
    }
    c.add(Cnt::Xblocks, probs);
    c.info(format!("xblocks: {n} data-tree blocks checked, {probs} problems"));
    Ok(())
}

// ---- folder tables vs messages (the reader's view of the committed file) --------------------------------------------------------------

fn pc_has(p: &Pst, nid: u32, pid: u16) -> Option<i64> {
    let n = p.node_get(nid).ok()?;
    let pc = Pc::open(p, &n).ok()?;
    let (t, d) = pc.value(p, pid)?;
    Some(value_i64(t, &d, 0))
}

struct TblCtx<'a> {
    p: &'a Pst,
    probs: i32,
    listed: Vec<u32>,
}

fn walk_check_folder(c: &mut Chk, t: &mut TblCtx, nid: u32, name: &str, depth: u32) {
    let p = t.p;
    if depth > 64 {
        return;
    }
    let rows = match p.messages(nid) {
        Ok(r) => r,
        Err(_) => {
            c.note(&mut t.probs, format!("  folder {name}: cannot read contents table"));
            Vec::new()
        }
    };
    let nr = rows.len();
    let real_unread = rows.iter().filter(|r| r.flags & 1 == 0).count();
    if let Some(v) = pc_has(p, nid, 0x3602) {
        if v != nr as i64 {
            c.note(&mut t.probs, format!("  folder {name}: content count property {v} != {nr} table rows"));
        }
    }
    if let Some(v) = pc_has(p, nid, 0x3603) {
        if v != real_unread as i64 {
            c.note(&mut t.probs, format!("  folder {name}: unread property {v} != {real_unread} unread rows"));
        }
    }
    let kids = p.folder_children(nid).unwrap_or_default();
    let nk = kids.len();
    if let Some(flag) = pc_has(p, nid, 0x360A) {
        if (flag != 0) != (nk != 0) {
            c.note(&mut t.probs, format!("  folder {name}: has-subfolders property {flag} but {nk} subfolders"));
        }
    }
    for k in &kids {
        if let Some(e) = p.nbt_find(k.nid) {
            if e.parent != nid {
                c.note(&mut t.probs, format!("  folder {name}: nidParent of subfolder {} is 0x{:x}, expected 0x{nid:x}", k.name, e.parent));
            }
        }
    }
    for r in &rows {
        let mn = r.nid;
        t.listed.push(mn);
        let Some(e) = p.nbt_find(mn) else {
            c.note(&mut t.probs, format!("  folder {name}: row 0x{mn:x} has no message node"));
            continue;
        };
        if e.parent != nid {
            c.note(&mut t.probs, format!("  folder {name}: message 0x{mn:x} has nidParent 0x{:x}", e.parent));
        }
        let Ok(m) = p.open_message(mn) else {
            c.note(&mut t.probs, format!("  folder {name}: message 0x{mn:x} unreadable"));
            continue;
        };
        let mut diffs = 0;
        if m.str_prop(0x0037).unwrap_or_default() != r.subject {
            diffs += 1;
        }
        let mf = m.i64_prop(0x0E07, -1);
        if mf >= 0 && r.flags != 0 && mf as u32 != r.flags {
            diffs += 1;
        }
        let ms = m.i64_prop(0x0E08, -1);
        if ms >= 0 && r.size != 0 && ms != r.size {
            diffs += 1;
        }
        let mr = m.i64_prop(0x0E06, 0);
        if mr != 0 && r.received != 0 && mr != r.received {
            diffs += 1;
        }
        if diffs != 0 {
            c.note(
                &mut t.probs,
                format!("  folder {name}: row 0x{mn:x} differs from its message ({diffs} field(s): subject / flags / size / delivery time)"),
            );
        }
    }
    for k in &kids {
        walk_check_folder(c, t, k.nid, &k.name, depth + 1);
    }
}

fn check_tables(c: &mut Chk, p: &Pst) {
    let mut t = TblCtx { p, probs: 0, listed: Vec::new() };
    walk_check_folder(c, &mut t, ROOT, "(root)", 0);
    t.listed.sort_unstable();
    let lone = p.nbt.iter().filter(|e| e.nid & 0x1F == 4 && t.listed.binary_search(&e.nid).is_err()).count();
    c.add(Cnt::Tables, t.probs);
    c.info(format!("tables: {} messages listed in contents tables, {lone} message nodes not listed, {} problems", t.listed.len(), t.probs));
}

// ---- ID map and row versions ------------------------------------------------------------------------------------------------------------

fn check_idmap(c: &mut Chk, o: &mut Ops, tabs: &[u32]) -> Result<()> {
    if !o.idmap()?.present {
        c.info("idmap: no node 0xC01 in this file".into());
        return Ok(());
    }
    let mut probs = 0;
    let (mut rows, mut noid) = (0usize, 0usize);
    for &tn in tabs {
        let Ok(tc) = o.w.load_tc(tn) else { continue };
        let Some(ci) = tc.col(0x0E30) else { continue };
        for r in &tc.rows {
            rows += 1;
            let Some(v) = r.cell[ci].as_ref().filter(|v| v.len() == 16) else {
                noid += 1; // original rows of some files never had IDs
                continue;
            };
            let g: [u8; 16] = v[..].try_into().expect("16");
            let got = o.idmap()?.lookup(&g);
            if got != Some(r.rowid) {
                let hex: String = g.iter().map(|b| format!("{b:02x}")).collect();
                c.note(&mut probs, format!("  table 0x{tn:x} row 0x{:x}: ID {hex} maps to {}", r.rowid, got.unwrap_or(0)));
            }
        }
    }
    let recs: Vec<u32> = o.idmap()?.r.iter().map(|x| x.1).collect();
    let (mut live, mut stale) = (0usize, 0usize);
    for nid in recs.iter().copied().filter(|&n| n != 0) {
        live += 1;
        if matches!(o.w.node(nid), Err(e) if e.kind == crate::error::Kind::NotFound) {
            stale += 1;
            if stale <= 10 {
                c.note(&mut probs, format!("  record points to missing node 0x{nid:x} (should be 0)"));
            } else {
                probs += 1;
            }
        }
    }
    c.add(Cnt::Idmap, probs);
    c.info(format!(
        "idmap: {} records ({live} live), {rows} rows checked ({noid} without an ID, informational), {probs} problems",
        recs.len()
    ));
    Ok(())
}

fn check_rowvers(c: &mut Chk, o: &Ops, tabs: &[u32]) {
    let mut probs = 0;
    let mut vals: Vec<u32> = Vec::new();
    let mut top: Option<u32> = None;
    for &tn in tabs {
        if !matches!(tn & 0x1F, 0xD | 0xE) {
            continue;
        }
        let Ok(tc) = o.w.load_tc(tn) else { continue };
        let Some(ci) = tc.col(0x67F3) else { continue };
        for r in &tc.rows {
            let Some(v) = r.cell[ci].as_ref().filter(|v| v.len() >= 4) else { continue };
            let v = u32le(v, 0);
            if top.is_none_or(|t| v > t) {
                top = Some(v);
            }
            vals.push(v);
        }
    }
    let tot = vals.len();
    vals.sort_unstable();
    for i in 1..vals.len() {
        if vals[i] == vals[i - 1] && (i < 2 || vals[i - 2] != vals[i]) {
            c.note(&mut probs, format!("  row version 0x{:x} is used by more than one row", vals[i]));
        }
    }
    if let Some(t) = top.filter(|&t| t >= o.w.unique) {
        c.note(&mut probs, format!("  highest row version 0x{t:x} >= dwUnique 0x{:x}", o.w.unique));
    }
    c.add(Cnt::Rowver, probs);
    c.info(format!("rowvers: {tot} rows with a version, {probs} problems"));
}

// ---- messages: attachment sizes and local nid counters ---------------------------------------------------------------------------------

fn check_subnodes(c: &mut Chk, w: &Opw) -> Result<()> {
    let mut msgs_e: Vec<(u32, u64)> = Vec::new();
    w.bt_items(true, &mut |e| {
        let nid = u64le(e, 0) as u32;
        let bs = u64le(e, 16);
        if nid & 0x1F == 4 && bs != 0 {
            msgs_e.push((nid, bs));
        }
        Ok(())
    })?;
    let mut mx = [0u32; 32];
    let (mut probs, mut atts, mut msgs) = (0i32, 0usize, 0usize);
    for (nid, bs) in msgs_e {
        let Ok(subs) = w.subnodes(bs) else { continue }; // multi-level subnode trees are not examined
        msgs += 1;
        for s in &subs {
            let t = (s.nid & 0x1F) as usize;
            let idx = s.nid >> 5;
            if idx > mx[t] {
                mx[t] = idx;
            }
            if t != 5 {
                continue;
            }
            let Ok(hp) = w.leaf_blocks(s.bd) else { continue };
            if !(heap_is_heap(&hp) && heap_client(&hp) == 0xBC) {
                continue;
            }
            let own: Vec<WSub> = if s.bs != 0 {
                match w.subnodes(s.bs) {
                    Ok(o) => o,
                    Err(_) => continue, // a multi-level subnode tree: its sizes are not summed here
                }
            } else {
                Vec::new()
            };
            let (mut sum, mut stored, mut method) = (0u64, -1i64, -1i64);
            let walked = {
                let hpr = &hp;
                let mut cb = |k: &[u8], v: &[u8]| -> Result<()> {
                    let (pid, pt, hn) = (u16le(k, 0), u16le(v, 0), u32le(v, 2));
                    let fs = fixed_size(pt);
                    if fs != 0 && fs <= 4 {
                        // value stored inline in the record: its own size counts
                        sum += fs as u64;
                        if pid == 0x0E20 {
                            stored = hn as i32 as i64;
                        }
                        if pid == 0x3705 {
                            method = hn as i32 as i64;
                        }
                        return Ok(());
                    }
                    if hn == 0 {
                        return Ok(());
                    }
                    if hn & 0x1F != 0 {
                        // value in a subnode of the attachment
                        if let Some(x) = own.iter().find(|x| x.nid == hn) {
                            if let Ok(hb) = w.leaf_blocks(x.bd) {
                                sum += hb.iter().map(|b| b.len() as u64).sum::<u64>();
                            }
                        }
                        return Ok(());
                    }
                    if let Ok(d) = heap_get(hpr, hn) {
                        sum += d.len() as u64;
                    }
                    Ok(())
                };
                heap_bth_walk(&hp, heap_root(&hp), Some(&mut cb)).is_ok()
            };
            // only by-value attachments (method 1): the size of an embedded message or OLE object includes storage that is not a value
            if walked && method == 1 {
                atts += 1;
                if stored >= 0 && stored as u64 != sum {
                    c.note(
                        &mut probs,
                        format!("  attachment 0x{:x} of message 0x{nid:x}: PR_ATTACH_SIZE {stored} != {sum} (the sum of its property value sizes)", s.nid),
                    );
                } else if stored < 0 {
                    c.note(&mut probs, format!("  attachment 0x{:x} of message 0x{nid:x}: PR_ATTACH_SIZE is missing", s.nid));
                }
            }
        }
    }
    for t in [5usize, 0x1F] {
        // local attachment and LTP nids come from the header counters
        let hv = u32le(&w.hdr, 44 + 4 * t);
        if mx[t] > hv {
            let m = mx[t];
            c.note(
                &mut probs,
                format!("  local nids of type 0x{t:02x}: highest index in message subnodes {m} (0x{m:x}), header says {hv}   <-- below the highest NID in use"),
            );
        }
    }
    c.add(Cnt::Subnode, probs);
    c.info(format!("subnodes: {msgs} messages with subnodes, {atts} attachments, {probs} problems"));
    Ok(())
}

// ---- contents-table rows: the row-only cells ----------------------------------------------------------------------------------------------

fn check_rowcells(c: &mut Chk, o: &mut Ops, p: &Pst, tabs: &[u32]) -> Result<()> {
    let mut probs = 0;
    let mut rows = 0usize;
    for &tn in tabs {
        if tn & 0x1F != 0xE {
            continue;
        }
        let Ok(mut tc) = o.w.load_tc(tn) else { continue };
        let (c17, c30) = (tc.col(0x0E17), tc.col(0x3013));
        let (mut miss, mut short_rows, mut conv_rows) = (0usize, 0usize, 0usize);
        for r in 0..tc.rows.len() {
            rows += 1;
            if c17.is_some_and(|c| tc.rows[r].cell[c].is_none()) || c30.is_some_and(|c| tc.rows[r].cell[c].is_none()) {
                miss += 1;
            }
            if let Ok(mp) = o.w.pcprops_get_ex(tc.rows[r].rowid, 1) {
                if row_fill_missing(&mut tc, r, &mp, false) > 0 {
                    short_rows += 1;
                }
                if let (Some(c3), Some(want3)) = (c30, msg_conv_id(&mp)) {
                    if tc.rows[r].cell[c3].as_ref().is_some_and(|v| v[..] != want3[..]) {
                        conv_rows += 1;
                    }
                }
            }
        }
        let n = tc.rows.len();
        if conv_rows != 0 {
            c.note(&mut probs, format!("  contents table 0x{tn:x}: {conv_rows} of {n} rows have a conversation id (0x3013) other than the one Outlook writes (the conversation index's GUID, or MD5 of the topic when the index is not valid; SCANPST rewrites it and re-indexes the message)"));
        }
        if short_rows != 0 {
            c.note(&mut probs, format!("  contents table 0x{tn:x}: {short_rows} of {n} rows lack cells for columns of the table that the message has a value for (SCANPST: Contents Table row doesn't match sub-object)"));
        }
        if miss != 0 {
            c.note(&mut probs, format!("  contents table 0x{tn:x}: {miss} of {n} rows lack the row cells 0x0E17 / 0x3013 that Outlook writes (SCANPST adds them)"));
        }
    }
    let nbcc = fix_display_bcc(o, p, false)?;
    if nbcc != 0 {
        c.note(&mut probs, format!("  {nbcc} message(s) with Bcc recipients lack PidTagDisplayBcc (0x0E02) (SCANPST: minor inconsistencies; its repair adds the property)"));
    }
    c.add(Cnt::Rowcell, probs);
    c.info(format!("rowcells: {rows} message rows, {probs} problems"));
    Ok(())
}

fn check_amap(c: &mut Chk, w: &mut Opw) -> Result<()> {
    let (un, comp, hdr) = w.amap_state()?;
    let mut probs = 0;
    if un != 0 {
        c.note(&mut probs, format!("  {un} blocks / tree pages are referenced by the B-trees but not marked allocated in the AMaps   <-- SCANPST: Block is not allocated in AMAP"));
    }
    if comp != hdr {
        c.note(&mut probs, format!("  Computed cbAMapFree of {comp}, but header has {hdr}"));
    }
    let stale = w.fmap_state(false)?;
    if stale != 0 {
        c.note(&mut probs, format!("  {stale} FMap bytes disagree with their AMap's longest free run   <-- SCANPST: AMap page has csFree of X, but should have Y"));
        probs += stale as i32 - 1;
    }
    c.add(Cnt::Amap, probs);
    c.info(format!("amap: free {comp} (header {hdr}), {un} blocks not allocated, {probs} problems"));
    Ok(())
}

fn check_folders(c: &mut Chk, o: &mut Ops) -> Result<()> {
    let mut probs = 0;
    o.fo_repair_all(false, &mut |line: &str| c.note(&mut probs, line.to_string()))?;
    c.add(Cnt::Folder, probs);
    c.info(format!("folders: {probs} problems"));
    Ok(())
}

impl Pst {
    /// Read-only scan-style checks: the report and one text line per finding plus a summary line per check. Works on any handle.
    pub fn check(&self) -> Result<(CheckReport, String)> {
        if !matches!(self.fmt, Fmt::Uni512) {
            return Ok((CheckReport::default(), "the integrity check is not available for ANSI and 4K-page files\n".into()));
        }
        let mut c = Chk { out: Some(String::new()), rep: CheckReport::default() };
        let mut o = self.ops_begin_ro()?;
        let mut tabs = Vec::new();
        o.w.bt_items(true, &mut |e| {
            let nid = u64le(e, 0) as u32;
            if matches!(nid & 0x1F, 0xD..=0xF) {
                tabs.push(nid);
            }
            Ok(())
        })?;
        check_refs(&mut c, &o.w, None)?;
        check_nids(&mut c, &o.w)?;
        check_tables(&mut c, self);
        check_idmap(&mut c, &mut o, &tabs)?;
        check_xblocks(&mut c, &o.w)?;
        check_rowvers(&mut c, &o, &tabs);
        check_subnodes(&mut c, &o.w)?;
        check_rowcells(&mut c, &mut o, self, &tabs)?;
        check_amap(&mut c, &mut o.w)?;
        check_folders(&mut c, &mut o)?;
        Ok((c.rep, c.out.unwrap_or_default()))
    }
}
