//! Heap-on-node reading / editing / building, BTree-on-heap builder, table contexts, property contexts and node-level editing
//! through a writer transaction (port of op_edit.c / op_edit2.c).

use crate::error::{bail, err, Error, Kind, Result};
use crate::ndb::crypt_block;
use crate::util::{u16le, u32le, u64le, wr16, wr32};
use crate::ltp::BthCb;
use crate::wr::{Opw, BIGDISPLAY, BLOCKMAX, MAXALLOC};

fn bad(msg: String) -> Error {
    Error::new(Kind::Format, msg)
}

/// Data blocks of a node (decrypted).
pub(crate) type Hb = Vec<Vec<u8>>;

// ---- heap reading ------------------------------------------------------------------------------------------------------------

pub(crate) fn heap_is_heap(h: &Hb) -> bool {
    !h.is_empty() && h[0].len() >= 12 && h[0][2] == 0xEC
}
pub(crate) fn heap_client(h: &Hb) -> u8 {
    h[0][3]
}
pub(crate) fn heap_root(h: &Hb) -> u32 {
    u32le(&h[0], 4)
}

/// (block, start, end) of a heap item.
pub(crate) fn heap_loc(h: &Hb, hid: u32) -> Result<(usize, usize, usize)> {
    let idx = ((hid >> 5) & 0x7FF) as usize;
    let bi = (hid >> 16) as usize;
    if hid & 0x1F != 0 || idx == 0 || bi >= h.len() {
        return Err(bad(format!("bad HID 0x{hid:x}")));
    }
    let b = &h[bi];
    let bn = b.len();
    if bn < 2 {
        return Err(bad("bad heap block".into()));
    }
    let pm = u16le(b, 0) as usize;
    if pm + 4 > bn {
        return Err(bad("heap page map outside its block".into()));
    }
    if idx > u16le(b, pm) as usize {
        return Err(bad(format!("HID 0x{hid:x} out of range")));
    }
    if pm + 4 + 2 * idx + 2 > bn {
        return Err(bad("heap page map outside its block".into()));
    }
    let a = u16le(b, pm + 4 + 2 * (idx - 1)) as usize;
    let z = u16le(b, pm + 4 + 2 * (idx - 1) + 2) as usize;
    if a > z || z > bn {
        return Err(bad(format!("heap item 0x{hid:x} outside its block")));
    }
    Ok((bi, a, z))
}

pub(crate) fn heap_get(h: &Hb, hid: u32) -> Result<&[u8]> {
    let (b, s, e) = heap_loc(h, hid)?;
    Ok(&h[b][s..e])
}

fn bthw_rec(h: &Hb, x: u32, level: u32, cbk: usize, cbe: usize, cb: BthCb<'_>, depth: u32) -> Result<()> {
    if depth > 8 {
        return Err(bad("BTH too deep".into()));
    }
    let d = heap_get(h, x)?;
    if level == 0 {
        let sz = cbk + cbe;
        for i in 0..d.len() / sz {
            cb(&d[i * sz..i * sz + cbk], &d[i * sz + cbk..(i + 1) * sz])?;
        }
    } else {
        let sz = cbk + 4;
        for i in 0..d.len() / sz {
            bthw_rec(h, u32le(d, i * sz + cbk), level - 1, cbk, cbe, cb, depth + 1)?;
        }
    }
    Ok(())
}

/// Walks a BTH; `cb(key, value)` for each leaf record in order. Returns (cbKey, cbEnt).
pub(crate) fn heap_bth_walk(h: &Hb, hdr_hid: u32, cb: Option<BthCb<'_>>) -> Result<(usize, usize)> {
    let d = heap_get(h, hdr_hid)?;
    if d.len() < 8 || d[0] != 0xB5 {
        return Err(bad("bad BTH header".into()));
    }
    let (cbk, cbe, lv) = (d[1] as usize, d[2] as usize, d[3] as u32);
    let root = u32le(d, 4);
    let Some(cb) = cb else { return Ok((cbk, cbe)) };
    if root == 0 {
        return Ok((cbk, cbe));
    }
    if cbk + cbe == 0 {
        return Err(bad("bad BTH header".into()));
    }
    bthw_rec(h, root, lv, cbk, cbe, cb, 0)?;
    Ok((cbk, cbe))
}

#[allow(clippy::too_many_arguments)]
fn find_rec(h: &Hb, x: u32, level: u32, cbk: usize, cbe: usize, key: &[u8], depth: u32) -> Option<(usize, usize)> {
    if depth > 8 {
        return None;
    }
    let (b, s, e) = heap_loc(h, x).ok()?;
    let d = &h[b][s..e];
    if level == 0 {
        let sz = cbk + cbe;
        for i in 0..d.len() / sz {
            if d[i * sz..i * sz + cbk] == key[..cbk] {
                return Some((b, s + i * sz + cbk));
            }
        }
    } else {
        let sz = cbk + 4;
        for i in 0..d.len() / sz {
            if let Some(r) = find_rec(h, u32le(d, i * sz + cbk), level - 1, cbk, cbe, key, depth + 1) {
                return Some(r);
            }
        }
    }
    None
}

/// Block index and offset of the value of the BTH leaf record with `key`.
pub(crate) fn heap_find_record(h: &Hb, bth_hid: u32, key: &[u8]) -> Option<(usize, usize)> {
    let d = heap_get(h, bth_hid).ok()?;
    if d.len() < 8 || d[0] != 0xB5 {
        return None;
    }
    let root = u32le(d, 4);
    if root == 0 {
        return None;
    }
    let (lv, cbk, cbe) = (d[3] as u32, d[1] as usize, d[2] as usize);
    find_rec(h, root, lv, cbk, cbe, key, 0)
}

// ---- heap editing ------------------------------------------------------------------------------------------------------------

pub(crate) fn heap_fill_level(free_b: usize) -> u32 {
    const T: [(usize, u32); 15] = [
        (3584, 0),
        (2560, 1),
        (2048, 2),
        (1792, 3),
        (1536, 4),
        (1280, 5),
        (1024, 6),
        (768, 7),
        (512, 8),
        (256, 9),
        (128, 10),
        (64, 11),
        (32, 12),
        (16, 13),
        (8, 14),
    ];
    T.iter().find(|t| free_b >= t.0).map_or(15, |t| t.1)
}

fn set_fill(h: &mut Hb, blk: usize, fill: u32) {
    if blk < 8 {
        let mut v = u32le(&h[0], 8);
        v = (v & !(0xF << (4 * blk))) | (fill << (4 * blk));
        wr32(&mut h[0], 8, v);
    } else {
        let base = 8 + ((blk - 8) / 128) * 128;
        let pos = blk - base;
        let o = 2 + (pos >> 1);
        let sh = 4 * (pos & 1);
        if base < h.len() && o < h[base].len() {
            h[base][o] = ((h[base][o] as u32 & !(0xF << sh)) | (fill << sh)) as u8;
        }
    }
}

