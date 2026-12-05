//! PST Lab: runs operation scripts against a PST file with either engine and returns a text log, so that the C engine (`openpst`) and
//! the Rust engine (`openpst-rs`) can be compared (the log and the resulting file bytes).
//!
//! A script is a list of operations separated by `;`, the arguments of each separated by `,`:
//!
//! | op | arguments |
//! |---|---|
//! | `create` | display name (creates the file anew) |
//! | `dump` | – (folder tree with counts and a digest of every folder's rows) |
//! | `fcreate` | parent folder, name \[, container class\] |
//! | `frename` / `fmove` | folder, name / destination folder |
//! | `fdelete` / `fpurge` / `fprot` | folder |
//! | `move` / `copy` | destination folder, messages |
//! | `delete` / `purge` | messages |
//! | `state` | read (-1 / 0 / 1), flag (-1 / 0 / 1 / 2), messages |
//! | `import` | folder, count (synthesized messages: recipients incl. Bcc, HTML + text, an attachment) |
//! | `xcopy` | source PST path, destination folder, messages (messages are resolved in the source) |
//! | `xtree` | source PST path, destination parent folder, name: a new folder `name` gets the source's whole IPM folder tree, every message copied (one `copy_messages_to` per folder) |
//! | `fix` | 0 (count) / 1 (repair) |
//! | `check` | – |
//! | `reopen` | – (closes and opens the file again) |
//!
//! Folders: `root`, `ipm`, `deleted`, `last` (the last folder created), `0x…` (a NID), or `p:Path/Below/IPM` (folder_find from the IPM
//! root). Messages: `m:<folder>:<start>:<count>` (rows of the folder's contents table), `new` (the NIDs the last copy / import returned),
//! several joined with `+`.

pub fn fnv(h: &mut u64, s: &str) {
    for b in s.bytes() {
        *h ^= b as u64;
        *h = h.wrapping_mul(0x100_0000_01b3);
    }
}

fn parse_nid(s: &str) -> Option<u32> {
    let s = s.trim();
    if let Some(h) = s.strip_prefix("0x") {
        u32::from_str_radix(h, 16).ok()
    } else {
        s.parse().ok()
    }
}

static ATT_DATA: &[u8] = b"PST Lab attachment payload. The quick brown fox jumps over the lazy dog. 0123456789\n";

