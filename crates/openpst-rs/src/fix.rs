//! Fixes, in place and without rebuilding the file, the "minor inconsistencies" SCANPST reports in PST files (port of op_fix.c; see that
//! file for the rules R1-R13 and how each was found).

use std::collections::HashSet;

use crate::check::refs_collect;
use crate::edit::{heap_bth_walk, heap_client, heap_get, heap_is_heap};
use crate::error::{bail, Kind, Result};
use crate::folders::{folder_index_floor, utf16};
use crate::ltp::Pc;
use crate::ndb::{Fmt, Pst};
use crate::ops::{msg_conv_id, row_fill_missing, IdxGroup, Ops};
use crate::platform;
use crate::types::FixReport;
use crate::util::{u32le, u64le, wr32};
use crate::wr::{Opw, MAXALLOC};

const ROOT_HIER: u32 = 0x12D;

/// NIDs of the hierarchy and contents tables (types 0x0D / 0x0E), in NBT order.
fn tables_of(w: &Opw) -> Result<Vec<u32>> {
    let mut v = Vec::new();
    w.bt_items(true, &mut |e| {
        let nid = u64le(e, 0) as u32;
        if matches!(nid & 0x1F, 0xD | 0xE) {
            v.push(nid);
        }
        Ok(())
    })?;
    Ok(v)
}

/// (nid, parent) of the nodes of one type, in NBT order.
pub(crate) fn nodes_of_type(w: &Opw, t: u32) -> Result<Vec<(u32, u32)>> {
    let mut v = Vec::new();
    w.bt_items(true, &mut |e| {
        let nid = u64le(e, 0) as u32;
        if nid & 0x1F == t {
            v.push((nid, u32le(e, 24)));
        }
        Ok(())
    })?;
    Ok(v)
}

/// The replica blob (0x0E34) of any table row, else the message store's own.
pub(crate) fn fix_replica_blob(o: &Ops) -> Result<Option<Vec<u8>>> {
    for tn in tables_of(&o.w)? {
        let Ok(tc) = o.w.load_tc(tn) else { continue }; // unreadable tables are skipped
        let Some(ci) = tc.col(0x0E34) else { continue };
        for r in &tc.rows {
            if let Some(v) = &r.cell[ci] {
                if !v.is_empty() {
                    return Ok(Some(v.clone()));
                }
            }
        }
    }
    // no row has one yet (a store whose ID map is still empty): the message store's own 0x0E34
    if let Ok(sp) = o.w.pcprops_get_ex(0x21, 1) {
        if let Some(p) = sp.find(0x0E34) {
            if !p.v.is_empty() {
                return Ok(Some(p.v.clone()));
            }
        }
    }
    Ok(None)
}

/// Message properties read through the reader (the committed state): (pid, raw value) sorted by pid; fixed 2/3/4/A/B types are their
/// 4 inline bytes. Unreadable: no properties.
fn load_mprops(p: &Pst, nid: u32) -> Vec<(u16, Vec<u8>)> {
    let Ok(node) = p.node_get(nid) else { return Vec::new() };
    let Ok(pc) = Pc::open(p, &node) else { return Vec::new() };
    let mut out = Vec::with_capacity(pc.props.len());
    for pr in &pc.props {
        let raw = if matches!(pr.ptype, 0x0002 | 0x0003 | 0x0004 | 0x000A | 0x000B) {
            pr.hnid.to_le_bytes().to_vec()
        } else {
            pc.resolve(p, pr).map(|d| d.into_owned()).unwrap_or_default()
        };
        out.push((pr.pid, raw));
    }
    out.sort_by_key(|x| x.0);
    out
}

fn mfind(m: &[(u16, Vec<u8>)], pid: u16) -> Option<&Vec<u8>> {
    m.binary_search_by_key(&pid, |x| x.0).ok().map(|i| &m[i].1)
}

