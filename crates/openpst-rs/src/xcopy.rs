//! Copy messages from one PST file into a folder of another (port of op_xcopy.c).
//!
//! For every message (the source is only read): the message node with its recipient / attachment sub-nodes is cloned into the destination
//! as new, independent blocks; named property ids (0x8000+) are translated through both files' name-to-id maps (names missing in the
//! destination are added; properties whose name is unknown in the source are dropped); the contents-table row gets ID cells, an ID-map
//! record and a unique row version; folder counts, the highest message NID and the NID high-water marks are updated.

use crate::edit::{heap_bth_walk, heap_client, heap_get, heap_grow_item, heap_is_heap, heap_root, Hb, PcProps, Tctx, WSub};
use crate::error::{bail, err, Kind, Result};
use crate::fix::fix_replica_blob;
use crate::ndb::{Fmt, Pst};
use crate::npm::NameMap;
use crate::ops::{ops_unread, row_conv_key, Ops};
use crate::platform;
use crate::util::{u16le, u32le};
use crate::wr::Opw;

/// from -> to (0 = drop the property)
type PidMap = Vec<(u16, u16)>;

fn pidmap_find(m: &PidMap, from: u16) -> Option<u16> {
    m.iter().find(|e| e.0 == from).map(|e| e.1)
}

/// Named property ids in a property context (ascending); empty for anything else.
fn named_pids(h: &Hb) -> Result<Vec<u16>> {
    let mut out: Vec<u16> = Vec::new();
    if !heap_is_heap(h) || heap_client(h) != 0xBC {
        return Ok(out);
    }
    heap_bth_walk(
        h,
        heap_root(h),
        Some(&mut |k: &[u8], _v: &[u8]| {
            let pid = u16le(k, 0);
            if pid >= 0x8000 && !out.contains(&pid) {
                out.push(pid);
            }
            Ok(())
        }),
    )?;
    out.sort_unstable();
    Ok(out)
}

/// Re-keys the properties of a property context heap (single-level BTH).
fn pc_remap(h: &mut Hb, tmap: &PidMap) -> Result<()> {
    if !heap_is_heap(h) || heap_client(h) != 0xBC {
        return Ok(());
    }
    let hd = heap_get(h, heap_root(h))?;
    if hd.len() < 8 {
        bail!(Format, "bad BTH header");
    }
    if hd[3] != 0 {
        bail!(Unsupported, "a property context with an index level cannot be re-keyed (more than ~440 properties)");
    }
    let leaf = u32le(hd, 4);
    let old = heap_get(h, leaf)?.to_vec();
    let mut recs: Vec<(u16, [u8; 6])> = Vec::with_capacity(old.len() / 8);
    for i in 0..old.len() / 8 {
        let mut pid = u16le(&old, i * 8);
        if pid >= 0x8000 {
            match pidmap_find(tmap, pid) {
                Some(to) if to != 0 => pid = to,
                _ => continue,
            }
        }
        let mut rest = [0u8; 6];
        rest.copy_from_slice(&old[i * 8 + 2..i * 8 + 8]);
        recs.push((pid, rest));
    }
    recs.sort_by_key(|r| r.0); // stable, like Python's sort
    let mut nw = Vec::with_capacity(recs.len() * 8);
    for (pid, rest) in &recs {
        nw.extend_from_slice(&pid.to_le_bytes());
        nw.extend_from_slice(rest);
    }
    if nw != old && !heap_grow_item(h, leaf, &nw)? {
        bail!(Unsupported, "no room to re-key a property context");
    }
    Ok(())
}

