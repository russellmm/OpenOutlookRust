//! The Name-to-ID map (node 0x61): named property id <-> (GUID, name) lookup, adding names, saving (port of op_npm.c).
//!
//! Format (MS-PST 2.4.7): a property context with 0x0001 bucket count (normally 251), 0x0002 GUID stream, 0x0003 entry stream (8-byte
//! NAMEID records), 0x0004 string stream (length-prefixed UTF-16 names, 4-byte aligned), 0x1000 + n hash bucket n.

use std::cmp::Ordering;

use crate::edit::{heap_bth_walk, heap_client, heap_get, heap_is_heap, heap_root, HBuild, WSub};
use crate::error::{bail, Result};
use crate::ops::Ops;
use crate::util::{crc, stricmp_utf8, u16le, u32le, utf16_to_utf8, wr32};
use crate::wr::{Opw, BLOCKMAX, MAXALLOC};

const PS_MAPI: [u8; 16] = [0x29, 0x03, 0x02, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46];
const PS_PUBLIC_STRINGS: [u8; 16] = [0x08, 0x29, 0x03, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46];

#[derive(Clone, Copy)]
struct NmEnt {
    dw: u32,
    wg: u16,
    idx: u16,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct NmName {
    pub guid: Option<[u8; 16]>,
    pub is_string: bool,
    pub num: u32,
    pub name: String,
}

#[derive(Default)]
pub(crate) struct NameMap {
    pub present: bool,
    guids: Vec<[u8; 16]>,
    ent: Vec<NmEnt>,
    strings: Vec<u8>,
    buckets: u32,
    dirty: bool,
    /// streams that were stored in subnodes: (pid, nid)
    subs: Vec<(u16, u32)>,
}

impl NameMap {
    pub fn load(w: &Opw) -> Result<NameMap> {
        let mut m = NameMap { buckets: 251, ..Default::default() };
        let Some(e) = w.node_opt(0x61)? else { return Ok(m) };
        m.present = true;
        let hp = w.leaf_blocks(e.bd)?;
        if !(heap_is_heap(&hp) && heap_client(&hp) == 0xBC) {
            bail!(Format, "node 0x61 is not a property context");
        }
        let subs = w.subnodes(e.bs)?;
        let mut pr: Vec<(u16, u32)> = Vec::new();
        heap_bth_walk(
            &hp,
            heap_root(&hp),
            Some(&mut |k: &[u8], v: &[u8]| {
                pr.push((u16le(k, 0), u32le(v, 2)));
                Ok(())
            }),
        )?;
        let (mut g, mut en) = (Vec::new(), Vec::new());
        for &(pid, hn) in &pr {
            if pid == 1 {
                if hn != 0 {
                    m.buckets = hn;
                }
                continue;
            }
            if !(2..=4).contains(&pid) || hn == 0 {
                continue;
            }
            let data = if hn & 0x1F != 0 {
                m.subs.push((pid, hn));
                let s = subs.iter().find(|s| s.nid == hn);
                let Some(s) = s else { bail!(Format, "subnode 0x{hn:x} of the name map is missing") };
                w.leaf_blocks(s.bd)?.concat()
            } else {
                heap_get(&hp, hn)?.to_vec()
            };
            match pid {
                2 => g.extend_from_slice(&data),
                3 => en.extend_from_slice(&data),
                _ => m.strings.extend_from_slice(&data),
            }
        }
        m.guids = g.as_chunks::<16>().0.to_vec();
        m.ent = en.as_chunks::<8>().0.iter().map(|c| NmEnt { dw: u32le(c, 0), wg: u16le(c, 4), idx: u16le(c, 6) }).collect();
        Ok(m)
    }

    #[allow(dead_code)]
    pub fn count(&self) -> usize {
        self.ent.len()
    }

    fn guid_of(&self, wg: u16) -> Option<[u8; 16]> {
        let gi = (wg >> 1) as usize;
        match gi {
            1 => Some(PS_MAPI),
            2 => Some(PS_PUBLIC_STRINGS),
            _ if gi >= 3 && gi - 3 < self.guids.len() => Some(self.guids[gi - 3]),
            _ => None,
        }
    }

