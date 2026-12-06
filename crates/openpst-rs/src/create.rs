//! Creating a new, empty Unicode PST (wVer 23, 512-byte pages, permutation encryption) from nothing (port of op_create.c).
//!
//! Step 1 writes the skeleton of a file with one allocation section; step 2 opens it for writing and builds everything else with the
//! same writer the editing code uses (one transaction).

use crate::edit::{pc_build, tc_build, HBuild, PcProps, TcCol, Tctx, WSub};
use crate::error::{bail, Result};
use crate::folders::{utf16, ROOT};
use crate::ndb::Pst;
use crate::ops::Ops;
use crate::platform;
use crate::tmpl::*;
use crate::util::{crc, u32le, wr16, wr32, wr64};
use crate::wr::{page_bytes, Opw, AMAP0, SECT, SLOTS};

const SEC0_END: u64 = AMAP0 + SECT;
const DLIST_IB: u64 = 0x4200;
const BID_DLIST: u64 = 1;
const BID_NBT: u64 = 2;
const BID_BBT: u64 = 3;
const IB_NBT: u64 = 0x4800;
const IB_BBT: u64 = 0x4A00;
/// AMap (8) + PMap (8) + NBT root (8) + BBT root (8)
const USED_SLOTS: u32 = 32;

fn put_page(f: &mut [u8], ib: u64, body: &[u8; 496], ptype: u8, bid: u64, signed: bool) {
    let pg = page_bytes(body, ptype, ib, bid, signed);
    f[ib as usize..ib as usize + 512].copy_from_slice(&pg);
}

/// The bytes of the empty file.
fn skeleton() -> Vec<u8> {
    let mut f = vec![0u8; SEC0_END as usize];
    let h = &mut f[..564];
    h[..4].copy_from_slice(b"!BDN");
    h[8] = b'S';
    h[9] = b'M';
    wr16(h, 10, 23); // wVer: Unicode
    wr16(h, 12, 19); // wVerClient
    h[14] = 1;
    h[15] = 1;
    wr64(h, 32, 4); // bidNextP: 1..3 are the pages written here
    wr32(h, 40, 0x100); // dwUnique
    for i in 0..32 {
        wr32(h, 44 + 4 * i, 0x400);
    }
    wr32(h, 44 + 4 * 3, 0x4000);
    wr32(h, 44 + 4 * 4, 0x10000);
    wr32(h, 44 + 4 * 8, 0x8000);
    let free_bytes = (SLOTS - USED_SLOTS) as u64 * 64;
    wr64(h, 184, SEC0_END);
    wr64(h, 192, AMAP0);
    wr64(h, 200, free_bytes);
    wr64(h, 216, BID_NBT);
    wr64(h, 224, IB_NBT);
    wr64(h, 232, BID_BBT);
    wr64(h, 240, IB_BBT);
    h[248] = 2;
    h[256..512].fill(0xFF); // rgbFM / rgbFP
    h[512] = 0x80; // bSentinel
    h[513] = 1; // bCryptMethod: permutation
    wr64(h, 516, 0x10); // bidNextB
    let c = crc(&h[8..8 + 471]);
    wr32(h, 4, c);
    let c = crc(&h[8..8 + 516]);
    wr32(h, 524, c);

    let mut body = [0u8; 496];
    body[0] = 1; // DList: flags 1, no entries
    put_page(&mut f, DLIST_IB, &body, 0x86, BID_DLIST, true);
    let mut body = [0u8; 496];
    for i in 0..USED_SLOTS {
        body[(i >> 3) as usize] |= 0x80 >> (i & 7);
    }
    put_page(&mut f, AMAP0, &body, 0x84, AMAP0, false);
    let body = [0xFFu8; 496];
    put_page(&mut f, AMAP0 + 512, &body, 0x83, AMAP0 + 512, false);
    let mut body = [0u8; 496];
    body[489] = 15;
    body[490] = 32;
    put_page(&mut f, IB_NBT, &body, 0x81, BID_NBT, true);
    let mut body = [0u8; 496];
    body[489] = 20;
    body[490] = 24;
    put_page(&mut f, IB_BBT, &body, 0x80, BID_BBT, true);
    f
}

fn put_pc(w: &mut Opw, nid: u32, parent: u32, p: &PcProps) -> Result<()> {
    let hb = pc_build(p)?;
    let bd = w.put_blocks(&hb)?;
    w.node_put(nid, bd, 0, parent)
}

fn str_prop(p: &mut PcProps, pid: u16, s: &str) {
    p.set(pid, 0x1F, &utf16(s));
}
fn i32_prop(p: &mut PcProps, pid: u16, v: u32) {
    p.set(pid, 3, &v.to_le_bytes());
}
fn bool_prop(p: &mut PcProps, pid: u16, v: bool) {
    p.set(pid, 0x0B, &[u8::from(v)]);
}