/// Named property ids among a table context's columns (ascending); empty for anything else.
fn tc_named_pids(h: &Hb) -> Result<Vec<u16>> {
    let mut out: Vec<u16> = Vec::new();
    if !heap_is_heap(h) || heap_client(h) != 0x7C {
        return Ok(out);
    }
    let ti = heap_get(h, heap_root(h))?;
    let n = ti.get(1).copied().unwrap_or(0) as usize;
    if ti.len() < 22 + 8 * n {
        bail!(Format, "bad TCINFO");
    }
    for i in 0..n {
        let pid = u16le(ti, 22 + 8 * i + 2);
        if pid >= 0x8000 && !out.contains(&pid) {
            out.push(pid);
        }
    }
    out.sort_unstable();
    Ok(out)
}

/// Re-keys the named-property columns of a table context (a message's attachment or recipient table) like [`pc_remap`] re-keys the
/// objects, so that the cells keep matching them (SCANPST: "Attachment table ..., row doesn't match sub-object"). The column
/// descriptors are re-sorted by tag; the rows are unchanged. A column whose name is unknown in the source keeps its id.
fn tc_remap(h: &mut Hb, tmap: &PidMap) -> Result<()> {
    if !heap_is_heap(h) || heap_client(h) != 0x7C {
        return Ok(());
    }
    let root = heap_root(h);
    let old = heap_get(h, root)?.to_vec();
    let n = old.get(1).copied().unwrap_or(0) as usize;
    if old.len() < 22 + 8 * n {
        bail!(Format, "bad TCINFO");
    }
    let mut cols: Vec<[u8; 8]> = old[22..22 + 8 * n].as_chunks::<8>().0.to_vec();
    for c in &mut cols {
        let pid = u16le(c, 2);
        if pid >= 0x8000 {
            if let Some(to) = pidmap_find(tmap, pid).filter(|&t| t != 0) {
                c[2..4].copy_from_slice(&to.to_le_bytes());
            }
        }
    }
    cols.sort_by_key(|c| u32le(c, 0)); // stable
    let mut nw = old.clone();
    for (i, c) in cols.iter().enumerate() {
        nw[22 + 8 * i..30 + 8 * i].copy_from_slice(c);
    }
    if nw != old && !heap_grow_item(h, root, &nw)? {
        bail!(Unsupported, "no room to re-key a table");
    }
    Ok(())
}

struct XCtx {
    snpm: NameMap,
    dnpm: NameMap,
    tmap: PidMap,
    hw: Vec<u32>,
    /// This message's data blocks copied so far: source bid -> destination bid.
    shared: Vec<(u64, u64)>,
}

impl XCtx {
    fn translate(&mut self, pids: &[u16]) -> Result<()> {
        for &pid in pids {
            if pidmap_find(&self.tmap, pid).is_some() {
                continue;
            }
            let np = match self.snpm.name_of(pid as u32) {
                Some(nm) => self.dnpm.add(&nm)? as u16,
                None => 0,
            };
            self.tmap.push((pid, np));
        }
        Ok(())
    }

    /// A sub-node that is not a property context is copied as it is, except that a message's own tables (`tables`: recipient /
    /// attachment table) get their named-property columns re-keyed.
    fn clone_plain(&mut self, src: &Opw, dst: &mut Opw, bd: u64, bs: u64, tables: bool) -> Result<(u64, u64)> {
        let mut blocks = src.leaf_blocks(bd)?;
        if tables {
            let pids = tc_named_pids(&blocks)?;
            self.translate(&pids)?;
            tc_remap(&mut blocks, &self.tmap)?;
        }
        // a data block the source shares between sub-nodes of one message (Outlook stores a large attachment-table cell and the
        // attachment's own value in the same block) stays shared: SCANPST reports the row as not matching the attachment otherwise
        let known = if !tables && bd != 0 { self.shared.iter().find(|s| s.0 == bd).map(|s| s.1) } else { None };
        let nbd = match known {
            Some(d) => {
                dst.add_ref(d)?;
                d
            }
            None => {
                let d = dst.put_blocks(&blocks)?;
                if !tables && bd != 0 {
                    self.shared.push((bd, d));
                }
                d
            }
        };
        let nbs = if bs != 0 { self.clone_subs(src, dst, bs, false)? } else { 0 };
        Ok((nbd, nbs))
    }