fn push16(b: &mut Vec<u8>, v: usize) {
    b.extend_from_slice(&(v as u16).to_le_bytes());
}

/// Replaces heap item `hid` by `nd` (any size) inside its block, shifting later items. true done, false no room.
pub(crate) fn heap_grow_item(h: &mut Hb, hid: u32, nd: &[u8]) -> Result<bool> {
    let (blk, _, _) = heap_loc(h, hid)?;
    let b = &h[blk];
    let bn = b.len();
    let idx = ((hid >> 5) & 0x7FF) as usize - 1;
    let pm = u16le(b, 0) as usize;
    let ca = u16le(b, pm) as usize;
    let cf = u16le(b, pm + 2) as usize;
    if pm + 4 + 2 * (ca + 1) > bn {
        return Err(bad("heap page map outside its block".into()));
    }
    let offs: Vec<usize> = (0..=ca).map(|i| u16le(b, pm + 4 + 2 * i) as usize).collect();
    let mut body = Vec::with_capacity(BLOCKMAX);
    let mut noffs = vec![0usize; ca + 1];
    body.extend_from_slice(&b[..offs[0]]);
    noffs[0] = offs[0];
    for i in 0..ca {
        if i == idx {
            body.extend_from_slice(nd);
        } else {
            body.extend_from_slice(&b[offs[i]..offs[i + 1]]);
        }
        noffs[i + 1] = body.len();
    }
    if body.len() & 1 != 0 {
        body.push(0);
    }
    let newpm = body.len();
    push16(&mut body, ca);
    push16(&mut body, cf);
    for &o in &noffs {
        push16(&mut body, o);
    }
    if body.len() > BLOCKMAX {
        return Ok(false);
    }
    let fill = heap_fill_level(BLOCKMAX - body.len());
    wr16(&mut body, 0, newpm as u16);
    if bn == BLOCKMAX {
        body.resize(BLOCKMAX, 0);
    }
    h[blk] = body;
    set_fill(h, blk, fill);
    Ok(true)
}

/// A new heap item at the end of the heap (last block, or a new one); no existing HID changes.
pub(crate) fn heap_append_item(h: &mut Hb, data: &[u8]) -> Result<u32> {
    let l = h.len() - 1;
    let b = &h[l];
    let bn = b.len();
    let pm = u16le(b, 0) as usize;
    let ca = u16le(b, pm) as usize;
    let cf = u16le(b, pm + 2) as usize;
    if pm + 4 + 2 * (ca + 1) > bn {
        return Err(bad("heap page map outside its block".into()));
    }
    let mut offs: Vec<usize> = (0..=ca).map(|i| u16le(b, pm + 4 + 2 * i) as usize).collect();
    let mut body = Vec::with_capacity(BLOCKMAX);
    body.extend_from_slice(&b[..offs[ca]]);
    body.extend_from_slice(data);
    offs.push(body.len());
    if body.len() & 1 != 0 {
        body.push(0);
    }
    let newpm = body.len();
    push16(&mut body, ca + 1);
    push16(&mut body, cf);
    for &o in &offs {
        push16(&mut body, o);
    }
    if body.len() <= BLOCKMAX && ca < 2046 {
        let fill = heap_fill_level(BLOCKMAX - body.len());
        wr16(&mut body, 0, newpm as u16);
        if bn == BLOCKMAX {
            body.resize(BLOCKMAX, 0);
        }
        h[l] = body;
        set_fill(h, l, fill);
        return Ok(((l << 16) | ((ca + 1) << 5)) as u32);
    }
    let nb = l + 1;
    if nb > 0xFFFF {
        bail!(Unsupported, "the heap has too many blocks");
    }
    // block 8, 136, 264 ... start with an HNBITMAPHDR: ibHnpm (2 bytes) + the fill levels of the next 128 blocks (64 bytes)
    let hdr = if nb >= 8 && (nb - 8).is_multiple_of(128) { 66 } else { 2 };
    if h[l].len() < BLOCKMAX {
        h[l].resize(BLOCKMAX, 0); // a non-final block must be full
    }
    let mut nbk = vec![0u8; hdr];
    nbk.extend_from_slice(data);
    if nbk.len() & 1 != 0 {
        nbk.push(0);
    }
    let npm = nbk.len();
    push16(&mut nbk, 1);
    push16(&mut nbk, 0);
    push16(&mut nbk, hdr);
    push16(&mut nbk, hdr + data.len());
    wr16(&mut nbk, 0, npm as u16);
    let fill = heap_fill_level(BLOCKMAX.saturating_sub(nbk.len()));
    h.push(nbk);
    set_fill(h, nb, fill);
    Ok(((nb << 16) | (1 << 5)) as u32)
}

#[allow(clippy::too_many_arguments)]
fn repoint_rec(h: &mut Hb, x: u32, level: u32, cbk: usize, cbe: usize, old: u32, new: u32, depth: u32) -> bool {
    if depth > 8 {
        return false;
    }
    let Ok((b, s, e)) = heap_loc(h, x) else { return false };
    let n = e - s;
    if level == 0 {
        let sz = cbk + cbe;
        for i in 0..n / sz {
            let at = s + i * sz + cbk;
            if cbe == 4 && u32le(&h[b], at) == old {
                wr32(&mut h[b], at, new);
                return true;
            }
        }
    } else {
        let sz = cbk + 4;
        for i in 0..n / sz {
            let child = u32le(&h[b], s + i * sz + cbk);
            if repoint_rec(h, child, level - 1, cbk, cbe, old, new, depth + 1) {
                return true;
            }
        }
    }
    false
}

/// In the BTH whose header is heap item `bth_hid`, changes the 4-byte value `old` to `new` (true = done).
pub(crate) fn heap_bth_repoint(h: &mut Hb, bth_hid: u32, old: u32, new: u32) -> bool {
    let Ok(d) = heap_get(h, bth_hid) else { return false };
    if d.len() < 8 {
        return false;
    }
    let root = u32le(d, 4);
    if root == 0 {
        return false;
    }
    let (lv, cbk, cbe) = (d[3] as u32, d[1] as usize, d[2] as usize);
    repoint_rec(h, root, lv, cbk, cbe, old, new, 0)
}

const BTH_MAX_ENT: usize = 1024;

struct BthNode {
    hid: u32,
    k: Vec<u32>,
    v: Vec<u32>,
    pos: usize,
}

