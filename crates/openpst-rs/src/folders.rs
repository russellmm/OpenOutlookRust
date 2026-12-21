//! Folder operations: create / rename / move / delete / purge, protection of special folders, repair of incomplete folders
//! (port of op_folders.c).

use std::cmp::Ordering;

use crate::edit::{pc_build, tc_build, PcProps};
use crate::error::{bail, err, Kind, Result};
use crate::ops::Ops;
use crate::platform;
use crate::types::PurgeStats;
use crate::util::{stricmp_utf8, u32le, u64le, utf16_to_utf8, wr32};
use crate::wr::Opw;

pub(crate) const ROOT: u32 = 0x122;
const T_HIER: u32 = 0x0D;
const T_CONT: u32 = 0x0E;
const T_FAI: u32 = 0x0F;

pub(crate) fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
}

fn is_space_cp(c: u32) -> bool {
    c == 0x20
        || (9..=13).contains(&c)
        || (0x1C..=0x1F).contains(&c)
        || c == 0x85
        || c == 0xA0
        || c == 0x1680
        || (0x2000..=0x200A).contains(&c)
        || c == 0x2028
        || c == 0x2029
        || c == 0x202F
        || c == 0x205F
        || c == 0x3000
}

fn check_name(name: &str) -> Result<()> {
    if name.is_empty() {
        bail!(Arg, "invalid folder name");
    }
    let first = name.chars().next().map_or(0, |c| c as u32);
    let last = name.chars().last().map_or(0, |c| c as u32);
    if name.contains(['/', '\\']) || is_space_cp(first) || is_space_cp(last) || name.chars().count() > 255 {
        bail!(Arg, "invalid folder name '{name}'");
    }
    Ok(())
}

/// The highest header counter of the folder-indexed table types (SCANPST rule 43: the folder counter must be at least this).
pub(crate) fn folder_index_floor(w: &Opw) -> u32 {
    [0x0Au32, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F, 0x13].iter().map(|&t| u32le(&w.hdr, 44 + 4 * t as usize)).max().unwrap_or(0)
}

fn push_unique(v: &mut Vec<u32>, x: u32) {
    if !v.contains(&x) {
        v.push(x);
    }
}

impl Ops {
    /// (nid, name) of the rows of a folder's hierarchy table; empty when the folder has no hierarchy table.
    pub fn fo_children(&self, nid: u32) -> Result<Vec<(u32, String)>> {
        let hn = (nid & !0x1F) | T_HIER;
        if self.w.node_opt(hn)?.is_none() {
            return Ok(Vec::new());
        }
        let tc = self.w.load_tc(hn)?;
        let ci = tc.col(0x3001);
        Ok(tc
            .rows
            .iter()
            .map(|r| (r.rowid, ci.and_then(|c| r.cell[c].as_deref()).map(utf16_to_utf8).unwrap_or_default()))
            .collect())
    }

    fn parent_of(&self, nid: u32) -> Result<u32> {
        match self.w.node(nid) {
            Ok(e) => Ok(e.parent),
            Err(x) if x.kind == Kind::NotFound => bail!(NotFound, "folder 0x{nid:x} not found"),
            Err(x) => Err(x),
        }
    }

    /// nid, parent, ..., root
    fn ancestors(&self, mut nid: u32) -> Result<Vec<u32>> {
        let mut out = Vec::new();
        while nid != ROOT {
            if out.len() >= 300 || out.len() > 256 {
                bail!(Format, "folder hierarchy loop");
            }
            out.push(nid);
            nid = self.parent_of(nid)?;
        }
        out.push(ROOT);
        Ok(out)
    }

