//! LTP layer: heap-on-node, BTH, property contexts (PC) and table contexts (TC) (port of op_ltp.c).

use std::borrow::Cow;
use std::cell::OnceCell;

use crate::error::{bail, err, Result};
use crate::ndb::{Fmt, Node, Pst, Subs};
use crate::util::{ansi_to_utf8, u16le, u32le, u64le, utf16_to_utf8};

/// Callback for BTH walks: `cb(key, value)` per leaf record.
pub(crate) type BthCb<'a> = &'a mut dyn FnMut(&[u8], &[u8]) -> Result<()>;

// ---- heap-on-node -----------------------------------------------------------------------------------------------------

pub(crate) struct Heap {
    pub node: Node,
    pub bl: Vec<Vec<u8>>,
    pub client_sig: u8,
    pub user_root: u32,
    fmt4k: bool,
    subs: OnceCell<Subs>,
}

impl Heap {
    pub fn open(p: &Pst, node: &Node) -> Result<Heap> {
        let bl = p.blocks_load(node.bd)?;
        if bl.is_empty() || bl[0].len() < 12 || bl[0][2] != 0xEC {
            bail!(Format, "node 0x{:x} is not a heap node", node.nid);
        }
        Ok(Heap { node: *node, client_sig: bl[0][3], user_root: u32le(&bl[0], 4), bl, fmt4k: p.fmt == Fmt::Uni4k, subs: OnceCell::new() })
    }

    pub fn get(&self, hid: u32) -> Result<&[u8]> {
        let idx = ((hid >> 5) & 0x7FF) as usize;
        let mut blk = (hid >> 16) as usize;
        if self.fmt4k {
            // 4K files: every data block (up to 64 KB) is one heap page and takes 8 block indexes
            blk >>= 3;
        }
        if idx == 0 {
            return Ok(&[]);
        }
        let b = self.bl.get(blk).ok_or_else(|| err!(Format, "HID 0x{hid:x}: heap block missing"))?;
        if b.len() < 2 {
            bail!(Format, "HID 0x{hid:x}: empty heap block");
        }
        let pm = u16le(b, 0) as usize;
        if pm + 4 > b.len() {
            bail!(Format, "HID 0x{hid:x}: bad page map");
        }
        let calloc = u16le(b, pm) as usize;
        if idx > calloc || pm + 4 + 2 * idx + 2 > b.len() {
            bail!(Format, "HID 0x{hid:x} out of range");
        }
        let s = u16le(b, pm + 4 + 2 * (idx - 1)) as usize;
        let e = u16le(b, pm + 4 + 2 * idx) as usize;
        if s > e || e > b.len() {
            bail!(Format, "HID 0x{hid:x} has a bad extent");
        }
        Ok(&b[s..e])
    }

    fn bth_rec(&self, hid: u32, level: u32, cbkey: usize, cbent: usize, cb: BthCb<'_>) -> Result<()> {
        let d = self.get(hid)?;
        if level == 0 {
            let sz = cbkey + cbent;
            let mut i = 0;
            while i + sz <= d.len() {
                cb(&d[i..i + cbkey], &d[i + cbkey..i + sz])?;
                i += sz;
            }
        } else {
            let sz = cbkey + 4;
            let mut i = 0;
            while i + sz <= d.len() {
                self.bth_rec(u32le(d, i + cbkey), level - 1, cbkey, cbent, cb)?;
                i += sz;
            }
        }
        Ok(())
    }

    /// Walks a BTH, calling `cb(key, value)` for every leaf record. Returns (cbKey, cbEnt).
    pub fn bth_walk(&self, hid: u32, cb: BthCb<'_>) -> Result<(usize, usize)> {
        let d = self.get(hid)?;
        if d.len() < 8 || d[0] != 0xB5 {
            bail!(Format, "bad BTH header at HID 0x{hid:x}");
        }
        let (cbkey, cbent, levels) = (d[1] as usize, d[2] as usize, d[3] as u32);
        let root = u32le(d, 4);
        if cbkey == 0 || levels > 8 {
            bail!(Format, "bad BTH at HID 0x{hid:x}");
        }
        if root != 0 {
            self.bth_rec(root, levels, cbkey, cbent, cb)?;
        }
        Ok((cbkey, cbent))
    }