/// An empty table template node: only the column layout.
fn put_template(w: &mut Opw, nid: u32, cols: &[TcCol], rgib: [u16; 4]) -> Result<()> {
    let t = Tctx { cols: cols.to_vec(), rgib, ..Default::default() };
    let (heap, _rows, _rn) = tc_build(&t)?;
    let bd = w.put_blocks(&heap)?;
    w.node_put(nid, bd, 0, 0)
}

fn put_empty_idmap(w: &mut Opw) -> Result<()> {
    let mut hb = HBuild::new(0x9C);
    let h0 = hb.alloc(None, 4)?;
    let hh = hb.build_bth(16, 4, &[], 0)?;
    hb.set(h0, &hh.to_le_bytes())?;
    let blocks = hb.finalize(h0)?;
    let bd = w.put_blocks(&blocks)?;
    w.node_put(0xC01, bd, 0, 0)
}

/// The message index: heap client 0xCC, root item {HID of the BTH, 1, highest message NID}, BTH (key 4, value 4) with no buckets yet.
fn put_empty_msgindex(w: &mut Opw) -> Result<()> {
    let mut hb = HBuild::new(0xCC);
    let root = hb.alloc(None, 12)?;
    let bth = hb.build_bth(4, 4, &[], 0)?;
    let mut b = [0u8; 12];
    wr32(&mut b, 0, bth);
    wr32(&mut b, 4, 1);
    hb.set(root, &b)?;
    let blocks = hb.finalize(root)?;
    let bd = w.put_blocks(&blocks)?;
    w.node_put(0xE01, bd, 0, 0)
}

fn put_empty_namemap(w: &mut Opw) -> Result<()> {
    let mut p = PcProps::default();
    i32_prop(&mut p, 0x0001, 251);
    for pid in 2..=4 {
        p.set(pid, 0x0102, &[]);
    }
    put_pc(w, 0x61, 0, &p)
}

fn entry_id(key: &[u8; 16], nid: u32) -> [u8; 24] {
    let mut out = [0u8; 24];
    out[4..20].copy_from_slice(key);
    wr32(&mut out, 20, nid);
    out
}

fn put_store(w: &mut Opw, name: &str, key: &[u8; 16], replica: &[u8; 16]) -> Result<()> {
    let mut p = PcProps::default();
    let mut blob = [0u8; 24];
    blob[0] = 1;
    blob[4..20].copy_from_slice(replica);
    blob[20] = 1;
    p.set(0x0E34, 0x0102, &blob);
    i32_prop(&mut p, 0x0E38, 0);
    p.set(0x0FF9, 0x0102, key);
    str_prop(&mut p, 0x3001, name);
    i32_prop(&mut p, 0x35DF, 0xC9); // valid folder mask: IPM subtree, Deleted Items, Common Views, Finder
    for (pid, nid) in [(0x35E0u16, 0x8022u32), (0x35E3, 0x8062), (0x35E6, 0x8082), (0x35E7, 0x8042)] {
        p.set(pid, 0x0102, &entry_id(key, nid));
    }
    bool_prop(&mut p, 0x6633, true);
    i32_prop(&mut p, 0x66FA, 0x000E_0011);
    let mut r = [0u8; 4];
    platform::random(&mut r)?;
    i32_prop(&mut p, 0x66FC, u32le(&r, 0) & 0x7F_FFFF);
    i32_prop(&mut p, 0x67FF, 0); // no password
    put_pc(w, 0x21, 0, &p)
}

impl Ops {
    /// The receive folder table: one row, the default message class (empty) delivers to the root folder; row id 1.
    fn put_receive_table(&mut self) -> Result<()> {
        let mut t = Tctx { cols: TMPL_62B_COLS.to_vec(), rgib: TMPL_62B_RGIB, ..Default::default() };
        t.add_row(1);
        let c = t.col(0x001A).expect("column");
        t.set_cell(0, c, &[]);
        let c = t.col(0x6605).expect("column");
        t.set_cell(0, c, &ROOT.to_le_bytes());
        let c = t.col(0x67F2).expect("column");
        t.set_cell(0, c, &1u32.to_le_bytes());
        let rv = self.next_row_ver();
        let c = t.col(0x67F3).expect("column");
        t.set_cell(0, c, &rv.to_le_bytes());
        let (heap, rows, rn) = tc_build(&t)?;
        let w = &mut self.w;
        let bd = w.put_blocks(&heap)?;
        let mut bs = 0;
        if !rows.is_empty() {
            let top = w.put_blocks(&rows)?;
            bs = w.put_subnodes(&[WSub { nid: rn, bd: top, bs: 0 }])?;
        }
        w.node_put(0x62B, bd, bs, 0)
    }