    /// A property context node (message, attachment) with its sub-nodes.
    fn clone_pc(&mut self, src: &Opw, dst: &mut Opw, bd: u64, bs: u64) -> Result<(u64, u64)> {
        let mut blocks = src.leaf_blocks(bd)?;
        let pids = named_pids(&blocks)?;
        self.translate(&pids)?;
        pc_remap(&mut blocks, &self.tmap)?;
        let nbd = dst.put_blocks(&blocks)?;
        let nbs = if bs != 0 { self.clone_subs(src, dst, bs, true)? } else { 0 };
        Ok((nbd, nbs))
    }

    fn clone_subs(&mut self, src: &Opw, dst: &mut Opw, bs: u64, pc: bool) -> Result<u64> {
        let subs = src.subnodes(bs)?;
        let mut ns = Vec::with_capacity(subs.len());
        for s in &subs {
            let (bd, b2) = if pc && s.nid & 0x1F == 5 {
                self.clone_pc(src, dst, s.bd, s.bs)? // attachment
            } else {
                // a message's / attachment's own recipient (0x692) and attachment (0x671) tables
                self.clone_plain(src, dst, s.bd, s.bs, pc && (s.nid == 0x692 || s.nid == 0x671))?
            };
            ns.push(WSub { nid: s.nid, bd, bs: b2 });
        }
        self.hw.extend(ns.iter().map(|s| s.nid));
        dst.put_subnodes(&ns)
    }
}