    /// NIDs that may not be moved / deleted / renamed.
    fn fo_protected(&self) -> Result<Vec<u32>> {
        let mut prot = vec![ROOT];
        let sp = match self.w.pcprops_get_ex(0x21, 1) {
            Ok(p) => p,
            Err(e) if e.kind == Kind::NotFound || e.kind == Kind::Format => PcProps::default(),
            Err(e) => return Err(e),
        };
        for pid in 0x35E0u16..0x35E8 {
            if let Some(p) = sp.find(pid) {
                if p.v.len() >= 4 {
                    push_unique(&mut prot, u32le(&p.v, p.v.len() - 4));
                }
            }
        }
        // default-folder entry ids on the root and on every protected folder that exists
        let mut scan = vec![ROOT];
        for &x in prot.clone().iter() {
            if x != ROOT && self.w.node(x).is_ok() {
                push_unique(&mut scan, x);
            }
        }
        for &s in &scan {
            let Ok(props) = self.w.pcprops_get(s) else { continue };
            for pid in 0x36D0u16..0x36D8 {
                if let Some(p) = props.find(pid) {
                    if p.v.len() >= 4 {
                        push_unique(&mut prot, u32le(&p.v, p.v.len() - 4));
                    }
                }
            }
        }
        for (n, _) in self.fo_children(ROOT)? {
            push_unique(&mut prot, n); // everything directly under the root is structural
        }
        prot.retain(|&x| x != 0);
        Ok(prot)
    }

    fn check_user_folder(&self, nid: u32) -> Result<()> {
        if nid & 0x1F != 2 {
            bail!(Arg, "0x{nid:x} is not a normal folder");
        }
        if self.fo_protected()?.contains(&nid) {
            bail!(Refused, "folder 0x{nid:x} is a special folder and cannot be changed");
        }
        Ok(())
    }

    fn sibling_clash(&self, parent: u32, name: &str, ignore: u32) -> Result<bool> {
        Ok(self.fo_children(parent)?.iter().any(|c| c.0 != ignore && stricmp_utf8(&c.1, name) == Ordering::Equal))
    }

    fn name_of(&self, nid: u32) -> Result<String> {
        let par = self.parent_of(nid)?;
        self.fo_children(par)?
            .into_iter()
            .find(|c| c.0 == nid)
            .map(|c| c.1)
            .ok_or_else(|| err!(NotFound, "folder 0x{nid:x} is not listed in its parent"))
    }

    fn pc_set(&mut self, nid: u32, pid: u16, ptype: u16, raw: &[u8]) -> Result<()> {
        let mut props = self.w.pcprops_get(nid)?;
        props.set(pid, ptype, raw);
        self.w.pc_store(nid, &props)
    }

    /// Updates a cell of the folder's row in its parent's hierarchy table.
    fn hier_set_cell(&mut self, folder: u32, pid: u16, raw: &[u8]) -> Result<()> {
        let par = self.parent_of(folder)?;
        let hn = (par & !0x1F) | T_HIER;
        let mut tc = self.w.load_tc(hn)?;
        if let (Some(i), Some(ci)) = (tc.find(folder), tc.col(pid)) {
            tc.set_cell(i, ci, raw);
            self.w.store_tc(hn, &mut tc)?;
        }
        Ok(())
    }

    pub fn set_has_sub(&mut self, nid: u32) -> Result<()> {
        let has = u8::from(!self.fo_children(nid)?.is_empty());
        let props = self.w.pcprops_get(nid)?;
        if props.find(0x360A).is_some_and(|p| !p.v.is_empty() && p.v[0] == has) {
            return Ok(());
        }
        self.pc_set(nid, 0x360A, 0x000B, &[has])?;
        if nid != ROOT && self.w.node(nid).is_ok() {
            self.hier_set_cell(nid, 0x360A, &[has])?;
        }
        Ok(())
    }

    /// 0x0E34 cell of any existing folder row, searching the folder's own table, then its ancestors'; else the message store's own 0x0E34.
    pub fn replica_blob(&self, folder: u32) -> Result<Option<Vec<u8>>> {
        for a in self.ancestors(folder)? {
            let hn = (a & !0x1F) | T_HIER;
            if self.w.node(hn).is_err() {
                continue;
            }
            let tc = self.w.load_tc(hn)?;
            if let Some(ci) = tc.col(0x0E34) {
                if let Some(v) = tc.rows.iter().filter_map(|r| r.cell[ci].as_ref()).find(|v| !v.is_empty()) {
                    return Ok(Some(v.clone()));
                }
            }
        }
        if let Ok(sp) = self.w.pcprops_get_ex(0x21, 1) {
            if let Some(p) = sp.find(0x0E34) {
                if !p.v.is_empty() {
                    return Ok(Some(p.v.clone()));
                }
            }
        }
        Ok(None)
    }