/// Stores the entries into node `hid` (split in two when too large); returns the (first key, hid) of each part.
fn bth_store(h: &mut Hb, hid0: u32, k: &[u32], v: &[u32]) -> Result<Vec<(u32, u32)>> {
    let n = k.len();
    let (parts, split) = if n * 8 > MAXALLOC { (2, n / 2) } else { (1, n) };
    let mut hid = hid0;
    let mut out = Vec::new();
    for j in 0..parts {
        let (from, to) = if j == 0 { (0, split) } else { (split, n) };
        let mut buf = Vec::with_capacity((to - from) * 8);
        for i in from..to {
            buf.extend_from_slice(&k[i].to_le_bytes());
            buf.extend_from_slice(&v[i].to_le_bytes());
        }
        let nh = if j == 0 {
            if !heap_grow_item(h, hid, &buf)? {
                hid = heap_append_item(h, &buf)?;
            }
            hid
        } else {
            heap_append_item(h, &buf)?
        };
        out.push((k[from], nh));
    }
    Ok(out)
}

/// Sorted insert of (key -> value) into the BTH at heap item 0x40 (4-byte keys and values, any number of index levels).
pub(crate) fn heap_bth_insert(h: &mut Hb, key: u32, val: u32) -> Result<()> {
    let hd = heap_get(h, 0x40)?;
    if hd.len() < 8 || hd[0] != 0xB5 || hd[1] != 4 || hd[2] != 4 {
        return Err(bad("message index BTH has an unexpected shape".into()));
    }
    let lv = hd[3] as u32;
    let root = u32le(hd, 4);
    if root == 0 {
        // an empty index (a newly created file): the first record becomes the root leaf
        let mut rec = [0u8; 8];
        wr32(&mut rec, 0, key);
        wr32(&mut rec, 4, val);
        let nh = heap_append_item(h, &rec)?;
        let (b, s, _) = heap_loc(h, 0x40)?;
        wr32(&mut h[b], s + 4, nh);
        return Ok(());
    }
    let mut path: Vec<BthNode> = Vec::new();
    let mut cur = root;
    let mut level = lv;
    loop {
        let d = heap_get(h, cur)?;
        let n = d.len() / 8;
        if n > BTH_MAX_ENT - 2 {
            return Err(bad("message index node too large".into()));
        }
        let mut nd = BthNode {
            hid: cur,
            k: (0..n).map(|i| u32le(d, i * 8)).collect(),
            v: (0..n).map(|i| u32le(d, i * 8 + 4)).collect(),
            pos: 0,
        };
        if level == 0 {
            path.push(nd);
            break;
        }
        let mut pos = 0;
        for (i, &k) in nd.k.iter().enumerate().take(n) {
            if k <= key {
                pos = i;
            }
        }
        nd.pos = pos;
        cur = nd.v[pos];
        path.push(nd);
        level -= 1;
    }
    let np = path.len();
    let leaf = &mut path[np - 1];
    let mut at = 0;
    for &k in &leaf.k {
        if k == key {
            bail!(Format, "message index key 0x{key:08x} already present");
        }
        if k < key {
            at += 1;
        }
    }
    leaf.k.insert(at, key);
    leaf.v.insert(at, val);
    let (lh, lk, lvv) = (leaf.hid, leaf.k.clone(), leaf.v.clone());
    let mut ret = bth_store(h, lh, &lk, &lvv)?;
    for i in (1..np).rev() {
        let pn = &path[i - 1];
        let mut nk = Vec::new();
        let mut nv = Vec::new();
        nk.extend_from_slice(&pn.k[..pn.pos]);
        nv.extend_from_slice(&pn.v[..pn.pos]);
        for &(k, v) in &ret {
            nk.push(k);
            nv.push(v);
        }
        nk.extend_from_slice(&pn.k[pn.pos + 1..]);
        nv.extend_from_slice(&pn.v[pn.pos + 1..]);
        ret = bth_store(h, pn.hid, &nk, &nv)?;
    }
    let (b, s, _) = heap_loc(h, 0x40)?;
    if ret.len() == 1 {
        if ret[0].1 != root {
            wr32(&mut h[b], s + 4, ret[0].1);
        }
    } else {
        let mut buf = [0u8; 16];
        wr32(&mut buf, 0, ret[0].0);
        wr32(&mut buf, 4, ret[0].1);
        wr32(&mut buf, 8, ret[1].0);
        wr32(&mut buf, 12, ret[1].1);
        let nr = heap_append_item(h, &buf)?;
        let (b, s, _) = heap_loc(h, 0x40)?;
        wr32(&mut h[b], s + 4, nr);
        h[b][s + 3] = (lv + 1) as u8;
    }
    Ok(())
}

// ---- heap builder --------------------------------------------------------------------------------------------------------------

#[derive(Default)]
struct HbBlk {
    it: Vec<Vec<u8>>,
    used: usize,
}

/// Heap builder: items are collected per block, finalize() lays out the blocks (page maps, fill levels).
pub(crate) struct HBuild {
    client: u8,
    blk: Vec<HbBlk>,
}

fn hb_hdr(bi: usize) -> usize {
    if bi == 0 {
        12
    } else if bi >= 8 && (bi - 8).is_multiple_of(128) {
        66
    } else {
        2
    }
}

fn hb_fits(blk: &HbBlk, bi: usize, n: usize) -> bool {
    let mut end = hb_hdr(bi) + blk.used + n;
    end += end & 1;
    end + 4 + 2 * (blk.it.len() + 2) <= BLOCKMAX
}

impl HBuild {
    pub fn new(client: u8) -> HBuild {
        HBuild { client, blk: vec![HbBlk::default()] }
    }

    /// `data` None = n zero bytes.
    pub fn alloc(&mut self, data: Option<&[u8]>, n: usize) -> Result<u32> {
        if n == 0 || n > MAXALLOC {
            bail!(Arg, "heap allocation of {n} bytes not allowed");
        }
        let mut bi = self.blk.len() - 1;
        if !hb_fits(&self.blk[bi], bi, n) {
            self.blk.push(HbBlk::default());
            bi += 1;
            if bi > 0xFFFF || !hb_fits(&self.blk[bi], bi, n) {
                bail!(Unsupported, "heap too large");
            }
        }
        if self.blk[bi].it.len() >= 2046 {
            self.blk.push(HbBlk::default());
            bi += 1;
        }
        let blk = &mut self.blk[bi];
        let mut c = vec![0u8; n];
        if let Some(d) = data {
            c.copy_from_slice(&d[..n]);
        }
        blk.it.push(c);
        blk.used += n;
        Ok(((bi << 16) | (blk.it.len() << 5)) as u32)
    }