/// R3: messages missing from Outlook's message index (node 0xE01).
fn r3_index(o: &mut Ops, p: &Pst, apply: bool) -> Result<i32> {
    let e = match o.w.node(0xE01) {
        Ok(e) => e,
        Err(x) if x.kind == Kind::NotFound => return Ok(0),
        Err(x) => return Err(x),
    };
    let hp = o.w.leaf_blocks(e.bd)?;
    if !heap_is_heap(&hp) || heap_client(&hp) != 0xCC {
        return Ok(0);
    }
    let mut ms: Vec<u32> = Vec::new();
    {
        let hpr = &hp;
        let mut cb = |_k: &[u8], v: &[u8]| -> Result<()> {
            let lst = heap_get(hpr, u32le(v, 0))?;
            for c in lst.as_chunks::<4>().0 {
                ms.push(u32le(c, 0));
            }
            Ok(())
        };
        heap_bth_walk(&hp, 0x40, Some(&mut cb))?;
    }
    ms.sort_unstable();
    let missing: Vec<u32> = nodes_of_type(&o.w, 4)?.into_iter().map(|x| x.0).filter(|n| ms.binary_search(n).is_err()).collect();
    if missing.is_empty() {
        return Ok(0);
    }
    let count = missing.len() as i32;
    if !apply {
        return Ok(count);
    }
    // the bucket key is a function of the conversation GUID; only messages without a conversation index fall back to "next to the best
    // matching message with the same topic"
    let mut keyed: Vec<(u32, u32)> = Vec::new();
    let mut nokey: Vec<u32> = Vec::new();
    for &m in &missing {
        match o.w.msg_conv_key(m) {
            Some(k) => keyed.push((k, m)),
            None => nokey.push(m),
        }
    }
    let nm = if nokey.is_empty() { 0 } else { ms.len() };
    let topics: Vec<Vec<u8>> = (0..nm).map(|i| mfind(&load_mprops(p, ms[i]), 0x70).cloned().unwrap_or_default()).collect();
    let mut pairs: Vec<(u32, u32)> = Vec::new();
    let mut groups: Vec<IdxGroup> = Vec::new();
    for &mi in &nokey {
        let pn = load_mprops(p, mi);
        let tbytes = mfind(&pn, 0x70).cloned().unwrap_or_default();
        let (mut best, mut score) = (-1i64, -1i64);
        for ci in 0..nm {
            if topics[ci] != tbytes {
                continue;
            }
            let pc = load_mprops(p, ms[ci]);
            let sc = pn.iter().filter(|(pid, raw)| mfind(&pc, *pid).is_some_and(|q| q == raw)).count() as i64;
            if sc > score {
                best = ms[ci] as i64;
                score = sc;
            }
        }
        if best >= 0 {
            pairs.push((best as u32, mi));
        } else {
            match groups.iter_mut().find(|g| g.topic == tbytes) {
                Some(g) => g.nids.push(mi),
                None => groups.push(IdxGroup { topic: tbytes, nids: vec![mi] }),
            }
        }
    }
    if !pairs.is_empty() || !groups.is_empty() || !keyed.is_empty() {
        o.note_max_message_nid(&pairs, &groups, &keyed)?;
    }
    Ok(count)
}

// ---- R5 -------------------------------------------------------------------------------------------------------------------------------

fn hwm_note(mx: &mut [u32; 32], n: u32) {
    let t = (n & 0x1F) as usize;
    let i = n >> 5;
    if t == 0x06 || t == 0x07 || t == 0x10 {
        return; // these hold NID-shaped values / are derived from their folder: not counters
    }
    if i > mx[t] {
        mx[t] = i;
    }
}

fn hwm_walk(w: &Opw, mx: &mut [u32; 32], bs: u64, depth: u32) {
    if depth > 4 {
        return;
    }
    let Ok(s) = w.subnodes(bs) else { return };
    for e in &s {
        hwm_note(mx, e.nid);
        if e.bs != 0 {
            hwm_walk(w, mx, e.bs, depth + 1);
        }
    }
}

// ---- R11 ------------------------------------------------------------------------------------------------------------------------------