    /// Empty hierarchy / contents / FAI tables for folder `nid`, layouts copied from a sibling / the parent / Deleted Items; with
    /// `only_missing` the tables the folder already has are left alone.
    pub fn fo_make_tables(&mut self, nid: u32, parent: u32, only_missing: bool) -> Result<()> {
        let mut order = Vec::new();
        if parent != nid {
            for (n, _) in self.fo_children(parent)? {
                if order.len() >= 1020 {
                    break;
                }
                if n & 0x1F == 2 && n != nid {
                    order.push(n);
                }
            }
            order.push(parent);
        }
        order.push(self.deleted);
        order.push(0x602); // the standard empty templates (nodes 0x60D / 0x60E / 0x60F) of a newly created file
        for t in [T_HIER, T_CONT, T_FAI] {
            let w = &mut self.w;
            if only_missing && w.node((nid & !0x1F) | t).is_ok() {
                continue;
            }
            let tmpl = order
                .iter()
                .find(|&&o| o != 0 && w.node((o & !0x1F) | t).is_ok())
                .map(|&o| (o & !0x1F) | t)
                .ok_or_else(|| err!(Format, "no template table of type 0x{t:x} found"))?;
            let te = w.node(tmpl)?;
            let mut tc = w.load_tc(tmpl)?;
            let tbd = if tc.rows.is_empty() && te.bs == 0 {
                w.add_ref(te.bd)?;
                te.bd
            } else {
                tc.clear_rows();
                let (heap, _rows, _rn) = tc_build(&tc)?;
                w.put_blocks(&heap)?
            };
            w.node_put((nid & !0x1F) | t, tbd, 0, 0)?;
            // the header's counter of this type must cover the folder's index
            let at = 44 + 4 * t as usize;
            if u32le(&w.hdr, at) < nid >> 5 {
                wr32(&mut w.hdr, at, nid >> 5);
            }
        }
        Ok(())
    }

    /// Row for folder `nid` in its parent's hierarchy table; `nm` / `cl` are the UTF-16 name and container class; `mirror` = the folder's
    /// properties when repairing an existing folder (None when the folder is new).
    pub fn fo_add_row(&mut self, nid: u32, parent: u32, nm: &[u8], cl: &[u8], mirror: Option<&PcProps>) -> Result<()> {
        let hn = (parent & !0x1F) | T_HIER;
        let mut tc = self.w.load_tc(hn)?;
        let mut cells = PcProps::default();
        let row_cell = |cells: &mut PcProps, pid: u16, ptype: u16, dflt: &[u8]| match mirror {
            None => cells.set(pid, ptype, dflt),
            Some(m) => {
                if let Some(p) = m.find(pid) {
                    cells.set(pid, ptype, &p.v)
                }
            }
        };
        cells.set(0x3001, 0x1F, nm);
        row_cell(&mut cells, 0x3602, 3, &[0; 4]);
        row_cell(&mut cells, 0x3603, 3, &[0; 4]);
        row_cell(&mut cells, 0x360A, 0x0B, &[0]);
        row_cell(&mut cells, 0x6635, 3, &[0; 4]);
        row_cell(&mut cells, 0x6636, 3, &[0; 4]);
        cells.set(0x67F2, 3, &nid.to_le_bytes());
        let rv = self.next_row_ver();
        cells.set(0x67F3, 3, &rv.to_le_bytes());
        if !cl.is_empty() {
            cells.set(0x3613, 0x1F, cl);
        }
        if self.idmap()?.present && tc.col(0x0E30).is_some() {
            let mut g = [0u8; 16];
            platform::random(&mut g)?;
            cells.set(0x0E30, 0x0102, &g);
            cells.set(0x0E33, 0x0014, &self.w.bid_next_b.to_le_bytes());
            if let Some(blob) = self.replica_blob(parent)? {
                cells.set(0x0E34, 0x0102, &blob);
            }
            self.idmap()?.add(&g, nid);
        }
        tc.add_by_pid(nid, &cells)?;
        self.w.store_tc(hn, &mut tc)
    }