    pub fn alloc_data(&mut self, d: &[u8]) -> Result<u32> {
        self.alloc(Some(d), d.len())
    }

    /// Same size as the placeholder.
    pub fn set(&mut self, hid: u32, data: &[u8]) -> Result<()> {
        let bi = (hid >> 16) as usize;
        let idx = ((hid >> 5) & 0x7FF) as usize;
        if bi >= self.blk.len() || idx == 0 || idx > self.blk[bi].it.len() || self.blk[bi].it[idx - 1].len() != data.len() {
            bail!(Arg, "size changed for placeholder");
        }
        self.blk[bi].it[idx - 1].copy_from_slice(data);
        Ok(())
    }

    pub fn finalize(&self, user_root: u32) -> Result<Hb> {
        let nblk = self.blk.len();
        let mut fills = vec![0u32; nblk];
        let mut out: Hb = Vec::with_capacity(nblk);
        for (bi, blk) in self.blk.iter().enumerate() {
            let hdr = hb_hdr(bi);
            let mut body = vec![0u8; hdr];
            let mut offs = Vec::with_capacity(blk.it.len() + 1);
            offs.push(hdr);
            for it in &blk.it {
                body.extend_from_slice(it);
                offs.push(body.len());
            }
            if body.len() & 1 != 0 {
                body.push(0);
            }
            let pm = body.len();
            push16(&mut body, blk.it.len());
            push16(&mut body, 0);
            for &o in &offs {
                push16(&mut body, o);
            }
            fills[bi] = heap_fill_level(BLOCKMAX.saturating_sub(body.len()));
            wr16(&mut body, 0, pm as u16);
            if bi < nblk - 1 && body.len() < BLOCKMAX {
                body.resize(BLOCKMAX, 0);
            }
            out.push(body);
        }
        let b0 = &mut out[0];
        b0[2] = 0xEC;
        b0[3] = self.client;
        wr32(b0, 4, user_root);
        let mut fl = 0u32;
        for (i, &f) in fills.iter().enumerate().take(8) {
            fl |= f << (4 * i);
        }
        wr32(b0, 8, fl);
        let mut bi = 8;
        while bi < out.len() {
            for pos in 0..128 {
                let j = bi + pos;
                if j >= out.len() {
                    break;
                }
                out[bi][2 + (pos >> 1)] |= (fills[j] << (4 * (pos & 1))) as u8;
            }
            bi += 128;
        }
        Ok(out)
    }

    /// Rewrites the single BTH leaf `hid` (same size) after the value bytes of its records changed.
    pub fn patch_bth_leaf(&mut self, hid: u32, recs: &[(Vec<u8>, Vec<u8>)]) -> Result<()> {
        let mut buf = Vec::new();
        for (k, v) in recs {
            buf.extend_from_slice(k);
            buf.extend_from_slice(v);
        }
        self.set(hid, &buf)
    }

    /// BTH from sorted records; `hdr_hid` non-zero is the already allocated 8-byte header placeholder. Returns the header's HID.
    pub fn build_bth(&mut self, cbkey: usize, cbent: usize, recs: &[(Vec<u8>, Vec<u8>)], hdr_hid: u32) -> Result<u32> {
        let hh = if hdr_hid != 0 { hdr_hid } else { self.alloc(None, 8)? };
        let mut root = 0u32;
        let mut levels = 0u8;
        let n = recs.len();
        if n != 0 {
            let per = ((MAXALLOC * 9 / 10) / (cbkey + cbent)).max(1);
            let mut firstkey: Vec<Vec<u8>> = Vec::new();
            let mut hids: Vec<u32> = Vec::new();
            let mut i = 0;
            while i < n {
                let m = (n - i).min(per);
                let mut buf = Vec::with_capacity(m * (cbkey + cbent));
                for r in &recs[i..i + m] {
                    buf.extend_from_slice(&r.0[..cbkey]);
                    buf.extend_from_slice(&r.1[..cbent]);
                }
                hids.push(self.alloc_data(&buf)?);
                firstkey.push(recs[i].0[..cbkey].to_vec());
                i += per;
            }
            let per_i = ((MAXALLOC * 9 / 10) / (cbkey + 4)).max(1);
            while hids.len() > 1 {
                let nl = hids.len();
                let mut fk2 = Vec::new();
                let mut h2 = Vec::new();
                let mut i = 0;
                while i < nl {
                    let m = (nl - i).min(per_i);
                    let mut buf = Vec::with_capacity(m * (cbkey + 4));
                    for k in 0..m {
                        buf.extend_from_slice(&firstkey[i + k]);
                        buf.extend_from_slice(&hids[i + k].to_le_bytes());
                    }
                    h2.push(self.alloc_data(&buf)?);
                    fk2.push(firstkey[i].clone());
                    i += per_i;
                }
                firstkey = fk2;
                hids = h2;
                levels += 1;
            }
            root = hids[0];
        }
        let mut hd = [0xB5, cbkey as u8, cbent as u8, levels, 0, 0, 0, 0];
        wr32(&mut hd, 4, root);
        self.set(hh, &hd)?;
        Ok(hh)
    }
}

// ---- decoded node data ---------------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct WSub {
    pub nid: u32,
    pub bd: u64,
    pub bs: u64,
}

fn leaf_rec(w: &Opw, bid: u64, out: &mut Hb, depth: u32) -> Result<()> {
    if depth > 3 {
        return Err(bad("data tree too deep".into()));
    }
    let mut raw = w.read_block_raw(bid)?;
    if bid & 2 == 0 {
        crypt_block(w.crypt, false, &mut raw, bid as u32);
        out.push(raw);
        return Ok(());
    }
    if raw.len() < 8 || raw[0] != 1 {
        return Err(bad("expected an XBLOCK".into()));
    }
    let cent = u16le(&raw, 2) as usize;
    if 8 + cent * 8 > raw.len() {
        return Err(bad("XBLOCK is truncated".into()));
    }
    for i in 0..cent {
        leaf_rec(w, u64le(&raw, 8 + 8 * i), out, depth + 1)?;
    }
    Ok(())
}

impl Opw {
    /// Expands XBLOCKs; decrypts.
    pub fn leaf_blocks(&self, bid: u64) -> Result<Hb> {
        let mut out = Vec::new();
        leaf_rec(self, bid, &mut out, 0)?;
        Ok(out)
    }

    /// Stores blocks as a data tree.
    pub fn put_blocks(&mut self, blocks: &[Vec<u8>]) -> Result<u64> {
        let refs: Vec<&[u8]> = blocks.iter().map(|b| b.as_slice()).collect();
        self.put_block_slices(&refs)
    }

