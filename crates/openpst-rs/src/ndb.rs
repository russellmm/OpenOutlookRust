//! NDB layer: file header, node / block B-trees, data blocks, subnodes, block encryption, open / close, verification
//! (port of op_ndb.c and op_inflate.c).

use crate::error::{bail, err, Result};
use crate::mpbb::{MPBB_I, MPBB_R, MPBB_S};
use crate::platform::{self, PFile};
use crate::util::{crc, u16le, u32le, u64le};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct NbtEnt {
    pub nid: u32,
    pub parent: u32,
    pub bd: u64,
    pub bs: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct BbtEnt {
    pub bid: u64,
    pub ib: u64,
    pub cb: u16,
}

/// File formats: only `Uni512` can be written; the other two are read-only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fmt {
    /// Unicode, 512-byte pages (wVer 23)
    Uni512,
    /// ANSI, 32-bit BIDs and file offsets (wVer 14, 15)
    Ansi,
    /// Unicode, 4096-byte pages and 24-byte trailers (wVer 36, 37)
    Uni4k,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Node {
    pub nid: u32,
    pub bd: u64,
    pub bs: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Sub {
    pub nid: u32,
    pub bd: u64,
    pub bs: u64,
}

/// Sorted subnode entries of a node.
#[derive(Debug, Clone, Default)]
pub(crate) struct Subs(pub Vec<Sub>);

impl Subs {
    pub fn find(&self, nid: u32) -> Option<&Sub> {
        self.0.binary_search_by_key(&nid, |s| s.nid).ok().map(|i| &self.0[i])
    }
}

pub(crate) const NID_STORE: u32 = 0x21;
pub(crate) const NID_ROOT: u32 = 0x122;
pub(crate) const NID_RECIP_TBL: u32 = 0x692;
pub(crate) const NID_ATTACH_TBL: u32 = 0x671;

/// An open PST file.
pub struct Pst {
    pub(crate) f: PFile,
    pub(crate) path: String,
    pub(crate) fsize: u64,
    pub(crate) ver: u32,
    pub(crate) fmt: Fmt,
    /// largest data block payload: 8176 (Unicode), 8180 (ANSI), 65512 (4K)
    pub(crate) blk_data_max: u32,
    pub(crate) crypt: u8,
    pub(crate) header: [u8; 564],
    pub(crate) nbt: Vec<NbtEnt>,
    pub(crate) bbt: Vec<BbtEnt>,
    pub(crate) page_crc_errors: u64,
    pub(crate) display_name: String,
    pub(crate) ipm_root: u32,
    pub(crate) deleted: u32,
    pub(crate) writable: bool,
    /// the allocation maps were reconciled with the B-trees by an earlier committed transaction of this handle
    pub(crate) reconciled: bool,
    /// a leftover journal was rolled back when the file was opened
    pub(crate) recovered: bool,
    /// read-only open and a journal of an interrupted write exists: the file may be inconsistent
    pub(crate) journal_pending: bool,
    /// the current write transaction, if any
    pub(crate) w: Option<Box<crate::wr::Opw>>,
}

/// zlib (RFC 1950) to exactly `want` bytes.
pub(crate) fn zinflate(input: &[u8], want: usize) -> Option<Vec<u8>> {
    let out = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(input, want).ok()?;
    (out.len() == want).then_some(out)
}

/// MS-PST 5.1 (permutation: decode with mpbbI, encode with mpbbR) and 5.2 (cyclic, keyed by the low DWORD of the block's BID).
pub(crate) fn crypt_block(method: u8, encode: bool, p: &mut [u8], key: u32) {
    if method == 1 {
        let t = if encode { &MPBB_R } else { &MPBB_I };
        for b in p.iter_mut() {
            *b = t[*b as usize];
        }
    } else if method == 2 {
        let mut w = (key ^ (key >> 16)) as u16;
        for x in p.iter_mut() {
            let mut b = *x;
            b = b.wrapping_add(w as u8);
            b = MPBB_R[b as usize];
            b = b.wrapping_add((w >> 8) as u8);
            b = MPBB_S[b as usize];
            b = b.wrapping_sub((w >> 8) as u8);
            b = MPBB_I[b as usize];
            b = b.wrapping_sub(w as u8);
            *x = b;
            w = w.wrapping_add(1);
        }
    }
}

impl Pst {
    // ---- B-tree loading -------------------------------------------------------------------------------------------------

    /// One B-tree page. Layouts: Unicode 512 - 488 bytes of entries, cEnt/cEntMax/cbEnt/cLevel at 488, trailer at 496 (CRC over 496);
    /// ANSI - 496 bytes of entries, counts at 496, trailer at 500 (CRC at 508 over the first 500 bytes), 32-bit fields;
    /// Unicode 4K - 4056 bytes of entries, 16-bit cEnt/cEntMax at 4056, cbEnt/cLevel at 4060, trailer at 4072 (CRC over 4072).
    fn load_tree(&mut self, ib: u64, ptype: u8, nbt: bool, depth: u32) -> Result<()> {
        let psz = if self.fmt == Fmt::Uni4k { 4096 } else { 512 };
        if depth > 8 {
            bail!(Format, "B-tree too deep");
        }
        if ib + psz as u64 > self.fsize {
            bail!(Format, "B-tree page at 0x{ib:x} is outside the file");
        }
        let mut page = vec![0u8; psz];
        self.f.pread(&mut page, ib)?;
        let (cent, cbent, clevel, esz_area, toff, crc_off, crc_len) = match self.fmt {
            Fmt::Ansi => (page[496] as usize, page[498] as usize, page[499], 496, 500, 508, 500),
            Fmt::Uni4k => (u16le(&page, 4056) as usize, page[4060] as usize, page[4061], 4056, 4072, 4076, 4072),
            Fmt::Uni512 => (page[488] as usize, page[490] as usize, page[491], 488, 496, 500, 496),
        };
        if page[toff] != ptype || page[toff + 1] != ptype {
            bail!(Format, "B-tree page type mismatch at 0x{ib:x}");
        }
        if u32le(&page, crc_off) != crc(&page[..crc_len]) {
            self.page_crc_errors += 1;
        }
        let minent = if self.fmt == Fmt::Ansi { 12 } else { 24 };
        if cbent < minent || cent * cbent > esz_area {
            bail!(Format, "bad B-tree page at 0x{ib:x}");
        }
        for i in 0..cent {
            let e = &page[i * cbent..];
            if self.fmt == Fmt::Ansi {
                if clevel > 0 {
                    self.load_tree(u32le(e, 8) as u64, ptype, nbt, depth + 1)?;
                } else if nbt {
                    self.nbt.push(NbtEnt { nid: u32le(e, 0), bd: u32le(e, 4) as u64, bs: u32le(e, 8) as u64, parent: u32le(e, 12) });
                } else {
                    self.bbt.push(BbtEnt { bid: u32le(e, 0) as u64 & !1, ib: u32le(e, 4) as u64, cb: u16le(e, 8) });
                }
            } else if clevel > 0 {
                self.load_tree(u64le(e, 16), ptype, nbt, depth + 1)?;
            } else if nbt {
                self.nbt.push(NbtEnt { nid: u64le(e, 0) as u32, bd: u64le(e, 8), bs: u64le(e, 16), parent: u32le(e, 24) });
            } else {
                self.bbt.push(BbtEnt { bid: u64le(e, 0) & !1, ib: u64le(e, 8), cb: u16le(e, 16) });
            }
        }
        Ok(())
    }

    pub(crate) fn nbt_find(&self, nid: u32) -> Option<&NbtEnt> {
        let lo = self.nbt.partition_point(|e| e.nid < nid);
        self.nbt.get(lo).filter(|e| e.nid == nid)
    }

    pub(crate) fn bbt_find(&self, bid: u64) -> Option<&BbtEnt> {
        let bid = bid & !1;
        let lo = self.bbt.partition_point(|e| e.bid < bid);
        self.bbt.get(lo).filter(|e| e.bid == bid)
    }

    pub(crate) fn node_get(&self, nid: u32) -> Result<Node> {
        let e = self.nbt_find(nid).ok_or_else(|| err!(NotFound, "node 0x{nid:x} not found"))?;
        Ok(Node { nid, bd: e.bd, bs: e.bs })
    }

    // ---- blocks ---------------------------------------------------------------------------------------------------------

    /// Raw (still encrypted) block bytes.
    pub(crate) fn read_raw(&self, bid: u64) -> Result<Vec<u8>> {
        let e = *self.bbt_find(bid).ok_or_else(|| err!(Format, "block 0x{bid:x} is not in the block B-tree"))?;
        if e.ib + e.cb as u64 > self.fsize {
            bail!(Format, "block 0x{bid:x} lies outside the file");
        }
        let mut out = vec![0u8; e.cb as usize];
        self.f.pread(&mut out, e.ib)?;
        if self.fmt == Fmt::Uni4k && e.cb >= 2 {
            // 4K files keep a 24-byte trailer at the end of the 512-aligned block: cb(2) sig(2) crc(4) bid(8) flags(2) cbUncompressed(2)
            // pad(4). A block whose cbUncompressed differs from cb is a zlib stream (starts 0x78) that inflates to cbUncompressed bytes.
            let tot = (e.cb as u64 + 24).div_ceil(512) * 512;
            let mut t = [0u8; 24];
            if e.ib + tot <= self.fsize && self.f.pread(&mut t, e.ib + tot - 24).is_ok() {
                let unc = u16le(&t, 18) as usize;
                if unc != 0 && unc != e.cb as usize && out[0] == 0x78 {
                    out = zinflate(&out, unc).ok_or_else(|| err!(Format, "block 0x{bid:x} is compressed and cannot be decompressed"))?;
                }
            }
        }
        Ok(out)
    }

    fn blocks_rec(&self, bid: u64, bl: &mut Vec<Vec<u8>>, depth: u32) -> Result<()> {
        let mut b = self.read_raw(bid)?;
        if bid & 2 == 0 {
            crypt_block(self.crypt, false, &mut b, bid as u32);
            bl.push(b);
            return Ok(());
        }
        if depth > 3 || b.len() < 8 || b[0] != 1 {
            bail!(Format, "expected an XBLOCK for block 0x{bid:x}");
        }
        let cent = u16le(&b, 2) as usize;
        let bw = if self.fmt == Fmt::Ansi { 4 } else { 8 };
        if 8 + cent * bw > b.len() {
            bail!(Format, "XBLOCK 0x{bid:x} is truncated");
        }
        for i in 0..cent {
            let child = if bw == 4 { u32le(&b, 8 + 4 * i) as u64 } else { u64le(&b, 8 + 8 * i) };
            self.blocks_rec(child, bl, depth + 1)?;
        }
        Ok(())
    }

    /// All data blocks of a node (XBLOCKs expanded), decrypted.
    pub(crate) fn blocks_load(&self, bid: u64) -> Result<Vec<Vec<u8>>> {
        let mut bl = Vec::new();
        if bid != 0 {
            self.blocks_rec(bid, &mut bl, 0)?;
        }
        Ok(bl)
    }

    // ---- subnodes -------------------------------------------------------------------------------------------------------

    fn subs_rec(&self, bid: u64, s: &mut Vec<Sub>, depth: u32) -> Result<()> {
        let b = self.read_raw(bid)?;
        if depth > 3 || b.len() < 8 || b[0] != 2 {
            bail!(Format, "expected an SLBLOCK/SIBLOCK for block 0x{bid:x}");
        }
        let clevel = b[1];
        let cent = u16le(&b, 2) as usize;
        let ansi = self.fmt == Fmt::Ansi;
        let esz = if ansi { if clevel == 0 { 12 } else { 8 } } else if clevel == 0 { 24 } else { 16 };
        let hdr = if ansi { 4 } else { 8 };
        if hdr + cent * esz > b.len() {
            bail!(Format, "subnode block 0x{bid:x} is truncated");
        }
        for i in 0..cent {
            let e = &b[hdr + esz * i..];
            if clevel == 0 {
                s.push(if ansi {
                    Sub { nid: u32le(e, 0), bd: u32le(e, 4) as u64, bs: u32le(e, 8) as u64 }
                } else {
                    Sub { nid: u64le(e, 0) as u32, bd: u64le(e, 8), bs: u64le(e, 16) }
                });
            } else {
                self.subs_rec(if ansi { u32le(e, 4) as u64 } else { u64le(e, 8) }, s, depth + 1)?;
            }
        }
        Ok(())
    }

    pub(crate) fn subs_load(&self, bsub: u64) -> Result<Subs> {
        let mut v = Vec::new();
        if bsub != 0 {
            self.subs_rec(bsub, &mut v, 0)?;
        }
        v.sort_by_key(|s| s.nid);
        Ok(Subs(v))
    }

    // ---- open / close ---------------------------------------------------------------------------------------------------

    fn store_info(&mut self) {
        let Ok(n) = self.node_get(NID_STORE) else { return };
        let Ok(pc) = crate::ltp::Pc::open(self, &n) else { return };
        if let Some(v) = pc.value(self, 0x3001) {
            self.display_name = crate::ltp::value_to_utf8(v.0, &v.1, 0).unwrap_or_default();
        }
        // wastebasket entry id: flags(4) + GUID(16) + NID(4)
        if let Some((_, d)) = pc.value(self, 0x35E3) {
            if d.len() >= 24 {
                self.deleted = u32le(&d, d.len() - 4);
            }
        }
        // IPM subtree entry id
        if let Some((_, d)) = pc.value(self, 0x35E0) {
            if d.len() >= 24 {
                self.ipm_root = u32le(&d, d.len() - 4);
            }
        }
        if self.ipm_root == 0 && self.deleted != 0 {
            if let Some(e) = self.nbt_find(self.deleted) {
                self.ipm_root = e.parent;
            }
        }
    }

    /// (Re)reads the header and both B-trees into the in-memory caches.
    pub(crate) fn load_all(&mut self) -> Result<()> {
        self.nbt.clear();
        self.bbt.clear();
        self.display_name.clear();
        self.page_crc_errors = 0;
        self.ipm_root = 0;
        self.deleted = 0;
        self.fsize = self.f.size();
        if self.fsize < 564 {
            bail!(Format, "file is too small to be a PST");
        }
        let mut h = [0u8; 564];
        self.f.pread(&mut h, 0)?;
        self.header = h;
        if &h[..4] != b"!BDN" {
            bail!(Format, "not a PST file (bad signature)");
        }
        self.ver = u16le(&h, 10) as u32;
        let (nbt_ib, bbt_ib);
        if self.ver == 14 || self.ver == 15 {
            // ANSI: ROOT at 0xA4, 32-bit fields, bCryptMethod at 0x1CD
            self.fmt = Fmt::Ansi;
            self.blk_data_max = 8180;
            nbt_ib = u32le(&h, 0xA4 + 24) as u64;
            bbt_ib = u32le(&h, 0xA4 + 32) as u64;
            self.crypt = h[0x1CD];
        } else if self.ver >= 23 {
            // Unicode: ROOT at 0xB4; 4K pages from wVer 36
            self.fmt = if self.ver >= 36 { Fmt::Uni4k } else { Fmt::Uni512 };
            self.blk_data_max = if self.fmt == Fmt::Uni4k { 65512 } else { 8176 };
            nbt_ib = u64le(&h, 224);
            bbt_ib = u64le(&h, 240);
            self.crypt = h[0x201];
        } else {
            bail!(Unsupported, "unsupported PST version (wVer={})", self.ver);
        }
        if self.crypt > 2 {
            bail!(Unsupported, "encryption method 0x{:02x} is not supported (Windows Information Protection?)", self.crypt);
        }
        self.load_tree(nbt_ib, 0x81, true, 0)?;
        self.load_tree(bbt_ib, 0x80, false, 0)?;
        self.nbt.sort_by_key(|e| e.nid);
        self.bbt.sort_by_key(|e| e.bid);
        self.store_info();
        Ok(())
    }

    pub(crate) fn reload(&mut self) -> Result<()> {
        self.load_all()
    }

    /// Opens a PST file. With `writable`, a leftover journal of an interrupted write is rolled back first.
    /// Opens a PST file; `writable` opens it for editing (and first replays a pending journal). Paths must be valid UTF-8.
    pub fn open(path: impl AsRef<std::path::Path>, writable: bool) -> Result<Pst> {
        Pst::open_str(crate::util::path_str(path.as_ref())?, writable)
    }

    fn open_str(path: &str, writable: bool) -> Result<Pst> {
        let mut recovered = false;
        if writable {
            recovered = crate::wr::journal_recover(path)?;
        }
        let f = PFile::open(path, writable)?;
        let journal_pending = !writable && platform::file_exists(&format!("{path}.journal"));
        let mut p = Pst {
            f,
            path: path.to_string(),
            fsize: 0,
            ver: 0,
            fmt: Fmt::Uni512,
            blk_data_max: 8176,
            crypt: 0,
            header: [0; 564],
            nbt: Vec::new(),
            bbt: Vec::new(),
            page_crc_errors: 0,
            display_name: String::new(),
            ipm_root: 0,
            deleted: 0,
            writable,
            reconciled: false,
            recovered,
            journal_pending,
            w: None,
        };
        p.load_all()?;
        if writable && p.fmt != Fmt::Uni512 {
            bail!(
                Unsupported,
                "{} PST files (wVer={}) can be read but not edited; editing supports Unicode files with 512-byte pages (wVer 23)",
                if p.ver >= 36 { "4K-page" } else { "ANSI" },
                p.ver
            );
        }
        Ok(p)
    }

    pub fn display_name(&self) -> &str {
        &self.display_name
    }
    pub fn root_folder(&self) -> u32 {
        NID_ROOT
    }
    pub fn ipm_root(&self) -> u32 {
        self.ipm_root
    }
    pub fn deleted_items(&self) -> u32 {
        self.deleted
    }
    pub fn is_writable(&self) -> bool {
        self.writable
    }
    pub fn recovered(&self) -> bool {
        self.recovered
    }
    pub fn journal_pending(&self) -> bool {
        self.journal_pending
    }
    pub fn path(&self) -> &str {
        &self.path
    }

    // ---- verification ---------------------------------------------------------------------------------------------------

    /// Checks the header CRCs, the B-tree page CRCs and every block's trailer and CRC.
    pub fn verify(&self) -> Result<VerifyReport> {
        let mut rep = VerifyReport::default();
        let note = |rep: &mut VerifyReport, s: String| {
            rep.problems += 1;
            rep.text.push_str(&s);
        };
        if self.fmt != Fmt::Uni512 {
            rep.blocks = self.bbt.len() as u64;
            if self.page_crc_errors != 0 {
                rep.crc_errors += self.page_crc_errors;
                note(&mut rep, format!("{} B-tree page CRC mismatches\n", self.page_crc_errors));
            }
            return Ok(rep);
        }
        let h = &self.header;
        if u32le(h, 4) != crc(&h[8..8 + 471]) {
            note(&mut rep, "header partial CRC mismatch\n".into());
        }
        if u32le(h, 0x20C) != crc(&h[8..8 + 516]) {
            note(&mut rep, "header full CRC mismatch\n".into());
        }
        if self.page_crc_errors != 0 {
            rep.crc_errors += self.page_crc_errors;
            note(&mut rep, format!("{} B-tree page CRC mismatches\n", self.page_crc_errors));
        }
        for e in &self.bbt {
            rep.blocks += 1;
            let tot = (e.cb as usize + 16).div_ceil(64) * 64;
            if e.ib + tot as u64 > self.fsize {
                note(&mut rep, format!("block 0x{:x} extends past the end of the file\n", e.bid));
                continue;
            }
            let mut buf = vec![0u8; tot];
            if self.f.pread(&mut buf, e.ib).is_err() {
                note(&mut rep, format!("block 0x{:x} cannot be read\n", e.bid));
                continue;
            }
            let tcb = u16le(&buf, tot - 16);
            let c = u32le(&buf, tot - 12);
            if tcb != e.cb {
                note(&mut rep, format!("block 0x{:x} trailer size {} != {}\n", e.bid, tcb, e.cb));
            }
            if c != crc(&buf[..e.cb as usize]) {
                rep.crc_errors += 1;
                note(&mut rep, format!("block 0x{:x} CRC mismatch\n", e.bid));
            }
        }
        Ok(rep)
    }
}

impl Drop for Pst {
    fn drop(&mut self) {
        self.w = None;
    }
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct VerifyReport {
    pub blocks: u64,
    pub crc_errors: u64,
    pub problems: u64,
    /// One line per problem (callers that serialize the report send this text separately).
    #[serde(skip)]
    pub text: String,
}