    /// UTF-8 name stored at `off` of the string stream ("" when out of range).
    fn string_at(&self, off: u32) -> String {
        let off = off as usize;
        if off + 4 > self.strings.len() {
            return String::new();
        }
        let mut n = u32le(&self.strings, off) as usize;
        if off + 4 + n > self.strings.len() {
            n = self.strings.len() - off - 4;
        }
        utf16_to_utf8(&self.strings[off + 4..off + 4 + n])
    }

    pub fn name_of(&self, propid: u32) -> Option<NmName> {
        let e = self.ent.iter().find(|e| 0x8000 + e.idx as u32 == propid)?;
        let is_string = e.wg & 1 != 0;
        Some(NmName {
            guid: self.guid_of(e.wg),
            is_string,
            num: if is_string { 0 } else { e.dw },
            name: if is_string { self.string_at(e.dw) } else { String::new() },
        })
    }

    /// Property id of a (GUID, name) pair; 0 when absent. Several entries with the same name: the last one wins.
    fn lookup(&self, n: &NmName) -> u32 {
        for e in self.ent.iter().rev() {
            let es = e.wg & 1 != 0;
            if es != n.is_string {
                continue;
            }
            if self.guid_of(e.wg) != n.guid {
                continue;
            }
            if es {
                if stricmp_utf8(&self.string_at(e.dw), &n.name) != Ordering::Equal {
                    continue;
                }
            } else if e.dw != n.num {
                continue;
            }
            return 0x8000 + e.idx as u32;
        }
        0
    }

    fn guid_index(&mut self, g: &[u8; 16]) -> u16 {
        if *g == PS_MAPI {
            return 1;
        }
        if *g == PS_PUBLIC_STRINGS {
            return 2;
        }
        if let Some(i) = self.guids.iter().position(|x| x == g) {
            return i as u16 + 3;
        }
        self.guids.push(*g);
        self.guids.len() as u16 - 1 + 3
    }

    /// The existing id or a new one.
    pub fn add(&mut self, n: &NmName) -> Result<u32> {
        let p = self.lookup(n);
        if p != 0 {
            return Ok(p);
        }
        if self.ent.len() >= 0x7FFF {
            bail!(Unsupported, "the named property table is full");
        }
        let Some(g) = n.guid else { bail!(Arg, "a named property needs a GUID") };
        let gi = self.guid_index(&g);
        let wg = (gi << 1) | u16::from(n.is_string);
        let dw = if n.is_string {
            let raw: Vec<u8> = n.name.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
            let dw = self.strings.len() as u32;
            self.strings.extend_from_slice(&(raw.len() as u32).to_le_bytes());
            self.strings.extend_from_slice(&raw);
            self.strings.resize(self.strings.len() + (4 - raw.len() % 4) % 4, 0);
            dw
        } else {
            n.num
        };
        let idx = self.ent.len() as u16;
        self.ent.push(NmEnt { dw, wg, idx });
        self.dirty = true;
        Ok(0x8000 + idx as u32)
    }