    pub fn put_block_slices(&mut self, blocks: &[&[u8]]) -> Result<u64> {
        if blocks.is_empty() {
            bail!(Arg, "no blocks to store");
        }
        if blocks.len() == 1 {
            return self.add_block(blocks[0], false, 2);
        }
        // A data tree records its total size in 32 bits and has at most two levels of 1021 entries: refuse a value it
        // cannot describe before writing anything (no message gets near 4 GiB; this keeps a bad size out of the file).
        let want: u64 = blocks.iter().map(|b| b.len() as u64).sum();
        if want > u32::MAX as u64 || blocks.len() > 1021 * 1021 {
            bail!(Arg, "value of {want} bytes is too large for a PST (the limit is 4 GiB per value)");
        }
        let mut ids = Vec::with_capacity(blocks.len());
        let mut total = 0u64;
        for b in blocks {
            ids.push(self.add_block(b, false, 2)?);
            total += b.len() as u64;
        }
        if blocks.len() <= 1021 {
            return self.xblock(1, &ids, total as u32);
        }
        let mut subs = Vec::new();
        let mut i = 0;
        while i < blocks.len() {
            let m = (blocks.len() - i).min(1021);
            let part: u32 = blocks[i..i + m].iter().map(|b| b.len() as u32).sum();
            subs.push(self.xblock(1, &ids[i..i + m], part)?);
            i += 1021;
        }
        self.xblock(2, &subs, total as u32)
    }

    /// Single SLBLOCK only; in stored order.
    pub fn subnodes(&self, bs: u64) -> Result<Vec<WSub>> {
        if bs == 0 {
            return Ok(Vec::new());
        }
        let raw = self.read_block_raw(bs)?;
        if raw.len() < 8 || raw[0] != 2 || raw[1] != 0 {
            bail!(Unsupported, "the subnode tree of this node is not a single SLBLOCK (not supported yet)");
        }
        let cent = u16le(&raw, 2) as usize;
        if 8 + cent * 24 > raw.len() {
            return Err(bad("subnode block is truncated".into()));
        }
        Ok((0..cent)
            .map(|i| WSub { nid: u64le(&raw, 8 + 24 * i) as u32, bd: u64le(&raw, 16 + 24 * i), bs: u64le(&raw, 24 + 24 * i) })
            .collect())
    }

    /// New SLBLOCK from the entries (sorted here); 0 when empty.
    pub fn put_subnodes(&mut self, e: &[WSub]) -> Result<u64> {
        if e.is_empty() {
            return Ok(0);
        }
        let mut s = e.to_vec();
        s.sort_by_key(|x| x.nid);
        let mut b = Vec::with_capacity(8 + 24 * s.len());
        b.extend_from_slice(&[2, 0]);
        b.extend_from_slice(&(s.len() as u16).to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        for x in &s {
            b.extend_from_slice(&(x.nid as u64).to_le_bytes());
            b.extend_from_slice(&x.bd.to_le_bytes());
            b.extend_from_slice(&x.bs.to_le_bytes());
        }
        self.add_block(&b, true, 2)
    }

    /// Independent copy of a node's blocks (data tree and subnode tree, recursively).
    pub fn clone_node(&mut self, bd: u64, bs: u64, patch: Option<&mut dyn FnMut(&mut Hb)>) -> Result<(u64, u64)> {
        let mut blocks = self.leaf_blocks(bd)?;
        if let Some(p) = patch {
            p(&mut blocks);
        }
        let nbd = self.put_blocks(&blocks)?;
        let mut nbs = 0;
        if bs != 0 {
            let subs = self.subnodes(bs)?;
            let mut ns = Vec::with_capacity(subs.len());
            for s in &subs {
                let (b, c) = self.clone_node(s.bd, s.bs, None)?;
                ns.push(WSub { nid: s.nid, bd: b, bs: c });
            }
            nbs = self.put_subnodes(&ns)?;
        }
        Ok((nbd, nbs))
    }
}

// ---- property values --------------------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub(crate) struct PcProp {
    pub pid: u16,
    pub ptype: u16,
    pub v: Vec<u8>,
    /// non-zero: the value is in the subnode with that nid (v is unused)
    pub ext_nid: u32,
}

/// Property values in insertion order.
#[derive(Debug, Clone, Default)]
pub(crate) struct PcProps(pub Vec<PcProp>);