/// Contents rows that point at nothing or at another folder's message, messages missing from their folder's table, and folder counts that
/// differ from the rows. Returns the number of problems found (fixed when apply).
fn fix_tables(o: &mut Ops, apply: bool) -> Result<i32> {
    let fl = nodes_of_type(&o.w, 2)?;
    let ml = nodes_of_type(&o.w, 4)?;
    let mut count = 0;
    for &(f, _) in &fl {
        let tn = (f & !0x1F) | 0xE;
        if o.w.node(tn).is_err() {
            continue;
        }
        let mut tc = match o.w.load_tc(tn) {
            Ok(t) => t,
            Err(_) => {
                // a table that cannot be read at all: replaced by an empty one, the rows come back below
                count += 1;
                if apply {
                    if let Ok(fe) = o.w.node(f) {
                        o.w.node_del(tn)?;
                        o.fo_make_tables(f, fe.parent, true)?;
                    }
                }
                continue;
            }
        };
        if tc.cols.is_empty() {
            continue; // an empty table node: R8 rebuilds it first
        }
        let mut dirty = false;
        let mut r = tc.rows.len();
        while r > 0 {
            r -= 1;
            let rid = tc.rows[r].rowid;
            let ok = matches!(o.w.node(rid), Ok(me) if me.parent == f);
            if ok {
                continue;
            }
            count += 1;
            if apply {
                tc.remove(rid)?;
                dirty = true;
            }
        }
        for &(mn, mp) in &ml {
            // messages of this folder that its table does not list
            if mp != f || tc.find(mn).is_some() {
                continue;
            }
            count += 1;
            if !apply {
                continue;
            }
            tc.add_row(mn);
            let ri = tc.find(mn);
            if let (Some(ri), Some(c2)) = (ri, tc.col(0x67F2)) {
                tc.set_cell(ri, c2, &mn.to_le_bytes());
            }
            if let (Some(ri), Some(c3)) = (ri, tc.col(0x67F3)) {
                let v = o.next_row_ver();
                tc.set_cell(ri, c3, &v.to_le_bytes());
            }
            if let Ok(props) = o.w.pcprops_get_ex(mn, 1) {
                if let Some(ri) = tc.find(mn) {
                    for (q, pid) in [0x0E08u16, 0x0E07, 0x0E06].into_iter().enumerate() {
                        let want = if q == 2 { 8 } else { 4 };
                        if let (Some(ci), Some(pp)) = (tc.col(pid), props.find(pid)) {
                            if pp.v.len() == want {
                                let v = pp.v.clone();
                                tc.set_cell(ri, ci, &v);
                            }
                        }
                    }
                    row_fill_missing(&mut tc, ri, &props, true);
                }
            }
            dirty = true;
        }
        if dirty {
            o.w.store_tc(tn, &mut tc)?;
        }
        let cf = tc.col(0x0E07);
        let is_unread = |cell: &Option<Vec<u8>>| cell.as_ref().is_some_and(|v| v.len() >= 4 && u32le(v, 0) & 1 == 0);
        let mut rows = tc.rows.len() as i64;
        let mut unread = 0i64;
        if let Some(cf) = cf {
            unread = tc.rows.iter().filter(|r| is_unread(&r.cell[cf])).count() as i64;
        }
        if !apply {
            // a dry run did not remove the rows: count what would remain
            for row in &tc.rows {
                let ok = matches!(o.w.node(row.rowid), Ok(me) if me.parent == f);
                if !ok {
                    rows -= 1;
                    if cf.is_some_and(|cf| is_unread(&row.cell[cf])) {
                        unread -= 1;
                    }
                }
            }
        }
        if let Ok(pp) = o.w.pcprops_get_ex(f, 1) {
            let val = |pid: u16| pp.find(pid).filter(|p| p.v.len() >= 4).map(|p| u32le(&p.v, 0) as i32 as i64);
            let dc = val(0x3602).map_or(0, |v| if v != rows { (rows - v) as i32 } else { 0 });
            let du = val(0x3603).map_or(0, |v| if v != unread { (unread - v) as i32 } else { 0 });
            if dc != 0 || du != 0 {
                count += 1;
                if apply {
                    o.counts(f, dc, du)?;
                }
            }
        }
    }
    Ok(count)
}