/// Copies `nids` of `srcp` into folder `dest` of the transaction's file; returns the new NIDs.
pub(crate) fn xc_copy(o: &mut Ops, srcp: &Pst, nids: &[u32], dest: u32) -> Result<Vec<u32>> {
    let src = srcp.ro_begin()?;
    let snpm = NameMap::load(&src)?;
    let dnpm = NameMap::load(&o.w)?;
    if !dnpm.present {
        bail!(Format, "the destination has no name-to-id map (node 0x61)");
    }
    let mut x = XCtx { snpm, dnpm, tmap: Vec::new(), hw: Vec::new(), shared: Vec::new() };
    let dtc_nid = (dest & !0x1F) | 0x0E;
    let mut dtc = o.w.load_tc(dtc_nid)?;
    let mut kn: Vec<(u32, u32)> = Vec::new();
    let blob = fix_replica_blob(o)?;
    let im_present = o.idmap()?.present;
    let mut change = o.w.bid_next_b;
    let (mut cnt, mut unread) = (0i32, 0i32);
    let mut cache: Vec<(u32, Tctx)> = Vec::new();
    let mut out = Vec::with_capacity(nids.len());
    for &m in nids {
        let e = match src.node(m) {
            Ok(e) if m & 0x1F == 4 => e,
            Ok(_) => bail!(NotFound, "message 0x{m:x} not found in the source file"),
            Err(er) if er.kind == Kind::NotFound => bail!(NotFound, "message 0x{m:x} not found in the source file"),
            Err(er) => return Err(er),
        };
        let tcn = (e.parent & !0x1F) | 0x0E;
        let ci = match cache.iter().position(|c| c.0 == tcn) {
            Some(i) => i,
            None => {
                cache.push((tcn, src.load_tc(tcn)?));
                cache.len() - 1
            }
        };
        let stc = &cache[ci].1;
        let row = stc.find(m).ok_or_else(|| err!(NotFound, "row 0x{m:x} not in table"))?;
        let mut vals = stc.row_pidvals(row);
        // row cells of named properties: re-keyed after the clone
        let mut named = PcProps::default();
        let mut i = 0;
        while i < vals.0.len() {
            if vals.0[i].pid >= 0x8000 {
                let p = vals.0.remove(i);
                named.set(p.pid, p.ptype, &p.v);
            } else {
                i += 1;
            }
        }
        let idx = u32le(&o.w.hdr, 44 + 4 * 4).wrapping_add(1);
        o.w.hdr[44 + 16..44 + 20].copy_from_slice(&idx.to_le_bytes());
        let nn = (idx << 5) | 4;
        x.shared.clear();
        let (nbd, nbs) = x.clone_pc(&src, &mut o.w, e.bd, e.bs)?;
        o.w.node_put(nn, nbd, nbs, dest)?;
        for p in &named.0 {
            // SCANPST compares these cells with the message: keep them under the destination's ids
            if let Some(to) = pidmap_find(&x.tmap, p.pid) {
                if to != 0 {
                    vals.set(to, p.ptype, &p.v);
                }
            }
        }
        vals.set(0x67F2, 3, &nn.to_le_bytes());
        let rv = o.next_row_ver();
        vals.set(0x67F3, 3, &rv.to_le_bytes());
        vals.del(0x0E30);
        vals.del(0x0E33);
        vals.del(0x0E34);
        if let (true, Some(b)) = (im_present, blob.as_ref()) {
            let mut g = [0u8; 16];
            platform::random(&mut g)?;
            vals.set(0x0E30, 0x0102, &g);
            change += 4;
            vals.set(0x0E33, 0x0014, &change.to_le_bytes());
            vals.set(0x0E34, 0x0102, b);
            o.idmap()?.add(&g, nn);
        }
        dtc.add_by_pid(nn, &vals)?;
        o.w.row_fill_node(&mut dtc, nn);
        o.w.row_sync_conv_id(&mut dtc, nn);
        // index the copy under both of its keys (see row_conv_key)
        let k1 = o.w.msg_conv_key(nn);
        if let Some(k) = k1 {
            kn.push((k, nn));
        }
        if let Some(k2) = row_conv_key(&dtc, nn) {
            if k1 != Some(k2) {
                kn.push((k2, nn));
            }
        }
        cnt += 1;
        unread += ops_unread(&vals) as i32;
        out.push(nn);
    }
    drop(cache);
    o.w.store_tc(dtc_nid, &mut dtc)?;
    o.counts(dest, cnt, unread)?;
    o.nm_save(&mut x.dnpm)?;
    if let Some(ne) = o.w.node_opt(0x61)? {
        if ne.bs != 0 {
            if let Ok(s) = o.w.subnodes(ne.bs) {
                x.hw.extend(s.iter().map(|s| s.nid));
            }
        }
    }
    o.bump_hwm(&x.hw);
    o.note_max_message_nid(&[], &[], &kn)?;
    Ok(out)
}

impl Pst {
    /// Copies messages of this file (only read) into folder `dest` of ANOTHER file `dst` (opened for writing): named properties are
    /// translated through both files' name-to-id maps, attachments are kept, ids / row versions are renewed. Afterwards the destination's
    /// message index is repaired (fixer rule R3). Returns the NIDs in the destination.
    pub fn copy_messages_to(&self, nids: &[u32], dst: &mut Pst, dest: u32) -> Result<Vec<u32>> {
        if !dst.writable {
            bail!(State, "the destination file was opened read-only (use OPST_OPEN_WRITE)");
        }
        if !matches!(self.fmt, Fmt::Uni512) {
            bail!(Unsupported, "copying out of ANSI and 4K-page files is not supported yet");
        }
        if platform::path_same(&self.path, &dst.path) {
            bail!(Arg, "source and destination are the same file (use opst_msgs_copy)");
        }
        let mut o = dst.ops_begin()?;
        if dest & 0x1F != 2 || o.w.node(dest).is_err() {
            bail!(Arg, "destination 0x{dest:x} is not a folder");
        }
        let new = xc_copy(&mut o, self, nids, dest)?;
        dst.ops_commit(o)?;
        dst.fix(true)?;
        Ok(new)
    }
}