    pub fn subs(&self, p: &Pst) -> &Subs {
        self.subs.get_or_init(|| p.subs_load(self.node.bs).unwrap_or_default())
    }

    /// Value reference: HID into the heap (borrowed) or NID of a subnode (owned copy of its data).
    pub fn resolve(&self, p: &Pst, hnid: u32) -> Result<Cow<'_, [u8]>> {
        if hnid == 0 {
            return Ok(Cow::Borrowed(&[]));
        }
        if hnid & 0x1F == 0 {
            return self.get(hnid).map(Cow::Borrowed);
        }
        let s = *self.subs(p).find(hnid).ok_or_else(|| err!(NotFound, "subnode 0x{hnid:x} is missing"))?;
        let bl = p.blocks_load(s.bd)?;
        Ok(Cow::Owned(bl.concat()))
    }
}

// ---- property context -------------------------------------------------------------------------------------------------

fn is_inline_type(t: u16) -> bool {
    matches!(t, 2 | 3 | 4 | 0xA | 0xB)
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct PcProp {
    pub pid: u16,
    pub ptype: u16,
    /// raw 4 bytes (inline value or HNID)
    pub hnid: u32,
}

pub(crate) struct Pc {
    pub heap: Heap,
    pub props: Vec<PcProp>,
}

impl Pc {
    pub fn open(p: &Pst, node: &Node) -> Result<Pc> {
        let heap = Heap::open(p, node)?;
        if heap.client_sig != 0xBC {
            bail!(Format, "node 0x{:x} is not a property context (client signature 0x{:x})", node.nid, heap.client_sig);
        }
        let mut props = Vec::new();
        let (ck, ce) = heap.bth_walk(heap.user_root, &mut |k, v| {
            props.push(PcProp { pid: u16le(k, 0), ptype: u16le(v, 0), hnid: u32le(v, 2) });
            Ok(())
        })?;
        if ck != 2 || ce != 6 {
            bail!(Format, "unexpected property BTH geometry on node 0x{:x}", node.nid);
        }
        props.sort_by_key(|p| p.pid);
        Ok(Pc { heap, props })
    }

    pub fn find(&self, pid: u16) -> Option<&PcProp> {
        self.props.binary_search_by_key(&pid, |p| p.pid).ok().map(|i| &self.props[i])
    }

    /// Resolves a property (inline values are their 4 bytes).
    pub fn resolve(&self, p: &Pst, pr: &PcProp) -> Result<Cow<'_, [u8]>> {
        if is_inline_type(pr.ptype) {
            return Ok(Cow::Owned(pr.hnid.to_le_bytes().to_vec()));
        }
        self.heap.resolve(p, pr.hnid)
    }

    /// (type, value) of `pid`; None when it is absent or cannot be resolved (C: `pr && op_pc_value(...) == 0`).
    pub fn value(&self, p: &Pst, pid: u16) -> Option<(u16, Cow<'_, [u8]>)> {
        let pr = *self.find(pid)?;
        self.resolve(p, &pr).ok().map(|d| (pr.ptype, d))
    }

    #[allow(dead_code)] // kept for the app swap; remove if still unused
    /// Like [`Pc::value`] but an unresolvable value is empty (C: op_pc_value's result ignored).
    pub fn value_lossy(&self, p: &Pst, pid: u16) -> Option<(u16, Cow<'_, [u8]>)> {
        let pr = *self.find(pid)?;
        Some((pr.ptype, self.resolve(p, &pr).unwrap_or(Cow::Borrowed(&[]))))
    }

    pub fn str(&self, p: &Pst, pid: u16, cp: u32) -> Option<String> {
        let (t, d) = self.value(p, pid)?;
        value_to_utf8(t, &d, cp)
    }

    #[allow(dead_code)]
    pub fn i64(&self, p: &Pst, pid: u16, dflt: i64) -> i64 {
        match self.value(p, pid) {
            Some((t, d)) => value_i64(t, &d, dflt),
            None => dflt,
        }
    }
}

