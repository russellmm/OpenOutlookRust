//! Writer core: transactions with journal, allocation maps, blocks, B-trees (port of op_wr.c / pstwrite.py).
//!
//! Design (same as the C and Python writers):
//!   - every public write operation is one transaction: all changes are buffered in memory (an overlay of 64-byte slots);
//!   - before the first byte of the file changes, the ORIGINAL bytes of every region about to be overwritten go to
//!     `<file>.journal` (flushed); a leftover journal is rolled back the next time the file is opened for writing;
//!   - commit order: journal -> header with fAMapValid=0 -> data / pages / AMaps -> final header -> flush -> drop journal.

use std::collections::BTreeMap;

use crate::error::{bail, err, Error, Kind, Result};
use crate::ndb::{crypt_block, Pst};
use crate::platform::{self, PFile};
use crate::util::{crc, u16le, u32le, u64le, wr16, wr32, wr64};

pub(crate) const AMAP0: u64 = 0x4400;
/// bytes covered by one AMap section
pub(crate) const SECT: u64 = 253_952;
/// 64-byte slots per section
pub(crate) const SLOTS: u32 = 3968;
/// sections appended when the file is full (about 4 MB)
const GROW: u32 = 16;
/// about 16 GB
const MAX_SECTIONS: u32 = 65536;
const FPMAP_FIRST: u32 = 8192;
const FPMAP_EVERY: u32 = 31744;
const DLIST_IB: u64 = 0x4200;
pub(crate) const BLOCKMAX: usize = 8176;
pub(crate) const MAXALLOC: usize = 3580;
/// display-to / display-cc over this many bytes: a subnode in the message and the contents-table cell share one data tree
pub(crate) const BIGDISPLAY: usize = 2047;

const JMAGIC: &[u8; 8] = b"PSTJRNL1";

fn corrupt(msg: String) -> Error {
    Error::new(Kind::Format, msg)
}

pub(crate) fn sig_of(ib: u64, bid: u64) -> u16 {
    let x = (ib ^ bid) as u32;
    ((x >> 16) ^ x) as u16
}

/// body (496 bytes) + 16-byte page trailer -> 512
pub(crate) fn page_bytes(body: &[u8], ptype: u8, ib: u64, bid: u64, signed: bool) -> [u8; 512] {
    let mut out = [0u8; 512];
    out[..496].copy_from_slice(&body[..496]);
    out[496] = ptype;
    out[497] = ptype;
    wr16(&mut out, 498, if signed { sig_of(ib, bid) } else { 0 });
    wr32(&mut out, 500, crc(&body[..496]));
    wr64(&mut out, 504, bid);
    out
}

fn journal_path(path: &str) -> String {
    format!("{path}.journal")
}

/// Rolls back a leftover journal; true when something was undone.
pub(crate) fn journal_recover(path: &str) -> Result<bool> {
    let jp = journal_path(path);
    if !platform::file_exists(&jp) {
        return Ok(false);
    }
    let raw = platform::file_read_all(&jp)?;
    if raw.len() < 16 || &raw[..8] != JMAGIC {
        platform::file_remove(&jp)?;
        return Ok(false);
    }
    let orig_eof = u64le(&raw, 8);
    let mut f = PFile::open(path, true)?;
    let mut recs = Vec::new();
    let mut p = 16;
    while p + 12 <= raw.len() {
        let off = u64le(&raw, p);
        let len = u32le(&raw, p + 8) as usize;
        if p + 12 + len > raw.len() {
            break;
        }
        recs.push((off, p + 12, len));
        p += 12 + len;
    }
    // records are applied in reverse order
    for &(off, at, len) in recs.iter().rev() {
        f.pwrite(&raw[at..at + len], off)?;
    }
    f.truncate(orig_eof)?;
    f.sync()?;
    drop(f);
    platform::file_remove(&jp)?;
    Ok(true)
}