    pub fn fo_create(&mut self, parent: u32, name: &str, cls: &str) -> Result<u32> {
        check_name(name)?;
        if parent & 0x1F != 2 || self.w.node(parent).is_err() {
            bail!(Arg, "parent 0x{parent:x} is not a folder");
        }
        if parent == ROOT {
            bail!(Refused, "create folders below \"Top of ...\" rather than at the store root");
        }
        if self.sibling_clash(parent, name, 0)? {
            bail!(Refused, "a folder named '{name}' already exists there");
        }
        let mut idx = u32le(&self.w.hdr, 44 + 4 * 2);
        idx = idx.max(folder_index_floor(&self.w)); // rule 43: a folder index is above every folder-indexed counter
        idx += 1;
        let nid = (idx << 5) | 2;
        for t in [2u32, T_HIER, T_CONT, T_FAI, 6, 7, 0x10] {
            if self.w.node((idx << 5) | t).is_ok() {
                bail!(Format, "folder index 0x{idx:x} already in use");
            }
        }
        wr32(&mut self.w.hdr, 44 + 4 * 2, idx);
        if std::env::var("OPST_TEST_FOLDER_COUNTER_GAP").is_ok_and(|v| !v.is_empty()) {
            wr32(&mut self.w.hdr, 44 + 4 * 0x0A, idx + 0x3000); // test hook (rule 43)
        }
        for t in [T_HIER, T_CONT, T_FAI] {
            let at = 44 + 4 * t as usize;
            if u32le(&self.w.hdr, at) < idx {
                wr32(&mut self.w.hdr, at, idx);
            }
        }
        let nm = utf16(name);
        let cl = utf16(cls);
        let mut props = PcProps::default();
        props.set(0x3001, 0x001F, &nm);
        props.set(0x3602, 3, &[0; 4]);
        props.set(0x3603, 3, &[0; 4]);
        props.set(0x360A, 0x000B, &[0]);
        props.set(0x6635, 3, &[0; 4]);
        props.set(0x6636, 3, &[0; 4]);
        if !cls.is_empty() {
            props.set(0x3613, 0x001F, &cl);
        }
        let hb = pc_build(&props)?;
        let bd = self.w.put_blocks(&hb)?;
        self.w.node_put(nid, bd, 0, parent)?;
        // test hook: leave the folder without tables and parent row, as early versions did
        if !std::env::var("OPST_TEST_INCOMPLETE_FOLDER").is_ok_and(|v| !v.is_empty()) {
            self.fo_make_tables(nid, parent, false)?;
            self.fo_add_row(nid, parent, &nm, &cl, None)?;
        }
        self.set_has_sub(parent)?;
        Ok(nid)
    }