// ---- R12: empty display-to / display-cc ------------------------------------------------------------------------------------------------

fn fix_empty_display(o: &mut Ops, apply: bool) -> Result<i32> {
    let ml = nodes_of_type(&o.w, 4)?;
    let mut count = 0;
    for &(nid, parent) in &ml {
        let Ok(mut pp) = o.w.pcprops_get_ex(nid, 2) else { continue };
        let mut dirty = false;
        for pid in [0x0E04u16, 0x0E03] {
            if pp.find(pid).is_some_and(|pr| pr.ext_nid == 0 && pr.v.is_empty() && (pr.ptype == 0x1F || pr.ptype == 0x1E)) {
                dirty = true;
                if apply {
                    pp.del(pid);
                }
            }
        }
        if !dirty {
            continue;
        }
        count += 1;
        if apply {
            o.w.pc_store(nid, &pp)?;
            let tn = (parent & !0x1F) | 0xE;
            if let Ok(mut tc) = o.w.load_tc(tn) {
                let mut changed = false;
                if let Some(ri) = tc.find(nid) {
                    for pid in [0x0E04u16, 0x0E03] {
                        if let Some(ci) = tc.col(pid) {
                            if tc.rows[ri].cell[ci].as_ref().is_some_and(|v| v.is_empty()) {
                                tc.rows[ri].cell[ci] = None;
                                changed = true;
                            }
                        }
                    }
                }
                if changed {
                    o.w.store_tc(tn, &mut tc)?;
                }
            }
        }
    }
    Ok(count)
}

// ---- R13: missing display-bcc ----------------------------------------------------------------------------------------------------------

pub(crate) fn fix_display_bcc(o: &mut Ops, p: &Pst, apply: bool) -> Result<i32> {
    let ml = nodes_of_type(&o.w, 4)?;
    let mut count = 0;
    for &(nid, _) in &ml {
        let names = {
            let Ok(m) = p.open_message(nid) else { continue }; // not a readable message: other rules deal with it
            if m.raw_prop(0x0E02).is_ok() {
                continue;
            }
            let Ok(rs) = m.recipients() else { continue };
            let mut names = String::new();
            for r in rs.iter().filter(|r| r.kind == 3) {
                let nm = if !r.name.is_empty() { &r.name } else { &r.email };
                if !names.is_empty() {
                    names.push_str("; ");
                }
                names.push_str(nm);
            }
            names
        };
        if names.is_empty() {
            continue;
        }
        count += 1;
        if apply {
            let u = utf16(&names);
            if u.len() <= MAXALLOC {
                // a longer list (over ~1,700 characters) is left for SCANPST
                if let Ok(mut pp) = o.w.pcprops_get_ex(nid, 2) {
                    pp.set(0x0E02, 0x1F, &u);
                    o.w.pc_store(nid, &pp)?;
                }
            }
        }
    }
    Ok(count)
}

fn any_issue(r: &FixReport) -> bool {
    r.total_issues() != 0
}

/// A new random ID that no object in the ID map owns yet.
fn fresh_id(o: &mut Ops) -> Result<[u8; 16]> {
    for _ in 0..64 {
        let mut g = [0u8; 16];
        platform::random(&mut g)?;
        if o.idmap()?.lookup(&g).is_none() {
            return Ok(g);
        }
    }
    bail!(Format, "no free ID")
}