    /// Subnode ids of the name map's streams (for the NID high-water marks).
    #[allow(dead_code)]
    pub fn subnids(&self) -> Vec<u32> {
        self.subs.iter().map(|s| s.1).collect()
    }
}

impl Ops {
    pub fn nm_save(&mut self, m: &mut NameMap) -> Result<()> {
        if !m.dirty {
            return Ok(());
        }
        let w = &mut self.w;
        let e = w.node(0x61)?;
        let nb = m.buckets as usize;
        let mut st: Vec<(u16, Vec<u8>)> = Vec::new();
        st.push((2, m.guids.concat()));
        let mut en = Vec::with_capacity(m.ent.len() * 8);
        for x in &m.ent {
            en.extend_from_slice(&x.dw.to_le_bytes());
            en.extend_from_slice(&x.wg.to_le_bytes());
            en.extend_from_slice(&x.idx.to_le_bytes());
        }
        st.push((3, en));
        st.push((4, m.strings.clone()));
        // buckets, records in entry order; only non-empty buckets get a stream
        let mut bk: Vec<Vec<u8>> = vec![Vec::new(); nb];
        for x in &m.ent {
            let key = if x.wg & 1 != 0 {
                let d = x.dw as usize;
                let mut n = if d + 4 <= m.strings.len() { u32le(&m.strings, d) as usize } else { 0 };
                if d + 4 + n > m.strings.len() {
                    n = 0;
                }
                let lo = (d + 4).min(m.strings.len());
                crc(&m.strings[lo..lo + n]) // the PST CRC (no inversion) of the UTF-16LE name
            } else {
                x.dw
            };
            let b = ((key ^ x.wg as u32) % m.buckets) as usize;
            bk[b].extend_from_slice(&key.to_le_bytes());
            bk[b].extend_from_slice(&x.wg.to_le_bytes());
            bk[b].extend_from_slice(&x.idx.to_le_bytes());
        }
        for (b, d) in bk.into_iter().enumerate() {
            if !d.is_empty() {
                st.push((0x1000 + b as u16, d));
            }
        }
        st.sort_by_key(|s| s.0);

        let mut hb = HBuild::new(0xBC);
        let hh = hb.alloc(None, 8)?;
        let mut next_sub = 0x400u32 << 5;
        for &(_, nid) in &m.subs {
            next_sub = next_sub.max(nid & !0x1F);
        }
        next_sub += 0x20;
        let mut recs: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
        let mut vb = vec![0u8; 6];
        wr32(&mut vb, 2, m.buckets);
        vb[0] = 3;
        recs.push((1u16.to_le_bytes().to_vec(), vb));
        let mut var: Vec<(usize, usize)> = Vec::new(); // (stream index, record index)
        let mut subs: Vec<(u32, usize)> = Vec::new(); // (nid, stream index)
        let mut nxt = 3u32;
        for (i, (pid, data)) in st.iter().enumerate() {
            let mut v = vec![0u8; 6];
            v[..2].copy_from_slice(&0x0102u16.to_le_bytes());
            if data.len() > MAXALLOC {
                let mut nid = 0;
                for &(p, n) in &m.subs {
                    if p == *pid {
                        nid = n;
                    }
                }
                if nid == 0 {
                    nid = next_sub | 0x1F;
                    next_sub += 0x20;
                }
                subs.push((nid, i));
                wr32(&mut v, 2, nid);
            } else {
                wr32(&mut v, 2, nxt << 5);
                var.push((i, recs.len()));
                nxt += 1;
            }
            recs.push((pid.to_le_bytes().to_vec(), v));
        }
        hb.build_bth(2, 6, &recs, hh)?;
        let mut patched = false;
        for (j, &(si, ri)) in var.iter().enumerate() {
            let got = hb.alloc_data(&st[si].1)?;
            if got != (3 + j as u32) << 5 {
                wr32(&mut recs[ri].1, 2, got); // the heap spilled into another block
                patched = true;
            }
        }
        if patched {
            hb.patch_bth_leaf(0x40, &recs)?;
        }
        let blocks = hb.finalize(hh)?;
        let new_bd = w.put_blocks(&blocks)?;
        let mut ws = Vec::new();
        for &(nid, si) in &subs {
            let d = &st[si].1;
            let parts: Vec<&[u8]> = if d.is_empty() { vec![&d[..]] } else { d.chunks(BLOCKMAX).collect() };
            let bd = w.put_block_slices(&parts)?;
            ws.push(WSub { nid, bd, bs: 0 });
        }
        let new_bs = if ws.is_empty() { 0 } else { w.put_subnodes(&ws)? };
        w.node_put(0x61, new_bd, new_bs, e.parent)?;
        w.release(e.bd)?;
        if e.bs != 0 {
            w.release(e.bs)?;
        }
        m.dirty = false;
        Ok(())
    }
}