    /// Finds (apply false) or repairs incomplete folders and hierarchy rows that do not mirror their folder. Returns the number of findings;
    /// `say` receives one line per finding.
    pub fn fo_repair_all(&mut self, apply: bool, say: &mut dyn FnMut(&str)) -> Result<i32> {
        let mut found = 0;
        let mut fnodes: Vec<(u32, u32)> = Vec::new();
        self.w.bt_items(true, &mut |e| {
            let nid = u64le(e, 0) as u32;
            let par = u32le(e, 24);
            if nid & 0x1F == 2 && par != nid && par & 0x1F == 2 {
                fnodes.push((nid, par));
            }
            Ok(())
        })?;
        for &(nid, par) in &fnodes {
            if self.w.node(par).is_err() {
                continue;
            }
            let mut missing = 0u32;
            for t in 0xDu32..=0xF {
                if self.w.node((nid & !0x1F) | t).is_err() {
                    missing |= 1 << (t - 0xD);
                }
            }
            let hn = (par & !0x1F) | T_HIER;
            let Ok(tc) = self.w.load_tc(hn) else { continue };
            let no_row = tc.find(nid).is_none();
            if missing == 0 && !no_row {
                continue;
            }
            found += 1;
            say(&format!(
                "  folder 0x{nid:x}: {}{}{}",
                if missing != 0 { "missing table nodes" } else { "" },
                if missing != 0 && no_row { ", " } else { "" },
                if no_row { "not listed in the hierarchy table of its parent" } else { "" }
            ));
            if !apply {
                continue;
            }
            let Ok(props) = self.w.pcprops_get_ex(nid, 1) else { continue }; // no readable property context: nothing to rebuild from
            if missing != 0 {
                self.fo_make_tables(nid, par, true)?;
            }
            if no_row {
                let nm = props.get(0x3001).unwrap_or_default().to_vec();
                let cl = props.get(0x3613).unwrap_or_default().to_vec();
                self.fo_add_row(nid, par, &nm, &cl, Some(&props))?;
            }
        }
        // rows that do not mirror their folder (also after the repair above)
        const ROW_PIDS: [u16; 7] = [0x3001, 0x3602, 0x3603, 0x360A, 0x3613, 0x6635, 0x6636];
        for &(nid, par) in &fnodes {
            if self.w.node(par).is_err() || self.w.node((par & !0x1F) | T_HIER).is_err() {
                continue;
            }
            let Ok(props) = self.w.pcprops_get_ex(nid, 1) else { continue };
            let hn = (par & !0x1F) | T_HIER;
            let Ok(mut tc) = self.w.load_tc(hn) else { continue };
            let Some(ri) = tc.find(nid) else { continue };
            let mut has = 0u8;
            if self.w.node((nid & !0x1F) | T_HIER).is_ok() {
                if let Ok(ch) = self.fo_children(nid) {
                    has = u8::from(!ch.is_empty());
                }
            }
            let (mut dirty, mut bad) = (false, false);
            for pid in ROW_PIDS {
                let Some(ci) = tc.col(pid) else { continue };
                let one = [has];
                let want: Option<&[u8]> = props.find(pid).map(|pp| if pid == 0x360A { &one[..] } else { &pp.v[..] });
                let cur = tc.rows[ri].cell[ci].as_deref().filter(|v| !v.is_empty());
                let same = match want {
                    Some(wv) => cur == Some(wv),
                    None => cur.is_none(),
                };
                if same {
                    continue;
                }
                bad = true;
                if !apply {
                    break;
                }
                match want {
                    Some(wv) => {
                        let wv = wv.to_vec();
                        tc.set_cell(ri, ci, &wv)
                    }
                    None => tc.rows[ri].cell[ci] = None,
                }
                dirty = true;
            }
            if bad {
                found += 1;
                say(&format!("  folder 0x{nid:x}: its row in the hierarchy table of 0x{par:x} does not match the folder's properties"));
            }
            if dirty {
                self.w.store_tc(hn, &mut tc)?;
            }
            // the folder's own has-subfolders property follows the children too
            if let Some(hp) = props.find(0x360A) {
                if !hp.v.is_empty() && hp.v[0] != has {
                    found += 1;
                    say(&format!(
                        "  folder 0x{nid:x}: has-subfolders property {} but {}",
                        hp.v[0],
                        if has != 0 { "it has subfolders" } else { "no subfolders" }
                    ));
                    if apply {
                        self.pc_set(nid, 0x360A, 0x000B, &[has])?;
                    }
                }
            }
        }
        Ok(found)
    }

    pub fn fo_rename(&mut self, nid: u32, name: &str) -> Result<()> {
        self.check_user_folder(nid)?;
        self.set_folder_name(nid, name)
    }