fn crash_point() -> i32 {
    std::env::var("OPST_TEST_CRASH").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(0)
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct BbtE {
    pub bid: u64,
    pub ib: u64,
    pub cb: u32,
    pub cref: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct NbtE {
    pub bd: u64,
    pub bs: u64,
    pub parent: u32,
}

#[derive(Clone)]
struct Btn {
    ib: u64,
    bid: u64,
    level: u32,
    cent: usize,
    idx: usize,
    ents: Vec<u8>,
}

const BT_MAXDEPTH: usize = 10;

fn bt_esz(nbt: bool, level: u32) -> usize {
    if level == 0 {
        if nbt {
            32
        } else {
            24
        }
    } else {
        24
    }
}

fn ekey(e: &[u8]) -> u64 {
    u64le(e, 0)
}

fn bbt_pack(bid: u64, ib: u64, cb: u32, cref: u32) -> [u8; 24] {
    let mut e = [0u8; 24];
    wr64(&mut e, 0, bid);
    wr64(&mut e, 8, ib);
    wr16(&mut e, 16, cb as u16);
    wr16(&mut e, 18, cref as u16);
    e
}

fn bit(a: &[u8], i: u32) -> bool {
    (a[(i >> 3) as usize] >> (7 - (i & 7))) & 1 != 0
}

fn maxrun(a: &[u8]) -> u32 {
    let (mut best, mut run) = (0u32, 0u32);
    for i in 0..SLOTS {
        if !bit(a, i) {
            run += 1;
            best = best.max(run);
        } else {
            run = 0;
        }
    }
    best.min(255)
}

/// The writer / transaction. It reads the file through its own handle and keeps every change in memory until commit.
pub(crate) struct Opw {
    pub f: PFile,
    pub path: String,
    pub hdr: [u8; 564],
    /// the header as read when the transaction began (a counter-only change must still be committed)
    hdr_start: [u8; 564],
    pub bid_next_p: u64,
    pub bid_next_b: u64,
    pub eof: u64,
    amap_last: u64,
    pub cb_amap_free: u64,
    eof_start: u64,
    pub unique: u32,
    pub nbt_bid: u64,
    pub nbt_ib: u64,
    pub bbt_bid: u64,
    pub bbt_ib: u64,
    /// overlay of pending 64-byte slots
    ov: BTreeMap<u64, [u8; 64]>,
    pub nsec: u32,
    /// 496-byte bitmaps, None = not loaded
    amaps: Vec<Option<Box<[u8; 496]>>>,
    dirty: Vec<bool>,
    /// per section: upper bound for the longest free run, -1 = unknown
    freecnt: Vec<i32>,
    pub free_delta: i64,
    pub reconciled: bool,
    pub reconciled_fixes: u64,
    pub crypt: u8,
}

impl Opw {
    /// A transaction object for `p` (writable or, for reading through the tree code, read-only).
    pub fn create(p: &Pst) -> Result<Opw> {
        let f = PFile::open(&p.path, p.writable)?;
        let mut hdr = [0u8; 564];
        f.pread(&mut hdr, 0)?;
        let mut w = Opw {
            f,
            path: p.path.clone(),
            hdr,
            hdr_start: hdr,
            bid_next_p: 0,
            bid_next_b: 0,
            eof: 0,
            amap_last: 0,
            cb_amap_free: 0,
            eof_start: 0,
            unique: 0,
            nbt_bid: 0,
            nbt_ib: 0,
            bbt_bid: 0,
            bbt_ib: 0,
            ov: BTreeMap::new(),
            nsec: 0,
            amaps: Vec::new(),
            dirty: Vec::new(),
            freecnt: Vec::new(),
            free_delta: 0,
            // reconciling walks both B-trees (hundreds of ms on a multi-GB file); once per handle is enough
            reconciled: p.reconciled,
            reconciled_fixes: 0,
            crypt: p.crypt,
        };
        w.load_header();
        w.nsec = ((w.eof.saturating_sub(AMAP0)) / SECT) as u32;
        w.cap_secs(w.nsec.max(1) as usize);
        Ok(w)
    }

    fn load_header(&mut self) {
        let h = &self.hdr;
        self.bid_next_p = u64le(h, 32);
        self.unique = u32le(h, 40);
        self.eof = u64le(h, 184);
        self.amap_last = u64le(h, 192);
        self.cb_amap_free = u64le(h, 200);
        self.nbt_bid = u64le(h, 216);
        self.nbt_ib = u64le(h, 224);
        self.bbt_bid = u64le(h, 232);
        self.bbt_ib = u64le(h, 240);
        self.bid_next_b = u64le(h, 516);
        self.eof_start = self.eof;
    }

    fn header_bytes(&self, valid: u8) -> [u8; 564] {
        let mut h = self.hdr;
        wr64(&mut h, 32, self.bid_next_p);
        wr32(&mut h, 40, self.unique.wrapping_add(1));
        wr64(&mut h, 184, self.eof);
        wr64(&mut h, 192, self.amap_last);
        wr64(&mut h, 200, self.cb_amap_free);
        wr64(&mut h, 216, self.nbt_bid);
        wr64(&mut h, 224, self.nbt_ib);
        wr64(&mut h, 232, self.bbt_bid);
        wr64(&mut h, 240, self.bbt_ib);
        h[248] = valid;
        wr64(&mut h, 516, self.bid_next_b);
        let c = crc(&h[8..8 + 471]);
        wr32(&mut h, 4, c);
        let c = crc(&h[8..8 + 516]);
        wr32(&mut h, 524, c);
        h
    }

    // ---- overlay --------------------------------------------------------------------------------------------------------

    /// Buffers a write; `off` and the length are multiples of 64.
    pub fn write(&mut self, off: u64, data: &[u8]) -> Result<()> {
        if off & 63 != 0 || data.len() & 63 != 0 {
            bail!(Arg, "internal: unaligned write at 0x{off:x}");
        }
        for (i, chunk) in data.chunks(64).enumerate() {
            let mut s = [0u8; 64];
            s.copy_from_slice(chunk);
            self.ov.insert((off >> 6) + i as u64, s);
        }
        Ok(())
    }

    /// Reads through the overlay (bytes past the end of the file read as zero).
    pub fn read(&self, off: u64, buf: &mut [u8]) -> Result<()> {
        let n = buf.len();
        buf.fill(0);
        let fsz = self.f.size();
        if off < fsz {
            let m = ((fsz - off) as usize).min(n);
            self.f.pread(&mut buf[..m], off)?;
        }
        if !self.ov.is_empty() && n != 0 {
            let first = off >> 6;
            let last = (off + n as u64 - 1) >> 6;
            for (&slot, d) in self.ov.range(first..=last) {
                let s0 = slot << 6;
                let lo = s0.max(off);
                let hi = (s0 + 64).min(off + n as u64);
                buf[(lo - off) as usize..(hi - off) as usize].copy_from_slice(&d[(lo - s0) as usize..(hi - s0) as usize]);
            }
        }
        Ok(())
    }

    pub fn read_vec(&self, off: u64, n: usize) -> Result<Vec<u8>> {
        let mut v = vec![0u8; n];
        self.read(off, &mut v)?;
        Ok(v)
    }

    #[allow(dead_code)]
    pub fn has_pending(&self) -> bool {
        !self.ov.is_empty()
    }

    // ---- allocation maps --------------------------------------------------------------------------------------------------

    fn cap_secs(&mut self, need: usize) {
        if need > self.amaps.len() {
            self.amaps.resize_with(need, || None);
            self.dirty.resize(need, false);
            self.freecnt.resize(need, -1);
        }
    }

    pub fn amap(&mut self, sec: u32) -> Result<&mut [u8; 496]> {
        self.cap_secs(sec as usize + 1);
        if self.amaps[sec as usize].is_none() {
            let ib = AMAP0 + sec as u64 * SECT;
            let mut pg = [0u8; 512];
            self.read(ib, &mut pg)?;
            if pg[496] != 0x84 {
                return Err(corrupt(format!("AMap page expected at 0x{ib:x}")));
            }
            let mut a = Box::new([0u8; 496]);
            a.copy_from_slice(&pg[..496]);
            self.amaps[sec as usize] = Some(a);
        }
        Ok(self.amaps[sec as usize].as_mut().expect("loaded"))
    }

    fn setbits(&mut self, sec: u32, start: u32, n: u32, val: bool) -> Result<()> {
        let a = self.amap(sec)?;
        for i in start..start + n {
            let m = 0x80u8 >> (i & 7);
            if val {
                a[(i >> 3) as usize] |= m;
            } else {
                a[(i >> 3) as usize] &= !m;
            }
        }
        self.dirty[sec as usize] = true;
        self.freecnt[sec as usize] = -1;
        Ok(())
    }

    fn walk_pages(&self, nbt: bool, ib: u64, sp: &mut Vec<(u64, u64)>, depth: u32) -> Result<()> {
        if depth > 8 {
            return Err(corrupt("B-tree too deep".into()));
        }
        sp.push((ib, 512));
        let mut pg = [0u8; 512];
        self.read(ib, &mut pg)?;
        if pg[496] != if nbt { 0x81 } else { 0x80 } {
            return Err(corrupt(format!("B-tree page type mismatch at 0x{ib:x}")));
        }
        if pg[491] != 0 {
            let (cent, cb) = (pg[488] as usize, pg[490] as usize);
            if cb < 24 || cent * cb > 488 {
                return Err(corrupt(format!("bad B-tree page at 0x{ib:x}")));
            }
            for i in 0..cent {
                let e = &pg[i * cb..];
                self.walk_pages(nbt, u64le(e, 16), sp, depth + 1)?;
            }
        }
        Ok(())
    }

    /// Every block / tree page referenced by the B-trees: (ib, size).
    fn spans(&self) -> Result<Vec<(u64, u64)>> {
        let mut sp = Vec::new();
        self.walk_pages(true, self.nbt_ib, &mut sp, 0)?;
        self.walk_pages(false, self.bbt_ib, &mut sp, 0)?;
        self.bt_items(false, &mut |e| {
            sp.push((u64le(e, 8), (u16le(e, 16) as u64 + 16).div_ceil(64) * 64));
            Ok(())
        })?;
        Ok(sp)
    }

    /// Free space the allocation maps show, in bytes (the truth cbAMapFree in the header must equal).
    pub fn free_from_maps(&mut self) -> Result<u64> {
        let mut total = 0u64;
        for sec in 0..self.nsec {
            let a = self.amap(sec)?;
            let ones: u32 = a.iter().map(|b| b.count_ones()).sum();
            total += (SLOTS - ones) as u64 * 64;
        }
        Ok(total)
    }

    /// Marks every block / tree page referenced by the B-trees as allocated (sets bits only).
    fn reconcile(&mut self) -> Result<()> {
        if self.reconciled {
            return Ok(());
        }
        self.reconciled = true;
        let sp = self.spans()?;
        let mut fixed = 0u64;
        for (ib, size) in sp {
            let k0 = (ib - AMAP0) / 64;
            for k in k0..k0 + size / 64 {
                let (sec, idx) = ((k / SLOTS as u64) as u32, (k % SLOTS as u64) as u32);
                if sec >= self.nsec {
                    continue; // outside the file's sections: the file is damaged; leave it
                }
                let a = self.amap(sec)?;
                let m = 0x80u8 >> (idx & 7);
                if a[(idx >> 3) as usize] & m == 0 {
                    a[(idx >> 3) as usize] |= m;
                    self.dirty[sec as usize] = true;
                    self.freecnt[sec as usize] = -1;
                    fixed += 1;
                }
            }
        }
        self.reconciled_fixes = fixed;
        if fixed != 0 {
            // the maps are the truth: a header that already counted (some of) these blocks as used must not be reduced a second time
            self.cb_amap_free = self.free_from_maps()?;
            self.free_delta = 0;
        }
        Ok(())
    }

    /// Read-only analysis for the checker / fixer: (referenced blocks and tree pages not marked allocated, free space the maps show,
    /// the header's cbAMapFree).
    pub fn amap_state(&mut self) -> Result<(u64, u64, u64)> {
        let sp = self.spans()?;
        let mut bad = 0u64;
        for (ib, size) in sp {
            let k0 = (ib - AMAP0) / 64;
            let mut missing = false;
            for k in k0..k0 + size / 64 {
                let (sec, idx) = ((k / SLOTS as u64) as u32, (k % SLOTS as u64) as u32);
                if sec >= self.nsec {
                    missing = true;
                    continue;
                }
                let a = self.amap(sec)?;
                if a[(idx >> 3) as usize] & (0x80 >> (idx & 7)) == 0 {
                    missing = true;
                }
            }
            bad += missing as u64;
        }
        let comp = self.free_from_maps()?;
        Ok((bad, comp, (self.cb_amap_free as i64 + self.free_delta) as u64))
    }

    /// Repairs both: marks unallocated spans, then sets cbAMapFree to the maps' free space and forces the header to be written.
    pub fn amap_repair(&mut self) -> Result<()> {
        self.reconciled = false;
        self.reconcile()?;
        self.cb_amap_free = self.free_from_maps()?;
        self.free_delta = 0;
        if self.nsec != 0 {
            self.amap(0)?;
            self.dirty[0] = true;
        }
        Ok(())
    }

    fn fmap_page_ib(sec: u32) -> u64 {
        AMAP0 + (128 + 496 * ((sec as u64 - 128) / 496)) * SECT + 1024
    }

    /// FMap bytes (the header's rgbFM for the first 128 sections, FMap pages after that) hold each section's longest run of free
    /// slots, 255 meaning 255 or more. SCANPST: "AMap page <@ib> has csFree of X, but should have Y". 0xFF is left alone (op_create
    /// writes it, SCANPST accepts it). Counts the stale bytes; with `mark` the sections are made dirty so the commit rewrites them.
    pub fn fmap_state(&mut self, mark: bool) -> Result<u64> {
        let mut n = 0u64;
        let mut cached: Option<(u64, [u8; 512])> = None;
        for sec in 0..self.nsec {
            let val = maxrun(&self.amap(sec)?[..]);
            let cur = if sec < 128 {
                self.hdr[256 + sec as usize]
            } else {
                let ib = Self::fmap_page_ib(sec);
                if cached.as_ref().is_none_or(|c| c.0 != ib) {
                    let mut pg = [0u8; 512];
                    self.read(ib, &mut pg)?;
                    cached = Some((ib, pg));
                }
                let pg = &cached.as_ref().expect("cached").1;
                if pg[496] != 0x82 {
                    continue;
                }
                pg[((sec - 128) % 496) as usize]
            };
            if cur == 0xFF || cur as u32 == val {
                continue;
            }
            n += 1;
            if mark {
                self.dirty[sec as usize] = true;
            }
        }
        Ok(n)
    }

    pub fn grow(&mut self, add: u32) -> Result<()> {
        let first = self.nsec;
        if first as u64 + add as u64 > MAX_SECTIONS as u64 {
            bail!(Unsupported, "file growth beyond {MAX_SECTIONS} sections (about 16 GB) is not supported");
        }
        self.cap_secs((first + add) as usize);
        for s in first..first + add {
            let base = AMAP0 + s as u64 * SECT;
            let mut used = 8u32;
            let body = [0xFFu8; 496];
            if s % 8 == 0 {
                let pg = page_bytes(&body, 0x83, base + 512, base + 512, false);
                self.write(base + 512, &pg)?;
                used += 8;
            }
            if s >= 128 && (s - 128) % 496 == 0 {
                let pg = page_bytes(&body, 0x82, base + 1024, base + 1024, false);
                self.write(base + 1024, &pg)?;
                used += 8;
            }
            if s >= FPMAP_FIRST && (s - FPMAP_FIRST).is_multiple_of(FPMAP_EVERY) {
                let pg = page_bytes(&body, 0x85, base + 1024, base + 1024, false);
                self.write(base + 1024, &pg)?;
                used += 8;
            }
            let mut bits = Box::new([0u8; 496]);
            for i in 0..used {
                bits[(i >> 3) as usize] |= 0x80 >> (i & 7);
            }
            self.amaps[s as usize] = Some(bits);
            self.freecnt[s as usize] = -1;
            self.dirty[s as usize] = true;
            self.free_delta += (SLOTS - used) as i64 * 64;
        }
        self.nsec = first + add;
        self.eof = AMAP0 + self.nsec as u64 * SECT;
        self.amap_last = AMAP0 + (self.nsec as u64 - 1) * SECT;
        Ok(())
    }

    pub fn alloc(&mut self, size: usize, align: usize) -> Result<u64> {
        self.reconcile()?;
        let n = size.div_ceil(64) as u32;
        let ab = ((align / 64) as u32).max(1);
        loop {
            for sec in (0..self.nsec).rev() {
                self.amap(sec)?;
                let a: [u8; 496] = **self.amaps[sec as usize].as_ref().expect("loaded");
                let mut fc = self.freecnt[sec as usize];
                if fc < 0 {
                    let ones: u32 = a.iter().map(|b| b.count_ones()).sum();
                    fc = (SLOTS - ones) as i32;
                    self.freecnt[sec as usize] = fc;
                }
                if (fc as u32) < n {
                    continue;
                }
                // first aligned start of a run of n free slots
                let mut i = 0u32;
                let mut found = None;
                while i + n <= SLOTS {
                    let mut j = i;
                    while j < i + n && !bit(&a, j) {
                        j += 1;
                    }
                    if j == i + n {
                        found = Some(i);
                        break;
                    }
                    i = ((j / ab) + 1) * ab; // next aligned position after the blocking slot
                }
                if let Some(found) = found {
                    self.setbits(sec, found, n, true)?;
                    self.free_delta -= n as i64 * 64;
                    return Ok(AMAP0 + sec as u64 * SECT + found as u64 * 64);
                }
                let (mut longest, mut run) = (0u32, 0u32);
                for k in 0..SLOTS {
                    if !bit(&a, k) {
                        run += 1;
                        longest = longest.max(run);
                    } else {
                        run = 0;
                    }
                }
                self.freecnt[sec as usize] = longest as i32; // exact longest free run: skip this section next time
            }
            self.grow(GROW)?;
        }
    }

    pub fn free(&mut self, ib: u64, size: usize) -> Result<()> {
        let n = size.div_ceil(64) as u32;
        let rel = ib - AMAP0;
        let sec = (rel / SECT) as u32;
        let off = (rel % SECT) as u32;
        self.setbits(sec, off / 64, n, false)?;
        self.free_delta += n as i64 * 64;
        Ok(())
    }

    pub fn is_allocated(&mut self, ib: u64, size: usize) -> bool {
        let n = size.div_ceil(64) as u32;
        let rel = ib.wrapping_sub(AMAP0);
        let sec = (rel / SECT) as u32;
        let off = (rel % SECT) as u32 / 64;
        if sec >= self.nsec {
            return false;
        }
        let Ok(a) = self.amap(sec) else { return false };
        let a = *a;
        (off..(off + n).min(SLOTS)).all(|i| bit(&a, i))
    }

    pub fn alloc_page_bid(&mut self) -> u64 {
        let b = self.bid_next_p;
        self.bid_next_p += 1;
        b
    }

    // ---- B-trees ----------------------------------------------------------------------------------------------------------

    fn bt_read(&self, nbt: bool, ib: u64, bid: u64) -> Result<Btn> {
        let mut pg = [0u8; 512];
        self.read(ib, &mut pg)?;
        if pg[496] != if nbt { 0x81 } else { 0x80 } {
            return Err(corrupt(format!("B-tree page type mismatch at 0x{ib:x}")));
        }
        let (cent, cb, level) = (pg[488] as usize, pg[490] as usize, pg[491] as u32);
        if level > 8 || cb != bt_esz(nbt, level) || cent * cb > 488 {
            return Err(corrupt(format!("bad B-tree page at 0x{ib:x}")));
        }
        Ok(Btn { ib, bid, level, cent, idx: 0, ents: pg[..cent * cb].to_vec() })
    }

    fn bt_page_write(&mut self, nbt: bool, node: &Btn, ents: &[u8], n: usize) -> Result<()> {
        let esz = bt_esz(nbt, node.level);
        let mut body = [0u8; 496];
        body[..n * esz].copy_from_slice(&ents[..n * esz]);
        body[488] = n as u8;
        body[489] = (488 / esz) as u8;
        body[490] = esz as u8;
        body[491] = node.level as u8;
        let pg = page_bytes(&body, if nbt { 0x81 } else { 0x80 }, node.ib, node.bid, true);
        self.write(node.ib, &pg)
    }

    fn bt_descend(&self, nbt: bool, key: u64) -> Result<Vec<Btn>> {
        let (mut bid, mut ib) = if nbt { (self.nbt_bid, self.nbt_ib) } else { (self.bbt_bid, self.bbt_ib) };
        let mut path: Vec<Btn> = Vec::new();
        loop {
            if path.len() >= BT_MAXDEPTH {
                return Err(corrupt("B-tree too deep".into()));
            }
            let mut nd = self.bt_read(nbt, ib, bid)?;
            if nd.level == 0 {
                path.push(nd);
                return Ok(path);
            }
            let mut idx = 0;
            for i in 0..nd.cent {
                if ekey(&nd.ents[i * 24..]) <= key {
                    idx = i;
                } else {
                    break;
                }
            }
            if nd.cent == 0 {
                return Err(corrupt(format!("empty index page at 0x{:x}", nd.ib)));
            }
            nd.idx = idx;
            bid = u64le(&nd.ents, idx * 24 + 8);
            ib = u64le(&nd.ents, idx * 24 + 16);
            path.push(nd);
        }
    }

    fn bt_set_root(&mut self, nbt: bool, bid: u64, ib: u64) {
        if nbt {
            self.nbt_bid = bid;
            self.nbt_ib = ib;
        } else {
            self.bbt_bid = bid;
            self.bbt_ib = ib;
        }
    }

    fn bt_store(&mut self, nbt: bool, path: &mut [Btn], i: usize, ents: &[u8], n: usize) -> Result<()> {
        let esz = bt_esz(nbt, path[i].level);
        let cmax = 488 / esz;
        if n <= cmax {
            let node = path[i].clone();
            self.bt_page_write(nbt, &node, ents, n)?;
            path[i].cent = n;
            path[i].ents = ents[..n * esz].to_vec();
            if i > 0 && n != 0 {
                let k0 = ekey(&path[i].ents);
                let parent = &path[i - 1];
                if ekey(&parent.ents[parent.idx * 24..]) != k0 {
                    let mut pents = parent.ents[..parent.cent * 24].to_vec();
                    wr64(&mut pents, parent.idx * 24, k0);
                    let pc = parent.cent;
                    return self.bt_store(nbt, path, i - 1, &pents, pc);
                }
            }
            return Ok(());
        }
        let mid = n / 2;
        let left = ents[..mid * esz].to_vec();
        let right = ents[mid * esz..n * esz].to_vec();
        let node = path[i].clone();
        self.bt_page_write(nbt, &node, &left, mid)?;
        let nbid = self.alloc_page_bid();
        let nib = self.alloc(512, 512)?;
        let nnode = Btn { ib: nib, bid: nbid, level: node.level, cent: 0, idx: 0, ents: Vec::new() };
        self.bt_page_write(nbt, &nnode, &right, n - mid)?;
        let mut new_e = [0u8; 24];
        wr64(&mut new_e, 0, ekey(&right));
        wr64(&mut new_e, 8, nbid);
        wr64(&mut new_e, 16, nib);
        if i == 0 {
            let rbid = self.alloc_page_bid();
            let rib = self.alloc(512, 512)?;
            let rnode = Btn { ib: rib, bid: rbid, level: node.level + 1, cent: 0, idx: 0, ents: Vec::new() };
            let mut re = [0u8; 48];
            wr64(&mut re, 0, ekey(&left));
            wr64(&mut re, 8, node.bid);
            wr64(&mut re, 16, node.ib);
            re[24..].copy_from_slice(&new_e);
            self.bt_page_write(nbt, &rnode, &re, 2)?;
            self.bt_set_root(nbt, rbid, rib);
            return Ok(());
        }
        let parent = &path[i - 1];
        let at = parent.idx + 1;
        let mut pents = Vec::with_capacity((parent.cent + 1) * 24);
        pents.extend_from_slice(&parent.ents[..at * 24]);
        pents.extend_from_slice(&new_e);
        pents.extend_from_slice(&parent.ents[at * 24..parent.cent * 24]);
        let pc = parent.cent + 1;
        self.bt_store(nbt, path, i - 1, &pents, pc)
    }

    /// The leaf entry with `key` (32 bytes in the node tree, 24 in the block tree).
    pub fn bt_get(&self, nbt: bool, key: u64) -> Result<Option<Vec<u8>>> {
        let path = self.bt_descend(nbt, key)?;
        let leaf = path.last().expect("leaf");
        let esz = bt_esz(nbt, 0);
        Ok((0..leaf.cent).map(|i| &leaf.ents[i * esz..(i + 1) * esz]).find(|e| ekey(e) == key).map(|e| e.to_vec()))
    }

    pub fn bt_put(&mut self, nbt: bool, key: u64, entry: &[u8]) -> Result<()> {
        let mut path = self.bt_descend(nbt, key)?;
        let d = path.len() - 1;
        let leaf = &path[d];
        let esz = bt_esz(nbt, 0);
        let n = leaf.cent;
        let (mut at, mut replace) = (n, false);
        for i in 0..n {
            let k = ekey(&leaf.ents[i * esz..]);
            if k == key {
                at = i;
                replace = true;
                break;
            }
            if k > key {
                at = i;
                break;
            }
        }
        let mut ents = Vec::with_capacity((n + 1) * esz);
        ents.extend_from_slice(&leaf.ents[..at * esz]);
        ents.extend_from_slice(&entry[..esz]);
        if replace {
            ents.extend_from_slice(&leaf.ents[(at + 1) * esz..n * esz]);
        } else {
            ents.extend_from_slice(&leaf.ents[at * esz..n * esz]);
        }
        let cnt = if replace { n } else { n + 1 };
        self.bt_store(nbt, &mut path, d, &ents, cnt)
    }

    fn bt_remove_node(&mut self, nbt: bool, path: &mut [Btn], i: usize) -> Result<()> {
        let ib = path[i].ib;
        self.free(ib, 512)?;
        let parent = &path[i - 1];
        let mut pents = Vec::new();
        for j in 0..parent.cent {
            if j == parent.idx {
                continue;
            }
            pents.extend_from_slice(&parent.ents[j * 24..(j + 1) * 24]);
        }
        let pn = pents.len() / 24;
        if pn == 0 && i - 1 > 0 {
            return self.bt_remove_node(nbt, path, i - 1);
        }
        if pn == 0 {
            // the root became empty: it turns into an empty leaf
            path[i - 1].level = 0;
            path[i - 1].cent = 0;
            let p = path[i - 1].clone();
            return self.bt_page_write(nbt, &p, &pents, 0);
        }
        self.bt_store(nbt, path, i - 1, &pents, pn)
    }

    /// Removes the entry with `key`; false when it was not there.
    pub fn bt_delete(&mut self, nbt: bool, key: u64) -> Result<bool> {
        let mut path = self.bt_descend(nbt, key)?;
        let d = path.len() - 1;
        let leaf = &path[d];
        let esz = bt_esz(nbt, 0);
        let mut ents = Vec::new();
        for i in 0..leaf.cent {
            let e = &leaf.ents[i * esz..(i + 1) * esz];
            if ekey(e) != key {
                ents.extend_from_slice(e);
            }
        }
        let n = ents.len() / esz;
        if n == leaf.cent {
            return Ok(false);
        }
        if n == 0 && path.len() > 1 {
            self.bt_remove_node(nbt, &mut path, d)?;
        } else {
            self.bt_store(nbt, &mut path, d, &ents, n)?;
        }
        Ok(true)
    }

    fn bt_walk(&self, nbt: bool, ib: u64, bid: u64, cb: &mut dyn FnMut(&[u8]) -> Result<()>, depth: usize) -> Result<()> {
        if depth > BT_MAXDEPTH {
            return Err(corrupt("B-tree too deep".into()));
        }
        let n = self.bt_read(nbt, ib, bid)?;
        for i in 0..n.cent {
            if n.level != 0 {
                let e = &n.ents[i * 24..];
                self.bt_walk(nbt, u64le(e, 16), u64le(e, 8), cb, depth + 1)?;
            } else {
                let esz = bt_esz(nbt, 0);
                cb(&n.ents[i * esz..(i + 1) * esz])?;
            }
        }
        Ok(())
    }

    /// Calls `cb` for every leaf entry in key order.
    pub fn bt_items(&self, nbt: bool, cb: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
        let (ib, bid) = if nbt { (self.nbt_ib, self.nbt_bid) } else { (self.bbt_ib, self.bbt_bid) };
        self.bt_walk(nbt, ib, bid, cb, 0)
    }

    // ---- blocks -----------------------------------------------------------------------------------------------------------

    pub fn bbt_entry(&self, bid: u64) -> Result<BbtE> {
        let e = self.bt_get(false, bid & !1)?.ok_or_else(|| corrupt(format!("BID 0x{bid:x} not in the block B-tree")))?;
        Ok(BbtE { bid: u64le(&e, 0), ib: u64le(&e, 8), cb: u16le(&e, 16) as u32, cref: u16le(&e, 18) as u32 })
    }

    /// The stored bytes (still encrypted).
    pub fn read_block_raw(&self, bid: u64) -> Result<Vec<u8>> {
        let e = self.bbt_entry(bid)?;
        self.read_vec(e.ib, e.cb as usize)
    }

    pub fn add_block(&mut self, data: &[u8], internal: bool, cref: u32) -> Result<u64> {
        let cb = data.len();
        if cb > BLOCKMAX {
            bail!(Arg, "block too large");
        }
        let bid = self.bid_next_b | if internal { 2 } else { 0 };
        self.bid_next_b += 4;
        let size = (cb + 16).div_ceil(64) * 64;
        let ib = self.alloc(size, 64)?;
        let mut buf = vec![0u8; size];
        buf[..cb].copy_from_slice(data);
        if !internal {
            crypt_block(self.crypt, true, &mut buf[..cb], bid as u32);
        }
        let c = crc(&buf[..cb]);
        let t = size - 16;
        wr16(&mut buf, t, cb as u16);
        wr16(&mut buf, t + 2, sig_of(ib, bid));
        wr32(&mut buf, t + 4, c);
        wr64(&mut buf, t + 8, bid);
        self.write(ib, &buf)?;
        self.bt_put(false, bid, &bbt_pack(bid, ib, cb as u32, cref))?;
        Ok(bid)
    }

    pub fn xblock(&mut self, level: u8, ids: &[u64], total: u32) -> Result<u64> {
        let mut b = Vec::with_capacity(8 + 8 * ids.len());
        b.push(1);
        b.push(level);
        b.extend_from_slice(&(ids.len() as u16).to_le_bytes());
        b.extend_from_slice(&total.to_le_bytes());
        for id in ids {
            b.extend_from_slice(&id.to_le_bytes());
        }
        self.add_block(&b, true, 2)
    }

    pub fn add_ref(&mut self, bid: u64) -> Result<()> {
        let e = self.bbt_entry(bid)?;
        self.bt_put(false, e.bid, &bbt_pack(e.bid, e.ib, e.cb, e.cref + 1))
    }

    /// Removes a block's BBT entry and frees its space without touching what it references (the fixer, for orphan blocks).
    pub fn bbt_drop(&mut self, bid: u64) -> Result<()> {
        let e = self.bbt_entry(bid)?;
        self.free(e.ib, (e.cb as usize + 16).div_ceil(64) * 64)?;
        self.bt_delete(false, e.bid)?;
        Ok(())
    }

    /// Total stored size (cb) of a block tree: the block itself and, for internal blocks, everything below it; subnode trees include
    /// the data of every subnode and of their own subnode trees.
    pub fn tree_bytes(&self, bid: u64, out: &mut u64, depth: u32) -> Result<()> {
        if bid == 0 {
            return Ok(());
        }
        if depth > 8 {
            return Err(corrupt("block tree too deep".into()));
        }
        let e = self.bbt_entry(bid)?;
        *out += e.cb as u64;
        if bid & 2 == 0 {
            return Ok(());
        }
        let d = self.read_vec(e.ib, e.cb as usize)?;
        if d.len() < 4 {
            return Ok(());
        }
        let (bt, lvl, cent) = (d[0], d[1], u16le(&d, 2) as usize);
        let cb = e.cb as usize;
        for i in 0..cent {
            if bt == 1 && 8 + (i + 1) * 8 <= cb {
                self.tree_bytes(u64le(&d, 8 + 8 * i), out, depth + 1)?;
            } else if bt == 2 && lvl == 0 && 8 + (i + 1) * 24 <= cb {
                self.tree_bytes(u64le(&d, 8 + 24 * i + 8), out, depth + 1)?;
                self.tree_bytes(u64le(&d, 8 + 24 * i + 16), out, depth + 1)?;
            } else if bt == 2 && lvl != 0 && 8 + (i + 1) * 16 <= cb {
                self.tree_bytes(u64le(&d, 8 + 16 * i + 8), out, depth + 1)?;
            }
        }
        Ok(())
    }

    pub fn bbt_set_cref(&mut self, bid: u64, cref: u32) -> Result<()> {
        let e = self.bbt_entry(bid)?;
        self.bt_put(false, e.bid, &bbt_pack(e.bid, e.ib, e.cb, cref))
    }

    /// Drops one reference; the block (and what it references) is freed when the last one goes.
    pub fn release(&mut self, bid: u64) -> Result<()> {
        if bid == 0 {
            return Ok(());
        }
        let e = self.bbt_entry(bid)?;
        if e.cref.wrapping_sub(1) > 1 {
            return self.bt_put(false, e.bid, &bbt_pack(e.bid, e.ib, e.cb, e.cref.wrapping_sub(1)));
        }
        let mut children = Vec::new();
        if bid & 2 != 0 {
            let d = self.read_vec(e.ib, e.cb as usize)?;
            let cb = e.cb as usize;
            if d.len() >= 4 {
                let (bt, lvl, cent) = (d[0], d[1], u16le(&d, 2) as usize);
                if bt == 1 && 8 + cent * 8 <= cb {
                    children.extend((0..cent).map(|i| u64le(&d, 8 + 8 * i)));
                } else if bt == 2 {
                    if lvl == 0 && 8 + cent * 24 <= cb {
                        for i in 0..cent {
                            children.push(u64le(&d, 8 + 24 * i + 8));
                            children.push(u64le(&d, 8 + 24 * i + 16));
                        }
                    } else if lvl != 0 && 8 + cent * 16 <= cb {
                        children.extend((0..cent).map(|i| u64le(&d, 8 + 16 * i + 8)));
                    }
                }
            }
        }
        self.free(e.ib, (e.cb as usize + 16).div_ceil(64) * 64)?;
        self.bt_delete(false, e.bid)?;
        for c in children {
            self.release(c)?;
        }
        Ok(())
    }

    // ---- nodes ------------------------------------------------------------------------------------------------------------

    /// The node's entry; NotFound when absent.
    pub fn node(&self, nid: u32) -> Result<NbtE> {
        match self.bt_get(true, nid as u64)? {
            Some(e) => Ok(NbtE { bd: u64le(&e, 8), bs: u64le(&e, 16), parent: u32le(&e, 24) }),
            None => Err(err!(NotFound, "node 0x{nid:x} not found")),
        }
    }

    pub fn node_opt(&self, nid: u32) -> Result<Option<NbtE>> {
        match self.node(nid) {
            Ok(e) => Ok(Some(e)),
            Err(e) if e.kind == Kind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn node_put(&mut self, nid: u32, bd: u64, bs: u64, parent: u32) -> Result<()> {
        let mut e = [0u8; 32];
        wr64(&mut e, 0, nid as u64);
        wr64(&mut e, 8, bd);
        wr64(&mut e, 16, bs);
        wr32(&mut e, 24, parent);
        self.bt_put(true, nid as u64, &e)
    }

    pub fn node_del(&mut self, nid: u32) -> Result<bool> {
        self.bt_delete(true, nid as u64)
    }

    // ---- commit -----------------------------------------------------------------------------------------------------------

    fn fmap_update(&mut self) -> Result<()> {
        let mut pages: Vec<(u64, [u8; 496], bool)> = Vec::new();
        for sec in 0..self.nsec {
            if !self.dirty[sec as usize] {
                continue;
            }
            let val = maxrun(&self.amap(sec)?[..]);
            if sec < 128 {
                self.hdr[256 + sec as usize] = val as u8;
                continue;
            }
            let ib = Self::fmap_page_ib(sec);
            let k = match pages.iter().position(|p| p.0 == ib) {
                Some(k) => k,
                None => {
                    let mut raw = [0u8; 512];
                    self.read(ib, &mut raw)?;
                    let mut d = [0u8; 496];
                    d.copy_from_slice(&raw[..496]);
                    pages.push((ib, d, raw[496] == 0x82));
                    pages.len() - 1
                }
            };
            if pages[k].2 {
                pages[k].1[((sec - 128) % 496) as usize] = val as u8;
            }
        }
        for (ib, d, ok) in pages {
            if ok {
                let pg = page_bytes(&d, 0x82, ib, ib, false);
                self.write(ib, &pg)?;
            }
        }
        Ok(())
    }

    fn dlist_update(&mut self) -> Result<()> {
        let mut d = [0u8; 512];
        self.read(DLIST_IB, &mut d)?;
        if d[496] != 0x86 {
            return Ok(());
        }
        let cent = d[1] as usize;
        let mut i = 0;
        while i < cent && 8 + 4 * i + 4 <= 496 {
            let v = u32le(&d, 8 + 4 * i);
            let pn = v & 0xFFFFF;
            if pn < self.nsec && self.dirty[pn as usize] {
                let a = self.amap(pn)?;
                let zeros = (0..SLOTS).filter(|&k| !bit(&a[..], k)).count() as u32;
                wr32(&mut d, 8 + 4 * i, pn | (zeros << 20));
            }
            i += 1;
        }
        let c = crc(&d[..496]);
        wr32(&mut d, 500, c);
        self.write(DLIST_IB, &d)
    }

    /// Writes everything (journal first). Returns the new header; Ok(None) when there was nothing to write.
    fn commit(&mut self) -> Result<Option<[u8; 564]>> {
        self.reconcile()?;
        if self.ov.is_empty() && self.eof == self.eof_start {
            let any = self.dirty.iter().take(self.nsec as usize).any(|&d| d);
            // the NID counters (offset 44, 32 x 4 bytes) can change without any block: the fixer's R5 / rule 43 raise only them
            if !any && self.hdr[44..172] == self.hdr_start[44..172] {
                return Ok(None);
            }
        }
        for sec in 0..self.nsec {
            if !self.dirty[sec as usize] {
                continue;
            }
            let ib = AMAP0 + sec as u64 * SECT;
            let a = **self.amaps[sec as usize].as_ref().expect("dirty sections are loaded");
            let pg = page_bytes(&a, 0x84, ib, ib, false);
            self.write(ib, &pg)?;
        }
        self.fmap_update()?;
        self.dlist_update()?;
        let cb = self.cb_amap_free as i64 + self.free_delta;
        self.cb_amap_free = cb.max(0) as u64;

        // the pending slots in file order, coalesced into runs
        let mut runs: Vec<(u64, Vec<u8>)> = Vec::new();
        for (&slot, d) in &self.ov {
            match runs.last_mut() {
                Some((start, data)) if *start + (data.len() as u64 / 64) == slot => data.extend_from_slice(d),
                _ => runs.push((slot, d.to_vec())),
            }
        }
        // journal: original header + original bytes of every run that lies inside the old file
        let mut j = Vec::new();
        j.extend_from_slice(JMAGIC);
        j.extend_from_slice(&self.eof_start.to_le_bytes());
        let mut orig_hdr = [0u8; 564];
        self.f.pread(&mut orig_hdr, 0)?;
        j.extend_from_slice(&0u64.to_le_bytes());
        j.extend_from_slice(&564u32.to_le_bytes());
        j.extend_from_slice(&orig_hdr);
        for (slot, data) in &runs {
            let off = slot << 6;
            let len = data.len() as u64;
            if off < self.eof_start {
                let m = len.min(self.eof_start - off) as usize;
                let mut tmp = vec![0u8; m];
                self.f.pread(&mut tmp, off)?;
                j.extend_from_slice(&off.to_le_bytes());
                j.extend_from_slice(&(m as u32).to_le_bytes());
                j.extend_from_slice(&tmp);
            }
        }
        let jp = journal_path(&self.path);
        platform::file_write_all(&jp, &j)?;
        let crash = crash_point();
        let crashed = |n: i32| -> Result<()> {
            if crash == n {
                bail!(Io, "simulated crash at point {n}");
            }
            Ok(())
        };
        crashed(1)?;
        let h = self.header_bytes(0);
        self.f.pwrite(&h, 0)?;
        self.f.sync()?;
        crashed(2)?;
        if self.eof > self.eof_start {
            self.f.truncate(self.eof)?; // grow to the exact section grid first
        }
        for (slot, data) in &runs {
            self.f.pwrite(data, slot << 6)?;
        }
        self.f.sync()?;
        crashed(3)?;
        let h = self.header_bytes(2);
        self.f.pwrite(&h, 0)?;
        self.f.sync()?;
        crashed(4)?;
        let _ = platform::file_remove(&jp);
        Ok(Some(h))
    }

    /// Structural check of the trees against the maps (the C engine's opw_validate, used by tests). Returns the report lines.
    pub fn validate(&mut self) -> Result<Vec<String>> {
        let mut notes = Vec::new();
        let mut blocks: Vec<(u64, u64, u32)> = Vec::new();
        for nbt in [true, false] {
            let (rb, ri) = if nbt { (self.nbt_bid, self.nbt_ib) } else { (self.bbt_bid, self.bbt_ib) };
            let mut pg = [0u8; 512];
            self.read(ri, &mut pg)?;
            let mut last = None;
            self.v_walk(nbt, ri, rb, pg[491] as i32, None, 0, &mut last, &mut blocks, &mut notes)?;
        }
        for (bid, ib, cb) in blocks {
            let size = (cb as usize + 16).div_ceil(64) * 64;
            if !self.is_allocated(ib, size) {
                notes.push(format!("block 0x{bid:x} not allocated in AMap"));
            }
            let buf = self.read_vec(ib, size)?;
            let t = &buf[size - 16..];
            if u64le(t, 8) != bid || u16le(t, 0) as u32 != cb {
                notes.push(format!("block 0x{bid:x} trailer mismatch"));
            }
            if u16le(t, 2) != sig_of(ib, bid) {
                notes.push(format!("block 0x{bid:x} sig mismatch"));
            }
            if u32le(t, 4) != crc(&buf[..cb as usize]) {
                notes.push(format!("block 0x{bid:x} CRC mismatch"));
            }
        }
        let mut cached: Option<(u64, [u8; 512])> = None;
        for sec in 0..self.nsec {
            let val = maxrun(&self.amap(sec)?[..]);
            let cur = if sec < 128 {
                self.hdr[256 + sec as usize]
            } else {
                let ib = Self::fmap_page_ib(sec);
                if cached.as_ref().is_none_or(|c| c.0 != ib) {
                    let mut pg = [0u8; 512];
                    self.read(ib, &mut pg)?;
                    cached = Some((ib, pg));
                }
                let pg = &cached.as_ref().expect("cached").1;
                if pg[496] != 0x82 {
                    continue;
                }
                pg[((sec - 128) % 496) as usize]
            };
            if cur != 0xFF && cur as u32 != val {
                notes.push(format!("FMap byte for AMap {sec} is {cur}, expected {val}"));
            }
        }
        Ok(notes)
    }

    #[allow(clippy::too_many_arguments)]
    fn v_walk(
        &mut self,
        nbt: bool,
        ib: u64,
        bid: u64,
        level: i32,
        pkey: Option<u64>,
        depth: u32,
        last: &mut Option<u64>,
        blocks: &mut Vec<(u64, u64, u32)>,
        notes: &mut Vec<String>,
    ) -> Result<()> {
        let nm = if nbt { "NBT" } else { "BBT" };
        if depth > 8 {
            return Ok(());
        }
        let mut pg = [0u8; 512];
        self.read(ib, &mut pg)?;
        if let Some(pk) = pkey {
            if pg[488] != 0 && u64le(&pg, 0) != pk {
                notes.push(format!("{nm} page 0x{ib:x} btkeyMin mismatch (page {:x}, parent {pk:x})", u64le(&pg, 0)));
            }
        }
        let ptype = if nbt { 0x81 } else { 0x80 };
        if pg[496] != ptype || pg[497] != ptype {
            notes.push(format!("{nm} page type bad at 0x{ib:x}"));
            return Ok(());
        }
        if u32le(&pg, 500) != crc(&pg[..496]) {
            notes.push(format!("{nm} page CRC bad at 0x{ib:x}"));
        }
        if u16le(&pg, 498) != sig_of(ib, u64le(&pg, 504)) {
            notes.push(format!("{nm} page sig bad at 0x{ib:x}"));
        }
        if u64le(&pg, 504) != bid {
            notes.push(format!("{nm} page bid mismatch at 0x{ib:x}"));
        }
        if !self.is_allocated(ib, 512) {
            notes.push(format!("{nm} page 0x{ib:x} not marked allocated in AMap"));
        }
        let (cent, cbent, lv) = (pg[488] as usize, pg[490] as usize, pg[491] as i32);
        if lv != level {
            notes.push(format!("{nm} level mismatch at 0x{ib:x}"));
        }
        if cbent < 24 || cent * cbent > 488 {
            return Ok(());
        }
        for i in 0..cent {
            let e = &pg[i * cbent..];
            if lv != 0 {
                let (k, b, child) = (u64le(e, 0), u64le(e, 8), u64le(e, 16));
                self.v_walk(nbt, child, b, lv - 1, Some(k), depth + 1, last, blocks, notes)?;
            } else {
                let k = u64le(e, 0);
                if last.is_some_and(|l| k <= l) {
                    notes.push(format!("{nm} keys out of order at 0x{ib:x}"));
                }
                *last = Some(k);
                if !nbt {
                    blocks.push((k, u64le(e, 8), u16le(e, 16) as u32));
                }
            }
        }
        Ok(())
    }
}

impl Pst {
    /// Starts a write transaction (an error on a read-only handle).
    pub(crate) fn txn_begin(&self) -> Result<Opw> {
        if !self.writable {
            bail!(State, "the file was opened read-only");
        }
        Opw::create(self)
    }

    /// A transaction object that is never committed: for reading through the tree code (e.g. the source file of a copy).
    pub(crate) fn ro_begin(&self) -> Result<Opw> {
        Opw::create(self)
    }

    /// Commits `w` and refreshes the reader's caches. On a real failure the journal is rolled back.
    pub(crate) fn txn_commit(&mut self, mut w: Opw) -> Result<()> {
        match w.commit() {
            Ok(h) => {
                if w.reconciled {
                    self.reconciled = true;
                }
                drop(w);
                if let Some(h) = h {
                    self.header = h;
                }
                self.f.refresh_size()?;
                self.reload()
            }
            Err(e) => {
                drop(w);
                if crash_point() == 0 {
                    // a real failure: undo what may have been written, using the journal
                    if journal_recover(&self.path).is_ok() {
                        let _ = self.f.refresh_size();
                        let _ = self.reload();
                    }
                }
                Err(e)
            }
        }
    }
}