// ---- table context ----------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct TcCol {
    pub pid: u16,
    pub ptype: u16,
    pub ibdata: u16,
    pub cbdata: u8,
    pub ibit: u8,
}

enum Rows {
    None,
    Heap(u32),
    Sub(Vec<Vec<u8>>),
}

pub(crate) struct Tc {
    pub heap: Heap,
    pub cols: Vec<TcCol>,
    pub rgib: [u16; 4],
    pub rowsize: u32,
    pub rowid: Vec<u32>,
    pub rowidx: Vec<u32>,
    rows: Rows,
    /// data block payload size of the file (rows per block = blkmax / rowsize)
    pub blkmax: u32,
}

impl Tc {
    pub fn open(p: &Pst, node: &Node) -> Result<Tc> {
        let heap = Heap::open(p, node)?;
        if heap.client_sig != 0x7C {
            bail!(Format, "node 0x{:x} is not a table context", node.nid);
        }
        let info = heap.get(heap.user_root)?;
        if info.len() < 22 || info[0] != 0x7C || info.len() < 22 + info[1] as usize * 8 {
            bail!(Format, "bad table info on node 0x{:x}", node.nid);
        }
        let ncols = info[1] as usize;
        let mut rgib = [0u16; 4];
        for (i, r) in rgib.iter_mut().enumerate() {
            *r = u16le(info, 2 + 2 * i);
        }
        let hid_rowindex = u32le(info, 10);
        let hnid_rows = u32le(info, 14);
        let cols = (0..ncols)
            .map(|i| {
                let c = &info[22 + 8 * i..];
                let tag = u32le(c, 0);
                TcCol { pid: (tag >> 16) as u16, ptype: tag as u16, ibdata: u16le(c, 4), cbdata: c[6], ibit: c[7] }
            })
            .collect();
        let mut tc = Tc {
            cols,
            rgib,
            rowsize: rgib[3] as u32,
            rowid: Vec::new(),
            rowidx: Vec::new(),
            rows: Rows::None,
            blkmax: if p.blk_data_max != 0 { p.blk_data_max } else { 8176 },
            heap,
        };
        if hnid_rows == 0 || hid_rowindex == 0 || tc.rowsize == 0 {
            return Ok(tc);
        }
        // width of a row index: 4; 2 in ANSI files
        let ce2 = matches!(tc.heap.get(hid_rowindex), Ok(bh) if bh.len() >= 8 && bh[0] == 0xB5 && bh[2] == 2);
        let (mut id, mut ix) = (Vec::new(), Vec::new());
        let (ck, ce) = tc.heap.bth_walk(hid_rowindex, &mut |k, v| {
            id.push(u32le(k, 0));
            ix.push(if ce2 { u16le(v, 0) as u32 } else { u32le(v, 0) });
            Ok(())
        })?;
        if ck != 4 || (ce != 4 && ce != 2) {
            bail!(Format, "unexpected row index BTH geometry on node 0x{:x}", node.nid);
        }
        tc.rowid = id;
        tc.rowidx = ix;
        if hnid_rows & 0x1F == 0 {
            tc.heap.get(hnid_rows)?;
            tc.rows = Rows::Heap(hnid_rows);
        } else {
            let s = tc.heap.subs(p).find(hnid_rows).copied();
            tc.rows = Rows::Sub(match s {
                Some(s) => p.blocks_load(s.bd)?,
                None => Vec::new(),
            });
        }
        Ok(tc)
    }

    pub fn nrows(&self) -> usize {
        self.rowid.len()
    }