impl PcProps {
    pub fn find(&self, pid: u16) -> Option<&PcProp> {
        self.0.iter().find(|p| p.pid == pid)
    }
    pub fn find_mut(&mut self, pid: u16) -> Option<&mut PcProp> {
        self.0.iter_mut().find(|p| p.pid == pid)
    }
    pub fn get(&self, pid: u16) -> Option<&[u8]> {
        self.find(pid).map(|p| p.v.as_slice())
    }
    /// Replaces the value (an existing entry keeps its position and its ext_nid, as in the C engine).
    pub fn set(&mut self, pid: u16, ptype: u16, v: &[u8]) {
        if let Some(e) = self.find_mut(pid) {
            e.ptype = ptype;
            e.v = v.to_vec();
        } else {
            self.0.push(PcProp { pid, ptype, v: v.to_vec(), ext_nid: 0 });
        }
    }
    pub fn del(&mut self, pid: u16) -> bool {
        match self.0.iter().position(|p| p.pid == pid) {
            Some(i) => {
                self.0.remove(i);
                true
            }
            None => false,
        }
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
}

pub(crate) fn fixed_size(pt: u16) -> usize {
    match pt {
        0x0002 => 2,
        0x0003 | 0x0004 | 0x000A => 4,
        0x0005 | 0x0006 | 0x0007 | 0x0014 | 0x0040 => 8,
        0x000B => 1,
        _ => 0,
    }
}

// ---- table contexts ---------------------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct TcCol {
    pub pid: u16,
    pub ptype: u16,
    pub ibd: u16,
    pub cbd: u8,
    pub ibit: u8,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct TcRow {
    pub rowid: u32,
    /// per column; None = not present
    pub cell: Vec<Option<Vec<u8>>>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Tctx {
    pub cols: Vec<TcCol>,
    pub rgib: [u16; 4],
    pub rows: Vec<TcRow>,
    /// subnode that held the row matrix (0 = heap)
    pub rows_nid: u32,
}

/// A cell value too large for the heap: it lives in a subnode of the table node.
pub(crate) struct TcBig {
    pub nid: u32,
    pub p: Vec<u8>,
    pub rowid: u32,
    pub pid: u16,
}

impl Tctx {
    pub fn col(&self, pid: u16) -> Option<usize> {
        self.cols.iter().position(|c| c.pid == pid)
    }
    pub fn find(&self, rowid: u32) -> Option<usize> {
        self.rows.iter().position(|r| r.rowid == rowid)
    }
    pub fn remove(&mut self, rowid: u32) -> Result<()> {
        match self.find(rowid) {
            Some(i) => {
                self.rows.remove(i);
                Ok(())
            }
            None => Err(err!(NotFound, "row 0x{rowid:x} not in table")),
        }
    }
    /// Appends an empty row; index = rows.len() - 1.
    pub fn add_row(&mut self, rowid: u32) {
        self.rows.push(TcRow { rowid, cell: vec![None; self.cols.len()] });
    }
    pub fn set_cell(&mut self, row: usize, col: usize, d: &[u8]) {
        self.rows[row].cell[col] = Some(d.to_vec());
    }
    pub fn cell(&self, row: usize, pid: u16) -> Option<&[u8]> {
        let c = self.col(pid)?;
        self.rows[row].cell[c].as_deref()
    }
    pub fn clear_rows(&mut self) {
        self.rows.clear();
        self.rows_nid = 0;
    }
    /// Copies of all cells of a row keyed by property id.
    pub fn row_pidvals(&self, row: usize) -> PcProps {
        let mut out = PcProps::default();
        for (c, col) in self.cols.iter().enumerate() {
            if let Some(v) = &self.rows[row].cell[c] {
                out.set(col.pid, col.ptype, v);
            }
        }
        out
    }
    /// New row from pid -> value (unknown columns dropped).
    pub fn add_by_pid(&mut self, rowid: u32, vals: &PcProps) -> Result<()> {
        if self.find(rowid).is_some() {
            bail!(Arg, "row 0x{rowid:x} already exists");
        }
        self.add_row(rowid);
        let r = self.rows.len() - 1;
        for p in &vals.0 {
            if let Some(c) = self.col(p.pid) {
                self.set_cell(r, c, &p.v);
            }
        }
        Ok(())
    }
}

fn sub_concat(w: &Opw, subs: &[WSub], nid: u32) -> Result<Vec<u8>> {
    let s = subs.iter().find(|s| s.nid == nid).ok_or_else(|| err!(Format, "subnode 0x{nid:x} missing"))?;
    Ok(w.leaf_blocks(s.bd)?.concat())
}

fn tc_parse(w: &Opw, hp: &Hb, subs: &[WSub]) -> Result<Tctx> {
    let mut tc = Tctx::default();
    if !heap_is_heap(hp) {
        return Err(bad("not a heap-on-node".into()));
    }
    if heap_client(hp) != 0x7C {
        return Err(bad("not a table context".into()));
    }
    let info = heap_get(hp, heap_root(hp))?;
    if info.len() < 22 {
        return Err(bad("table context header is truncated".into()));
    }
    let ccols = info[1] as usize;
    if info.len() < 22 + 8 * ccols {
        return Err(bad("table context column list is truncated".into()));
    }
    for (i, r) in tc.rgib.iter_mut().enumerate() {
        *r = u16le(info, 2 + 2 * i);
    }
    let hid_ri = u32le(info, 10);
    let hnid_rows = u32le(info, 14);
    for i in 0..ccols {
        let tag = u32le(info, 22 + 8 * i);
        tc.cols.push(TcCol {
            pid: (tag >> 16) as u16,
            ptype: tag as u16,
            ibd: u16le(info, 22 + 8 * i + 4),
            cbd: info[22 + 8 * i + 6],
            ibit: info[22 + 8 * i + 7],
        });
    }
    if hnid_rows == 0 {
        return Ok(tc);
    }
    let rs = tc.rgib[3] as usize;
    if rs == 0 || tc.rgib[2] as usize > rs {
        return Err(bad("bad table context row layout".into()));
    }
    let mut idx: Vec<(u32, u32)> = Vec::new(); // (row index, row id)
    heap_bth_walk(
        hp,
        hid_ri,
        Some(&mut |k: &[u8], v: &[u8]| {
            idx.push((u32le(v, 0), u32le(k, 0)));
            Ok(())
        }),
    )?;
    idx.sort_by_key(|x| x.0);
    let rpb = BLOCKMAX / rs;
    let (matrix, rowblocks): (Option<&[u8]>, Hb) = if hnid_rows & 0x1F == 0 {
        (Some(heap_get(hp, hnid_rows)?), Vec::new())
    } else {
        tc.rows_nid = hnid_rows;
        let s = subs.iter().find(|s| s.nid == hnid_rows).ok_or_else(|| err!(Format, "subnode 0x{hnid_rows:x} missing"))?;
        (None, w.leaf_blocks(s.bd)?)
    };
    let cebbytes = tc.rgib[3] as usize - tc.rgib[2] as usize;
    for &(i, id) in &idx {
        let i = i as usize;
        let row: Option<&[u8]> = match matrix {
            Some(m) => ((i + 1) * rs <= m.len()).then(|| &m[i * rs..(i + 1) * rs]),
            None => {
                let (bi, ri) = (i / rpb, i % rpb);
                (bi < rowblocks.len() && (ri + 1) * rs <= rowblocks[bi].len()).then(|| &rowblocks[bi][ri * rs..(ri + 1) * rs])
            }
        };
        let Some(row) = row else { return Err(bad(format!("row {i} missing from row matrix"))) };
        tc.add_row(id);
        let r = tc.rows.len() - 1;
        let ceb = &row[tc.rgib[2] as usize..];
        for c in 0..tc.cols.len() {
            let col = tc.cols[c];
            if (col.ibit >> 3) as usize >= cebbytes || ceb[(col.ibit >> 3) as usize] & (0x80 >> (col.ibit & 7)) == 0 {
                continue;
            }
            let fs = fixed_size(col.ptype);
            let v: Vec<u8> = if fs != 0 {
                if col.ibd as usize + col.cbd as usize > rs {
                    return Err(bad("column outside the row".into()));
                }
                row[col.ibd as usize..col.ibd as usize + col.cbd as usize].to_vec()
            } else {
                if col.ibd as usize + 4 > rs {
                    return Err(bad("column outside the row".into()));
                }
                let h = u32le(row, col.ibd as usize);
                if h == 0 {
                    Vec::new()
                } else if h & 0x1F == 0 {
                    heap_get(hp, h)?.to_vec()
                } else {
                    sub_concat(w, subs, h)?
                }
            };
            tc.set_cell(r, c, &v);
        }
    }
    Ok(tc)
}

impl Opw {
    pub fn load_tc(&self, nid: u32) -> Result<Tctx> {
        let e = self.node(nid)?;
        let subs = self.subnodes(e.bs)?;
        let hp = self.leaf_blocks(e.bd)?;
        tc_parse(self, &hp, &subs)
    }

    /// The message's data tree when it holds exactly this large cell value (Outlook shares one tree between the message property and the
    /// contents-table cell; SCANPST re-creates the row when they are independent copies), else 0.
    fn msg_shared_tree(&self, b: &TcBig) -> u64 {
        if b.rowid == 0 {
            return 0;
        }
        let Ok(e) = self.node(b.rowid) else { return 0 };
        if e.bs == 0 || e.bd == 0 {
            return 0;
        }
        let Ok(pc) = self.pcprops_get_ex(b.rowid, 2) else { return 0 };
        let Some(pp) = pc.find(b.pid) else { return 0 };
        if pp.ext_nid == 0 {
            return 0;
        }
        let Ok(subs) = self.subnodes(e.bs) else { return 0 };
        for s in subs.iter().filter(|s| s.nid == pp.ext_nid) {
            if let Ok(hb) = self.leaf_blocks(s.bd) {
                let total: usize = hb.iter().map(|x| x.len()).sum();
                if total == b.p.len() {
                    let mut at = 0;
                    let mut same = true;
                    for k in &hb {
                        if !same {
                            break;
                        }
                        same = k[..] == b.p[at..at + k.len()];
                        at += k.len();
                    }
                    if same {
                        return s.bd;
                    }
                }
            }
        }
        0
    }

    /// Stores the data trees of large cells; returns {nid, top, 0} for each.
    pub fn tcbig_put(&mut self, b: &[TcBig]) -> Result<Vec<WSub>> {
        let mut out = Vec::with_capacity(b.len());
        for x in b {
            let shared = self.msg_shared_tree(x);
            if shared != 0 {
                self.add_ref(shared)?;
                out.push(WSub { nid: x.nid, bd: shared, bs: 0 });
                continue;
            }
            let parts: Vec<&[u8]> = x.p.chunks(BLOCKMAX).collect();
            let top = self.put_block_slices(&parts)?;
            out.push(WSub { nid: x.nid, bd: top, bs: 0 });
        }
        Ok(out)
    }

    /// Editor.store_tc: new blocks for the table, old ones released.
    pub fn store_tc(&mut self, nid: u32, tc: &mut Tctx) -> Result<()> {
        let e = self.node(nid)?;
        let (heap, rows, rows_nid, bigs) = tc_build_ex(tc, Some(self))?;
        // every subnode of a table node is its row matrix or a large cell value, and all of them are rebuilt with the table
        let mut ns = Vec::new();
        let new_bd = self.put_blocks(&heap)?;
        if !rows.is_empty() {
            let top = self.put_blocks(&rows)?;
            ns.push(WSub { nid: rows_nid, bd: top, bs: 0 });
        }
        if !bigs.is_empty() {
            ns.extend(self.tcbig_put(&bigs)?);
        }
        ns.sort_by_key(|x| x.nid);
        let new_bs = self.put_subnodes(&ns)?;
        self.node_put(nid, new_bd, new_bs, e.parent)?;
        self.release(e.bd)?;
        if e.bs != 0 {
            self.release(e.bs)?;
        }
        tc.rows_nid = rows_nid;
        Ok(())
    }

    /// lenient 0: an error for properties stored in subnodes; 1: they are skipped; 2: kept as references (ext_nid).
    pub fn pcprops_get_ex(&self, nid: u32, lenient: i32) -> Result<PcProps> {
        let e = match self.node(nid) {
            Ok(e) => e,
            Err(x) if x.kind == Kind::NotFound => return Err(err!(NotFound, "node 0x{nid:x} not found")),
            Err(x) => return Err(x),
        };
        let hp = self.leaf_blocks(e.bd)?;
        if !heap_is_heap(&hp) || heap_client(&hp) != 0xBC {
            bail!(Format, "node 0x{nid:x} is not a property context");
        }
        let mut out = PcProps::default();
        let hpr = &hp;
        heap_bth_walk(
            hpr,
            heap_root(hpr),
            Some(&mut |k: &[u8], v: &[u8]| {
                let pid = u16le(k, 0);
                let pt = u16le(v, 0);
                let val = u32le(v, 2);
                let fs = fixed_size(pt);
                if fs != 0 && fs <= 4 {
                    out.set(pid, pt, &val.to_le_bytes()[..fs]);
                    return Ok(());
                }
                if val == 0 {
                    out.set(pid, pt, &[]);
                    return Ok(());
                }
                if val & 0x1F != 0 {
                    if lenient == 2 {
                        out.set(pid, pt, &[]);
                        out.find_mut(pid).expect("just set").ext_nid = val;
                        return Ok(());
                    }
                    if lenient != 0 {
                        return Ok(());
                    }
                    bail!(Unsupported, "property 0x{pid:04x} is stored in a subnode (unsupported)");
                }
                let d = heap_get(hpr, val)?;
                out.set(pid, pt, d);
                Ok(())
            }),
        )?;
        Ok(out)
    }

    pub fn pcprops_get(&self, nid: u32) -> Result<PcProps> {
        self.pcprops_get_ex(nid, 0)
    }

    pub fn pc_store(&mut self, nid: u32, p: &PcProps) -> Result<()> {
        let e = self.node(nid)?;
        let hb = pc_build(p)?;
        let new_bd = self.put_blocks(&hb)?;
        if e.bs != 0 {
            self.add_ref(e.bs)?;
        }
        self.node_put(nid, new_bd, e.bs, e.parent)?;
        self.release(e.bd)?;
        if e.bs != 0 {
            self.release(e.bs)?;
        }
        Ok(())
    }
}

/// Builds a table context: (heap blocks, row-matrix blocks, row-matrix subnode NID (0 = in the heap), large cells).
/// Without a writer, large cells are an error (they go to the heap and fail there).
pub(crate) fn tc_build_ex(t: &Tctx, mut w: Option<&mut Opw>) -> Result<(Hb, Hb, u32, Vec<TcBig>)> {
    let rs = t.rgib[3] as usize;
    let mut hb = HBuild::new(0x7C);
    let mut bigs: Vec<TcBig> = Vec::new();
    let h_ri = hb.alloc(None, 8)?;
    let h_info = hb.alloc(None, 22 + 8 * t.cols.len())?;
    let rowbytes = t.rows.len() * rs;
    let mut rowbuf = vec![0u8; rowbytes];
    let cebn = t.rgib[3] as usize - t.rgib[2] as usize;
    for (r, trow) in t.rows.iter().enumerate() {
        let row = &mut rowbuf[r * rs..(r + 1) * rs];
        for (c, col) in t.cols.iter().enumerate() {
            let Some(v) = &trow.cell[c] else { continue };
            if ((col.ibit >> 3) as usize) < cebn {
                row[t.rgib[2] as usize + (col.ibit >> 3) as usize] |= 0x80 >> (col.ibit & 7);
            }
            let limit = if col.pid == 0x0E03 || col.pid == 0x0E04 { BIGDISPLAY } else { MAXALLOC };
            if fixed_size(col.ptype) != 0 {
                let m = v.len().min(col.cbd as usize);
                row[col.ibd as usize..col.ibd as usize + m].copy_from_slice(&v[..m]);
            } else if v.len() > limit && w.is_some() {
                // too large for the heap: a subnode of the table node
                let wr = w.as_deref_mut().expect("writer");
                let idx = u32le(&wr.hdr, 44 + 4 * 0x1F).wrapping_add(1);
                wr32(&mut wr.hdr, 44 + 4 * 0x1F, idx);
                let nid = (idx << 5) | 0x1F;
                bigs.push(TcBig { nid, p: v.clone(), rowid: trow.rowid, pid: col.pid });
                wr32(row, col.ibd as usize, nid);
            } else if !v.is_empty() {
                let hid = hb.alloc_data(v)?;
                wr32(row, col.ibd as usize, hid);
            }
        }
    }
    let mut hnid_rows = 0u32;
    let mut use_sub = false;
    let mut rowblocks: Hb = Vec::new();
    if !t.rows.is_empty() {
        if rowbytes <= MAXALLOC {
            hnid_rows = hb.alloc_data(&rowbuf)?;
        } else {
            use_sub = true;
            hnid_rows = if t.rows_nid != 0 { t.rows_nid } else { 0x3F };
            let rpb = BLOCKMAX / rs;
            let nb = t.rows.len().div_ceil(rpb);
            for i in 0..nb {
                let first = i * rpb;
                let m = (t.rows.len() - first).min(rpb);
                let len = if i + 1 < nb { BLOCKMAX } else { m * rs }; // every non-final row block is padded to a full block
                let mut blk = vec![0u8; len];
                blk[..m * rs].copy_from_slice(&rowbuf[first * rs..(first + m) * rs]);
                rowblocks.push(blk);
            }
        }
    }
    let mut order: Vec<(u32, u32)> = t.rows.iter().enumerate().map(|(i, r)| (r.rowid, i as u32)).collect();
    order.sort_by_key(|x| x.0);
    let mut recs = Vec::with_capacity(order.len());
    for (i, &(id, pos)) in order.iter().enumerate() {
        if i > 0 && id == order[i - 1].0 {
            bail!(Arg, "duplicate row ids");
        }
        recs.push((id.to_le_bytes().to_vec(), pos.to_le_bytes().to_vec()));
    }
    hb.build_bth(4, 4, &recs, h_ri)?;
    let mut info = Vec::with_capacity(22 + 8 * t.cols.len());
    info.push(0x7C);
    info.push(t.cols.len() as u8);
    for g in t.rgib {
        info.extend_from_slice(&g.to_le_bytes());
    }
    info.extend_from_slice(&h_ri.to_le_bytes());
    info.extend_from_slice(&hnid_rows.to_le_bytes());
    info.extend_from_slice(&0u32.to_le_bytes());
    for c in &t.cols {
        info.extend_from_slice(&(((c.pid as u32) << 16) | c.ptype as u32).to_le_bytes());
        info.extend_from_slice(&c.ibd.to_le_bytes());
        info.push(c.cbd);
        info.push(c.ibit);
    }
    hb.set(h_info, &info)?;
    let heap = hb.finalize(h_info)?;
    Ok((heap, rowblocks, if use_sub { hnid_rows } else { 0 }, bigs))
}

pub(crate) fn tc_build(t: &Tctx) -> Result<(Hb, Hb, u32)> {
    let (h, r, n, _) = tc_build_ex(t, None)?;
    Ok((h, r, n))
}

/// A property context with a single-leaf BTH.
pub(crate) fn pc_build(props: &PcProps) -> Result<Hb> {
    let n = props.len();
    if n == 0 || n * 8 > MAXALLOC {
        bail!(Arg, "property count out of range");
    }
    if n > MAXALLOC * 9 / 10 / 8 {
        bail!(Unsupported, "too many properties for a single-leaf property context");
    }
    let mut sorted: Vec<&PcProp> = props.0.iter().collect();
    sorted.sort_by_key(|p| p.pid);
    let mut hb = HBuild::new(0xBC);
    let hh = hb.alloc(None, 8)?;
    let mut nxt = 3u32; // heap item after the header (1) and the single BTH leaf (2)
    let mut recs: Vec<(Vec<u8>, Vec<u8>)> = Vec::with_capacity(n);
    let mut var = Vec::new();
    for (i, p) in sorted.iter().enumerate() {
        let fs = fixed_size(p.ptype);
        let val = if fs != 0 && fs <= 4 {
            let mut b = [0u8; 4];
            let m = p.v.len().min(4);
            b[..m].copy_from_slice(&p.v[..m]);
            u32::from_le_bytes(b)
        } else if p.ext_nid != 0 {
            p.ext_nid
        } else if p.v.is_empty() {
            0
        } else {
            let v = nxt << 5;
            nxt += 1;
            var.push(i);
            v
        };
        let mut vv = vec![0u8; 6];
        wr16(&mut vv, 0, p.ptype);
        wr32(&mut vv, 2, val);
        recs.push((p.pid.to_le_bytes().to_vec(), vv));
    }
    hb.build_bth(2, 6, &recs, hh)?;
    let mut patched = false;
    for &i in &var {
        let want = u32le(&recs[i].1, 2);
        let got = hb.alloc_data(&sorted[i].v)?;
        if got != want {
            wr32(&mut recs[i].1, 2, got); // the heap spilled into another block
            patched = true;
        }
    }
    if patched {
        hb.patch_bth_leaf(0x40, &recs)?;
    }
    hb.finalize(hh)
}

#[cfg(test)]
mod tests {
    use crate::Pst;

    /// A value the data tree can't describe (here: more than 1021 x 1021 blocks) is refused before anything is written.
    #[test]
    fn oversize_value_is_refused() {
        let path = std::env::temp_dir().join(format!("openpst_rs_oversize_{}.pst", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let p = Pst::create(&path, "Oversize").expect("create");
        let mut w = p.ro_begin().expect("writer");
        let one = [0u8; 1];
        let blocks: Vec<&[u8]> = vec![&one[..]; 1021 * 1021 + 1];
        let e = w.put_block_slices(&blocks).expect_err("must be refused");
        assert_eq!(e.kind, crate::Kind::Arg);
        assert!(e.message.contains("too large for a PST"), "{e}");
        drop(w);
        drop(p);
        let _ = std::fs::remove_file(&path);
    }
}