/// One pass of all rules.
pub(crate) fn fix_run(o: &mut Ops, p: &Pst, apply: bool) -> Result<FixReport> {
    let mut rep = FixReport::default();
    let tabs = tables_of(&o.w)?;
    let blob = fix_replica_blob(o)?;
    let mut change = o.w.bid_next_b;
    let im_present = o.idmap()?.present;

    // ---- R7 ----
    {
        let (un, comp, hdr) = o.w.amap_state()?;
        if un != 0 || comp != hdr {
            rep.amap_issues = un as i32 + (comp != hdr) as i32;
            if apply {
                o.w.amap_repair()?;
            }
        }
        let stale = o.w.fmap_state(apply)?;
        rep.amap_issues += stale as i32;
    }

    // ---- R1 ----
    for &tn in &tabs {
        let Ok(mut tc) = o.w.load_tc(tn) else { continue };
        let (Some(c30), true, Some(b)) = (tc.col(0x0E30), im_present, blob.as_ref()) else { continue };
        let (c33, c34) = (tc.col(0x0E33), tc.col(0x0E34));
        let mut changed = false;
        for r in 0..tc.rows.len() {
            if tc.rows[r].cell[c30].as_ref().is_some_and(|v| !v.is_empty()) {
                continue;
            }
            if tn == ROOT_HIER && tc.rows[r].rowid & 0x1F != 2 {
                continue; // search folders in the root table carry no ID
            }
            rep.rows_without_ids += 1;
            if apply {
                let g = fresh_id(o)?;
                tc.set_cell(r, c30, &g);
                if let Some(c33) = c33 {
                    change += 4;
                    tc.set_cell(r, c33, &change.to_le_bytes());
                }
                if let Some(c34) = c34 {
                    tc.set_cell(r, c34, b);
                }
                let rid = tc.rows[r].rowid;
                o.idmap()?.add(&g, rid);
                changed = true;
            }
        }
        if changed {
            o.w.store_tc(tn, &mut tc)?;
        }
    }

    // ---- R14 ---- rows whose ID does not map back to them in the ID map (check: "ID ... maps to N"): when another object owns the ID
    // (duplicate IDs, e.g. from a file built by tools that reused IDs) the row gets a new ID like R1; when the ID has no record, the
    // record is added and the row keeps its ID.
    for &tn in &tabs {
        let Ok(mut tc) = o.w.load_tc(tn) else { continue };
        let (Some(c30), true, Some(b)) = (tc.col(0x0E30), im_present, blob.as_ref()) else { continue };
        let (c33, c34) = (tc.col(0x0E33), tc.col(0x0E34));
        let mut changed = false;
        for r in 0..tc.rows.len() {
            let Some(id) = tc.rows[r].cell[c30].as_ref().filter(|v| v.len() == 16) else { continue };
            let id: [u8; 16] = id[..].try_into().expect("16");
            let rid = tc.rows[r].rowid;
            let got = o.idmap()?.lookup(&id);
            if got == Some(rid) {
                continue;
            }
            rep.id_conflicts += 1;
            if !apply {
                continue;
            }
            if got.is_none() {
                o.idmap()?.add(&id, rid);
                continue;
            }
            let g = fresh_id(o)?;
            tc.set_cell(r, c30, &g);
            if let Some(c33) = c33 {
                change += 4;
                tc.set_cell(r, c33, &change.to_le_bytes());
            }
            if let Some(c34) = c34 {
                tc.set_cell(r, c34, b);
            }
            o.idmap()?.add(&g, rid);
            changed = true;
        }
        if changed {
            o.w.store_tc(tn, &mut tc)?;
        }
    }

    // ---- R2 ----
    {
        let n = o.idmap()?.r.len();
        for i in 0..n {
            let nid = o.idmap()?.r[i].1;
            if nid == 0 {
                continue;
            }
            if let Err(e) = o.w.node(nid) {
                if e.kind == Kind::NotFound {
                    rep.dangling_idmap += 1;
                    if apply {
                        o.idmap()?.zero_nid(nid);
                    }
                }
            }
        }
    }

    // ---- R3 ----
    rep.messages_not_indexed = r3_index(o, p, apply)?;

    // ---- R4 ----
    {
        let mut rt = Vec::new();
        for &tn in &tabs {
            let Ok(tc) = o.w.load_tc(tn) else { continue };
            let Some(ci) = tc.col(0x67F3) else { continue };
            rt.push((tn, tc, ci));
        }
        let val = |c: &Option<Vec<u8>>| c.as_ref().filter(|v| v.len() >= 4).map(|v| u32le(v, 0));
        let mut seen: HashSet<u32> = HashSet::new();
        let mut top: Option<u32> = None;
        let mut issues = 0;
        for (_, tc, ci) in &rt {
            for row in &tc.rows {
                let Some(v) = val(&row.cell[*ci]) else { continue };
                if !seen.insert(v) {
                    issues += 1;
                }
                if top.is_none_or(|t| v > t) {
                    top = Some(v);
                }
            }
        }
        if top.is_some_and(|t| t >= o.w.unique) {
            issues += 1;
        }
        rep.row_version_issues = issues;
        if apply && issues != 0 {
            if let Some(t) = top {
                if t > o.w.unique {
                    o.w.unique = t;
                }
            }
            seen.clear();
            for (tn, tc, ci) in rt.iter_mut() {
                let mut dirty = false;
                for r in 0..tc.rows.len() {
                    let Some(v) = val(&tc.rows[r].cell[*ci]) else { continue };
                    if !seen.insert(v) {
                        let nv = o.next_row_ver();
                        tc.set_cell(r, *ci, &nv.to_le_bytes());
                        dirty = true;
                    }
                }
                if dirty {
                    o.w.store_tc(*tn, tc)?;
                }
            }
        }
    }

    // ---- R5 ----
    {
        let mut mx = [0u32; 32];
        let w = &o.w;
        let mut ents: Vec<(u32, u64)> = Vec::new();
        w.bt_items(true, &mut |e| {
            ents.push((u64le(e, 0) as u32, u64le(e, 16)));
            Ok(())
        })?;
        for (nid, bs) in ents {
            hwm_note(&mut mx, nid);
            if bs != 0 {
                hwm_walk(w, &mut mx, bs, 0);
            }
        }
        for (t, &m) in mx.iter().enumerate() {
            if m == 0 {
                continue;
            }
            let cur = u32le(&o.w.hdr, 44 + 4 * t);
            if m > cur {
                rep.nid_mark_issues += 1;
                if apply {
                    wr32(&mut o.w.hdr, 44 + 4 * t, m);
                }
            }
        }
        // rule 43: the folder counter covers the counters of the folder-indexed table types (SCANPST "Folder invalid high-water-mark")
        let fl = folder_index_floor(&o.w);
        if u32le(&o.w.hdr, 44 + 8) < fl {
            rep.nid_mark_issues += 1;
            if apply {
                wr32(&mut o.w.hdr, 44 + 8, fl);
            }
        }
    }

    // ---- R6 ----
    for &tn in &tabs {
        if tn & 0x1F != 0xE {
            continue;
        }
        let Ok(mut tc) = o.w.load_tc(tn) else { continue };
        let (c17, c30) = (tc.col(0x0E17), tc.col(0x3013));
        let mut dirty = false;
        for r in 0..tc.rows.len() {
            if let Some(c) = c17 {
                if tc.rows[r].cell[c].is_none() {
                    rep.rowcell_issues += 1;
                    if apply {
                        tc.set_cell(r, c, &[0, 0, 0, 0]);
                        dirty = true;
                    }
                }
            }
            if let Some(c) = c30 {
                if tc.rows[r].cell[c].is_none() {
                    rep.rowcell_issues += 1;
                    if apply {
                        let mut g = [0u8; 16];
                        platform::random(&mut g)?;
                        g[7] = (g[7] & 0x0F) | 0x40; // a version-4 GUID, like Outlook's own
                        g[8] = (g[8] & 0x3F) | 0x80;
                        tc.set_cell(r, c, &g);
                        dirty = true;
                    }
                }
            }
        }
        if dirty {
            o.w.store_tc(tn, &mut tc)?;
        }
    }

    // ---- R10 ----
    for &tn in &tabs {
        if tn & 0x1F != 0xE {
            continue;
        }
        let Ok(mut tc) = o.w.load_tc(tn) else { continue };
        const PIDS: [u16; 3] = [0x0E08, 0x0E07, 0x0E06];
        let cols: Vec<Option<usize>> = PIDS.iter().map(|&p| tc.col(p)).collect();
        let c3 = tc.col(0x3013);
        let mut dirty = false;
        for r in 0..tc.rows.len() {
            let Ok(mp) = o.w.pcprops_get_ex(tc.rows[r].rowid, 1) else { continue }; // no readable message: the other rules deal with that
            for k in 0..3 {
                let Some(ck) = cols[k] else { continue };
                let want = if k == 2 { 8 } else { 4 };
                let Some(pv) = mp.find(PIDS[k]).filter(|p| p.v.len() == want) else { continue };
                let has_cell = tc.rows[r].cell[ck].as_ref().is_some_and(|v| v.len() == want);
                if has_cell && tc.rows[r].cell[ck].as_deref() == Some(&pv.v[..]) {
                    continue;
                }
                rep.rowsync_issues += 1;
                if apply {
                    let v = pv.v.clone();
                    tc.set_cell(r, ck, &v);
                    dirty = true;
                }
            }
            // 0x3013 = the conversation id Outlook writes
            if let (Some(c3), Some(want3)) = (c3, msg_conv_id(&mp)) {
                if tc.rows[r].cell[c3].as_deref() != Some(&want3[..]) {
                    rep.rowsync_issues += 1;
                    if apply {
                        tc.set_cell(r, c3, &want3);
                        dirty = true;
                    }
                }
            }
            let added = row_fill_missing(&mut tc, r, &mp, apply);
            if added != 0 {
                rep.rowsync_issues += added as i32;
                dirty = dirty || apply;
            }
        }
        if dirty {
            o.w.store_tc(tn, &mut tc)?;
        }
    }

    drop(blob);
    // ---- R11 ---- (before R8, which adds the rows a message needs in its own folder)
    rep.table_issues = fix_tables(o, apply)?;
    // ---- R12 ----
    rep.rowsync_issues += fix_empty_display(o, apply)?;
    // ---- R13 ----
    rep.rowsync_issues += fix_display_bcc(o, p, apply)?;
    // ---- R8 ----
    rep.folder_issues = o.fo_repair_all(apply, &mut |_| {})?;
    // ---- R9 ---- (last: earlier rules may add references)
    {
        let (orphans, fixes) = refs_collect(&o.w)?;
        rep.refs_issues = (orphans.len() + fixes.len()) as i32;
        if apply {
            for b in orphans {
                o.w.bbt_drop(b)?;
            }
            for (b, c) in fixes {
                o.w.bbt_set_cref(b, c)?;
            }
        }
    }
    if apply && any_issue(&rep) {
        o.note_max_message_nid(&[], &[], &[])?;
    }
    Ok(rep)
}

impl Pst {
    /// Fixes known "minor inconsistencies" that SCANPST reports. apply false: only count (works on a read-only handle); apply true:
    /// repair in one transaction, then repeat (at most four more passes) while a pass still finds something. The report is the first pass's.
    pub fn fix(&mut self, apply: bool) -> Result<FixReport> {
        if !matches!(self.fmt, Fmt::Uni512) {
            bail!(Unsupported, "the fixer supports Unicode files with 512-byte pages only");
        }
        if !apply {
            let mut o = self.ops_begin_ro()?;
            return fix_run(&mut o, self, false);
        }
        if !self.writable {
            bail!(State, "the file was opened read-only (use OPST_OPEN_WRITE)");
        }
        let mut o = self.ops_begin()?;
        let rep = fix_run(&mut o, self, true)?;
        self.ops_commit(o)?;
        for _ in 0..4 {
            let mut o2 = self.ops_begin_ro()?;
            let next = fix_run(&mut o2, self, false)?;
            drop(o2);
            if !any_issue(&next) {
                break;
            }
            let mut o2 = self.ops_begin()?;
            fix_run(&mut o2, self, true)?;
            self.ops_commit(o2)?;
        }
        Ok(rep)
    }
}