    /// Row data (rowsize bytes) of row `i`, in row-index (BTH) order.
    pub fn row(&self, i: usize) -> Option<&[u8]> {
        let ridx = *self.rowidx.get(i)? as u64;
        let rs = self.rowsize as u64;
        match &self.rows {
            Rows::None => None,
            Rows::Heap(hid) => {
                let h = self.heap.get(*hid).ok()?;
                let off = ridx * rs;
                (off + rs <= h.len() as u64).then(|| &h[off as usize..(off + rs) as usize])
            }
            Rows::Sub(blocks) => {
                let rpb = (self.blkmax / self.rowsize) as u64;
                if rpb == 0 {
                    return None;
                }
                let bi = (ridx / rpb) as usize;
                let off = (ridx % rpb) * rs;
                let b = blocks.get(bi)?;
                (off + rs <= b.len() as u64).then(|| &b[off as usize..(off + rs) as usize])
            }
        }
    }

    pub fn col(&self, pid: u16) -> Option<usize> {
        self.cols.iter().position(|c| c.pid == pid)
    }

    /// Cell `col` of `row`: (type, value) when present.
    pub fn cell<'a>(&'a self, p: &Pst, row: &'a [u8], col: Option<usize>) -> Option<(u16, Cow<'a, [u8]>)> {
        let c = *self.cols.get(col?)?;
        let cebn = (self.rgib[3] as usize).saturating_sub(self.rgib[2] as usize);
        if (c.ibit >> 3) as usize >= cebn {
            return None;
        }
        if row[self.rgib[2] as usize + (c.ibit >> 3) as usize] & (0x80 >> (c.ibit & 7)) == 0 {
            return None;
        }
        if is_fixed_type(c.ptype) {
            let (s, e) = (c.ibdata as usize, c.ibdata as usize + c.cbdata as usize);
            if e > self.rowsize as usize {
                return None;
            }
            return Some((c.ptype, Cow::Borrowed(&row[s..e])));
        }
        if c.ibdata as usize + 4 > self.rowsize as usize {
            return None;
        }
        let v = self.heap.resolve(p, u32le(row, c.ibdata as usize)).unwrap_or(Cow::Borrowed(&[]));
        Some((c.ptype, v))
    }

    pub fn cell_str(&self, p: &Pst, row: &[u8], col: Option<usize>, cp: u32) -> Option<String> {
        let (t, d) = self.cell(p, row, col)?;
        value_to_utf8(t, &d, cp)
    }

    pub fn cell_i64(&self, p: &Pst, row: &[u8], col: Option<usize>, dflt: i64) -> i64 {
        match self.cell(p, row, col) {
            Some((t, d)) => value_i64(t, &d, dflt),
            None => dflt,
        }
    }
}

pub(crate) fn is_fixed_type(t: u16) -> bool {
    matches!(t, 2 | 3 | 4 | 5 | 6 | 7 | 0xA | 0xB | 0x14 | 0x40)
}

// ---- value decoding ---------------------------------------------------------------------------------------------------

/// A string value (PT_UNICODE 0x1F, PT_STRING8 0x1E) as UTF-8; None for other types. Trailing NULs are padding, not text.
pub(crate) fn value_to_utf8(ptype: u16, d: &[u8], cp: u32) -> Option<String> {
    match ptype {
        0x1F => {
            let mut n = d.len();
            while n >= 2 && d[n - 2] == 0 && d[n - 1] == 0 {
                n -= 2;
            }
            Some(utf16_to_utf8(&d[..n]))
        }
        0x1E => {
            let mut n = d.len();
            while n > 0 && d[n - 1] == 0 {
                n -= 1;
            }
            Some(ansi_to_utf8(&d[..n], cp))
        }
        _ => None,
    }
}

pub(crate) fn value_i64(ptype: u16, d: &[u8], dflt: i64) -> i64 {
    match ptype {
        0x02 if d.len() >= 2 => u16le(d, 0) as i16 as i64,
        0x03 | 0x0A if d.len() >= 4 => u32le(d, 0) as i32 as i64,
        0x0B if !d.is_empty() => (d[0] != 0) as i64,
        0x14 | 0x40 if d.len() >= 8 => u64le(d, 0) as i64,
        _ => dflt,
    }
}