    /// Renames a folder even when it is a special folder (Inbox, Deleted Items, Drafts, ...): only the store
    /// root is refused here (the API refuses the IPM subtree too). For a program that owns the store's layout,
    /// e.g. a mail mirror giving a provider's folder its display name; the user-facing rename stays `fo_rename`.
    pub fn fo_rename_special(&mut self, nid: u32, name: &str) -> Result<()> {
        if nid & 0x1F != 2 {
            bail!(Arg, "0x{nid:x} is not a normal folder");
        }
        if nid == ROOT {
            bail!(Refused, "folder 0x{nid:x} is a store root and cannot be renamed");
        }
        self.set_folder_name(nid, name)
    }

    fn set_folder_name(&mut self, nid: u32, name: &str) -> Result<()> {
        check_name(name)?;
        let par = self.parent_of(nid)?;
        if self.sibling_clash(par, name, nid)? {
            bail!(Refused, "a folder named '{name}' already exists there");
        }
        let nm = utf16(name);
        self.pc_set(nid, 0x3001, 0x001F, &nm)?;
        self.hier_set_cell(nid, 0x3001, &nm)
    }

    pub fn fo_move(&mut self, nid: u32, dest: u32) -> Result<bool> {
        self.check_user_folder(nid)?;
        if dest & 0x1F != 2 || self.w.node(dest).is_err() {
            bail!(Arg, "destination 0x{dest:x} is not a folder");
        }
        if dest == ROOT {
            bail!(Refused, "cannot move a folder to the store root");
        }
        if self.ancestors(dest)?.contains(&nid) {
            bail!(Refused, "cannot move a folder into itself or one of its subfolders");
        }
        let old = self.parent_of(nid)?;
        if old == dest {
            return Ok(false);
        }
        let name = self.name_of(nid)?;
        if self.sibling_clash(dest, &name, 0)? {
            bail!(Refused, "'{name}' already exists in the destination folder");
        }
        let (hn_old, hn_new) = ((old & !0x1F) | T_HIER, (dest & !0x1F) | T_HIER);
        let mut otc = self.w.load_tc(hn_old)?;
        let row = otc.find(nid).ok_or_else(|| err!(NotFound, "row 0x{nid:x} not in table"))?;
        let mut vals = otc.row_pidvals(row);
        otc.remove(nid)?;
        self.w.store_tc(hn_old, &mut otc)?;
        let mut ntc = self.w.load_tc(hn_new)?;
        let rv = self.next_row_ver();
        vals.set(0x67F3, 3, &rv.to_le_bytes());
        ntc.add_by_pid(nid, &vals)?;
        self.w.store_tc(hn_new, &mut ntc)?;
        let e = self.w.node(nid)?;
        self.w.node_put(nid, e.bd, e.bs, dest)?;
        self.set_has_sub(old)?;
        self.set_has_sub(dest)?;
        Ok(true)
    }

    fn purge_node(&mut self, n: u32) -> Result<()> {
        let Some(e) = self.w.node_opt(n)? else { return Ok(()) };
        self.idmap()?.zero_nid(n);
        self.w.node_del(n)?;
        self.w.release(e.bd)?;
        if e.bs != 0 {
            self.w.release(e.bs)?;
        }
        Ok(())
    }

    fn purge_tree(&mut self, kids: &[(u32, u32)], nid: u32, st: &mut PurgeStats, depth: u32) -> Result<()> {
        if depth > 256 {
            bail!(Format, "folder hierarchy loop");
        }
        let mut subs: Vec<u32> = Vec::new();
        let mut msgs: Vec<u32> = Vec::new();
        for (n, _) in self.fo_children(nid)? {
            push_unique(&mut subs, n);
        }
        for &(k, p) in kids {
            if p != nid {
                continue;
            }
            match k & 0x1F {
                2 => push_unique(&mut subs, k),
                4 | 8 => push_unique(&mut msgs, k),
                _ => {}
            }
        }
        subs.sort_unstable();
        for &s in &subs {
            if s != nid && self.w.node(s).is_ok() {
                self.purge_tree(kids, s, st, depth + 1)?;
            }
        }
        let base = nid & !0x1F;
        for t in [T_CONT, T_FAI] {
            if self.w.node(base | t).is_err() {
                continue;
            }
            let tc = self.w.load_tc(base | t)?;
            for r in &tc.rows {
                if self.w.node(r.rowid).is_ok() {
                    push_unique(&mut msgs, r.rowid);
                }
            }
        }
        msgs.sort_unstable();
        for &m in &msgs {
            self.purge_node(m)?;
            st.messages += 1;
        }
        for t in [T_HIER, T_CONT, T_FAI] {
            self.purge_node(base | t)?;
        }
        self.purge_node(nid)?;
        st.folders += 1;
        Ok(())
    }