    /// One of the folders every file starts with.
    fn mk_folder(&mut self, nid: u32, parent: u32, name: &str, comment: Option<&str>) -> Result<()> {
        let mut p = PcProps::default();
        str_prop(&mut p, 0x3001, name);
        if let Some(c) = comment {
            str_prop(&mut p, 0x3004, c);
        }
        i32_prop(&mut p, 0x3602, 0);
        i32_prop(&mut p, 0x3603, 0);
        bool_prop(&mut p, 0x360A, false);
        i32_prop(&mut p, 0x6635, 0);
        i32_prop(&mut p, 0x6636, 0);
        put_pc(&mut self.w, nid, parent, &p)?;
        self.fo_make_tables(nid, parent, false)?;
        self.fo_add_row(nid, parent, &utf16(name), &[], None)?;
        self.set_has_sub(parent)
    }

    fn build_store(&mut self, name: &str, top_name: &str) -> Result<()> {
        let mut key = [0u8; 16];
        let mut replica = [0u8; 16];
        platform::random(&mut key)?;
        platform::random(&mut replica)?;
        let w = &mut self.w;
        put_template(w, 0x60D, TMPL_60D_COLS, TMPL_60D_RGIB)?;
        put_template(w, 0x60E, TMPL_60E_COLS, TMPL_60E_RGIB)?;
        put_template(w, 0x60F, TMPL_60F_COLS, TMPL_60F_RGIB)?;
        put_template(w, 0x610, TMPL_610_COLS, TMPL_610_RGIB)?;
        put_template(w, 0x671, TMPL_671_COLS, TMPL_671_RGIB)?;
        put_template(w, 0x692, TMPL_692_COLS, TMPL_692_RGIB)?;
        put_template(w, 0x6B6, TMPL_6B6_COLS, TMPL_6B6_RGIB)?;
        put_template(w, 0x6D7, TMPL_6D7_COLS, TMPL_6D7_RGIB)?;
        put_template(w, 0x6F8, TMPL_6F8_COLS, TMPL_6F8_RGIB)?;
        put_template(w, 0x64C, TMPL_64C_COLS, TMPL_64C_RGIB)?; // the outgoing queue
        self.put_receive_table()?;
        let w = &mut self.w;
        for n in [0x1E1u32, 0x201, 0xE41, 0xEC1, 0xF21] {
            w.node_put(n, 0, 0, 0)?; // search queues, activity list, outgoing queue: present but empty (no search domain object 0x261: SCANPST deletes an empty one)
        }
        put_empty_idmap(w)?;
        put_empty_msgindex(w)?;
        put_empty_namemap(w)?;
        put_store(w, name, &key, &replica)?;
        // root folder: its own parent, no row anywhere
        let mut rp = PcProps::default();
        rp.set(0x3001, 0x1F, &[]);
        i32_prop(&mut rp, 0x3602, 0);
        i32_prop(&mut rp, 0x3603, 0);
        bool_prop(&mut rp, 0x360A, true);
        put_pc(w, ROOT, ROOT, &rp)?;
        self.fo_make_tables(ROOT, ROOT, false)?;
        self.mk_folder(0x8022, ROOT, top_name, None)?; // "Top of ..."
        self.mk_folder(0x8042, ROOT, "Search Root", None)?;
        self.mk_folder(0x8062, 0x8022, "Deleted Items", Some("Deleted Items folder"))?;
        self.deleted = 0x8062;
        self.mk_folder(0x8082, ROOT, "IPM_COMMON_VIEWS", None)?;
        wr32(&mut self.w.hdr, 44 + 4 * 2, 0x404); // highest folder index in use
        Ok(())
    }
}

/// Creates the file (it must not exist). The name is the display name of the store and, without `top_name`, of its top folder.
pub(crate) fn create_file(path: &str, display_name: &str, top_name: Option<&str>) -> Result<()> {
    if path.is_empty() || display_name.is_empty() {
        bail!(Arg, "path and display name are required");
    }
    let top_name = top_name.filter(|s| !s.is_empty()).unwrap_or(display_name);
    if platform::file_exists(path) {
        bail!(Refused, "the file already exists: it is never overwritten");
    }
    platform::file_write_all(path, &skeleton())?;
    let r = (|| -> Result<()> {
        let mut p = Pst::open(path, true)?;
        let mut o = p.ops_begin()?;
        o.build_store(display_name, top_name)?;
        p.ops_commit(o)
    })();
    if r.is_err() {
        let _ = platform::file_remove(path);
    }
    r
}

impl Pst {
    /// Creates a new empty PST (the file must not exist) and opens it for writing.
    pub fn create(path: impl AsRef<std::path::Path>, display_name: &str) -> Result<Pst> {
        Pst::create_ex(path, display_name, None)
    }

    pub fn create_ex(path: impl AsRef<std::path::Path>, display_name: &str, top_folder_name: Option<&str>) -> Result<Pst> {
        let path = crate::util::path_str(path.as_ref())?;
        create_file(path, display_name, top_folder_name)?;
        Pst::open(path, true)
    }
}