macro_rules! runner {
    ($fname:ident, $m:ident, $conv:expr, $code:expr) => {
        pub fn $fname(path: &str, script: &str) -> Vec<String> {
            use $m::{ImportAttachment, ImportMessage, ImportRecipient, Pst};
            let mut log: Vec<String> = Vec::new();
            let ops: Vec<&str> = script.split(';').map(str::trim).filter(|s| !s.is_empty()).collect();
            let creating = ops.first().is_some_and(|o| o.starts_with("create"));
            let ro = ops.first() == Some(&"ro");
            let mut pst: Option<Pst> = None;
            if !creating {
                match Pst::open($conv(path), !ro) {
                    Ok(p) => pst = Some(p),
                    Err(e) => {
                        log.push(format!("open -> Err({})", $code(&e)));
                        return log;
                    }
                }
            }
            let mut last_folder = 0u32;
            let mut new_msgs: Vec<u32> = Vec::new();

            fn folder(p: &Pst, s: &str, last: u32) -> Option<u32> {
                match s {
                    "root" => Some(p.root_folder()),
                    "ipm" => Some(p.ipm_root()),
                    "deleted" => Some(p.deleted_items()),
                    "last" => Some(last),
                    _ => match s.strip_prefix("p:") {
                        Some(path) => p.folder_find(p.ipm_root(), path).ok(),
                        None => parse_nid(s),
                    },
                }
            }
            fn msgs(p: &Pst, s: &str, last: u32, newm: &[u32]) -> Option<Vec<u32>> {
                let mut out = Vec::new();
                for part in s.split('+') {
                    if part == "new" {
                        out.extend_from_slice(newm);
                        continue;
                    }
                    if let Some(rest) = part.strip_prefix("m:") {
                        let q: Vec<&str> = rest.rsplitn(3, ':').collect(); // count, start, folder (the folder may contain ':')
                        if q.len() != 3 {
                            return None;
                        }
                        let f = folder(p, q[2], last)?;
                        let rows = p.messages(f).ok()?;
                        let (a, n): (usize, usize) = (q[1].parse().ok()?, q[0].parse().ok()?);
                        out.extend(rows.iter().skip(a).take(n).map(|r| r.nid));
                    } else {
                        out.push(parse_nid(part)?);
                    }
                }
                Some(out)
            }
            fn dump(p: &Pst, log: &mut Vec<String>) {
                fn walk(p: &Pst, nid: u32, depth: usize, log: &mut Vec<String>) {
                    if depth > 40 {
                        return;
                    }
                    let Ok(kids) = p.folder_children(nid) else {
                        log.push(format!("{:w$}0x{nid:x}: children unreadable", "", w = depth * 2));
                        return;
                    };
                    for k in kids {
                        let mut h = 0xcbf2_9ce4_8422_2325u64;
                        let rows = p.messages(k.nid);
                        let nrows = rows.as_ref().map_or(-1, |r| r.len() as i64);
                        if let Ok(rows) = &rows {
                            for r in rows {
                                fnv(&mut h, &format!("{}|{}|{}|{}|{}|{}|{}|{}", r.nid, r.flags, r.size, r.received, r.subject, r.sender, r.to, r.flag_status));
                            }
                        }
                        log.push(format!(
                            "{:w$}0x{:x} {:?} count={} unread={} sub={} rows={} digest={:016x}",
                            "",
                            k.nid,
                            k.name,
                            k.content_count,
                            k.unread_count,
                            k.has_subfolders,
                            nrows,
                            h,
                            w = depth * 2
                        ));
                        walk(p, k.nid, depth + 1, log);
                    }
                }
                walk(p, p.root_folder(), 0, log);
            }

            for op in ops {
                let a: Vec<&str> = op.split(',').map(str::trim).collect();
                let name = a[0];
                if name == "create" {
                    let _ = std::fs::remove_file(path);
                    pst = None;
                    match Pst::create($conv(path), a.get(1).copied().unwrap_or("PST Lab")) {
                        Ok(p) => {
                            pst = Some(p);
                            log.push(format!("{op} -> Ok"));
                        }
                        Err(e) => log.push(format!("{op} -> Err({})", $code(&e))),
                    }
                    continue;
                }
                if name == "reopen" {
                    pst = None;
                    match Pst::open($conv(path), true) {
                        Ok(p) => {
                            pst = Some(p);
                            log.push(format!("{op} -> Ok"));
                        }
                        Err(e) => log.push(format!("{op} -> Err({})", $code(&e))),
                    }
                    continue;
                }
                let Some(p) = pst.as_mut() else {
                    log.push(format!("{op} -> no file"));
                    continue;
                };
                macro_rules! f {
                    ($i:expr) => {
                        match a.get($i).and_then(|s| folder(p, s, last_folder)) {
                            Some(x) => x,
                            None => {
                                log.push(format!("{op} -> bad folder"));
                                continue;
                            }
                        }
                    };
                }
                macro_rules! ms {
                    ($i:expr) => {
                        match a.get($i).and_then(|s| msgs(p, s, last_folder, &new_msgs)) {
                            Some(x) => x,
                            None => {
                                log.push(format!("{op} -> bad messages"));
                                continue;
                            }
                        }
                    };
                }
                macro_rules! out {
                    ($r:expr) => {
                        match $r {
                            Ok(v) => log.push(format!("{op} -> Ok({:?})", v)),
                            Err(e) => log.push(format!("{op} -> Err({})", $code(&e))),
                        }
                    };
                }
                match name {
                    "ro" => {}
                    "dump" => dump(p, &mut log),
                    "fprot" => {
                        let x = f!(1);
                        out!(p.folder_is_protected(x));
                    }
                    "fcreate" => {
                        let par = f!(1);
                        let r = p.folder_create(par, a.get(2).copied().unwrap_or("New"), a.get(3).copied());
                        if let Ok(n) = &r {
                            last_folder = *n;
                        }
                        out!(r);
                    }
                    "frename" => {
                        let x = f!(1);
                        out!(p.folder_rename(x, a.get(2).copied().unwrap_or("Renamed")));
                    }
                    "fmove" => {
                        let (x, d) = (f!(1), f!(2));
                        out!(p.folder_move(x, d));
                    }
                    "fdelete" => {
                        let x = f!(1);
                        out!(p.folder_delete(x).map(|r| (r.permanent, r.stats.folders, r.stats.messages)));
                    }
                    "fpurge" => {
                        let x = f!(1);
                        out!(p.folder_purge(x).map(|s| (s.folders, s.messages)));
                    }
                    "move" => {
                        let (d, m) = (f!(1), ms!(2));
                        out!(p.move_messages(&m, d).map(|_| m.len()));
                    }
                    "copy" => {
                        let (d, m) = (f!(1), ms!(2));
                        let r = p.copy_messages(&m, d);
                        if let Ok(v) = &r {
                            new_msgs = v.clone();
                        }
                        out!(r);
                    }
                    "delete" => {
                        let m = ms!(1);
                        out!(p.delete_messages(&m).map(|r| (r.moved, r.purged)));
                    }
                    "purge" => {
                        let m = ms!(1);
                        out!(p.purge_messages(&m).map(|_| m.len()));
                    }
                    "state" => {
                        let rd: i32 = a.get(1).and_then(|s| s.parse().ok()).unwrap_or(-1);
                        let fl: i32 = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(-1);
                        let m = ms!(3);
                        let read = if rd < 0 { None } else { Some(rd != 0) };
                        let flag = if fl < 0 { None } else { Some(fl) };
                        out!(p.set_message_state(&m, read, flag).map(|_| m.len()));
                    }
                    "import" => {
                        let fo = f!(1);
                        let n: usize = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(1);
                        let subjects: Vec<String> = (0..n).map(|i| format!("PST Lab import {i} – naïve café ✓")).collect();
                        let texts: Vec<String> = (0..n).map(|i| format!("Body of message {i}.\r\nSecond line.")).collect();
                        let htmls: Vec<String> = (0..n).map(|i| format!("<html><body><p>Message <b>{i}</b></p></body></html>")).collect();
                        let msgs: Vec<ImportMessage> = (0..n)
                            .map(|i| ImportMessage {
                                message_class: None,
                                subject: &subjects[i],
                                sender_name: "Lab Sender",
                                sender_email: "sender@example.com",
                                body_text: Some(&texts[i]),
                                body_html: if i % 2 == 0 { Some(&htmls[i]) } else { None },
                                transport_headers: Some("Received: from lab\r\nSubject: test\r\n"),
                                message_id: Some("<lab@example.com>"),
                                sent: 133_000_000_000_000_000 + i as i64 * 600_000_000,
                                received: 0,
                                importance: (i % 3) as i32,
                                read: i % 2 == 1,
                                recipients: vec![
                                    ImportRecipient { name: "To Person", email: "to@example.com", kind: 1 },
                                    ImportRecipient { name: "", email: "cc@example.com", kind: 2 },
                                    ImportRecipient { name: "Hidden Bcc", email: "bcc@example.com", kind: 3 },
                                ],
                                attachments: if i % 3 == 0 {
                                    vec![ImportAttachment {
                                        filename: "notes.txt",
                                        mime: Some("text/plain"),
                                        content_id: None,
                                        data: ATT_DATA,
                                        hidden: false,
                                        modified: 0,
                                    }]
                                } else {
                                    Vec::new()
                                },
                            })
                            .collect();
                        let r = p.import_messages(fo, &msgs);
                        if let Ok(v) = &r {
                            new_msgs = v.clone();
                        }
                        out!(r);
                    }
                    "xcopy" => {
                        let src = match Pst::open($conv(a.get(1).copied().unwrap_or("")), false) {
                            Ok(s) => s,
                            Err(e) => {
                                log.push(format!("{op} -> source Err({})", $code(&e)));
                                continue;
                            }
                        };
                        let d = f!(2);
                        let m = match a.get(3).and_then(|s| msgs(&src, s, 0, &[])) {
                            Some(m) => m,
                            None => {
                                log.push(format!("{op} -> bad messages"));
                                continue;
                            }
                        };
                        let r = src.copy_messages_to(&m, p, d);
                        if let Ok(v) = &r {
                            new_msgs = v.clone();
                        }
                        out!(r);
                    }
                    "xtree" => {
                        let src = match Pst::open($conv(a.get(1).copied().unwrap_or("")), false) {
                            Ok(s) => s,
                            Err(e) => {
                                log.push(format!("{op} -> source Err({})", $code(&e)));
                                continue;
                            }
                        };
                        let parent = f!(2);
                        let top = match p.folder_create(parent, a.get(3).copied().unwrap_or("Copy"), None) {
                            Ok(n) => n,
                            Err(e) => {
                                log.push(format!("{op} -> Err({})", $code(&e)));
                                continue;
                            }
                        };
                        let (mut nf, mut nm, mut errs) = (0usize, 0usize, 0usize);
                        let mut stack = vec![(src.ipm_root(), top, 0usize)];
                        while let Some((sf, df, depth)) = stack.pop() {
                            nf += 1;
                            let rows: Vec<u32> = src.messages(sf).map(|v| v.into_iter().map(|r| r.nid).collect()).unwrap_or_default();
                            if !rows.is_empty() {
                                match src.copy_messages_to(&rows, p, df) {
                                    Ok(v) => nm += v.len(),
                                    Err(e) => {
                                        errs += 1;
                                        log.push(format!("    folder 0x{sf:x}: {} messages -> Err({})", rows.len(), $code(&e)));
                                    }
                                }
                            }
                            if depth >= 40 {
                                continue;
                            }
                            let Ok(kids) = src.folder_children(sf) else { continue };
                            for k in kids.into_iter().rev() {
                                match p.folder_create(df, &k.name, None) {
                                    Ok(n) => stack.push((k.nid, n, depth + 1)),
                                    Err(e) => {
                                        errs += 1;
                                        log.push(format!("    folder {:?}: create -> Err({})", k.name, $code(&e)));
                                    }
                                }
                            }
                        }
                        log.push(format!("{op} -> Ok({nf} folders, {nm} messages, {errs} errors)"));
                    }
                    "fix" => {
                        let apply = a.get(1).is_some_and(|s| *s == "1");
                        out!(p.fix(apply));
                    }
                    "check" => match p.check() {
                        Ok((r, text)) => {
                            log.push(format!("{op} -> Ok({r:?})"));
                            log.extend(text.lines().map(|l| format!("    {l}")));
                        }
                        Err(e) => log.push(format!("{op} -> Err({})", $code(&e))),
                    },
                    _ => log.push(format!("{op} -> unknown operation")),
                }
            }
            log
        }
    };
}