    pub fn fo_purge(&mut self, nid: u32) -> Result<PurgeStats> {
        let mut st = PurgeStats::default();
        self.check_user_folder(nid)?;
        let parent = self.parent_of(nid)?;
        let mut kids: Vec<(u32, u32)> = Vec::new();
        self.w.bt_items(true, &mut |e| {
            let n = u64le(e, 0) as u32;
            let par = u32le(e, 24);
            if matches!(n & 0x1F, 2 | 4 | 8) && par != 0 {
                kids.push((n, par));
            }
            Ok(())
        })?;
        self.purge_tree(&kids, nid, &mut st, 0)?;
        let hn = (parent & !0x1F) | T_HIER;
        let mut tc = self.w.load_tc(hn)?;
        if tc.find(nid).is_some() {
            tc.remove(nid)?;
            self.w.store_tc(hn, &mut tc)?;
        }
        self.set_has_sub(parent)?;
        Ok(st)
    }

    /// Moves the folder to Deleted Items; inside Deleted Items it is purged. Returns (permanent, stats).
    pub fn fo_delete(&mut self, nid: u32) -> Result<(bool, PurgeStats)> {
        self.check_user_folder(nid)?;
        if self.deleted == 0 {
            bail!(Format, "Deleted Items folder not found in the store");
        }
        let anc = self.ancestors(nid)?;
        if anc[1..].contains(&self.deleted) {
            return Ok((true, self.fo_purge(nid)?));
        }
        let par = self.parent_of(nid)?;
        if par != self.deleted {
            let name = self.name_of(nid)?;
            let del = self.deleted;
            if self.sibling_clash(del, &name, 0)? {
                // Outlook-style disambiguation
                let mut k = 2;
                let alt = loop {
                    let alt = format!("{name} ({k})");
                    if !self.sibling_clash(del, &alt, 0)? {
                        break alt;
                    }
                    k += 1;
                };
                self.fo_rename(nid, &alt)?;
            }
            self.fo_move(nid, del)?;
        }
        Ok((false, PurgeStats::default()))
    }

    /// "Protected" as the GUI sees it: ids recorded in the store, plus the English names of the standard folders directly below the top of the store.
    pub fn fo_is_protected(&self, nid: u32) -> Result<bool> {
        let mut is = self.fo_protected()?.contains(&nid);
        if !is && self.deleted != 0 {
            if let Ok(top) = self.parent_of(self.deleted) {
                if self.parent_of(nid).is_ok_and(|p| p == top) {
                    if let Ok(name) = self.name_of(nid) {
                        const WELL_KNOWN: [&str; 19] = [
                            "Inbox",
                            "Outbox",
                            "Sent Items",
                            "Deleted Items",
                            "Drafts",
                            "Junk Email",
                            "Junk E-mail",
                            "Calendar",
                            "Contacts",
                            "Tasks",
                            "Notes",
                            "Journal",
                            "RSS Feeds",
                            "Conversation History",
                            "Sync Issues",
                            "Search Root",
                            "Quick Step Settings",
                            "Suggested Contacts",
                            "Conversation Action Settings",
                        ];
                        is = WELL_KNOWN.iter().any(|w| stricmp_utf8(&name, w) == Ordering::Equal);
                    }
                }
            }
        }
        Ok(is)
    }
}