fn c_code(e: &openpst::Error) -> i32 {
    use openpst::Error::*;
    match e {
        Io { code, .. } | Format { code, .. } | Unsupported { code, .. } | NotFound { code, .. } | NoMem { code, .. } | Arg { code, .. }
        | State { code, .. } | Refused { code, .. } | Other { code, .. } => *code,
        _ => -100,
    }
}

fn rs_code(e: &openpst_rs::Error) -> i32 {
    e.code()
}

runner!(run_c, openpst, std::path::Path::new, c_code);
runner!(run_rs, openpst_rs, std::convert::identity, rs_code);

/// Runs `script` on `path` with engine "c" or "rs".
pub fn run(engine: &str, path: &str, script: &str) -> Vec<String> {
    match engine {
        "c" => run_c(path, script),
        _ => run_rs(path, script),
    }
}

// ---- browsing (read-only, for the GUI) --------------------------------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct FolderLine {
    pub depth: usize,
    pub nid: u32,
    pub name: String,
    pub count: i32,
    pub unread: i32,
}

#[derive(Debug, Clone)]
pub struct MsgLine {
    pub nid: u32,
    pub read: bool,
    pub flag: i32,
    pub size: i64,
    pub received: String,
    pub sender: String,
    pub subject: String,
}

macro_rules! browser {
    ($tree:ident, $rows:ident, $m:ident, $conv:expr) => {
        pub fn $tree(path: &str) -> Result<(Vec<FolderLine>, u32, u32), String> {
            let p = $m::Pst::open($conv(path), false).map_err(|e| e.to_string())?;
            let mut out = Vec::new();
            fn walk(p: &$m::Pst, nid: u32, depth: usize, out: &mut Vec<FolderLine>) {
                if depth > 40 {
                    return;
                }
                let Ok(kids) = p.folder_children(nid) else { return };
                for k in kids {
                    out.push(FolderLine { depth, nid: k.nid, name: k.name.clone(), count: k.content_count, unread: k.unread_count });
                    walk(p, k.nid, depth + 1, out);
                }
            }
            walk(&p, p.root_folder(), 0, &mut out);
            Ok((out, p.ipm_root(), p.deleted_items()))
        }
        pub fn $rows(path: &str, folder: u32) -> Result<Vec<MsgLine>, String> {
            let p = $m::Pst::open($conv(path), false).map_err(|e| e.to_string())?;
            let rows = p.messages(folder).map_err(|e| e.to_string())?;
            Ok(rows
                .into_iter()
                .map(|r| MsgLine {
                    nid: r.nid,
                    read: r.is_read,
                    flag: r.flag_status,
                    size: r.size,
                    received: r.received_iso.unwrap_or_default(),
                    sender: r.sender,
                    subject: r.subject,
                })
                .collect())
        }
    };
}

browser!(tree_c, rows_c, openpst, std::path::Path::new);
browser!(tree_rs, rows_rs, openpst_rs, std::convert::identity);

/// Folder tree: (folders depth first, IPM root, Deleted Items).
pub fn tree(engine: &str, path: &str) -> Result<(Vec<FolderLine>, u32, u32), String> {
    if engine == "c" {
        tree_c(path)
    } else {
        tree_rs(path)
    }
}

pub fn rows(engine: &str, path: &str, folder: u32) -> Result<Vec<MsgLine>, String> {
    if engine == "c" {
        rows_c(path, folder)
    } else {
        rows_rs(path, folder)
    }
}
